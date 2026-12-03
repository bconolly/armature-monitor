//! End to end: the real `armature-monitor` binary tails a temp Claude home
//! while a websocket client, built from the browser client's own frame logic,
//! watches. Only synthetic content is used; the secret is assembled at run time.
//!
//! The binary runs as a child process, so the wall clock is the real one and
//! the active window is shortened with `--active-window`. The clock port itself
//! is covered by the state and activity unit tests.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use monitor_client::net::Session;
use monitor_client::roster;
use monitor_core::code_view;
use monitor_core::Snapshot;
use serde_json::json;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const WINDOW_SECS: u64 = 2;
const WAIT: Duration = Duration::from_secs(15);
const DEV_ID: &str = "a0000000000000001";
const REV_ID: &str = "a0000000000000002";

fn secret() -> String {
    // Built from pieces so no secret-shaped literal sits in the source.
    ["sk", "_live_", &"X".repeat(24)].concat()
}

fn now_ms() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(d.as_millis()).unwrap()
}

/// ISO 8601 UTC with milliseconds, as transcripts write it.
fn iso(ms: u64) -> String {
    let (days, rem) = (ms / 86_400_000, ms % 86_400_000);
    // Civil date from days since 1970-01-01 (Hinnant's algorithm).
    let z = i64::try_from(days).unwrap() + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

fn text_line(agent_id: &str, ts: u64) -> String {
    json!({"type":"assistant","timestamp":iso(ts),"agentId":agent_id,
        "message":{"role":"assistant","content":[{"type":"text","text":"working"}]}})
    .to_string()
}

fn edit_line(agent_id: &str, ts: u64, new: &str) -> String {
    json!({"type":"assistant","timestamp":iso(ts),"agentId":agent_id,
        "message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_e2e_edit",
            "name":"Edit","input":{"file_path":"/work/src/parser.rs",
            "old_string":"fn parse() {}","new_string":new}}]}})
    .to_string()
}

fn append(path: &Path, lines: &[String]) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

