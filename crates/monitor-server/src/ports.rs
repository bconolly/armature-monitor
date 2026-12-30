//! Traits between the application and the outside world. Each has a real
//! adapter in `adapters/` and a fake in the tests.

use monitor_core::plugin::SessionId;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Source of random bytes; the real one is the OS RNG, tests use a fixed one.
pub trait Entropy {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct EntropyError;

/// Wall clock. The only source of `Tick`: no hook payload or transcript line
/// can move the state's clock.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
    /// Milliseconds since an arbitrary start that never go backwards, even when the wall clock
    /// is set back. Nonce expiry takes the longer of this and `now_ms`, so setting the wall
    /// clock back cannot extend a nonce, and neither can sleep, which this may not count.
    fn monotonic_ms(&self) -> u64;
    /// Today in the machine's local time zone, for the approval marker. `None` when the local
    /// date cannot be read or is outside `dd/mm/yyyy`.
    fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate>;
}

/// Most bytes one `poll` may return.
pub const MAX_POLL_BYTES: usize = 1024 * 1024;

/// New bytes of one transcript file since the last poll.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Chunk {
    pub bytes: Vec<u8>,
    /// The file was truncated or replaced; `bytes` start at its new beginning
    /// and any half-read line from before is stale.
    pub rotated: bool,
}

/// One transcript file, read forward from a remembered offset.
pub trait TranscriptSource: Send {
    /// At most [`MAX_POLL_BYTES`]. A missing file is an empty chunk, not an error.
    fn poll(&mut self) -> io::Result<Chunk>;
}

/// One subagent's transcript and the meta file that names its role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentFiles {
    pub agent_id: String,
    pub transcript: PathBuf,
    pub meta: PathBuf,
}

/// The files of one session: the main transcript and each subagent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFiles {
    pub main: PathBuf,
    pub subagents: Vec<SubagentFiles>,
}

/// Finds the sessions of one project. Only that project's directories are
/// ever read, never a sibling's.
pub trait SessionLocator {
    /// The newest session filed under any of `projects`, the paths naming one project.
    fn newest(&self, projects: &[PathBuf], claude_home: &Path) -> Option<SessionFiles>;
    /// The session named `pin` filed under any of `projects`, and no other, however new.
    fn pinned(
        &self,
        projects: &[PathBuf],
        claude_home: &Path,
        pin: &SessionId,
    ) -> Option<SessionFiles>;
    /// The files now of the session whose main transcript is `main`, as `newest` gave it.
    fn files(&self, main: &Path) -> Option<SessionFiles>;
}

/// Opens a URL in the owner's browser.
pub trait BrowserOpener {
    fn open(&self, url: &str) -> io::Result<()>;
}

/// Starts the managed monitor in a process that outlives the caller.
pub trait Spawner {
    fn spawn_detached(&self, args: &[std::ffi::OsString]) -> io::Result<()>;
}

/// The fixed replies on the control socket. A closed set of static lines, so no
/// reply can carry a launch code, a token or a URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Err,
    /// `open` came again inside the rate-limit window.
    Rate,
    /// A further distinct session was refused: the attached set is full.
    Full,
}

impl Reply {
    pub fn line(self) -> &'static str {
        match self {
            Reply::Ok => "ok",
            Reply::Err => "err",
            Reply::Rate => "err rate",
            Reply::Full => "err full",
        }
    }
}

/// What the control socket serves. It only ever sees a parsed request.
pub trait ControlHandler: Send + Sync {
    fn handle(&self, request: monitor_core::plugin::control::Request) -> Reply;
}

/// Why a claim failed.
#[derive(Debug, PartialEq, Eq)]
pub enum ClaimError {
    /// The key is already served by a live monitor.
    Busy,
    /// The run directory or socket path is not safe to use.
    Unsafe(&'static str),
    Io(io::ErrorKind),
}

/// The note that a session has ended, for a monitor that was not listening when the
/// detach was sent. Best effort: nothing here fails, blocks or prints, so a hook never
/// depends on it.
pub trait EndedMarks: Send + Sync {
    fn mark_ended(&self, key: &monitor_core::plugin::control::InstanceKey, session: &SessionId);
    /// A resumed session is not ended.
    fn clear_ended(&self, key: &monitor_core::plugin::control::InstanceKey, session: &SessionId);
    fn is_ended(
        &self,
        key: &monitor_core::plugin::control::InstanceKey,
        session: &SessionId,
    ) -> bool;
}

/// One monitor per instance key: claim the key, bind its socket, or connect to
/// the monitor that holds it.
pub trait InstanceRegistry: EndedMarks {
    /// Proof of holding the key; releases it on drop.
    type Claim;
    type Listener;
    type Conn;
    fn claim(
        &self,
        key: &monitor_core::plugin::control::InstanceKey,
    ) -> Result<Self::Claim, ClaimError>;
    fn bind(&self, claim: &Self::Claim) -> io::Result<Self::Listener>;
    fn connect(&self, key: &monitor_core::plugin::control::InstanceKey) -> Option<Self::Conn>;
    /// Removes this key's ended notes that are `min_age` old or older. The claim proves no
    /// other monitor is reading them. Younger ones stay: a process for that session may
    /// still be starting.
    fn sweep_ended(&self, claim: &Self::Claim, min_age: std::time::Duration);
}

/// The text of the two planning files; `None` when a file is absent or
/// unreadable (missing, a link, not a regular file, or over the byte cap).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PlanText {
    pub plan: Option<String>,
    pub progress: Option<String>,
}

