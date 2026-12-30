//! Managed mode: the hook client, the detached start and the monitor's lifetime.
//!
//! The hooks run inside Claude Code's session, so they never fail loudly: every
//! outcome is a value, and the caller prints nothing. The launch code never
//! passes through here; `ControlService` hands it to the opener.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use monitor_core::plugin::control::{self, InstanceKey, Request};
use monitor_core::plugin::hook_input::{self, MAX_HOOK_INPUT_BYTES, MAX_PROJECT_BYTES};
use monitor_core::plugin::instance::GRACE_MS;
use monitor_core::plugin::key::instance_key;
use monitor_core::plugin::SessionId;
use monitor_core::Event;

use crate::adapters::entropy::OsEntropy;
use crate::adapters::instance::UnixRegistry;
use crate::app::control::ControlService;
use crate::app::state::StateHandle;
use crate::cli::{Cli, Command, DEFAULT_ACTIVE_WINDOW_SECS};
use crate::http::static_files::Diag;
use crate::ports::{
    BrowserOpener, ClaimError, Clock, ControlHandler, InstanceRegistry, Reply, Spawner,
};

/// Longest a hook waits on the socket; SessionEnd has 1.5 s in all.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(1);
/// Longest a whole hook runs, stdin and spawn included, before it gives up quietly.
pub const START_BUDGET: Duration = Duration::from_secs(4);
pub const END_BUDGET: Duration = Duration::from_secs(1);
/// How long a monitor that lost the start race keeps trying to attach to the winner.
const JOIN_WAIT: Duration = Duration::from_secs(5);
const JOIN_STEP: Duration = Duration::from_millis(50);

/// Hooks print nothing, so a panic must not reach stderr either.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// Runs `f` on a thread and gives up after `budget`. The thread is left behind,
/// and ends with the process, so a socket that never answers cannot hold a hook.
pub fn within<T: Send + 'static>(
    budget: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(budget).ok()
}

/// At most the hook-input cap plus one byte, so an oversize input is seen as oversize.
pub fn read_bounded(r: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = r
        .take(MAX_HOOK_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut buf);
    buf
}

/// The canonical project and its key, or `None` when the path is not usable. A
/// path that is not valid UTF-8 has no key: a lossy conversion would map two
/// projects to one key, so such a project gets no monitor at all.
pub fn project_key(candidate: &Path) -> Option<(PathBuf, InstanceKey)> {
    let bytes = candidate.as_os_str().as_bytes();
    // Not `is_absolute`, which depends on the target; a project path starts with a slash.
    if bytes.first() != Some(&b'/') || bytes.len() > MAX_PROJECT_BYTES || bytes.contains(&0) {
        return None;
    }
    let canonical = std::fs::canonicalize(candidate).ok()?;
    if !canonical.is_dir() {
        return None;
    }
    let key = instance_key(canonical.to_str()?);
    Some((canonical, key))
}

/// `CLAUDE_PROJECT_DIR` first, then the hook's `cwd`; the first that is usable.
pub fn pick_project(
    env_dir: Option<OsString>,
    cwd: Option<&str>,
) -> Option<(PathBuf, InstanceKey)> {
    let from_env = env_dir.and_then(|d| project_key(Path::new(&d)));
    from_env.or_else(|| cwd.and_then(|c| project_key(Path::new(c))))
}

/// The session and project a hook was run for, from its stdin and environment.
pub fn hook_target(
    stdin: &[u8],
    env_dir: Option<OsString>,
) -> Option<(SessionId, PathBuf, InstanceKey)> {
    let input = hook_input::parse(stdin).ok()?;
    let (path, key) = pick_project(env_dir, input.project.as_deref())?;
    Some((input.session_id, path, key))
}

/// What a monitor said to a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// No socket to talk to: no monitor, or a stale file.
    NoMonitor,
    /// Connected, but nothing usable came back in time.
    Silent,
    Line(String),
}

/// One request on a fresh connection, with a timeout on every step.
pub fn ask<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
    request: &Request,
) -> Answer {
    let Some(mut conn) = reg.connect(key) else {
        return Answer::NoMonitor;
    };
    let _ = conn.set_write_timeout(Some(CLIENT_TIMEOUT));
    let _ = conn.set_read_timeout(Some(CLIENT_TIMEOUT));
    let line = format!("{}\n", control::format(request));
    if conn.write_all(line.as_bytes()).is_err() {
        return Answer::Silent;
    }
    // A reply is at most a few bytes; reading more would only serve a hostile socket.
    let mut buf = Vec::new();
    let _ = conn.take(64).read_to_end(&mut buf);
    match String::from_utf8(buf) {
        Ok(s) if !s.trim().is_empty() => Answer::Line(s.trim().to_owned()),
        _ => Answer::Silent,
    }
}

/// True once a monitor has taken the attach (`ok`) or refused it as full. An empty
/// answer is tried once more after a moment, and then counts as no, so a monitor that
/// is hung is never mistaken for one that has the session.
fn attached<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
    attach: &Request,
) -> bool {
    let mut answer = ask(reg, key, attach);
    if answer == Answer::Silent {
        std::thread::sleep(Duration::from_millis(100));
        answer = ask(reg, key, attach);
    }
    matches!(answer, Answer::Line(l) if l == "ok" || l == "err full")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// A monitor was running and has the session.
    Joined,
    /// No monitor answered, so one was started for the session.
    Spawned,
    /// None was running and none could be started.
    Failed,
}

