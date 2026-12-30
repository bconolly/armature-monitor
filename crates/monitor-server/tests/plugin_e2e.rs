//! The plugin end to end with fakes only: the real plugin scripts, the real monitor binary,
//! a fixture server in place of GitHub, a fake `open` in place of the browser, a temp HOME
//! (so a temp Claude home) and a temp TMPDIR for the run directory.
//!
//! The scripts force PATH to the system directories, so a monitor started through them
//! would reach the real `/usr/bin/open`. The "downloaded binary" is therefore a two-line
//! shim, pinned in release.lock, that puts the fake `open` first on PATH, points TMPDIR at
//! the temp run directory and execs the real monitor binary. Everything after that is real.
//! Each site execs its own copy of that binary, so its monitors are the processes running
//! that file: `ps` and `pgrep` are refused in the Bash sandbox, `lsof` is not.

#[path = "common/lsof.rs"]
mod lsof;
mod plugin_support;
#[path = "common/short_dir.rs"]
mod short_dir;

use plugin_support::*;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use monitor_client::net::Session;
use monitor_core::plugin::key::{instance_key, short_key};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const REAL: &str = env!("CARGO_BIN_EXE_armature-monitor");

struct Project {
    dir: PathBuf,
    key: String,
}

struct Site {
    rig: Rig,
    root: PathBuf,
    /// This site's own copy of the monitor.
    bin: PathBuf,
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
        let root = short_dir::short_folder("e").keep();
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
        let bin = root.join("bin/armature-monitor");
        std::fs::copy(REAL, &bin).unwrap();
        let shim = format!(
            "#!/bin/sh\nPATH='{}:/usr/bin:/bin'; TMPDIR='{}'; export PATH TMPDIR\nexec '{}' \"$@\"\n",
            root.join("bin").display(),
            root.join("tmp").display(),
            bin.display()
        )
        .into_bytes();
        let mut rig = Rig::good();
        rig.write_lock(&lock_text(VERSION, &sha256(&shim)));
        rig.fx.set(Serve::Body(shim.clone()));
        rig.good = shim;
        Some(Site {
            rig,
            root,
            bin,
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
    /// It holds one edit, of a file named after the session.
    fn transcript(&self, p: &Project, session: &str) -> PathBuf {
        let d = self.rig.home.join(".claude/projects").join(slug(&p.dir));
        std::fs::create_dir_all(&d).unwrap();
        let line = serde_json::json!({"type":"assistant","timestamp":"2026-01-01T10:00:00.000Z",
            "message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Edit",
                "input":{"file_path":format!("/work/{session}.rs"),"old_string":"a","new_string":"b"}}]}});
        let path = d.join(format!("{session}.jsonl"));
        std::fs::write(&path, format!("{line}\n")).unwrap();
        path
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

    /// The project's file of this kind in the run directory.
    fn run_file(&self, p: &Project, kind: &str) -> PathBuf {
        let key = monitor_core::plugin::control::InstanceKey::parse(&p.key).unwrap();
        self.run_dir().join(format!("{}.{kind}", short_key(&key)))
    }