/// A project, a Claude home holding one session of it, and the running server.
struct Rig {
    _dir: tempfile::TempDir,
    child: Child,
    dev: PathBuf,
    rev: PathBuf,
    port: u16,
    code: String,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Rig {
    /// `main_body` is the main transcript at start. Two subagents, a developer
    /// and a code-reviewer, have empty transcripts the test appends to.
    fn start(main_body: &str) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let project = root.join("app");
        std::fs::create_dir_all(&project).unwrap();
        let slug: String = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let home = root.join("home");
        let sessions = home.join("projects").join(slug);
        let subs = sessions.join("s1/subagents");
        std::fs::create_dir_all(&subs).unwrap();
        let main = sessions.join("s1.jsonl");
        std::fs::write(&main, main_body).unwrap();
        let mut paths = Vec::new();
        for (id, role) in [(DEV_ID, "developer"), (REV_ID, "code-reviewer")] {
            let t = subs.join(format!("agent-{id}.jsonl"));
            std::fs::write(&t, "").unwrap();
            let meta = subs.join(format!("agent-{id}.meta.json"));
            std::fs::write(meta, json!({"agentType": role}).to_string()).unwrap();
            paths.push(t);
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_armature-monitor"))
            .args(["--port", "0", "--active-window", &WINDOW_SECS.to_string()])
            .arg("--project")
            .arg(&project)
            .arg("--claude-home")
            .arg(&home)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(out).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        // "armature-monitor: open http://127.0.0.1:PORT/?launch=CODE"
        let url = line.trim().rsplit(' ').next().unwrap().to_string();
        let (hostport, code) = url
            .trim_start_matches("http://")
            .split_once("/?launch=")
            .unwrap();
        let port = hostport.rsplit(':').next().unwrap().parse().unwrap();
        Rig {
            _dir: dir,
            child,
            dev: paths.remove(0),
            rev: paths.remove(0),
            port,
            code: code.to_string(),
        }
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Burns the launch code on the page, as the browser does, and returns the token.
    fn page_token(&self) -> String {
        let mut s = TcpStream::connect(self.host()).unwrap();
        write!(
            s,
            "GET /?launch={} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.code,
            self.host()
        )
        .unwrap();
        let mut body = String::new();
        s.read_to_string(&mut body).unwrap();
        assert!(body.starts_with("HTTP/1.1 200"), "{body}");
        body.split("name=\"monitor-token\" content=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_string()
    }

    async fn watch(&self) -> View {
        let token = self.page_token();
        let mut req = format!("ws://{}/ws", self.host())
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("Origin", format!("http://{}", self.host()).parse().unwrap());
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            monitor_client::net::protocols(&token)
                .join(", ")
                .parse()
                .unwrap(),
        );
        let (ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        View {
            ws,
            session: Session::default(),
            raw: Vec::new(),
        }
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One socket and everything it has delivered, kept as the page keeps it.
struct View {
    ws: Ws,
    session: Session,
    raw: Vec<String>,
}

impl View {
    fn snap(&self) -> Option<&Snapshot> {
        self.session.snapshot()
    }

    /// Reads frames until `done` holds for the snapshot; false on timeout.
    async fn until(&mut self, done: impl Fn(&Snapshot) -> bool) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            if self.snap().is_some_and(&done) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, self.ws.next()).await {
                Ok(Some(Ok(Message::Text(t)))) => {
                    self.session.apply_text(t.as_str()).unwrap();
                    self.raw.push(t.to_string());
                }
                Ok(Some(Ok(_))) => {}
                _ => return false,
            }
        }
    }

    async fn until_state(&mut self, name: &str, state: &str) -> bool {
        self.until(|s| {
            roster::rows(s)
                .iter()
                .any(|r| r.name == name && r.state == state)
        })
        .await
    }

    /// Row text the way the roster draws it: name, state, optional detail.
    fn row(&self, name: &str) -> Option<roster::Row> {
        roster::rows(self.snap()?)
            .into_iter()
            .find(|r| r.name == name)
    }

    /// Every string the page would show for edits.
    fn code_text(&self) -> String {
        let snap = self.snap().unwrap();
        let mut out: Vec<String> = code_view::build(snap)
            .tabs
            .iter()
            .map(|t| t.path.clone())
            .collect();
        out.extend(
            code_view::build(snap)
                .tabs
                .iter()
                .filter_map(|t| t.chip.as_ref())
                .map(|c| format!("{}: writing", c.agent)),
        );
        for e in &snap.recent_edits {
            let rows = code_view::view_of(snap, &e.path).rows;
            out.extend(rows.iter().map(|r| {
                let line: String = r.spans.iter().map(|s| s.text.as_str()).collect();
                line
            }));
        }
        out.join("\n")
    }

    fn state_of(&self, name: &str) -> Option<&'static str> {
        self.row(name).map(|r| r.state)
    }

    fn assert_no_secret(&self) {
        let s = secret();
        assert!(!self.raw.is_empty());
        assert!(
            self.raw.iter().all(|f| !f.contains(&s)),
            "secret in a frame"
        );
        assert!(!self.code_text().contains(&s), "secret in the page text");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_wake_on_activity_edits_arrive_live_and_silence_puts_them_to_sleep() {
    let rig = Rig::start("");
    let mut v = rig.watch().await;
    // Before anything is written, nobody is awake.
    assert!(v.until(|_| true).await);
    assert!(v.snap().unwrap().activity.is_empty());

    // The developer works; the reviewer has not started (AC-3, AC-4).
    let t0 = now_ms();
    append(&rig.dev, &[text_line(DEV_ID, t0)]);
    assert!(
        v.until(|s| s.activity.iter().any(|a| a.name == "developer"))
            .await
    );
    assert!(v.until_state("developer", "working").await);
    let dev = v.row("developer").unwrap();
    assert_eq!(
        dev.detail.as_deref(),
        Some("writing code"),
        "with no tool yet, the persona's role line"
    );
    assert!(v.row("code-reviewer").is_none());

    // A new edit shows up on the same socket, without a reload (AC-9), and the
    // planted secret is redacted before it leaves the server (AC-10).
    let body = format!(
        "const KEY: &str = \"{}\";\nfn parse() {{ todo!() }}",
        secret()
    );
    let t1 = now_ms();
    append(&rig.dev, &[edit_line(DEV_ID, t1, &body)]);
    assert!(v.until(|s| !s.recent_edits.is_empty()).await);
    let shown = v.code_text();
    assert!(shown.contains("/work/src/parser.rs"), "{shown}");
    assert!(shown.contains("developer: writing"), "{shown}");
    assert!(shown.contains("[REDACTED]"), "{shown}");
    v.assert_no_secret();

    // The reviewer wakes while the developer goes quiet: Reviewing is not Working.
    append(&rig.rev, &[text_line(REV_ID, now_ms())]);
    assert!(v.until_state("code-reviewer", "reviewing").await);

    // Silence: nothing is shown awake past the window (AC-4). Asleep needs the
    // clock to pass the last activity by more than the window, so the time that
    // passed before the page showed it is at least the window.
    assert!(v.until_state("developer", "asleep").await);
    assert!(now_ms() - t1 >= WINDOW_SECS * 1000, "slept early");
    let asleep = v.row("developer").unwrap();
    assert_eq!((asleep.state, asleep.detail), ("asleep", None));
    assert!(v.until_state("code-reviewer", "asleep").await);
    v.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_fixture_session_shows_its_agents_asleep_and_leaks_no_secret() {
    let fixture = include_str!("fixtures/session.jsonl").replace("{{PLANTED_SECRET}}", &secret());
    let rig = Rig::start(&fixture);
    let mut v = rig.watch().await;
    // The fixture is stamped long ago, so replaying it never wakes anyone.
    // Wait for the last line of the fixture to be applied (the final main-agent
    // record), so every planted-secret line, the Bash result and the denied
    // edit included, has been read and redacted before anything is checked.
    let last = |s: &Snapshot| {
        s.activity.iter().any(|a| {
            a.name == "main" && a.last_ms.map(iso).as_deref() == Some("2026-01-01T10:00:22.000Z")
        }) && s.recent_edits.iter().any(|e| e.id == "toolu_denied")
    };
    assert!(v.until(last).await);
    let shown = v.code_text();
    assert!(shown.contains("src/parser.rs"), "{shown}");
    // Agents are asleep here, so no chip shows; attribution is checked on the snapshot.
    assert!(v
        .snap()
        .unwrap()
        .recent_edits
        .iter()
        .any(|e| { e.path.ends_with("src/parser.rs") && e.agent.as_deref() == Some("developer") }));
    assert!(shown.contains("[REDACTED]"), "{shown}");
    assert_eq!(v.state_of("developer"), Some("asleep"));
    assert_eq!(v.state_of("main"), Some("asleep"));
    // The edit to a denied path keeps its row but none of its content.
    let denied = v
        .snap()
        .unwrap()
        .recent_edits
        .iter()
        .find(|e| e.path.ends_with(".env"))
        .unwrap();
    assert!(denied.old.is_empty() && denied.new.is_empty());
    v.assert_no_secret();
}
