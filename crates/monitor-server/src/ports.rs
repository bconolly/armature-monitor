//! Traits between the application and the outside world. Each has a real
//! adapter in `adapters/` and a fake in the tests.

use std::io;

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
