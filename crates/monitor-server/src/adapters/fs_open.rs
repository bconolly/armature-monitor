//! The one way the monitor opens a file it did not create: a link is not
//! followed, a FIFO cannot block, and the type is judged on the open handle, so
//! nothing swapped in after an earlier check is read.
//!
//! Only the last path component is covered. Which directories are trusted is in
//! docs/dev/transcript-shape.md, "Directory trust".

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

// std does not export these two flags, and their values differ by platform
// (taken from the libc crate). Another target must fail to build rather than
// open with the wrong bits.
#[cfg(target_os = "macos")]
mod flag {
    pub const NONBLOCK: i32 = 0x4;
    pub const NOFOLLOW: i32 = 0x100;
}
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod flag {
    pub const NONBLOCK: i32 = 0x800;
    pub const NOFOLLOW: i32 = 0x20000;
}
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
mod flag {
    pub const NONBLOCK: i32 = 0x800;
    pub const NOFOLLOW: i32 = 0x8000;
}
#[cfg(not(any(
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
compile_error!("add the O_NONBLOCK and O_NOFOLLOW values for this target");

/// The handle and its metadata when `path` is a regular file, `None` when it is
/// a link, directory, FIFO or other special file. A missing path is `NotFound`.
pub fn open_regular(path: &Path) -> io::Result<Option<(File, Metadata)>> {
    open_kind(path, Metadata::is_file)
}

/// As [`open_regular`], for a directory: `None` when `path` is a link or not one.
pub fn open_dir(path: &Path) -> io::Result<Option<(File, Metadata)>> {
    open_kind(path, Metadata::is_dir)
}

fn open_kind(path: &Path, want: fn(&Metadata) -> bool) -> io::Result<Option<(File, Metadata)>> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(flag::NOFOLLOW | flag::NONBLOCK)
        .open(path);
    match opened {
        Ok(f) => {
            let m = f.metadata()?;
            Ok(want(&m).then_some((f, m)))
        }
        // A link or a socket fails the open itself, with codes that differ by
        // platform, so the path is looked at to tell that from a real error.
        Err(e) => match fs::symlink_metadata(path) {
            Ok(m) if !want(&m) => Ok(None),
            _ => Err(e),
        },
    }
}

/// The whole of a regular file of at most `max` bytes, else `None`. The read is
/// bounded too, so a file that grows after the size check is refused, not cut.
pub fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    let (file, meta) = open_regular(path).ok()??;
    if meta.len() > max {
        return None;
    }
    let mut buf = Vec::new();
    file.take(max + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= max).then_some(buf)
}

/// File-kind fixtures shared by the tests of every reader.
#[cfg(test)]
pub(crate) mod testing {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    pub fn mkfifo(path: &Path) {
        let made = Command::new("mkfifo").arg(path).status().unwrap();
        assert!(made.success());
    }

