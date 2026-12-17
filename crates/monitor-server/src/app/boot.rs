//! Starts the monitor: finds the session, follows it, serves the page.

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use monitor_core::plugin::SessionId;
use monitor_core::TaskRow;

use crate::adapters::audit::StreamAudit;
use crate::adapters::clock::SystemClock;
use crate::adapters::entropy::OsEntropy;
use crate::adapters::plan_store::FsPlanStore;
use crate::adapters::progress::ProgressWatch;
use crate::adapters::session::{project_paths, Discovery, FsLocator};
use crate::adapters::tail::{run_with, Follower};
use crate::adapters::watch::FsPlanSource;
use crate::app::docs::LazyStore;
use crate::app::gate::{gate_from_disk, GateService};
use crate::app::gate_feed::{spawn_gate_feed, GATE_POLL};
use crate::app::launch::Launch;
use crate::app::plan::spawn_plan_feed;
use crate::app::state::{spawn_state, spawn_ticker, StateHandle};
use crate::cli::Cli;
use crate::http::static_files::Diag;
use crate::ports::{AuditLog, BrowserOpener, PlanStore, ReadOnlyGate, StoreError};

const RESCAN_EVERY: Duration = Duration::from_secs(1);
const PLAN_POLL: Duration = Duration::from_millis(250);
const IDLE: Duration = Duration::from_millis(200);

/// Looks again for session files and for a changed task table, at most once a second.
struct Rescan {
    /// The session a managed monitor was started for. Discovery still follows the newest
    /// transcript; making it follow only `<slug>/<pin>.jsonl` reads this field.
    #[allow(dead_code)]
    pin: Option<SessionId>,
    projects: Vec<PathBuf>,
    home: PathBuf,
    diag: Diag,
    discovery: Discovery,
    progress: ProgressWatch,
    last: Option<Instant>,
}

impl Rescan {
    fn run(&mut self, follower: &mut Follower) -> Option<Vec<TaskRow>> {
        if self.last.is_some_and(|t| t.elapsed() < RESCAN_EVERY) {
            return None;
        }
        self.last = Some(Instant::now());
        let hint = self
            .discovery
            .scan(&FsLocator, &self.projects, &self.home, follower);
        if let (Some(hint), Ok(mut d)) = (hint, self.diag.lock()) {
            let _ = writeln!(d, "{hint}");
        }
        self.progress.poll()
    }
}

/// Prints the launch URL, once, to `out`, and opens it when asked. The URL is
/// the only place the launch code is ever written.
pub fn announce(
    url: &str,
    open: bool,
    opener: &dyn BrowserOpener,
    out: &mut dyn Write,
    diag: &Diag,
) {
    let _ = writeln!(out, "armature-monitor: open {url}");
    if open && opener.open(url).is_err() {
        if let Ok(mut d) = diag.lock() {
            let _ = writeln!(d, "could not open a browser; open the URL above yourself");
        }
    }
}

/// The plan store for the project resolved at start. A project path that has
/// since become a link elsewhere is refused rather than followed.
fn open_plan_dir(
    project: &Path,
    audit: Arc<dyn AuditLog>,
) -> Result<Arc<dyn PlanStore>, StoreError> {
    if std::fs::canonicalize(project).is_ok_and(|now| now != project) {
        return Err(StoreError::Unsafe);
    }
    Ok(Arc::new(FsPlanStore::new(project, audit)?))
}

fn plan_store(project: PathBuf, audit: Arc<dyn AuditLog>, diag: Diag) -> Arc<dyn PlanStore> {
    let store = LazyStore::new(
        move || open_plan_dir(&project, audit.clone()),
        move |why| {
            if let Ok(mut d) = diag.lock() {
                let _ = writeln!(d, "armature-monitor: {why}");
            }
        },
    );
    // Looked for at once, so the start-up sweep runs and any reason is logged now.
    store.ready();
    Arc::new(store)
}

/// A started server: where it listens and the handles managed mode drives.
pub struct Running {
    pub addr: SocketAddr,
    pub launch: Arc<Launch>,
    pub state: StateHandle,
}