/// Attaches to the running monitor, or starts one. A monitor that answers
/// `err` is stopping (or not ours), so a new one is started behind it.
pub fn session_start<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    spawner: &dyn Spawner,
    key: &InstanceKey,
    project: &Path,
    claude_home: &Path,
    session: &SessionId,
) -> Started {
    // Before any attach: a resumed id is not an ended one.
    reg.clear_ended(key, session);
    let attach = Request::Attach {
        key: key.clone(),
        session: session.clone(),
    };
    if attached(reg, key, &attach) {
        return Started::Joined;
    }
    let cli = Cli {
        project: project.to_owned(),
        port: 0,
        open: true,
        claude_home: claude_home.to_owned(),
        active_window_secs: DEFAULT_ACTIVE_WINDOW_SECS,
    };
    let command = Command::Managed {
        cli,
        session: session.clone(),
    };
    match spawner.spawn_detached(&command.to_args()) {
        Ok(()) => Started::Spawned,
        Err(_) => Started::Failed,
    }
}

/// Leaves a note, then one short socket write; no reply matters. The note comes first, so a
/// monitor that attaches the session after the detach was lost still finds it.
pub fn session_end<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
    session: &SessionId,
) {
    reg.mark_ended(key, session);
    let detach = Request::Detach {
        key: key.clone(),
        session: session.clone(),
    };
    ask(reg, key, &detach);
}

pub const NO_MONITOR_LINE: &str =
    "No armature-monitor is running for this project. Start a new session to start one.";

/// The status line of the `open` command. Never the code or the URL.
pub fn open_tab<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
) -> &'static str {
    match ask(reg, key, &Request::Open { key: key.clone() }) {
        Answer::Line(l) if l == "ok" => "Opened a new armature-monitor tab.",
        Answer::Line(l) if l == "err rate" => "Try again in a second.",
        Answer::NoMonitor => NO_MONITOR_LINE,
        _ => "armature-monitor could not open a tab.",
    }
}

/// What `run` needs from the machine, so tests can supply their own.
pub struct Runtime {
    pub registry: UnixRegistry,
    pub opener: Arc<dyn BrowserOpener + Send + Sync>,
    pub clock: Arc<dyn Clock>,
    /// How often the lifetime is checked.
    pub tick: Duration,
    /// How long a monitor that lost the start race waits on the winner.
    pub join_wait: Duration,
}

