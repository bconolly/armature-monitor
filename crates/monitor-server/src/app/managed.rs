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
    let attach = Request::Attach {
        key: key.clone(),
        session: session.clone(),
    };
    match ask(reg, key, &attach) {
        Answer::Line(l) if l == "err" => {}
        Answer::NoMonitor => {}
        // `ok`, `err full`, or a monitor too busy to answer: leave it be.
        _ => return Started::Joined,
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

/// One short socket write; no reply matters.
pub fn session_end<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
    session: &SessionId,
) {
    let detach = Request::Detach {
        key: key.clone(),
        session: session.clone(),
    };
    ask(reg, key, &detach);
}

/// The status line of the `open` command. Never the code or the URL.
pub fn open_tab<R: InstanceRegistry<Conn = UnixStream>>(
    reg: &R,
    key: &InstanceKey,
) -> &'static str {
    match ask(reg, key, &Request::Open { key: key.clone() }) {
        Answer::Line(l) if l == "ok" => "opened a new tab",
        Answer::Line(l) if l == "err rate" => "wait a second and try again",
        Answer::NoMonitor => "no monitor running",
        _ => "the monitor did not open a tab",
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::launch::Launch;
    use crate::app::state::spawn_state;
    use monitor_core::plugin::instance::{GRACE_MS, IDLE_MS};
    use proptest::prelude::*;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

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
        tempfile::Builder::new()
            .prefix("m")
            .tempdir_in("/tmp")
            .unwrap()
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

}
