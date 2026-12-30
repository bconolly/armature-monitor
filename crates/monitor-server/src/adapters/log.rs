//! The managed monitor's own log, for when its stderr is null: one private file
//! per project and the run before it, both size limited.
//!
//! Logging never stops the monitor and never says so: a name that is not ours to
//! use, or a failed write, turns the log off.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use monitor_core::redact::invisible;

use super::instance::{create_private, own_file};

/// Neither file grows past this.
const CAP: u64 = 64 * 1024;
/// The most bytes of one record's text.
const MAX_TEXT: usize = 1024;

type Stream = Arc<Mutex<dyn Write + Send>>;

/// One record: local date and time, then the text on one line.
fn record_line(at: &jiff::Zoned, text: &str) -> String {
    let mut line = at.strftime("%d/%m/%Y %H:%M:%S ").to_string();
    let end = line.len() + MAX_TEXT;
    // Controls, line separators and reordering marks would forge or hide a line.
    for c in text.chars().filter(|c| !invisible(*c)) {
        if line.len() + c.len_utf8() > end {
            break;
        }
        line.push(c);
    }
    line.push('\n');
    line
}

#[derive(Default)]
struct Files {
    current: PathBuf,
    prev: PathBuf,
    uid: u32,
    /// The current file and its length; `None` once the log is off.
    open: Option<(File, u64)>,
}

impl Files {
    /// Keeps the current file as the previous one and starts an empty one. A link,
    /// special file or foreign file at either name is left exactly as it is.
    fn rotate(&self) -> Option<(File, u64)> {
        let usable = |path: &Path| match fs::symlink_metadata(path) {
            Ok(_) => own_file(path, self.uid).is_some(),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        };
        if !usable(&self.current) || !usable(&self.prev) {
            return None;
        }
        if own_file(&self.current, self.uid).is_some() {
            fs::rename(&self.current, &self.prev).ok()?;
        }
        Some((create_private(&self.current).ok()?, 0))
    }

    fn append(&mut self, line: &str) {
        let Some((file, len)) = self.open.take() else {
            return;
        };
        let added = line.len() as u64;
        let target = if len + added > CAP {
            self.rotate()
        } else {
            Some((file, len))
        };
        self.open = target.and_then(|(mut file, len)| {
            file.write_all(line.as_bytes()).ok()?;
            Some((file, len + added))
        });
    }
}

/// A handle on the log; every clone writes to the same files.
#[derive(Clone)]
pub struct Log(Arc<Mutex<Files>>);

fn lock(files: &Mutex<Files>) -> MutexGuard<'_, Files> {
    files.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Log {
    /// Starts a new log at `current`. Only the holder of the project's lock may call it.
    pub(super) fn open(current: PathBuf, prev: PathBuf, uid: u32) -> Log {
        let mut files = Files {
            current,
            prev,
            uid,
            open: None,
        };
        files.open = files.rotate();
        Log(Arc::new(Mutex::new(files)))
    }

    /// A log that records nothing.
    pub(super) fn off() -> Log {
        Log(Arc::default())
    }

    pub fn record(&self, text: &str) {
        // Formatted before the lock: a panic here must not find it held.
        let line = record_line(&jiff::Zoned::now(), text);
        lock(&self.0).append(&line);
    }

    /// Closes the log when dropped, so nothing is written once the project's lock is gone.
    pub fn close_on_drop(&self) -> CloseOnDrop {
        CloseOnDrop(self.clone())
    }

    /// Notes where each later panic happened, never its payload, then does what the
    /// process did before.
    pub fn record_panics(&self) {
        let files = Arc::downgrade(&self.0);
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let (Some(files), Some(at)) = (files.upgrade(), info.location()) {
                Log(files).record(&format!("panic at {at}"));
            }
            before(info);
        }));
    }

    /// A stream that writes to `inner` as before and records every line of it.
    pub fn tee(&self, inner: Stream) -> Stream {
        Arc::new(Mutex::new(Tee {
            inner,
            log: self.clone(),
            line: Vec::new(),
        }))
    }
}

pub struct CloseOnDrop(Log);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        lock(&self.0 .0).open = None;
    }
}

struct Tee {
    inner: Stream,
    log: Log,
    /// The line so far: one `writeln!` arrives in several pieces.
    line: Vec<u8>,
}

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Ok(mut inner) = self.inner.lock() {
            let _ = inner.write_all(buf);
        }
        for &byte in buf {
            if byte == b'\n' {
                self.log.record(&String::from_utf8_lossy(&self.line));
                self.line.clear();
            } else if self.line.len() < MAX_TEXT {
                self.line.push(byte);
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut inner) = self.inner.lock() {
            let _ = inner.flush();
        }
        Ok(())
    }
}
