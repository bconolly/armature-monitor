//! The real binary, started the way the plugin starts it: hooks that print
//! nothing, a detached monitor that stops after its last session, and a fake
//! `open` in place of the browser. Everything lives in a temp directory, never
//! in the owner's run directory.

#[path = "common/page_http.rs"]
mod page_http;
#[path = "common/short_dir.rs"]
mod short_dir;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use monitor_core::plugin::key::{instance_key, short_key};

const BIN: &str = env!("CARGO_BIN_EXE_armature-monitor");

/// The program the monitor's `SystemOpener` runs on this platform, so the fake sits where
/// the real browser opener would be looked up.
fn opener_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

struct Site {
    dir: PathBuf,
    project: PathBuf,
    key: String,
    sessions: Vec<String>,
}

impl Site {
    fn new() -> Site {
        // Short: a Unix socket path may not pass 103 bytes.
        let dir = short_dir::short_folder("p").keep();
        let dir = std::fs::canonicalize(dir).unwrap();
        let project = dir.join("proj");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(dir.join("home")).unwrap();
        let bin = dir.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let fake = bin.join(opener_name());
        std::fs::write(&fake, "#!/bin/sh\necho \"$1\" >> \"$TMPDIR/open.log\"\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let key = instance_key(project.to_str().unwrap()).as_str().to_owned();
        Site {
            dir,
            project,
            key,
            sessions: Vec::new(),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("TMPDIR", &self.dir)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.join("bin").display()),
            )
            .env("CLAUDE_PROJECT_DIR", &self.project);
        c
    }

    fn hook(&mut self, which: &str, input: &str) -> (Output, Duration) {
        let t = Instant::now();
        let mut child = self
            .command(&["hook", which])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        (out, t.elapsed())
    }

    fn event(session: &str) -> String {
        format!(r#"{{"session_id":"{session}","cwd":"/nowhere","source":"startup"}}"#)
    }

    /// The project's file of this kind in the run directory.
    fn run_file(&self, kind: &str) -> PathBuf {
        let key = monitor_core::plugin::control::InstanceKey::parse(&self.key).unwrap();
        self.dir
            .join("armature-monitor")
            .join(format!("{}.{kind}", short_key(&key)))
    }

    fn sock(&self) -> PathBuf {
        self.run_file("sock")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.run_file("log")).unwrap_or_default()
    }

    fn opens(&self) -> usize {
        std::fs::read_to_string(self.dir.join("open.log")).map_or(0, |s| s.lines().count())
    }

    fn ask(&self, line: &str) -> Option<String> {
        let mut c = UnixStream::connect(self.sock()).ok()?;
        c.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        c.write_all(format!("{line}\n").as_bytes()).ok()?;
        let mut out = String::new();
        c.read_to_string(&mut out).ok()?;
        Some(out.trim().to_owned())
    }
}

impl Drop for Site {
    /// A failed test must not leave a monitor running.
    fn drop(&mut self) {
        for s in &self.sessions {
            self.ask(&format!("detach {} {s}", self.key));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn quiet(out: &Output) {
    assert!(out.status.success(), "{:?}", out.status);
    assert!(out.stdout.is_empty(), "a hook wrote to stdout");
    assert!(out.stderr.is_empty(), "a hook wrote to stderr");
}

#[test]
fn hooks_start_one_monitor_reuse_it_and_stop_it_with_nothing_printed() {
    let mut site = Site::new();
    site.sessions = vec!["sess-a".into(), "sess-b".into()];

    let (out, took) = site.hook("session-start", &Site::event("sess-a"));
    quiet(&out);
    assert!(took < Duration::from_secs(3), "the hook waited {took:?}");
    wait_until("the monitor's socket", 20, || site.sock().exists());
    wait_until("the one tab", 20, || site.opens() == 1);
    let ping = format!("ping {}", site.key);
    wait_until("a ping", 20, || site.ask(&ping).as_deref() == Some("ok"));

    // A second session attaches, starts no process and opens no tab.
    let (out, took) = site.hook("session-start", &Site::event("sess-b"));
    quiet(&out);
    assert!(took < Duration::from_secs(3));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(site.opens(), 1, "a second session opened a tab");

    // `open` gives one status line, never the URL, and a new tab.
    std::thread::sleep(Duration::from_millis(1100));
    let open = site.command(&["open"]).output().unwrap();
    let line = String::from_utf8(open.stdout).unwrap();
    assert_eq!(line.trim(), "Opened a new armature-monitor tab.");
    assert!(!line.contains("http") && !line.contains("launch"));
    wait_until("the second tab", 10, || site.opens() == 2);

    // Both sessions end: the monitor stops after the grace and leaves no socket.
    for s in ["sess-a", "sess-b"] {
        let (out, took) = site.hook("session-end", &Site::event(s));
        quiet(&out);
        // The hook's own budget is one second; the margin is for a loaded runner.
        assert!(took < Duration::from_secs(1), "the hook waited {took:?}");
    }
    wait_until("the monitor to stop", 30, || !site.sock().exists());
    let gone = site.command(&["open"]).output().unwrap();
    assert_eq!(
        String::from_utf8(gone.stdout).unwrap().trim(),
        "No armature-monitor is running for this project. Start a new session to start one."
    );
}

/// Every regular file under `dir`, read as lossy text.
fn files_under(dir: &std::path::Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            out.extend(files_under(&path));
        } else if meta.is_file() {
            let text =
                String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned();
            out.push((path, text));
        }
    }
    out
}

#[test]
fn the_launch_code_reaches_only_the_opener() {
    let mut site = Site::new();
    site.sessions = vec!["sess-a".into()];
    let mut seen = String::new(); // everything a hook or the open command printed
    fn take(seen: &mut String, out: &Output) {
        seen.push_str(&String::from_utf8_lossy(&out.stdout));
        seen.push_str(&String::from_utf8_lossy(&out.stderr));
    }

    let (out, _) = site.hook("session-start", &Site::event("sess-a"));
    take(&mut seen, &out);
    wait_until("the first tab", 20, || site.opens() == 1);
    let ping = format!("ping {}", site.key);
    wait_until("a ping", 20, || site.ask(&ping).as_deref() == Some("ok"));
    // Over the socket, a request must never be answered with the code either.
    let reply = site.ask(&format!("open {}", site.key));
    seen.push_str(&reply.unwrap_or_default());
    std::thread::sleep(Duration::from_millis(1100));
    let open = site.command(&["open"]).output().unwrap();
    take(&mut seen, &open);
    wait_until("the later tabs", 20, || site.opens() >= 2);
    let (out, _) = site.hook("session-end", &Site::event("sess-a"));
    take(&mut seen, &out);

    let log = std::fs::read_to_string(site.dir.join("open.log")).unwrap();
    let codes: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split("launch=").nth(1))
        .collect();
    assert!(!codes.is_empty(), "the fake opener received no URL");
    let run_dir = site.dir.join("armature-monitor");
    let files = files_under(&run_dir);
    for code in codes {
        assert_eq!(code.len(), 64, "the opener got a real code");
        assert!(
            !seen.contains(code),
            "the code reached a hook or the open command"
        );
        for (path, text) in &files {
            assert!(!text.contains(code), "the code is in {path:?}");
        }
    }
    wait_until("the monitor to stop", 30, || !site.sock().exists());
    for (path, text) in files_under(&run_dir) {
        assert!(
            !log.lines()
                .filter_map(|l| l.split("launch=").nth(1))
                .any(|c| text.contains(c)),
            "{path:?}"
        );
    }
}

