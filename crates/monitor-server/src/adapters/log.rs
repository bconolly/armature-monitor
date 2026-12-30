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

/// What of `text` may go on one line of a log: controls, line separators and reordering
/// marks would forge or hide a line.
pub(super) fn visible(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| !invisible(*c))
}

/// One record: local date and time, then the text on one line.
fn record_line(at: &jiff::Zoned, text: &str) -> String {
    let mut line = at.strftime("%d/%m/%Y %H:%M:%S ").to_string();
    let end = line.len() + MAX_TEXT;
    for c in visible(text) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::fs_open::testing::{mkfifo, within};
    use proptest::prelude::*;
    use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt};

    struct Dir {
        dir: tempfile::TempDir,
        uid: u32,
    }

    impl Dir {
        fn new() -> Dir {
            let dir = tempfile::tempdir().unwrap();
            let uid = fs::metadata(dir.path()).unwrap().uid();
            Dir { dir, uid }
        }
        fn current(&self) -> PathBuf {
            self.dir.path().join("k.log")
        }
        fn prev(&self) -> PathBuf {
            self.dir.path().join("k.prev.log")
        }
        fn open(&self) -> Log {
            Log::open(self.current(), self.prev(), self.uid)
        }
    }

    fn text(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    /// What kind of thing is at `path`, and which one.
    fn state(path: &Path) -> Option<(bool, bool, bool, u64)> {
        let m = fs::symlink_metadata(path).ok()?;
        let t = m.file_type();
        Some((t.is_symlink(), t.is_fifo(), t.is_dir(), m.ino()))
    }

    #[test]
    fn the_log_is_private_and_a_link_or_special_file_is_never_opened() {
        let d = Dir::new();
        d.open().record("one");
        d.open().record("two");
        for (path, has) in [(d.current(), " two\n"), (d.prev(), " one\n")] {
            assert!(text(&path).ends_with(has), "{path:?}");
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{path:?}");
        }
        for bad in ["k.log", "k.prev.log"] {
            for kind in ["symlink", "fifo", "directory", "foreign"] {
                refuses(bad, kind);
            }
        }
    }

    /// Puts `kind` at the name `bad` and a file of ours at the other, opens a log, and
    /// checks that neither moved or changed.
    fn refuses(bad: &str, kind: &str) {
        let d = Dir::new();
        let target = d.dir.path().join("target");
        fs::write(&target, "kept").unwrap();
        let other = if bad == "k.log" {
            d.prev()
        } else {
            d.current()
        };
        let bad = d.dir.path().join(bad);
        match kind {
            "symlink" => symlink(&target, &bad).unwrap(),
            "fifo" => mkfifo(&bad),
            "directory" => fs::create_dir(&bad).unwrap(),
            // Ours on disk, but opened as another user would see it.
            _ => fs::write(&bad, "kept").unwrap(),
        }
        fs::write(&other, "older").unwrap();
        let before = (state(&bad), state(&other));
        let uid = d.uid + u32::from(kind == "foreign");
        let (current, prev) = (d.current(), d.prev());
        within(move || Log::open(current, prev, uid).record("marker"));
        assert_eq!((state(&bad), state(&other)), before, "{bad:?} {kind}");
        assert_eq!(text(&target), "kept", "{bad:?} {kind}");
        assert_eq!(text(&other), "older", "{bad:?} {kind}");
        if kind == "foreign" {
            assert_eq!(text(&bad), "kept", "{bad:?}");
        }
    }

    #[test]
    fn a_link_put_in_place_while_running_is_left_alone_at_the_next_rotation() {
        let d = Dir::new();
        let log = d.open();
        let target = d.dir.path().join("target");
        fs::write(&target, "kept").unwrap();
        symlink(&target, d.prev()).unwrap();
        for _ in 0..100 {
            log.record(&"x".repeat(MAX_TEXT));
        }
        assert_eq!(text(&target), "kept");
        assert!(fs::symlink_metadata(d.prev()).unwrap().is_symlink());
        assert!(fs::metadata(d.current()).unwrap().len() <= CAP);
    }

    #[test]
    fn a_closed_log_and_one_that_is_off_record_nothing() {
        let d = Dir::new();
        let log = d.open();
        drop(log.close_on_drop());
        log.record("late");
        Log::off().record("nowhere");
        assert_eq!(text(&d.current()), "");
    }

    #[test]
    fn each_line_written_to_the_tee_reaches_the_stream_and_the_log_once() {
        let d = Dir::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let tee = d.open().tee(seen.clone());
        writeln!(tee.lock().unwrap(), "audit a {}", 1).unwrap();
        assert_eq!(*seen.lock().unwrap(), b"audit a 1\n");
        let log = text(&d.current());
        assert_eq!(log.lines().count(), 1, "{log:?}");
        assert!(log.ends_with(" audit a 1\n"), "{log:?}");
    }

    proptest! {
        #[test]
        fn any_text_becomes_exactly_one_line(
            text in prop_oneof![any::<String>(), "[a\n\r\u{2028}\u{202e}é]{0,2000}"],
            secs in 0i64..4_000_000_000,
        ) {
            let at = jiff::Timestamp::from_second(secs).unwrap().to_zoned(jiff::tz::TimeZone::UTC);
            let line = record_line(&at, &text);
            let body = line.strip_suffix('\n').expect("ends the line");
            prop_assert!(!body.chars().any(invisible), "{:?}", body);
            let stamp = at.strftime("%d/%m/%Y %H:%M:%S ").to_string();
            let rest = body.strip_prefix(&stamp).expect("stamped");
            prop_assert!(rest.len() <= MAX_TEXT);
            let clean: String = text.chars().filter(|c| !invisible(*c)).collect();
            prop_assert!(clean.starts_with(rest));
            prop_assert!(rest.len() == clean.len() || rest.len() + 4 > MAX_TEXT);
        }

        #[test]
        fn any_run_of_lines_keeps_both_files_within_the_cap(
            texts in proptest::collection::vec((any::<char>(), 0usize..1500), 1..150),
        ) {
            let d = Dir::new();
            let log = d.open();
            let mut newest = String::new();
            for (i, (c, n)) in texts.iter().enumerate() {
                newest = format!("{i} {}", std::iter::repeat_n(*c, *n).collect::<String>());
                log.record(&newest);
                for path in [d.current(), d.prev()] {
                    prop_assert!(fs::metadata(&path).map_or(0, |m| m.len()) <= CAP);
                }
            }
            let line = record_line(&jiff::Zoned::now(), &newest);
            let stamp = "dd/mm/yyyy hh:mm:ss ".len();
            prop_assert!(text(&d.current()).ends_with(&line[stamp..]));
        }
    }
}