    fn sock(&self, p: &Project) -> PathBuf {
        self.run_file(p, "sock")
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

    /// Every process running this site's monitor, whether or not it holds a lock.
    fn procs(&self) -> Vec<u32> {
        lsof::running(&self.bin).unwrap()
    }

    /// The project's monitor: the one of those that holds the project's lock file.
    fn monitors_of(&self, p: &Project) -> Vec<u32> {
        let holders = lsof::holders(&self.run_file(p, "lock")).unwrap();
        let mine = self.procs();
        holders
            .into_iter()
            .filter(|pid| mine.contains(pid))
            .collect()
    }

    /// Waits for the project's monitor to answer `ping` and for its first tab.
    fn up(&self, p: &Project, tabs: usize) {
        wait_for("the monitor's socket", 30, || self.sock(p).exists());
        wait_for("a ping", 30, || self.ping(p));
        wait_for("the tab", 30, || self.opened().len() >= tabs);
    }
}

/// Kills every process running `bin` and waits up to 10 s for them to go.
fn stop_all(bin: &Path) -> Result<(), String> {
    for pid in lsof::running(bin)? {
        let _ = Command::new("/bin/kill").arg(pid.to_string()).output();
    }
    let end = Instant::now() + Duration::from_secs(10);
    while !lsof::running(bin)?.is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

impl Drop for Site {
    /// A failed test must not leave a monitor running or a directory behind.
    fn drop(&mut self) {
        let stopped = stop_all(&self.bin);
        let _ = std::fs::remove_dir_all(&self.root);
        if let Err(e) = stopped {
            // A second panic while one unwinds would abort and hide the first.
            if std::thread::panicking() {
                eprintln!("monitors may still be running: {e}");
            } else {
                panic!("monitors may still be running: {e}");
            }
        }
    }
}

/// What the monitor serves the page at `url`, read over its socket as the page reads it,
/// once it shows an edit: the edited paths, and every frame received.
fn served_edits(url: &str) -> (Vec<String>, String) {
    let (status, token) = redeem(url, code_of(url));
    let token = token.unwrap_or_else(|| panic!("no token: {status}"));
    let host = host_of(url);
    let mut req = format!("ws://{host}/ws").into_client_request().unwrap();
    let headers = req.headers_mut();
    headers.insert("Origin", format!("http://{host}").parse().unwrap());
    let protocols = monitor_client::net::protocols(&token).join(", ");
    headers.insert("Sec-WebSocket-Protocol", protocols.parse().unwrap());
    let read = async move {
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let (mut session, mut frames) = (Session::default(), String::new());
        loop {
            let edits = session.snapshot().map(|s| &s.recent_edits);
            if let Some(edits) = edits.filter(|e| !e.is_empty()) {
                return (edits.iter().map(|e| e.path.clone()).collect(), frames);
            }
            let next = tokio::time::timeout(Duration::from_secs(15), ws.next()).await;
            match next.expect("an edit in time").expect("an open socket") {
                Ok(Message::Text(t)) => {
                    session.apply_text(t.as_str()).unwrap();
                    frames.push_str(t.as_str());
                }
                other => assert!(other.is_ok(), "{other:?}"),
            }
        }
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(read)
}

#[test]
fn ac53_first_start_opens_one_tab_following_the_session_the_hook_named() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    // The session the hook names is the older file, so following the newest would fail.
    let new = s.transcript(&p, "sess-new");
    let earlier = std::time::SystemTime::now() - Duration::from_secs(60);
    let file = std::fs::File::options().write(true).open(new).unwrap();
    file.set_modified(earlier).unwrap();
    s.transcript(&p, "sess-old");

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
    wait_for("no other process of the site", 10, || s.procs() == mons);
    // Give a second tab every chance to appear; there must still be exactly one.
    assert!(s.ping(&p));
    assert_eq!(s.opened().len(), 1, "the fake open was called once");
    assert!(s.opened()[0].starts_with("http://127.0.0.1:"));
    let (paths, frames) = served_edits(&s.opened()[0]);
    assert_eq!(
        paths,
        ["/work/sess-new.rs"],
        "the monitor follows the hook's session id"
    );
    assert!(!frames.contains("sess-old"), "{frames}");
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
    assert_eq!(s.procs(), first, "no other process");
    assert_eq!(s.opened().len(), 1, "no second tab");
    assert_eq!(s.rig.fx.requests(), 1, "no second download");

    // Another project gets a monitor and a tab of its own.
    s.start(&b, "sess-3");
    s.up(&b, 2);
    assert_eq!(s.monitors_of(&b).len(), 1);
    assert_ne!(s.monitors_of(&b)[0], first[0]);
    assert_eq!(s.monitors_of(&a), first, "the first project is untouched");
    assert_eq!(s.opened().len(), 2);
    let ports: std::collections::HashSet<_> = s
        .opened()
        .iter()
        .map(|u| u.split("?launch=").next().unwrap().to_owned())
        .collect();
    assert_eq!(ports.len(), 2, "two monitors, two ports");
}

/// True once no monitor of a site with the one project `p` is left and its socket is gone.
fn stopped(s: &Site, p: &Project) -> bool {
    // Every process of the site, so one that let go of its lock and stayed still counts.
    s.procs().is_empty() && !s.sock(p).exists()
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
    assert_eq!(s.procs().len(), 1);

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
    assert_eq!(s.procs(), pid);
    assert_eq!(s.opened().len(), 1);
    // The 30 minute idle exit is not waited for here: the instance state machine tests in
    // monitor-core (plugin::instance) and the fake-clock tests in app::managed cover it.
}

fn code_of(url: &str) -> &str {
    url.split("?launch=").nth(1).expect("a launch url")
}

fn host_of(url: &str) -> String {
    let rest = url.trim_start_matches("http://");
    rest.split('/').next().unwrap().to_owned()
}

/// GET `/?launch=<code>` on the monitor's HTTP port as the browser would. Returns the status
/// line and, for a 200, the browser token the page carries.
fn redeem(url: &str, code: &str) -> (String, Option<String>) {
    let host = host_of(url);
    let mut c = std::net::TcpStream::connect(&host).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        c,
        "GET /?launch={code} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut body = String::new();
    c.read_to_string(&mut body).unwrap();
    let status = body.lines().next().unwrap_or_default().to_owned();
    let token = body
        .split("name=\"monitor-token\" content=\"")
        .nth(1)
        .and_then(|t| t.split('"').next())
        .map(str::to_owned)
        .filter(|t| !t.is_empty());
    (status, token)
}

/// Waits until the one-per-second `open` limit has certainly passed since `since`.
fn past_rate_limit(since: Instant) {
    while since.elapsed() < Duration::from_millis(1300) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn ac56_open_reissues_a_new_code_and_the_old_one_stops_working() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "sess-1");
    s.up(&p, 1);
    past_rate_limit(Instant::now());

    let r = s.script("open.sh", &p, "");
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(r.out, "Opened a new armature-monitor tab.\n");
    wait_for("the second tab", 20, || s.opened().len() == 2);
    let urls = s.opened();
    let (old, new) = (code_of(&urls[0]), code_of(&urls[1]));
    assert_ne!(old, new, "a new code");
    assert_eq!(urls.len(), 2);

    // The unredeemed first code is dead; the new one redeems once.
    assert!(redeem(&urls[0], old).0.contains("403"));
    let (status, token) = redeem(&urls[1], new);
    assert!(status.contains("200") && token.is_some(), "{status}");
    assert!(redeem(&urls[1], new).0.contains("403"), "single use");
    // The 120 s expiry is covered by the fake-clock tests in app::launch, not waited for here.
}

#[test]
fn ac56_with_no_monitor_open_says_so_in_one_line_and_starts_nothing() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    // Not cached: no download either.
    let r = s.script("open.sh", &p, "");
    let line =
        "No armature-monitor is running for this project. Start a new session to start one.\n";
    assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, line, ""));
    assert_eq!(s.rig.fx.requests(), 0, "open never downloads");

    // Cached, still no monitor.
    s.rig.install();
    let r = s.script("open.sh", &p, "");
    assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, line, ""));
    assert!(s.procs().is_empty(), "nothing was started");
    assert!(!s.sock(&p).exists());
    assert!(s.opened().is_empty());
}