#[test]
fn a_hook_with_bad_input_or_no_monitor_still_exits_zero_and_prints_nothing() {
    let mut site = Site::new();
    for input in [
        "",
        "not json",
        "{}",
        r#"{"session_id":"../x"}"#,
        &"x".repeat(100_000),
    ] {
        for which in ["session-start", "session-end"] {
            let (out, _) = site.hook(which, input);
            quiet(&out);
        }
    }
    let (out, _) = site.hook("session-end", &Site::event("never-attached"));
    quiet(&out);
    assert!(!site.sock().exists(), "bad input started a monitor");
}

#[test]
fn managed_mode_writes_nothing_to_stdout() {
    let mut site = Site::new();
    site.sessions = vec!["only".into()];
    let project = site.project.to_str().unwrap().to_owned();
    let mut child = site
        .command(&[
            "serve",
            "--managed",
            "--session",
            "only",
            "--project",
            &project,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("the socket", 20, || site.sock().exists());
    wait_until("the tab", 20, || site.opens() == 1);
    site.ask(&format!("detach {} only", site.key));
    wait_until("the exit", 30, || child.try_wait().unwrap().is_some());
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out, "", "managed mode wrote to stdout");
    assert!(child.wait().unwrap().success());
    assert!(!site.sock().exists());
}

/// `dd/mm/yyyy hh:mm:ss ` at the front of a line.
fn is_stamped(line: &str) -> bool {
    let shape: String = line
        .chars()
        .take(20)
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    shape == "00/00/0000 00:00:00 "
}

#[test]
fn a_managed_monitor_logs_its_start_audit_lines_and_stop() {
    let mut site = Site::new();
    site.sessions = vec!["sess-a".into()];
    let plan = site.project.join("docs/plan");
    std::fs::create_dir_all(&plan).unwrap();
    std::fs::write(plan.join("plan.md"), "document-marker-before\n").unwrap();

    let (out, _) = site.hook("session-start", &Site::event("sess-a"));
    quiet(&out);
    wait_until("the tab", 20, || site.opens() == 1);

    // A plan save through the page leaves an audit line.
    let url = std::fs::read_to_string(site.dir.join("open.log")).unwrap();
    let url = url.trim();
    let code = page_http::code_of(url);
    let (status, token) = page_http::redeem(url, code);
    let token = token.unwrap_or_else(|| panic!("no token: {status}"));
    let host = page_http::host_of(url);
    let origin = format!("http://{host}");
    let headers = [
        ("x-monitor-token", token.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let got = page_http::request(&host, "GET /api/docs/plan.md", &headers, "");
    let got: serde_json::Value =
        serde_json::from_str(got.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let put = serde_json::json!({ "content": "document-marker-after\n", "base_hash": got["hash"] });
    let saved = page_http::request(&host, "PUT /api/docs/plan.md", &headers, &put.to_string());
    assert!(saved.starts_with("HTTP/1.1 200"), "{saved}");

    let (out, _) = site.hook("session-end", &Site::event("sess-a"));
    quiet(&out);
    wait_until("the monitor to stop", 30, || !site.sock().exists());
    let end = Instant::now() + Duration::from_secs(5);
    while !site.log().contains(" stopped") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }

    let log = site.log();
    assert!(log.lines().all(is_stamped), "{log:?}");
    let at = |what: &str| log.lines().position(|l| l.contains(what));
    let (started, audit, stopped) = (
        at(" started"),
        at("audit plan-write plan.md "),
        at(" stopped"),
    );
    assert!(
        started == Some(0) && audit > started && stopped > audit,
        "{log:?}"
    );
    let mode = std::fs::metadata(site.run_file("log"))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
    for secret in [code, token.as_str(), "launch=", "http", "document-marker"] {
        assert!(!log.contains(secret), "{secret:?} is in the log: {log:?}");
    }
}