    /// Runs `f` on its own thread, so a blocked open fails the test instead of hanging it.
    pub fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(Duration::from_secs(20))
            .expect("the read blocked or panicked")
    }

    /// Puts a symlink, a FIFO, a directory and then a regular file at `path`.
    /// `read` renders whatever the reader got; only the regular file may give
    /// `good`, and the link target's `secret` must never appear.
    pub fn only_a_regular_file_is_read(
        path: &Path,
        good: &str,
        read: impl FnMut() -> String + Send + 'static,
    ) {
        let target = path.with_file_name("target");
        fs::write(&target, good.replace("good", "secret")).unwrap();
        let read = Arc::new(std::sync::Mutex::new(read));
        let run = || {
            let read = read.clone();
            within(move || (read.lock().unwrap())())
        };
        for kind in ["symlink", "fifo", "directory"] {
            match kind {
                "symlink" => symlink(&target, path).unwrap(),
                "fifo" => mkfifo(path),
                _ => fs::create_dir(path).unwrap(),
            }
            let got = run();
            assert!(
                !got.contains("secret") && !got.contains("good"),
                "{kind}: {got}"
            );
            if kind == "directory" {
                fs::remove_dir(path).unwrap();
            } else {
                fs::remove_file(path).unwrap();
            }
        }
        fs::write(path, good).unwrap();
        let got = run();
        assert!(got.contains("good"), "regular: {got}");
    }

    /// Reads while another thread keeps replacing `path` with a regular file, a
    /// FIFO and a link, which is the race a check before the open cannot close.
    pub fn a_swap_never_blocks_or_follows(
        path: &Path,
        good: &str,
        mut read: impl FnMut() -> String + Send + 'static,
    ) {
        let target = path.with_file_name("target");
        let fifo = path.with_file_name("fifo");
        let next = path.with_file_name("next");
        fs::write(&target, good.replace("good", "secret")).unwrap();
        mkfifo(&fifo);
        fs::write(path, good).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let swapper = {
            let (stop, path, good) = (stop.clone(), path.to_path_buf(), good.to_string());
            std::thread::spawn(move || {
                for turn in 0.. {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    match turn % 4 {
                        0 => fs::hard_link(&fifo, &next).unwrap(),
                        2 => symlink(&target, &next).unwrap(),
                        _ => fs::write(&next, &good).unwrap(),
                    }
                    fs::rename(&next, &path).unwrap();
                }
            })
        };
        let (secrets, goods) = within(move || {
            let (mut secrets, mut goods) = (0, 0);
            for _ in 0..20_000 {
                let got = read();
                secrets += usize::from(got.contains("secret"));
                goods += usize::from(got.contains("good"));
            }
            (secrets, goods)
        });
        stop.store(true, Ordering::Relaxed);
        swapper.join().unwrap();
        assert_eq!(secrets, 0, "a link was followed");
        assert!(goods > 0, "the regular file was never read");
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{mkfifo, within};
    use super::*;
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    /// `Ok(true)` when the path opened as a regular file.
    fn opened(path: PathBuf) -> Result<bool, ErrorKind> {
        within(move || {
            open_regular(&path)
                .map(|o| o.is_some())
                .map_err(|e| e.kind())
        })
    }

    #[test]
    fn a_regular_file_opens_with_its_own_metadata() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("f");
        fs::write(&p, b"abc").unwrap();
        let (mut f, m) = open_regular(&p).unwrap().unwrap();
        assert_eq!(m.len(), 3);
        let mut text = String::new();
        f.read_to_string(&mut text).unwrap();
        assert_eq!(text, "abc");
    }

    #[test]
    fn a_symlink_to_a_file_a_directory_or_nothing_does_not_open() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("f"), b"abc").unwrap();
        for (name, to) in [("file", "f"), ("dir", "."), ("dangling", "gone")] {
            symlink(t.path().join(to), t.path().join(name)).unwrap();
            assert_eq!(opened(t.path().join(name)), Ok(false), "{name}");
        }
    }

    #[test]
    fn a_fifo_with_no_writer_returns_at_once_and_does_not_open() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p");
        mkfifo(&p);
        assert_eq!(opened(p), Ok(false));
    }

    #[test]
    fn a_directory_does_not_open_and_a_missing_path_is_not_found() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(opened(t.path().to_path_buf()), Ok(false));
        assert_eq!(opened(t.path().join("gone")), Err(ErrorKind::NotFound));
    }

    #[test]
    fn open_dir_opens_a_directory_and_never_a_link_file_or_fifo() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("d")).unwrap();
        fs::write(t.path().join("f"), b"abc").unwrap();
        symlink(t.path().join("d"), t.path().join("l")).unwrap();
        mkfifo(&t.path().join("p"));
        for (name, want) in [("d", true), ("f", false), ("l", false), ("p", false)] {
            let path = t.path().join(name);
            let got = within(move || open_dir(&path).map(|o| o.is_some()).map_err(|e| e.kind()));
            assert_eq!(got, Ok(want), "{name}");
        }
    }

    #[test]
    fn read_capped_refuses_a_file_over_the_cap_instead_of_cutting_it() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("f");
        fs::write(&p, b"abcd").unwrap();
        assert_eq!(read_capped(&p, 4), Some(b"abcd".to_vec()));
        assert_eq!(read_capped(&p, 3), None);
        assert_eq!(read_capped(&t.path().join("gone"), 3), None);
    }
}