impl Runtime {
    pub fn new(
        registry: UnixRegistry,
        opener: Arc<dyn BrowserOpener + Send + Sync>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Runtime {
            registry,
            opener,
            clock,
            tick: Duration::from_secs(1),
            join_wait: JOIN_WAIT,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The lifetime ran out; the socket is gone and the key is released.
    Stopped,
    /// Another monitor already serves the project and has the session.
    Joined,
}

/// Wins the key, or attaches to whoever has it. A refusal while the winner is
/// still starting, or stopping, is retried until `wait` runs out.
async fn acquire<R>(
    reg: &R,
    key: &InstanceKey,
    session: &SessionId,
    wait: Duration,
) -> Result<Option<R::Claim>, String>
where
    R: InstanceRegistry<Conn = UnixStream> + Clone + Send + 'static,
{
    let end = Instant::now() + wait;
    loop {
        match reg.claim(key) {
            Ok(claim) => return Ok(Some(claim)),
            Err(ClaimError::Busy) => {
                let attach = Request::Attach {
                    key: key.clone(),
                    session: session.clone(),
                };
                // The call blocks for up to two seconds. On a worker it would also hold
                // back the winner's own tasks queued behind it on that worker, which
                // are what would answer this call.
                let (reg, key) = (reg.clone(), key.clone());
                let taken = tokio::task::spawn_blocking(move || attached(&reg, &key, &attach))
                    .await
                    .unwrap_or(false);
                if taken {
                    return Ok(None);
                }
            }
            Err(ClaimError::Unsafe(why)) => return Err(format!("run directory refused: {why}")),
            Err(ClaimError::Io(kind)) => return Err(format!("run directory unusable: {kind}")),
        }
        if Instant::now() >= end {
            return Err("another monitor holds this project and did not answer".into());
        }
        tokio::time::sleep(JOIN_STEP).await;
    }
}

/// Transcript growth counts as activity; the clock, the gate, the plan and the
/// task table do not, since they change without the session doing anything.
fn is_transcript_growth(event: &Event) -> bool {
    matches!(
        event,
        Event::Agent(_) | Event::Activity { .. } | Event::Tool { .. } | Event::Edit(_)
    )
}

/// Tells the service about transcript growth. A lagging subscriber missed events, which
/// means there were plenty.
async fn feed_activity(state: StateHandle, svc: Arc<ControlService>) {
    use tokio::sync::broadcast::error::RecvError;
    let Some(mut sub) = state.subscribe().await else {
        return;
    };
    loop {
        match sub.rx.recv().await {
            Ok(delta) if is_transcript_growth(&delta.event) => svc.activity(),
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => svc.activity(),
            Err(RecvError::Closed) => return,
        }
    }
}

/// Runs the managed monitor until its lifetime ends. Nothing is written to stdout.
pub async fn run(rt: &Runtime, cli: &Cli, session: SessionId, diag: Diag) -> Result<Ended, String> {
    let (project, key) = project_key(&absolute(&cli.project))
        .ok_or_else(|| "the project directory is unusable".to_string())?;
    let Some(claim) = acquire(&rt.registry, &key, &session, rt.join_wait).await? else {
        return Ok(Ended::Joined);
    };
    // Only the winner of the lock gets here, so only it touches the log. Declared after
    // the claim, the closer is dropped before it.
    let log = rt.registry.open_log(&claim);
    let _closer = log.close_on_drop();
    log.record_panics();
    log.record("started");
    let ended = serve(rt, &claim, (project, key), cli, session, log.tee(diag)).await;
    match &ended {
        Ok(_) => log.record("stopped"),
        Err(why) => log.record(&format!("error: {why}")),
    }
    ended
}

/// The monitor's life once the project's lock is held.
async fn serve(
    rt: &Runtime,
    claim: &<UnixRegistry as InstanceRegistry>::Claim,
    (project, key): (PathBuf, InstanceKey),
    cli: &Cli,
    session: SessionId,
    diag: Diag,
) -> Result<Ended, String> {
    let listener = rt
        .registry
        .bind(claim)
        .map_err(|e| format!("cannot open the control socket: {}", e.kind()))?;
    let cli = Cli {
        project,
        port: cli.port,
        open: true,
        claude_home: cli.claude_home.clone(),
        active_window_secs: cli.active_window_secs,
    };
    // No hook token: the child's cleared environment has none to give.
    let running = crate::app::boot::serve(&cli, None, diag.clone(), Some(session.clone())).await?;
    let svc = Arc::new(
        ControlService::new(
            key.clone(),
            session.clone(),
            running.launch,
            Box::new(OsEntropy),
            rt.opener.clone(),
            rt.clock.clone(),
            running.addr.port(),
        )
        .with_ended_marks(Arc::new(rt.registry.clone())),
    );
    // The session on the command line may have ended while this process was starting.
    svc.drop_if_ended(&session);
    let serving = tokio::spawn(listener.serve(svc.clone()));
    let state = running.state;
    let feeding = tokio::spawn(feed_activity(state.clone(), svc.clone()));
    // The one tab at start: a fresh code straight to the opener, never printed.
    if svc.handle(Request::Open { key }) != Reply::Ok {
        if let Ok(mut d) = diag.lock() {
            let _ = writeln!(d, "armature-monitor: could not open a browser");
        }
    }
    let mut every = tokio::time::interval(rt.tick);
    loop {
        // An open page counts as activity. The activity feed holds one subscription itself,
        // so a second one is a page's socket.
        if state.subscribers().await > 1 {
            svc.activity();
        }
        if svc.tick() {
            break;
        }
        every.tick().await;
    }
    feeding.abort();
    serving.abort();
    // Awaiting the aborted task returns once the listener is dropped and its socket unlinked;
    // the caller drops the claim after it, so the key is released only when the socket is gone.
    let _ = serving.await;
    rt.registry
        .sweep_ended(claim, Duration::from_millis(GRACE_MS));
    Ok(Ended::Stopped)
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_owned()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

/// The hook subcommands and `open` against the real machine: the environment, stdin,
/// `$TMPDIR` and this binary. They print nothing themselves; `main` prints `open`'s line.
pub mod real {
    use super::*;
    use crate::adapters::spawn::DetachedSpawner;

    fn project_env() -> Option<OsString> {
        std::env::var_os("CLAUDE_PROJECT_DIR")
    }

    /// SessionStart: attach to the monitor or start one. Always quiet.
    pub fn hook_session_start() {
        quiet_panics();
        let _ = within(START_BUDGET, || {
            let (session, project, key) =
                hook_target(&read_bounded(std::io::stdin()), project_env())?;
            let home = Path::new(&std::env::var_os("HOME")?).join(".claude");
            let reg = UnixRegistry::from_env().ok()?;
            let spawner = DetachedSpawner::current_exe().ok()?;
            Some(session_start(
                &reg, &spawner, &key, &project, &home, &session,
            ))
        });
    }

    /// SessionEnd: one short detach. Always quiet.
    pub fn hook_session_end() {
        quiet_panics();
        let _ = within(END_BUDGET, || {
            let (session, _, key) = hook_target(&read_bounded(std::io::stdin()), project_env())?;
            session_end(&UnixRegistry::from_env().ok()?, &key, &session);
            Some(())
        });
    }

    /// The `open` command's one status line.
    pub fn open_command() -> &'static str {
        quiet_panics();
        let line = within(END_BUDGET * 2, || {
            let dir = project_env()
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())?;
            let (_, key) = project_key(&dir)?;
            Some(open_tab(&UnixRegistry::from_env().ok()?, &key))
        });
        line.flatten().unwrap_or(NO_MONITOR_LINE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::launch::Launch;
    use crate::app::state::spawn_state;
    use crate::ports::EndedMarks;
    use monitor_core::plugin::instance::IDLE_MS;
    use proptest::prelude::*;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeClock(AtomicU64);
    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn monotonic_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
            None
        }
    }
    impl FakeClock {
        fn advance(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    #[derive(Default)]
    struct Opened(Mutex<Vec<String>>);
    impl BrowserOpener for Opened {
        fn open(&self, url: &str) -> io::Result<()> {
            self.0.lock().unwrap().push(url.to_owned());
            Ok(())
        }
    }

    #[derive(Default)]
    struct Counting(Mutex<Vec<Vec<OsString>>>);
    impl Spawner for Counting {
        fn spawn_detached(&self, args: &[OsString]) -> io::Result<()> {
            self.0.lock().unwrap().push(args.to_vec());
            Ok(())
        }
    }
    impl Counting {
        fn count(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    /// Answers every request with one reply and records what it was asked.
    struct Fixed(Reply, Mutex<Vec<Request>>);
    impl ControlHandler for Fixed {
        fn handle(&self, r: Request) -> Reply {
            self.1.lock().unwrap().push(r);
            self.0
        }
    }

    fn base() -> tempfile::TempDir {
        // Short, because a socket path may not pass 103 bytes.
        crate::short_dir::short_folder("m")
    }

    fn sid(s: &str) -> SessionId {
        SessionId::parse(s).unwrap()
    }

    fn key_of(dir: &Path) -> InstanceKey {
        project_key(dir).unwrap().1
    }

    /// A registry in a fresh base, a project directory and a Claude home.
    struct Site {
        _base: tempfile::TempDir,
        reg: UnixRegistry,
        project: PathBuf,
        home: PathBuf,
        key: InstanceKey,
    }

    fn site() -> Site {
        let b = base();
        let project = std::fs::canonicalize(b.path()).unwrap().join("proj");
        std::fs::create_dir(&project).unwrap();
        let home = b.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let reg = UnixRegistry::new(&std::fs::canonicalize(b.path()).unwrap()).unwrap();
        let key = key_of(&project);
        Site {
            _base: b,
            reg,
            project,
            home,
            key,
        }
    }

    impl Site {
        /// A monitor stand-in that answers `reply`.
        fn serve(&self, reply: Reply) -> (UnixClaimGuard, Arc<Fixed>) {
            let claim = self.reg.claim(&self.key).unwrap();
            let listener = self.reg.bind(&claim).unwrap();
            let handler = Arc::new(Fixed(reply, Mutex::default()));
            tokio::spawn(listener.serve(handler.clone()));
            (claim, handler)
        }

        fn start(&self, spawner: &Counting, s: &str) -> Started {
            session_start(
                &self.reg,
                spawner,
                &self.key,
                &self.project,
                &self.home,
                &sid(s),
            )
        }
    }

    type UnixClaimGuard = <UnixRegistry as InstanceRegistry>::Claim;

    // --- project and hook input ---

    #[test]
    fn a_symlinked_project_has_the_key_of_its_target() {
        let b = base();
        let real = std::fs::canonicalize(b.path()).unwrap().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = b.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(project_key(&link), project_key(&real));
        assert_eq!(project_key(&real).unwrap().0, real);
    }

    #[test]
    fn a_file_is_not_a_project() {
        let b = base();
        let file = std::fs::canonicalize(b.path()).unwrap().join("f");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(project_key(&file), None);
    }

    /// Runs in a child process so the global panic hook and stderr can be inspected.
    #[test]
    fn a_panic_in_a_hook_worker_prints_nothing() {
        if std::env::var_os("ARMATURE_PANIC_CHILD").is_some() {
            quiet_panics();
            let r = within(Duration::from_secs(1), || -> u8 { panic!("boom-marker") });
            assert_eq!(r, None);
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::managed::tests::a_panic_in_a_hook_worker_prints_nothing",
            ])
            .args(["--nocapture", "--test-threads=1"])
            .env("ARMATURE_PANIC_CHILD", "1")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !err.contains("boom-marker") && !err.contains("panicked"),
            "{err}"
        );
        assert!(out.status.success(), "{err}");
    }

    #[test]
    fn unusable_projects_have_no_key() {
        let b = base();
        let gone = b.path().join("gone");
        let bad_utf8 = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff\xfe"));
        for p in [
            Path::new(""),
            Path::new("relative/dir"),
            Path::new("/a\0b"),
            gone.as_path(),
            bad_utf8,
        ] {
            assert_eq!(project_key(p), None, "{p:?}");
        }
        let long = format!("/{}", "a".repeat(MAX_PROJECT_BYTES));
        assert_eq!(project_key(Path::new(&long)), None);
    }

    #[test]
    fn the_environment_directory_wins_and_the_cwd_is_the_fallback() {
        let (a, b) = (base(), base());
        let pa = std::fs::canonicalize(a.path()).unwrap();
        let pb = std::fs::canonicalize(b.path()).unwrap();
        let (sa, sb) = (pa.to_str().unwrap(), pb.to_str().unwrap());
        let key = |env: Option<&str>, cwd: Option<&str>| {
            pick_project(env.map(OsString::from), cwd).map(|(p, _)| p)
        };
        assert_eq!(key(Some(sa), Some(sb)), Some(pa.clone()));
        assert_eq!(key(Some("relative"), Some(sb)), Some(pb.clone()));
        assert_eq!(key(None, Some(sb)), Some(pb));
        assert_eq!(key(None, None), None);
    }

    #[test]
    fn the_transcript_path_in_the_hook_input_is_never_used() {
        let b = base();
        let dir = std::fs::canonicalize(b.path()).unwrap();
        let json = serde_json::json!({
            "session_id": "abc-1", "cwd": dir, "transcript_path": "/etc/passwd"
        });
        let (s, p, _) = hook_target(json.to_string().as_bytes(), None).unwrap();
        assert_eq!((s.as_str(), p), ("abc-1", dir));
        assert!(hook_target(b"{}", None).is_none());
    }

    proptest! {
        #[test]
        fn hook_target_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..300),
                                    env in proptest::option::of(".*")) {
            let _ = hook_target(&bytes, env.map(OsString::from));
        }

        #[test]
        fn read_bounded_never_returns_more_than_one_over_the_cap(extra in 0usize..2000) {
            let input = vec![b'x'; MAX_HOOK_INPUT_BYTES + extra];
            prop_assert_eq!(read_bounded(&input[..]).len(), MAX_HOOK_INPUT_BYTES + extra.min(1));
        }
    }

    #[test]
    fn within_gives_up_on_a_stuck_closure() {
        let t = Instant::now();
        let r = within(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(2));
        });
        assert_eq!(r, None);
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(within(Duration::from_secs(1), || 7), Some(7));
    }

    // --- the hook client ---

    #[tokio::test]
    async fn with_no_monitor_a_start_spawns_one_managed_process_for_the_session() {
        let s = site();
        let sp = Counting::default();
        assert_eq!(s.start(&sp, "sess-1"), Started::Spawned);
        let calls = sp.0.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        let cmd = crate::cli::parse_command(calls[0].clone(), "/c".into(), None).unwrap();
        let Command::Managed { cli, session } = cmd else {
            panic!("{cmd:?}")
        };
        assert_eq!(
            (cli.project, session.as_str()),
            (s.project.clone(), "sess-1")
        );
        assert!(cli.open);
    }

    #[tokio::test]
    async fn a_second_session_attaches_and_starts_nothing() {
        let s = site();
        let (_claim, monitor) = s.serve(Reply::Ok);
        let sp = Arc::new(Counting::default());
        let (reg, sp2, project, home, key) = (
            s.reg.clone(),
            sp.clone(),
            s.project.clone(),
            s.home.clone(),
            s.key.clone(),
        );
        let got = tokio::task::spawn_blocking(move || {
            session_start(&reg, &*sp2, &key, &project, &home, &sid("second"))
        })
        .await
        .unwrap();
        assert_eq!(got, Started::Joined);
        assert_eq!(sp.count(), 0, "no second process");
        let seen = monitor.1.lock().unwrap().clone();
        assert!(
            matches!(&seen[..], [Request::Attach { session, .. }] if session.as_str() == "second")
        );
    }

    #[tokio::test]
    async fn a_full_monitor_is_left_alone_and_a_stopping_one_is_replaced() {
        for (reply, want, spawned) in [
            (Reply::Full, Started::Joined, 0),
            (Reply::Err, Started::Spawned, 1),
        ] {
            let s = site();
            let (_claim, _m) = s.serve(reply);
            let sp = Arc::new(Counting::default());
            let (reg, sp2, p, h, k) = (
                s.reg.clone(),
                sp.clone(),
                s.project.clone(),
                s.home.clone(),
                s.key.clone(),
            );
            let got = tokio::task::spawn_blocking(move || {
                session_start(&reg, &*sp2, &k, &p, &h, &sid("x"))
            })
            .await
            .unwrap();
            assert_eq!((got, sp.count()), (want, spawned), "{reply:?}");
        }
    }

    #[test]
    fn a_stale_socket_file_is_no_monitor() {
        let s = site();
        // A socket file with nothing behind it, as a crashed monitor leaves.
        let claim = s.reg.claim(&s.key).unwrap();
        drop(claim);
        let short = monitor_core::plugin::key::short_key(&s.key);
        let sock = s
            ._base
            .path()
            .join("armature-monitor")
            .join(format!("{short}.sock"));
        drop(std::os::unix::net::UnixListener::bind(&sock).unwrap());
        assert!(sock.exists());
        let sp = Counting::default();
        assert_eq!(s.start(&sp, "x"), Started::Spawned);
        assert_eq!(sp.count(), 1);
    }

    #[test]
    fn a_spawn_that_fails_is_reported_not_raised() {
        struct Broken;
        impl Spawner for Broken {
            fn spawn_detached(&self, _: &[OsString]) -> io::Result<()> {
                Err(io::Error::other("no exec"))
            }
        }
        let s = site();
        let got = session_start(&s.reg, &Broken, &s.key, &s.project, &s.home, &sid("x"));
        assert_eq!(got, Started::Failed);
    }

    /// A monitor that answers each connection from `script`: `None` hangs up without a reply.
    fn scripted(s: &Site, script: Vec<Option<&'static str>>) -> std::thread::JoinHandle<usize> {
        let claim = s.reg.claim(&s.key).unwrap();
        drop(claim);
        let short = monitor_core::plugin::key::short_key(&s.key);
        let sock = s
            ._base
            .path()
            .join("armature-monitor")
            .join(format!("{short}.sock"));
        let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let mut asked = 0;
            for reply in script {
                let Ok((mut c, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 300];
                let _ = c.read(&mut buf);
                asked += 1;
                if let Some(r) = reply {
                    let _ = c.write_all(format!("{r}\n").as_bytes());
                }
            }
            asked
        })
    }

    #[test]
    fn one_silent_answer_is_retried_and_then_joined() {
        let s = site();
        let server = scripted(&s, vec![None, Some("ok")]);
        let sp = Counting::default();
        assert_eq!(s.start(&sp, "x"), Started::Joined);
        assert_eq!((sp.count(), server.join().unwrap()), (0, 2));
    }

    #[test]
    fn a_monitor_that_stays_silent_is_not_taken_for_joined() {
        let s = site();
        let server = scripted(&s, vec![None, None]);
        let sp = Counting::default();
        assert_eq!(s.start(&sp, "x"), Started::Spawned);
        assert_eq!((sp.count(), server.join().unwrap()), (1, 2));
    }

    #[tokio::test]
    async fn session_end_sends_one_detach() {
        let s = site();
        let (_claim, monitor) = s.serve(Reply::Ok);
        let (reg, key) = (s.reg.clone(), s.key.clone());
        tokio::task::spawn_blocking(move || session_end(&reg, &key, &sid("gone")))
            .await
            .unwrap();
        let seen = monitor.1.lock().unwrap().clone();
        assert!(
            matches!(&seen[..], [Request::Detach { session, .. }] if session.as_str() == "gone")
        );
        // And with nobody there it simply returns.
        session_end(&site().reg, &key_of(Path::new("/tmp")), &sid("x"));
    }

    #[tokio::test]
    async fn the_open_command_prints_one_fixed_line_and_never_the_url() {
        let none = site();
        assert_eq!(open_tab(&none.reg, &none.key), NO_MONITOR_LINE);
        assert_eq!(
            NO_MONITOR_LINE,
            "No armature-monitor is running for this project. Start a new session to start one."
        );
        for (reply, line) in [
            (Reply::Ok, "Opened a new armature-monitor tab."),
            (Reply::Rate, "Try again in a second."),
            (Reply::Err, "armature-monitor could not open a tab."),
        ] {
            let s = site();
            let (_claim, _m) = s.serve(reply);
            let (reg, key) = (s.reg.clone(), s.key.clone());
            let got = tokio::task::spawn_blocking(move || open_tab(&reg, &key))
                .await
                .unwrap();
            assert_eq!(got, line);
            assert!(!got.contains("http") && !got.contains("launch"));
        }
    }

    // --- the monitor's life ---

    struct Run {
        s: Site,
        rt: Arc<Runtime>,
        clock: Arc<FakeClock>,
        opened: Arc<Opened>,
    }

    fn run_rig() -> Run {
        let s = site();
        let clock = Arc::new(FakeClock::default());
        let opened = Arc::new(Opened::default());
        let mut rt = Runtime::new(s.reg.clone(), opened.clone(), clock.clone());
        rt.tick = Duration::from_millis(5);
        rt.join_wait = Duration::from_secs(5);
        Run {
            s,
            rt: Arc::new(rt),
            clock,
            opened,
        }
    }

    impl Run {
        fn launch(&self, session: &str) -> tokio::task::JoinHandle<Result<Ended, String>> {
            let (rt, session) = (self.rt.clone(), sid(session));
            let cli = Cli {
                project: self.s.project.clone(),
                port: 0,
                open: true,
                claude_home: self.s.home.clone(),
                active_window_secs: 30,
            };
            let diag: Diag = Arc::new(Mutex::new(Vec::new()));
            tokio::spawn(async move { run(&rt, &cli, session, diag).await })
        }

        fn log_path(&self) -> PathBuf {
            self.sock().with_extension("log")
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.log_path()).unwrap_or_default()
        }

        async fn send(&self, request: Request) -> Answer {
            let (reg, key) = (self.s.reg.clone(), self.s.key.clone());
            tokio::task::spawn_blocking(move || ask(&reg, &key, &request))
                .await
                .unwrap()
        }

        async fn detach(&self, id: &str) {
            let key = self.s.key.clone();
            self.send(Request::Detach {
                key,
                session: sid(id),
            })
            .await;
        }

        /// Waits until the monitor answers a ping.
        async fn up(&self) {
            let key = self.s.key.clone();
            for _ in 0..400 {
                if self.send(Request::Ping { key: key.clone() }).await == Answer::Line("ok".into())
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the monitor never came up");
        }

        fn sock(&self) -> PathBuf {
            let short = monitor_core::plugin::key::short_key(&self.s.key);
            self.s
                ._base
                .path()
                .join("armature-monitor")
                .join(format!("{short}.sock"))
        }
    }

    async fn finished<T>(h: tokio::task::JoinHandle<T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), h)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_stopped_the_socket_is_removed_and_the_lock_released() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        assert!(r.sock().exists());
        assert!(matches!(r.s.reg.claim(&r.s.key), Err(ClaimError::Busy)));

        r.detach("one").await;
        r.clock.advance(GRACE_MS + 1);
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
        assert!(!r.sock().exists(), "the socket file is gone");
        assert!(r.s.reg.claim(&r.s.key).is_ok(), "and the key is free");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_page_opens_exactly_once_and_through_the_opener_only() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        let urls = r.opened.0.lock().unwrap().clone();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].starts_with("http://127.0.0.1:") && urls[0].contains("?launch="));
        // A second session joins quietly: no second tab.
        let key = r.s.key.clone();
        let reply = r
            .send(Request::Attach {
                key,
                session: sid("two"),
            })
            .await;
        assert_eq!(reply, Answer::Line("ok".into()));
        assert_eq!(r.opened.0.lock().unwrap().len(), 1);
        r.detach("one").await;
        r.detach("two").await;
        r.clock.advance(GRACE_MS + 1);
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_starts_at_once_leave_one_monitor_holding_both_sessions() {
        let r = run_rig();
        let (a, b) = (r.launch("sess-a"), r.launch("sess-b"));
        // One of them lost the race and joined the other.
        let (loser, winner) = loop {
            if a.is_finished() {
                break (a, b);
            }
            if b.is_finished() {
                break (b, a);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(finished(loser).await, Ok(Ended::Joined));
        r.detach("sess-a").await;
        r.clock.advance(GRACE_MS + 1);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !winner.is_finished(),
            "the other session still holds it open"
        );
        assert_eq!(
            r.opened.0.lock().unwrap().len(),
            1,
            "one tab for two starts"
        );
        r.detach("sess-b").await;
        r.clock.advance(GRACE_MS + 1);
        assert_eq!(finished(winner).await, Ok(Ended::Stopped));
    }

    /// A monitor on `port`, run to its end, with whatever it returned.
    async fn run_on(r: &Run, port: u16) -> Result<Ended, String> {
        let cli = Cli {
            project: r.s.project.clone(),
            port,
            open: true,
            claude_home: r.s.home.clone(),
            active_window_secs: 30,
        };
        let diag: Diag = Arc::new(Mutex::new(Vec::new()));
        run(&r.rt, &cli, sid("one"), diag).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_error_after_the_lock_is_taken_is_logged() {
        let r = run_rig();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let why = run_on(&r, taken.local_addr().unwrap().port()).await;
        let why = why.unwrap_err();
        let log = r.log();
        assert!(log.ends_with(&format!(" error: {why}\n")), "{log:?}");
    }

    /// Panics where the monitor opens its first tab.
    struct Panicking;
    impl BrowserOpener for Panicking {
        fn open(&self, url: &str) -> io::Result<()> {
            panic!("payload-marker {url}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_panic_is_logged_by_its_source_location_only() {
        let mut r = run_rig();
        Arc::get_mut(&mut r.rt).unwrap().opener = Arc::new(Panicking);
        assert!(r.launch("one").await.unwrap_err().is_panic());
        let log = r.log();
        assert!(
            log.contains(" panic at ") && log.contains("managed.rs:"),
            "{log:?}"
        );
        assert!(
            !log.contains("payload-marker") && !log.contains("launch="),
            "{log:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_process_that_loses_the_start_race_leaves_the_log_alone() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        let before = (r.log(), r.log_path().with_extension("prev.log").exists());
        assert_eq!(finished(r.launch("two")).await, Ok(Ended::Joined));
        assert_eq!(
            (r.log(), r.log_path().with_extension("prev.log").exists()),
            before
        );
        h.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_log_that_cannot_be_opened_does_not_stop_the_monitor() {
        let r = run_rig();
        std::fs::create_dir(r.s._base.path().join("armature-monitor")).unwrap();
        std::fs::create_dir(r.log_path()).unwrap();
        let h = r.launch("one");
        r.up().await;
        r.detach("one").await;
        r.clock.advance(GRACE_MS + 1);
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn transcript_growth_keeps_an_idle_monitor_alive() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        // A feed of the same kind the transcript follower makes.
        let state = spawn_state(30_000);
        let clock = r.clock.clone();
        let launch = Arc::new(Launch::with_clock(&mut OsEntropy, clock.clone()).unwrap());
        let svc = Arc::new(ControlService::new(
            instance_key("/x"),
            sid("one"),
            launch,
            Box::new(OsEntropy),
            Arc::new(Opened::default()),
            clock.clone(),
            1,
        ));
        tokio::spawn(feed_activity(state.clone(), svc.clone()));
        tokio::time::sleep(Duration::from_millis(50)).await;
        clock.advance(IDLE_MS - 1_000);
        state
            .observed(vec![Event::Activity {
                agent: "main".into(),
                ts_ms: 1,
            }])
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        clock.advance(2_000);
        assert!(!svc.tick(), "growth reset the idle clock");
        clock.advance(IDLE_MS);
        assert!(svc.tick(), "and silence still ends it");
        h.abort();
    }

    /// What a page does: redeem the launch URL the opener got, then hold the socket.
    async fn open_page(
        url: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let rest = url.strip_prefix("http://127.0.0.1:").unwrap();
        let (port, code) = rest.split_once("/?launch=").unwrap();
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let host = addr.to_string();
        let page = crate::http::testing::get_raw(addr, &host, &format!("/?launch={code}")).await;
        let token = page
            .body
            .split("name=\"monitor-token\" content=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned();
        let mut req = format!("ws://{host}/ws").into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", format!("http://{host}").parse().unwrap());
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("monitor, monitor.{token}").parse().unwrap(),
        );
        tokio_tungstenite::connect_async(req).await.unwrap().0
    }

    /// Moves the fake clock by `total` in steps shorter than the idle limit, so a step
    /// that lands between the loop's two clock reads cannot by itself end the monitor.
    async fn pass_time(clock: &FakeClock, total: u64) {
        let step = IDLE_MS / 4;
        for _ in 0..=(total / step) {
            clock.advance(step);
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_open_page_keeps_an_idle_monitor_alive_until_it_closes() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        let url = r.opened.0.lock().unwrap()[0].clone();
        let page = open_page(&url).await;

        pass_time(&r.clock, IDLE_MS + 1).await;
        assert!(!h.is_finished(), "an open page is activity");

        drop(page);
        let end = Instant::now() + Duration::from_secs(10);
        while !h.is_finished() && Instant::now() < end {
            pass_time(&r.clock, IDLE_MS + 1).await;
        }
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn silence_with_no_page_ends_an_idle_monitor() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        pass_time(&r.clock, IDLE_MS + 1).await;
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    /// One session line that edits a file, as the transcript follower reads it.
    fn edit_line() -> String {
        let input = serde_json::json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"});
        let tool =
            serde_json::json!({"type": "tool_use", "id": "t1", "name": "Edit", "input": input});
        let line = serde_json::json!({"type": "assistant",
            "timestamp": "2026-01-01T10:00:00.000Z", "message": {"content": [tool]}});
        format!("{line}\n")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn transcript_growth_read_by_the_monitor_resets_its_idle_clock() {
        let r = run_rig();
        let sessions =
            r.s.home
                .join("projects")
                .join(crate::adapters::session::slug(&r.s.project));
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("one.jsonl"), "").unwrap();
        let h = r.launch("one");
        r.up().await;
        // Late in the idle window, the session writes a line; the monitor's own follower reads it.
        r.clock.advance(IDLE_MS - 1_000);
        std::fs::write(sessions.join("one.jsonl"), edit_line()).unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        r.clock.advance(2_000);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!h.is_finished(), "growth did not reset the idle clock");
        r.clock.advance(IDLE_MS);
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    // --- a session that ends while a monitor process is still starting ---

    /// The real end hook, off the runtime because it blocks on the socket.
    async fn end_hook(r: &Run, id: &str) {
        let (reg, key, id) = (r.s.reg.clone(), r.s.key.clone(), sid(id));
        tokio::task::spawn_blocking(move || session_end(&reg, &key, &id))
            .await
            .unwrap();
    }

    /// Passes the AC-55 limit on the fake clock; the monitor must be gone.
    async fn stops_within_the_limit(r: &Run, h: tokio::task::JoinHandle<Result<Ended, String>>) {
        r.clock.advance(GRACE_MS + 5_000);
        for _ in 0..300 {
            if h.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(h.is_finished(), "an ended session holds the monitor open");
        assert_eq!(finished(h).await, Ok(Ended::Stopped));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_that_ends_before_the_monitor_listens_does_not_hold_it_open() {
        let r = run_rig();
        end_hook(&r, "one").await;
        let h = r.launch("one");
        r.up().await;
        stops_within_the_limit(&r, h).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_that_ends_before_its_process_joins_does_not_hold_the_monitor_open() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        end_hook(&r, "two").await;
        assert_eq!(finished(r.launch("two")).await, Ok(Ended::Joined));
        r.detach("one").await;
        stops_within_the_limit(&r, h).await;
    }

    fn ended(r: &Run, id: &str) -> bool {
        r.s.reg.is_ended(&r.s.key, &sid(id))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_resumed_session_is_not_treated_as_ended() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        end_hook(&r, "two").await;
        // The same id starts again and attaches to the running monitor.
        let (reg, key, p, home) = (
            r.s.reg.clone(),
            r.s.key.clone(),
            r.s.project.clone(),
            r.s.home.clone(),
        );
        let got = tokio::task::spawn_blocking(move || {
            session_start(&reg, &Counting::default(), &key, &p, &home, &sid("two"))
        })
        .await
        .unwrap();
        assert_eq!(got, Started::Joined);
        r.detach("one").await;
        r.clock.advance(GRACE_MS + 5_000);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!h.is_finished(), "the resumed session is live");
        assert!(!ended(&r, "two"));
        r.detach("two").await;
        stops_within_the_limit(&r, h).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stop_keeps_a_young_note_and_removes_an_old_one() {
        let r = run_rig();
        let h = r.launch("one");
        r.up().await;
        end_hook(&r, "old").await;
        end_hook(&r, "young").await;
        let short = monitor_core::plugin::key::short_key(&r.s.key);
        let note = r.sock().with_file_name(format!("{short}.old.ended"));
        let file = std::fs::File::options().write(true).open(note).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_millis(GRACE_MS))
            .unwrap();
        r.detach("one").await;
        stops_within_the_limit(&r, h).await;
        assert!(ended(&r, "young"), "a process for it may still be starting");
        assert!(!ended(&r, "old"));
    }

    /// Records, as each detach arrives, whether its end note is already on disk.
    struct NoteSeen(UnixRegistry, Mutex<Vec<bool>>);
    impl ControlHandler for NoteSeen {
        fn handle(&self, r: Request) -> Reply {
            if let Request::Detach { key, session } = r {
                self.1.lock().unwrap().push(self.0.is_ended(&key, &session));
            }
            Reply::Ok
        }
    }

    #[tokio::test]
    async fn the_note_is_on_disk_before_the_detach_is_sent() {
        let s = site();
        let claim = s.reg.claim(&s.key).unwrap();
        let listener = s.reg.bind(&claim).unwrap();
        let monitor = Arc::new(NoteSeen(s.reg.clone(), Mutex::default()));
        tokio::spawn(listener.serve(monitor.clone()));
        let (reg, key) = (s.reg.clone(), s.key.clone());
        tokio::task::spawn_blocking(move || session_end(&reg, &key, &sid("gone")))
            .await
            .unwrap();
        assert_eq!(*monitor.1.lock().unwrap(), [true]);
    }

    #[tokio::test]
    async fn a_note_that_cannot_be_written_does_not_stop_the_detach() {
        let s = site();
        let (_claim, monitor) = s.serve(Reply::Ok);
        let short = monitor_core::plugin::key::short_key(&s.key);
        let run = s._base.path().join("armature-monitor");
        std::fs::create_dir(run.join(format!("{short}.gone.ended"))).unwrap();
        let (reg, key) = (s.reg.clone(), s.key.clone());
        tokio::task::spawn_blocking(move || session_end(&reg, &key, &sid("gone")))
            .await
            .unwrap();
        assert!(matches!(
            &monitor.1.lock().unwrap()[..],
            [Request::Detach { .. }]
        ));
    }

    #[test]
    fn only_transcript_events_count_as_growth() {
        assert!(is_transcript_growth(&Event::Activity {
            agent: "a".into(),
            ts_ms: 1
        }));
        assert!(is_transcript_growth(&Event::Tool {
            agent: "a".into(),
            name: "Edit".into()
        }));
        assert!(!is_transcript_growth(&Event::Tick { now_ms: 1 }));
        assert!(!is_transcript_growth(&Event::Tasks(Vec::new())));
        assert!(!is_transcript_growth(&Event::Lane(Vec::new())));
    }
}
