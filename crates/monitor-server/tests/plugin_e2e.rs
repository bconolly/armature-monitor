//! The plugin end to end with fakes only: the real plugin scripts, the real monitor binary,
//! a fixture server in place of GitHub, a fake `open` in place of the browser, a temp HOME
//! (so a temp Claude home) and a temp TMPDIR for the run directory.
//!
//! The scripts force PATH to the system directories, so a monitor started through them
//! would reach the real `/usr/bin/open`. The "downloaded binary" is therefore a two-line
//! shim, pinned in release.lock, that puts the fake `open` first on PATH, points TMPDIR at
//! the temp run directory and execs the real monitor binary. Everything after that is real.

mod plugin_support;

use plugin_support::*;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use monitor_core::plugin::key::{instance_key, short_key};

const REAL: &str = env!("CARGO_BIN_EXE_armature-monitor");

struct Project {
    dir: PathBuf,
    key: String,
}

struct Site {
    rig: Rig,
    root: PathBuf,
    seen: Vec<String>,
}

fn slug(p: &Path) -> String {
    p.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

impl Site {
    /// None off macOS arm64 (the skip is printed by `supported`).
    fn new() -> Option<Site> {
        if !supported() {
            return None;
        }
        // Short: a Unix socket path may not pass 103 bytes.
        let root = tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .unwrap()
            .keep();
        let root = std::fs::canonicalize(root).unwrap();
        for d in ["tmp", "bin"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        let fake = root.join("bin/open");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho \"$1\" >> '{}'\n",
                root.join("open.log").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let shim = format!(
            "#!/bin/sh\nPATH='{}:/usr/bin:/bin'; TMPDIR='{}'; export PATH TMPDIR\nexec '{REAL}' \"$@\"\n",
            root.join("bin").display(),
            root.join("tmp").display()
        )
        .into_bytes();
        let mut rig = Rig::good();
        rig.write_lock(&lock_text(VERSION, &sha256(&shim)));
        rig.fx.set(Serve::Body(shim.clone()));
        rig.good = shim;
        Some(Site {
            rig,
            root,
            seen: Vec::new(),
        })
    }

    fn project(&self, name: &str) -> Project {
        let dir = self.root.join(name);
        std::fs::create_dir(&dir).unwrap();
        let key = instance_key(dir.to_str().unwrap()).as_str().to_owned();
        Project { dir, key }
    }

    /// A transcript for `session` in the project's slug directory under the temp Claude home.
    fn transcript(&self, p: &Project, session: &str) {
        let d = self.rig.home.join(".claude/projects").join(slug(&p.dir));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("{session}.jsonl")), "").unwrap();
    }

    fn event(p: &Project, session: &str) -> String {
        format!(
            r#"{{"session_id":"{session}","cwd":"{}","source":"startup"}}"#,
            p.dir.display()
        )
    }

    /// Runs a plugin script, keeps what it printed for the leak search.
    fn script(&mut self, script: &str, p: &Project, stdin: &str) -> Ran {
        let r = self.rig.run(
            script,
            &[],
            stdin,
            &[("CLAUDE_PROJECT_DIR", p.dir.to_str().unwrap())],
        );
        self.seen.push(r.out.clone());
        self.seen.push(r.err.clone());
        r
    }

    fn start(&mut self, p: &Project, session: &str) -> Ran {
        let r = self.script("session-start.sh", p, &Site::event(p, session));
        assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, "", ""));
        r
    }

    #[allow(dead_code)]
    fn end(&mut self, p: &Project, session: &str) -> Ran {
        let r = self.script("session-end.sh", p, &Site::event(p, session));
        assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, "", ""));
        r
    }

    fn run_dir(&self) -> PathBuf {
        self.root.join("tmp/armature-monitor")
    }

    fn sock(&self, p: &Project) -> PathBuf {
        let key = monitor_core::plugin::control::InstanceKey::parse(&p.key).unwrap();
        self.run_dir().join(format!("{}.sock", short_key(&key)))
    }

    fn opened(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.join("open.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn ask_raw(&self, p: &Project, bytes: &[u8], half_close: bool) -> Option<String> {
        let mut c = UnixStream::connect(self.sock(p)).ok()?;
        c.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        c.write_all(bytes).ok()?;
        if half_close {
            c.shutdown(std::net::Shutdown::Write).ok()?;
        }
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        Some(out.trim().to_owned())
    }

    fn ask(&self, p: &Project, line: &str) -> Option<String> {
        self.ask_raw(p, format!("{line}\n").as_bytes(), false)
    }

    fn ping(&self, p: &Project) -> bool {
        self.ask(p, &format!("ping {}", p.key)).as_deref() == Some("ok")
    }

    /// Command lines of processes whose arguments mention anything under this site.
    fn procs(&self) -> Vec<(u32, String)> {
        let o = Command::new("/bin/ps")
            .args(["-axo", "pid=,command="])
            .output()
            .unwrap();
        let root = self.root.to_str().unwrap();
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| l.contains(root) && l.contains("serve --managed"))
            .filter_map(|l| {
                let l = l.trim_start();
                let (pid, cmd) = l.split_once(' ')?;
                Some((pid.parse().ok()?, cmd.to_owned()))
            })
            .collect()
    }

    fn monitors_of(&self, p: &Project) -> Vec<(u32, String)> {
        let dir = p.dir.to_str().unwrap().to_owned();
        self.procs()
            .into_iter()
            .filter(|(_, c)| {
                c.contains(&format!("--project {dir} ")) || c.ends_with(&format!("--project {dir}"))
            })
            .collect()
    }

    /// Waits for the project's monitor to answer `ping` and for its first tab.
    fn up(&self, p: &Project, tabs: usize) {
        wait_for("the monitor's socket", 30, || self.sock(p).exists());
        wait_for("a ping", 30, || self.ping(p));
        wait_for("the tab", 30, || self.opened().len() >= tabs);
    }
}

impl Drop for Site {
    /// A failed test must not leave a monitor running or a directory behind.
    fn drop(&mut self) {
        for (pid, _) in self.procs() {
            let _ = Command::new("/bin/kill").arg(pid.to_string()).output();
        }
        let end = Instant::now() + Duration::from_secs(10);
        while !self.procs().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn ac53_first_start_opens_one_tab_following_the_session_the_hook_named() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.transcript(&p, "sess-old");
    s.transcript(&p, "sess-new");

    // Nothing is cached, so the script fetches in the background and returns at once.
    let r = s.start(&p, "sess-new");
    assert!(
        r.took < Duration::from_secs(3),
        "the hook waited {:?}",
        r.took
    );
    s.up(&p, 1);

    assert_eq!(s.rig.fx.requests(), 1, "one download");
    let mons = s.monitors_of(&p);
    assert_eq!(mons.len(), 1, "one monitor: {mons:?}");
    assert!(
        mons[0].1.contains("--session sess-new") && !mons[0].1.contains("sess-old"),
        "the monitor follows the hook's session id: {}",
        mons[0].1
    );
    // Give a second tab every chance to appear; there must still be exactly one.
    assert!(s.ping(&p));
    assert_eq!(s.opened().len(), 1, "the fake open was called once");
    assert!(s.opened()[0].starts_with("http://127.0.0.1:"));
    assert!(
        s.seen.iter().all(String::is_empty),
        "scripts printed something"
    );
}