/// Watches `docs/plan/plan.md` and `progress.md`. A source says that something
/// changed; it never parses, so a hostile file cannot reach the parser except
/// through a capped `read`.
pub trait PlanSource: Send {
    /// True when either file may have changed since the last call, and on the
    /// first call.
    fn changed(&mut self) -> bool;
    fn read(&mut self) -> PlanText;
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    /// A transcript the test appends to; each `poll` returns what was pushed since.
    #[derive(Clone, Default)]
    pub struct MemSource(Arc<Mutex<VecDeque<Chunk>>>);

    impl MemSource {
        pub fn push(&self, bytes: &[u8]) {
            self.queue().push_back(Chunk {
                bytes: bytes.to_vec(),
                rotated: false,
            });
        }

        pub fn rotate(&self, bytes: &[u8]) {
            self.queue().push_back(Chunk {
                bytes: bytes.to_vec(),
                rotated: true,
            });
        }

        fn queue(&self) -> std::sync::MutexGuard<'_, VecDeque<Chunk>> {
            self.0.lock().unwrap()
        }
    }

    /// A pair of planning files the test edits; `changed` reports each edit once.
    #[derive(Clone)]
    pub struct MemPlan(Arc<Mutex<(PlanText, bool, usize)>>);

    impl Default for MemPlan {
        fn default() -> Self {
            Self(Arc::new(Mutex::new((PlanText::default(), true, 0))))
        }
    }

    impl MemPlan {
        pub fn set(&self, plan: Option<&str>, progress: Option<&str>) {
            let mut g = self.0.lock().unwrap();
            g.0 = PlanText {
                plan: plan.map(Into::into),
                progress: progress.map(Into::into),
            };
            g.1 = true;
        }

        /// How many times `read` was called.
        pub fn reads(&self) -> usize {
            self.0.lock().unwrap().2
        }
    }

    impl PlanSource for MemPlan {
        fn changed(&mut self) -> bool {
            std::mem::take(&mut self.0.lock().unwrap().1)
        }

        fn read(&mut self) -> PlanText {
            let mut g = self.0.lock().unwrap();
            g.2 += 1;
            g.0.clone()
        }
    }

    impl TranscriptSource for MemSource {
        fn poll(&mut self) -> io::Result<Chunk> {
            Ok(self.queue().pop_front().unwrap_or_default())
        }
    }
}

/// The only documents the monitor lists, reads or writes.
pub const DOC_NAMES: [&str; 5] = [
    "plan.md",
    "intent.md",
    "ux.md",
    "architecture.md",
    "security.md",
];

/// Exact match against the five names, so no path separator, dot segment or
/// case variant can pass.
pub fn is_allowed_doc_name(name: &str) -> bool {
    DOC_NAMES.contains(&name)
}

/// One document's exact bytes and their git blob hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub bytes: Vec<u8>,
    pub hash: monitor_core::gate::BlobHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// Not one of the five names.
    NameNotAllowed,
    /// The document does not exist.
    Missing,
    /// A link, a non-regular file, a file with other hard links, or a
    /// directory that resolves outside the project.
    Unsafe,
    TooLarge,
    /// `base` was not the current hash; nothing was written.
    Conflict {
        current: monitor_core::gate::BlobHash,
    },
    Io(io::ErrorKind),
}

/// A record of one write. Names and short hashes only, never content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLine(pub String);

pub trait AuditLog: Send + Sync {
    fn record(&self, line: AuditLine);
}

// `present` is for the gate display, which is not built yet.
#[allow(dead_code)]
/// Storage for the plan documents and the approval marker. The methods block
/// on disk IO, so async callers run them on a blocking thread.
pub trait PlanStore: Send + Sync {
    /// There is a plan directory behind this store.
    fn ready(&self) -> bool {
        true
    }
    /// `plan.md` exists as a safe regular file.
    fn present(&self) -> bool;
    /// The allow-listed names that exist, in allow-list order.
    fn list(&self) -> Vec<&'static str>;
    fn read(&self, name: &str) -> Result<Doc, StoreError>;
    /// Writes `bytes` and returns their hash only if `base` equals the hash of
    /// the bytes on disk now.
    fn compare_and_write(
        &self,
        name: &str,
        bytes: &[u8],
        base: &monitor_core::gate::BlobHash,
    ) -> Result<monitor_core::gate::BlobHash, StoreError>;
    /// Raw marker bytes, `None` when there is no marker.
    fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError>;
    fn write_marker(&self, marker: &monitor_core::gate::Marker) -> Result<(), StoreError>;
}

/// What the gate display needs from the plan directory: reads only.
pub trait GateSource: Send + Sync {
    fn plan_doc(&self) -> Result<Doc, StoreError>;
    fn marker_bytes(&self) -> Result<Option<Vec<u8>>, StoreError>;
}

impl<S: PlanStore + ?Sized> GateSource for S {
    fn plan_doc(&self) -> Result<Doc, StoreError> {
        self.read("plan.md")
    }
    fn marker_bytes(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.read_marker()
    }
}

/// A store narrowed to `GateSource`, for a holder that must not be able to write.
#[derive(Clone)]
pub struct ReadOnlyGate(Arc<dyn PlanStore>);

impl ReadOnlyGate {
    pub fn new(store: Arc<dyn PlanStore>) -> Self {
        Self(store)
    }
}

impl GateSource for ReadOnlyGate {
    fn plan_doc(&self) -> Result<Doc, StoreError> {
        self.0.plan_doc()
    }
    fn marker_bytes(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.marker_bytes()
    }
}
