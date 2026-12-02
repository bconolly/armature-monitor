//! Traits between the application and the outside world. Each has a real
//! adapter in `adapters/` and a fake in the tests.

use std::io;
use std::path::{Path, PathBuf};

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

/// Finds the newest session of one project. Only that project's directory is
/// ever read, never a sibling's.
pub trait SessionLocator {
    fn newest(&self, project: &Path, claude_home: &Path) -> Option<SessionFiles>;
}

/// Opens a URL in the owner's browser.
pub trait BrowserOpener {
    fn open(&self, url: &str) -> io::Result<()>;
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