/// Binds the loopback port, starts every task and prints the launch URL.
///
/// `hook_token` is the token `/hook` accepts, taken from the environment by `main`. It is kept out
/// of `Cli` so no `Debug` of the arguments can print it. A token that is too short is not used.
pub async fn start(
    cli: &Cli,
    hook_token: Option<String>,
    opener: &dyn BrowserOpener,
    out: &mut dyn Write,
    diag: Diag,
) -> Result<SocketAddr, String> {
    let running = serve(cli, hook_token, diag.clone(), None).await?;
    let url = running
        .launch
        .launch_url(running.addr.port())
        .ok_or_else(|| "launch code unavailable".to_string())?;
    announce(&url, cli.open, opener, out, &diag);
    Ok(running.addr)
}

/// Starts every task and the HTTP server, and prints nothing. `pin` is the session a managed
/// monitor was started for.
pub async fn serve(
    cli: &Cli,
    hook_token: Option<String>,
    diag: Diag,
    pin: Option<SessionId>,
) -> Result<Running, String> {
    // Claude Code names the session directory after the directory it was started in, which is
    // usually the resolved path; `project_paths` also tries the path as given.
    let project = std::fs::canonicalize(&cli.project)
        .map_err(|_| "the project directory does not exist".to_string())?;
    let launch = Arc::new(Launch::new(&mut OsEntropy).map_err(|_| "no random bytes".to_string())?);
    let listener = crate::http::bind_loopback(cli.port)
        .await
        .map_err(|e| format!("cannot listen on port {}: {}", cli.port, e.kind()))?;
    let addr = listener.local_addr().map_err(|e| e.kind().to_string())?;

    // Until `docs/plan` can be opened the docs routes answer 404 and the gate is hidden.
    let audit: Arc<StreamAudit> = Arc::new(StreamAudit::new(diag.clone()));
    let plan = plan_store(project.clone(), audit.clone(), diag.clone());
    // The one holder of the approval handle. The state actor and the ingest tasks started below
    // are given none, so no transcript line can approve.
    let gate = Arc::new(GateService::new(
        plan.clone(),
        audit,
        Arc::new(SystemClock),
        Box::new(OsEntropy),
    ));
    let state = spawn_state(cli.active_window_secs.saturating_mul(1000));
    // The feed holds the store narrowed to its two reads, and no approval service.
    // Each poll also looks again for a plan directory that was not there before.
    let read = ReadOnlyGate::new(plan.clone());
    spawn_gate_feed(state.clone(), move || gate_from_disk(&read), GATE_POLL);
    spawn_ticker(state.clone(), Arc::new(SystemClock), Duration::from_secs(1));
    spawn_plan_feed(
        state.clone(),
        FsPlanSource::new(&project),
        Arc::new(SystemClock),
        PLAN_POLL,
    );
    let mut rescan = Rescan {
        pin,
        discovery: Discovery::default(),
        progress: ProgressWatch::new(&project),
        projects: project_paths(&cli.project, &project),
        home: cli.claude_home.clone(),
        diag: diag.clone(),
        last: None,
    };
    tokio::spawn(run_with(Follower::new(), state.clone(), IDLE, move |f| {
        rescan.run(f)
    }));

    let hook_token = hook_token.filter(|t| t.len() >= crate::http::hook::MIN_TOKEN_BYTES);
    let hook = crate::http::HookConfig {
        token: hook_token,
        clock: Arc::new(SystemClock),
    };
    let app = crate::http::app(
        launch.clone(),
        addr.port(),
        state.clone(),
        diag,
        Some(plan),
        Some(gate),
        hook,
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(Running {
        addr,
        launch,
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::testing::get_raw;
    use futures_util::StreamExt;
    use std::io;
    use std::sync::Mutex;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);
    impl BrowserOpener for Recorder {
        fn open(&self, url: &str) -> io::Result<()> {
            self.0.lock().unwrap().push(url.to_string());
            Ok(())
        }
    }
    struct Failing;
    impl BrowserOpener for Failing {
        fn open(&self, _: &str) -> io::Result<()> {
            Err(io::Error::other("no browser"))
        }
    }

    struct Rig {
        _dir: tempfile::TempDir,
        cli: Cli,
    }

    /// A project holding a progress table, and a Claude home with one session.
    fn rig(open: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let project = std::fs::canonicalize(dir.path()).unwrap().join("app");
        std::fs::create_dir_all(project.join("docs/plan")).unwrap();
        std::fs::write(
            project.join("docs/plan/progress.md"),
            "| T1 | building | 1 | base: x |\n",
        )
        .unwrap();
        std::fs::write(
            project.join("docs/plan/plan.md"),
            "| Task id | Slice | Name |\n|---|---|---|\n| T1 | S1 One | Alpha |\n",
        )
        .unwrap();
        let home = dir.path().join("home");
        let sessions = home
            .join("projects")
            .join(crate::adapters::session::slug(&project));
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("s1.jsonl"), "").unwrap();
        let cli = Cli {
            project,
            port: 0,
            open,
            claude_home: home,
            active_window_secs: 30,
        };
        Rig { _dir: dir, cli }
    }

    type Buf = Arc<Mutex<Vec<u8>>>;

    async fn boot(rig: &Rig, opener: &dyn BrowserOpener) -> (SocketAddr, String, Buf) {
        let buf: Buf = Arc::default();
        let diag: Diag = buf.clone();
        let mut out = Vec::new();
        let addr = start(&rig.cli, None, opener, &mut out, diag).await.unwrap();
        (addr, String::from_utf8(out).unwrap(), buf)
    }

    fn diag_text(buf: &Buf) -> String {
        String::from_utf8(buf.lock().unwrap().clone()).unwrap()
    }

    fn code_of(out: &str) -> &str {
        out.trim().split("?launch=").nth(1).unwrap()
    }

    fn page_token(body: &str) -> &str {
        body.split("name=\"monitor-token\" content=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
    }

    #[tokio::test]
    async fn the_launch_url_is_printed_once_and_the_page_shows_the_progress_table() {
        let rig = rig(false);
        let (addr, out, diag) = boot(&rig, &Recorder::default()).await;
        assert_eq!(out.matches("?launch=").count(), 1);
        assert!(out.contains(&format!("http://127.0.0.1:{}/?launch=", addr.port())));

        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        assert_eq!(page.status, 200);
        let token = page_token(&page.body).to_string();
        assert_eq!(token.len(), 64);

        // The socket delivers the task table read from progress.md.
        let mut req = format!("ws://{host}/ws").into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", format!("http://{host}").parse().unwrap());
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("monitor, monitor.{token}").parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let seen = tokio::time::timeout(Duration::from_secs(5), async {
            let (mut tasks, mut lane) = (false, false);
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                tasks |= t.contains(r#""id":"T1""#);
                lane |= t.contains(r#""name":"Alpha""#);
                if tasks && lane {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(seen, Ok(true), "task table and lane both reach the socket");

        // Nothing but the launch line was written, and the token appears nowhere.
        let logged = diag_text(&diag);
        assert!(!logged.contains(&token) && !out.contains(&token));
    }

    /// A transcript line that edits `name`, so the socket shows which session is followed.
    fn edit_line(name: &str) -> String {
        let input = serde_json::json!({"file_path": name, "old_string": "a", "new_string": "b"});
        let tool =
            serde_json::json!({"type": "tool_use", "id": name, "name": "Edit", "input": input});
        let line = serde_json::json!({"type": "assistant",
            "timestamp": "2026-01-01T10:00:00.000Z", "message": {"content": [tool]}});
        format!("{line}\n")
    }

    /// Reads frames until one mentions `needle`, or five seconds pass.
    async fn socket_shows(addr: SocketAddr, token: &str, needle: &str) -> bool {
        let host = format!("127.0.0.1:{}", addr.port());
        let mut req = format!("ws://{host}/ws").into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", format!("http://{host}").parse().unwrap());
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("monitor, monitor.{token}").parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                if t.contains(needle) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_start_path_finds_its_session_and_a_newer_session_is_only_hinted_at() {
        let mut rig = rig(false);
        let link = rig.cli.project.with_file_name("app-link");
        std::os::unix::fs::symlink(&rig.cli.project, &link).unwrap();
        // Filed under the path as given, not the resolved one.
        let sessions = rig
            .cli
            .claude_home
            .join("projects")
            .join(crate::adapters::session::slug(&link));
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::remove_dir_all(
            rig.cli
                .claude_home
                .join("projects")
                .join(crate::adapters::session::slug(&rig.cli.project)),
        )
        .unwrap();
        let first = sessions.join("s1.jsonl");
        std::fs::write(&first, edit_line("first_session.rs")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&first)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(100))
            .unwrap();
        rig.cli.project = link;

        let (addr, out, diag) = boot(&rig, &Recorder::default()).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        let token = page_token(&page.body).to_string();
        assert!(socket_shows(addr, &token, "first_session.rs").await);

        std::fs::write(sessions.join("s2.jsonl"), edit_line("second_session.rs")).unwrap();
        for _ in 0..100 {
            if diag_text(&diag).contains("another session") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Two more rescans: the hint is not repeated and nothing is taken from the new file.
        tokio::time::sleep(RESCAN_EVERY * 2 + IDLE).await;
        let logged = diag_text(&diag);
        assert_eq!(logged.matches("another session").count(), 1, "{logged}");
        assert!(logged.contains("restart armature-monitor"), "{logged}");
        assert!(
            !logged.contains("s2") && !logged.contains("app-link"),
            "{logged}"
        );
        assert!(!socket_shows(addr, &token, "second_session.rs").await);
    }

    #[tokio::test]
    async fn the_socket_tells_the_page_what_the_gate_says_from_the_files_on_disk() {
        let rig = rig(false);
        let (addr, out, _) = boot(&rig, &Recorder::default()).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        let token = page_token(&page.body).to_string();
        let mut req = format!("ws://{host}/ws").into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", format!("http://{host}").parse().unwrap());
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("monitor, monitor.{token}").parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        // No approval line is ticked and there is no marker, so the gate asks for a review.
        let seen = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else {
                    continue;
                };
                // Either the snapshot already carries it or a gate_state delta follows.
                let in_snapshot =
                    v["kind"] == "snapshot" && v["data"]["gate"] == "ReviewAndApprove";
                let delta = v["kind"] == "gate_state" && v["data"] == "ReviewAndApprove";
                if in_snapshot || delta {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(seen, Ok(true));
    }

    #[tokio::test]
    async fn a_saved_document_is_audited_without_its_content() {
        use crate::http::testing::request;
        let rig = rig(false);
        let (addr, out, diag) = boot(&rig, &Recorder::default()).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        let token = page_token(&page.body).to_string();
        let origin = format!("http://{host}");
        let h = [
            ("x-monitor-token", token.as_str()),
            ("origin", origin.as_str()),
        ];
        let doc = request(addr, "GET", "/api/docs/plan.md", &host, &h, b"").await;
        let hash = serde_json::from_str::<serde_json::Value>(&doc.body).unwrap()["hash"]
            .as_str()
            .unwrap()
            .to_string();
        let h = [
            ("x-monitor-token", token.as_str()),
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
        ];
        let body = serde_json::json!({"content": "hush-content", "base_hash": hash}).to_string();
        let put = request(addr, "PUT", "/api/docs/plan.md", &host, &h, body.as_bytes()).await;
        assert_eq!(put.status, 200, "{}", put.body);
        let logged = diag_text(&diag);
        assert!(logged.contains("audit plan-write plan.md"), "{logged}");
        assert!(!logged.contains("hush-content") && !logged.contains(&token));
        let on_disk = std::fs::read_to_string(rig.cli.project.join("docs/plan/plan.md")).unwrap();
        assert_eq!(on_disk, "hush-content");
    }

    #[tokio::test]
    async fn a_project_without_docs_plan_serves_404_on_the_docs_routes() {
        use crate::http::testing::request;
        let rig = rig(false);
        std::fs::remove_dir_all(rig.cli.project.join("docs/plan")).unwrap();
        let (addr, out, _) = boot(&rig, &Recorder::default()).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        let token = page_token(&page.body).to_string();
        let origin = format!("http://{host}");
        let h = [
            ("x-monitor-token", token.as_str()),
            ("origin", origin.as_str()),
        ];
        assert_eq!(
            request(addr, "GET", "/api/docs", &host, &h, b"")
                .await
                .status,
            404
        );
    }

    #[tokio::test]
    async fn a_plan_directory_created_after_start_gets_a_gate_and_docs_without_restart() {
        use crate::http::testing::request;
        let rig = rig(false);
        let docs = rig.cli.project.join("docs/plan");
        std::fs::remove_dir_all(&docs).unwrap();
        let (addr, out, diag) = boot(&rig, &Recorder::default()).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let page = get_raw(addr, &host, &format!("/?launch={}", code_of(&out))).await;
        let token = page_token(&page.body).to_string();
        let origin = format!("http://{host}");
        let h = [
            ("x-monitor-token", token.as_str()),
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
            ("sec-fetch-site", "same-origin"),
        ];
        let call = |method, path| request(addr, method, path, &host, &h, b"{}");
        assert_eq!(call("GET", "/api/docs").await.status, 404);
        let dialog = call("POST", "/api/gate/dialog").await;
        assert!(dialog.body.contains("gate_hidden"), "{}", dialog.body);

        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("plan.md"), "- [ ] Plan approved\n").unwrap();

        // The page is told by the socket, which is what makes the editor list again.
        assert!(socket_shows(addr, &token, "ReviewAndApprove").await);
        let list = call("GET", "/api/docs").await;
        assert_eq!(list.status, 200);
        assert!(list.body.contains("plan.md"), "{}", list.body);
        // The reason was logged once, however often the directory was looked for.
        let logged = diag_text(&diag);
        assert_eq!(logged.matches("no docs/plan").count(), 1, "{logged}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_plan_directory_is_refused_with_the_reason_logged_and_no_path() {
        let rig = rig(false);
        let docs = rig.cli.project.join("docs/plan");
        let aside = rig.cli.project.join("aside");
        std::fs::rename(&docs, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &docs).unwrap();
        let (_, _, diag) = boot(&rig, &Recorder::default()).await;
        let logged = diag_text(&diag);
        assert!(logged.contains("docs/plan refused"), "{logged}");
        assert!(
            !logged.contains(rig.cli.project.to_str().unwrap()),
            "{logged}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_project_swapped_for_a_link_after_start_gets_no_plan_store() {
        let rig = rig(false);
        let project = rig.cli.project.clone();
        let audit = Arc::new(StreamAudit::new(Arc::new(Mutex::new(Vec::new()))));
        assert!(open_plan_dir(&project, audit.clone()).is_ok());
        let moved = project.with_file_name("moved");
        std::fs::rename(&project, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &project).unwrap();
        let got = open_plan_dir(&project, audit);
        assert!(matches!(got, Err(StoreError::Unsafe)));
    }

    #[tokio::test]
    async fn logs_contain_no_token() {
        let rig = rig(true);
        let (addr, out, diag) = boot(&rig, &Failing).await;
        let host = format!("127.0.0.1:{}", addr.port());
        let path = format!("/?launch={}", code_of(&out));
        let token = page_token(&get_raw(addr, &host, &path).await.body).to_string();
        // A second visit finds the code burned and logs the restart hint.
        assert_eq!(get_raw(addr, &host, &path).await.status, 403);
        let logged = diag_text(&diag);
        assert!(logged.contains("could not open a browser"), "{logged}");
        assert!(logged.contains("restart armature-monitor"), "{logged}");
        assert!(!logged.contains(&token) && !logged.contains(code_of(&out)));
        assert!(!out.contains(&token));
    }

    #[tokio::test]
    async fn open_is_called_once_with_the_url_only_when_asked() {
        let rec = Recorder::default();
        let (_, out, _) = boot(&rig(true), &rec).await;
        assert_eq!(
            *rec.0.lock().unwrap(),
            [out.trim().trim_start_matches("armature-monitor: open ")]
        );
        let rec = Recorder::default();
        boot(&rig(false), &rec).await;
        assert!(rec.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_missing_project_is_an_error() {
        let mut rig = rig(false);
        rig.cli.project = rig.cli.project.join("nope");
        let diag: Diag = Arc::new(Mutex::new(Vec::new()));
        let r = start(&rig.cli, None, &Recorder::default(), &mut Vec::new(), diag).await;
        assert!(r.is_err());
    }
}
