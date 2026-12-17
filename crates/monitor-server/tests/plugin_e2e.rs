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

#[test]
fn ac54_second_start_attaches_without_a_process_or_a_tab_and_projects_stay_apart() {
    let Some(mut s) = Site::new() else { return };
    let (a, b) = (s.project("proj-a"), s.project("proj-b"));
    s.start(&a, "sess-1");
    s.up(&a, 1);
    let first = s.monitors_of(&a);
    assert_eq!(first.len(), 1);

    // The binary is cached now, so this start takes the quick path and attaches.
    s.start(&a, "sess-2");
    assert_eq!(
        s.ask(&a, &format!("attach {} sess-2", a.key)).as_deref(),
        Some("ok"),
        "an attach for a known session"
    );
    assert!(s.ping(&a));
    assert_eq!(s.monitors_of(&a), first, "same single process");
    assert_eq!(s.opened().len(), 1, "no second tab");
    assert_eq!(s.rig.fx.requests(), 1, "no second download");

    // Another project gets a monitor and a tab of its own.
    s.start(&b, "sess-3");
    s.up(&b, 2);
    assert_eq!(s.monitors_of(&b).len(), 1);
    assert_ne!(s.monitors_of(&b)[0].0, first[0].0);
    assert_eq!(s.monitors_of(&a), first, "the first project is untouched");
    assert_eq!(s.opened().len(), 2);
    let ports: std::collections::HashSet<_> = s
        .opened()
        .iter()
        .map(|u| u.split("?launch=").next().unwrap().to_owned())
        .collect();
    assert_eq!(ports.len(), 2, "two monitors, two ports");
}

/// True once no monitor of `p` is left and its socket is gone.
fn stopped(s: &Site, p: &Project) -> bool {
    s.monitors_of(p).is_empty() && !s.sock(p).exists()
}

#[test]
fn ac55_the_last_session_ending_stops_the_monitor_and_leaves_nothing_behind() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "sess-1");
    s.up(&p, 1);
    s.start(&p, "sess-2");
    assert!(s.ping(&p));

    // One session ending is not the last one.
    s.end(&p, "sess-1");
    std::thread::sleep(Duration::from_millis(300));
    assert!(s.ping(&p) && s.monitors_of(&p).len() == 1);

    let t = Instant::now();
    s.end(&p, "sess-2");
    wait_for("the monitor to stop", 15, || stopped(&s, &p));
    assert!(t.elapsed() <= Duration::from_secs(15), "{:?}", t.elapsed());
    // The per-key lock file stays on disk by design (unlinking it would race a new claim);
    // what must not be left is a socket or a held lock, so take the lock here.
    let left: Vec<String> = std::fs::read_dir(s.run_dir())
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        left.iter().all(|n| n.ends_with(".lock")),
        "left behind: {left:?}"
    );
    for name in &left {
        let f = std::fs::File::open(s.run_dir().join(name)).unwrap();
        f.try_lock().expect("the lock was released");
    }
}

#[test]
fn ac55_an_end_then_a_start_inside_the_grace_keeps_the_monitor_running() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "before");
    s.up(&p, 1);
    let pid = s.monitors_of(&p);

    // The /clear shape: the session ends and a new one starts straight away.
    s.end(&p, "before");
    s.start(&p, "after");
    // Past the 10 s grace the monitor is still the same process, with no new tab.
    let past = Instant::now() + Duration::from_millis(11_500);
    while Instant::now() < past {
        assert!(s.sock(&p).exists(), "the monitor left during the grace");
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(s.ping(&p));
    assert_eq!(s.monitors_of(&p), pid);
    assert_eq!(s.opened().len(), 1);
    // The 30 minute idle exit is not waited for here: the instance state machine tests in
    // monitor-core (plugin::instance) and the fake-clock tests in app::managed cover it.
}