/// Every regular file under `dir`, read as lossy text.
fn files_under(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            out.extend(files_under(&path));
        } else if meta.is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            out.push((path, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    out
}

#[test]
fn ac57_no_launch_code_or_token_reaches_any_output_or_file() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "sess-1");
    s.up(&p, 1);
    past_rate_limit(Instant::now());
    s.script("open.sh", &p, "");
    wait_for("the second tab", 20, || s.opened().len() == 2);
    // The socket's own replies count as output too.
    let reply = s.ask(&p, &format!("open {}", p.key)).unwrap_or_default();
    s.seen.push(reply);
    s.start(&p, "sess-2");
    s.end(&p, "sess-1");
    s.end(&p, "sess-2");
    wait_for("the monitor to stop", 20, || stopped(&s, &p));

    let urls = s.opened();
    assert!(urls.len() >= 2);
    let codes: Vec<&str> = urls.iter().map(|u| code_of(u)).collect();
    assert!(codes.iter().all(|c| c.len() == 64), "real codes");
    let mut files = files_under(&s.rig.home);
    files.extend(files_under(&s.root.join("tmp")));
    files.extend(files_under(&s.rig.plugin));
    assert!(files.len() >= 4, "searched {} files", files.len());
    for code in &codes {
        for out in &s.seen {
            assert!(!out.contains(code), "the code reached script output");
        }
        for (path, text) in &files {
            assert!(!text.contains(code), "the code is in {path:?}");
        }
    }
    println!(
        "secret search: {} codes, {} captured outputs, {} files: no match",
        codes.len(),
        s.seen.len(),
        files.len()
    );
}

