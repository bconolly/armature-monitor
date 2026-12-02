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

    impl TranscriptSource for MemSource {
        fn poll(&mut self) -> io::Result<Chunk> {
            Ok(self.queue().pop_front().unwrap_or_default())
        }
    }
}