#[test]
fn ac60_run_directory_and_socket_are_private_and_answer_only_the_four_verbs() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "sess-1");
    s.up(&p, 1);

    let me = std::fs::metadata(s.root.join("tmp")).unwrap().uid();
    let dir = std::fs::metadata(s.run_dir()).unwrap();
    assert_eq!(dir.permissions().mode() & 0o777, 0o700);
    assert_eq!(dir.uid(), me);
    let sock = std::fs::metadata(s.sock(&p)).unwrap();
    assert!(sock.file_type().is_socket());
    assert_eq!(sock.permissions().mode() & 0o777, 0o600);
    assert_eq!(sock.uid(), me);
    // A peer with another uid needs a second user; the adapter's own test refuses one
    // (adapters::instance), and the 0700 directory stops the connect before that.

    // The browser token, learned by redeeming the live code, as a browser would.
    let url = s.opened()[0].clone();
    let (_, token) = redeem(&url, code_of(&url));
    let token = token.expect("the page carries the token");
    let code = code_of(&url).to_owned();

    let k = &p.key;
    let valid = [
        format!("attach {k} probe"),
        format!("ping {k}"),
        format!("open {k}"),
        format!("detach {k} probe"),
    ];
    let long = "a".repeat(300);
    let invalid = ["shell", "quit", long.as_str(), "ping", "attach x y"];
    let allowed = ["", "ok", "err", "err rate", "err full"];
    let mut replies = Vec::new();
    for line in valid.iter().map(String::as_str).chain(invalid) {
        replies.push((line.to_owned(), s.ask(&p, line).expect("connected")));
    }
    // A line with no newline, then the peer closes.
    let partial = s.ask_raw(&p, format!("ping {k}").as_bytes(), true);
    replies.push(("no newline".into(), partial.expect("connected")));

    for (line, reply) in &replies {
        assert!(allowed.contains(&reply.as_str()), "{line:?} -> {reply:?}");
        assert!(!reply.contains(&code) && !reply.contains(&token));
    }
    let of = |i: usize| replies[i].1.as_str();
    assert_eq!((of(0), of(1)), ("ok", "ok"), "attach and ping");
    assert!(["ok", "err rate"].contains(&of(2)), "open: {}", of(2));
    assert_eq!(of(3), "ok", "detach of the probe session");
    for (line, reply) in &replies[4..replies.len() - 1] {
        assert_ne!(reply, "ok", "{line:?} was accepted");
    }
    assert!(s.ping(&p), "the monitor survived every line");
}

#[test]
fn no_monitor_outlives_its_site() {
    let Some(mut s) = Site::new() else { return };
    let p = s.project("proj");
    s.start(&p, "sess-1");
    s.up(&p, 1);
    // The site's folder goes with it, so keep a second name for its binary.
    let keep = short_dir::short_folder("k");
    let link = keep.path().join("monitor");
    std::fs::hard_link(&s.bin, &link).unwrap();
    let running = lsof::running(&link).unwrap();
    assert!(!running.is_empty() && running == s.procs(), "{running:?}");
    drop(s);
    wait_for("no process for the site", 10, || {
        lsof::running(&link).unwrap().is_empty()
    });
}

/// A child that is killed and collected when dropped, so a failed assertion leaves none.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A process running `program`, which serves a temp project until it is killed, with `file`
/// open as its input.
fn serving(program: &Path, dir: &Path, file: &Path) -> KillOnDrop {
    let child = Command::new(program)
        .args(["--port", "0", "--project"])
        .arg(dir)
        .arg("--claude-home")
        .arg(dir)
        .stdin(std::fs::File::open(file).unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    KillOnDrop(child)
}

// The site's own lookups, on real processes and on any system, not only where the plugin runs.
#[test]
fn lsof_tells_who_runs_a_program_who_holds_a_file_and_when_they_are_gone() {
    if cfg!(target_os = "linux") && !lsof::installed() {
        eprintln!("SKIPPED: lsof is not installed");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let (program, link, lock) = (dir.join("monitor"), dir.join("link"), dir.join("x.lock"));
    assert_eq!(lsof::running(&program), Ok(vec![]), "not downloaded yet");
    std::fs::copy(REAL, &program).unwrap();
    // macOS kills a fresh copy whose name is removed right after its first start, so the
    // first start is this one: a bad argument makes it run to the end at once.
    let first = Command::new(&program)
        .arg("--no-such-flag")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(first.code(), Some(2), "the first run: {first:?}");
    std::fs::write(&lock, "").unwrap();
    assert_eq!(lsof::holders(&lock), Ok(vec![]));

    let mut run = serving(&program, &dir, &lock);
    // Another program that only reads the file.
    let mut reader = serving(Path::new(REAL), &dir, &program);
    assert_eq!(lsof::running(&program), Ok(vec![run.0.id()]));
    assert!(lsof::holders(&program).unwrap().contains(&reader.0.id()));
    assert_eq!(lsof::holders(&lock), Ok(vec![run.0.id()]));
    assert_eq!(lsof::group_members(run.0.id()), Ok(vec![run.0.id()]));
    assert_eq!(lsof::lsof_group_members(run.0.id()), Ok(vec![run.0.id()]));

    // Found by a second name after the first is gone, as after a site's folder is removed.
    std::fs::hard_link(&program, &link).unwrap();
    std::fs::remove_file(&program).unwrap();
    assert_eq!(lsof::running(&link), Ok(vec![run.0.id()]));

    // Not yet collected by its parent, it is already gone to every lookup.
    run.0.kill().unwrap();
    wait_for("the process to go", 10, || {
        lsof::running(&link) == Ok(vec![]) && lsof::group_members(run.0.id()) == Ok(vec![])
    });
    assert_eq!(lsof::lsof_group_members(run.0.id()), Ok(vec![]));
    assert_eq!(lsof::holders(&lock), Ok(vec![]));
    run.0.wait().unwrap();
    reader.0.kill().unwrap();
    reader.0.wait().unwrap();
}
