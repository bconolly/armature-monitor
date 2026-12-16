//! Unix adapter for the instance registry: run directory, per-key lock and the
//! control socket.
//!
//! Nothing here prints or logs.
#![allow(dead_code)] // wired into startup by the managed-mode task

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use monitor_core::plugin::control::InstanceKey;
use monitor_core::plugin::key::short_key;

use crate::ports::{ClaimError, InstanceRegistry};

const RUN_DIR_NAME: &str = "armature-monitor";
/// `sockaddr_un.sun_path` is 104 bytes on macOS, including the terminator.
const MAX_SOCKET_PATH: usize = 103;

pub struct UnixRegistry {
    base: PathBuf,
    pub(crate) uid: u32,
}

/// Holds the key's lock file; the lock goes when this is dropped.
pub struct UnixClaim {
    _lock: File,
    sock: PathBuf,
}

/// The bound socket. Dropping it unlinks the socket, so a clean exit leaves none.
pub struct UnixListener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
    pub(crate) uid: u32,
}

impl Drop for UnixListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn unsafe_dir(why: &'static str) -> ClaimError {
    ClaimError::Unsafe(why)
}

fn io_err(e: io::Error) -> ClaimError {
    ClaimError::Io(e.kind())
}

/// The uid this process creates files as, read off a file it just made: the
/// std library has no `getuid`, and a new dependency is not worth one call.
fn current_uid(dir: &Path) -> io::Result<u32> {
    static N: AtomicU32 = AtomicU32::new(0);
    let probe = dir.join(format!(
        ".uid-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)?;
    let uid = f.metadata().map(|m| m.uid());
    drop(f);
    let _ = std::fs::remove_file(&probe);
    uid
}

/// A directory that only this uid can write, reached without a link.
fn check_dir(dir: &Path, uid: u32) -> Result<(), ClaimError> {
    let m = std::fs::symlink_metadata(dir).map_err(io_err)?;
    if m.file_type().is_symlink() {
        return Err(unsafe_dir("run directory is a symlink"));
    }
    if !m.is_dir() {
        return Err(unsafe_dir("run directory is not a directory"));
    }
    if m.uid() != uid {
        return Err(unsafe_dir("run directory has another owner"));
    }
    if m.permissions().mode() & 0o022 != 0 {
        return Err(unsafe_dir("run directory is group or world writable"));
    }
    Ok(())
}

/// Only the owner's own uid may talk to the socket.
fn peer_allowed(peer: u32, own: u32) -> bool {
    peer == own
}

impl UnixRegistry {
    /// `base` is `$TMPDIR`; the run directory is made inside it on first claim.
    pub fn new(base: &Path) -> Result<Self, ClaimError> {
        let uid = current_uid(base).map_err(io_err)?;
        Ok(UnixRegistry {
            base: base.to_owned(),
            uid,
        })
    }

    /// `$TMPDIR`, which must be set and absolute.
    pub fn from_env() -> Result<Self, ClaimError> {
        match std::env::var_os("TMPDIR") {
            Some(v) if Path::new(&v).is_absolute() => Self::new(Path::new(&v)),
            _ => Err(unsafe_dir("TMPDIR is not set to an absolute path")),
        }
    }

    fn run_dir(&self) -> PathBuf {
        self.base.join(RUN_DIR_NAME)
    }

    fn socket_path(&self, key: &InstanceKey) -> Result<PathBuf, ClaimError> {
        let path = self.run_dir().join(format!("{}.sock", short_key(key)));
        if path.as_os_str().len() > MAX_SOCKET_PATH {
            return Err(unsafe_dir("socket path is too long"));
        }
        Ok(path)
    }

    /// Checks `$TMPDIR` and the run directory, making the latter 0700 if absent.
    fn ensure_run_dir(&self) -> Result<PathBuf, ClaimError> {
        check_dir(&self.base, self.uid)?;
        let dir = self.run_dir();
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_err(e)),
        }
        check_dir(&dir, self.uid)?;
        Ok(dir)
    }
}

impl InstanceRegistry for UnixRegistry {
    type Claim = UnixClaim;
    type Listener = UnixListener;
    type Conn = std::os::unix::net::UnixStream;

    fn claim(&self, key: &InstanceKey) -> Result<UnixClaim, ClaimError> {
        let sock = self.socket_path(key)?;
        let dir = self.ensure_run_dir()?;
        let lock_path = dir.join(format!("{}.lock", short_key(key)));
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(io_err)?;
        let m = lock.metadata().map_err(io_err)?;
        if !m.is_file() || m.uid() != self.uid {
            return Err(unsafe_dir("lock file is not ours"));
        }
        match lock.try_lock() {
            Ok(()) => Ok(UnixClaim { _lock: lock, sock }),
            Err(TryLockError::WouldBlock) => Err(ClaimError::Busy),
            Err(TryLockError::Error(e)) => Err(io_err(e)),
        }
    }

    /// Holding the claim is holding the lock, so a socket file found here belongs
    /// to a monitor that is gone and can be replaced. A file that is not a
    /// socket is left alone and the bind fails.
    fn bind(&self, claim: &UnixClaim) -> io::Result<UnixListener> {
        if let Ok(m) = std::fs::symlink_metadata(&claim.sock) {
            if !m.file_type().is_socket() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "not a socket"));
            }
            std::fs::remove_file(&claim.sock)?;
        }
        let inner = tokio::net::UnixListener::bind(&claim.sock)?;
        std::fs::set_permissions(&claim.sock, std::fs::Permissions::from_mode(0o600))?;
        Ok(UnixListener {
            inner,
            path: claim.sock.clone(),
            uid: self.uid,
        })
    }

    fn connect(&self, key: &InstanceKey) -> Option<Self::Conn> {
        let sock = self.socket_path(key).ok()?;
        check_dir(&self.run_dir(), self.uid).ok()?;
        std::os::unix::net::UnixStream::connect(sock).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::plugin::key::instance_key;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn key(n: u32) -> InstanceKey {
        instance_key(&format!("/p/{n}"))
    }

    /// Short, because macOS's own temp paths leave little of the 103 bytes.
    fn base() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("t")
            .tempdir_in("/tmp")
            .unwrap()
    }

    fn run_dir(b: &Path) -> PathBuf {
        b.join("armature-monitor")
    }

    #[test]
    fn a_group_writable_or_linked_run_dir_is_refused() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        std::fs::create_dir(run_dir(b.path())).unwrap();
        std::fs::set_permissions(run_dir(b.path()), std::fs::Permissions::from_mode(0o770))
            .unwrap();
        assert!(matches!(reg.claim(&key(1)), Err(ClaimError::Unsafe(_))));

        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let elsewhere = b.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, run_dir(b.path())).unwrap();
        assert!(matches!(reg.claim(&key(1)), Err(ClaimError::Unsafe(_))));
    }

    #[test]
    fn a_foreign_owned_run_dir_is_refused() {
        let b = base();
        let mut reg = UnixRegistry::new(b.path()).unwrap();
        reg.claim(&key(1)).unwrap();
        reg.uid += 1;
        assert!(matches!(reg.claim(&key(2)), Err(ClaimError::Unsafe(_))));
    }

    #[test]
    fn a_new_run_dir_is_created_private() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let _c = reg.claim(&key(1)).unwrap();
        let m = std::fs::metadata(run_dir(b.path())).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o700);
        assert_eq!(m.uid(), reg.uid);
    }

    #[test]
    fn a_socket_path_over_103_bytes_is_refused() {
        let b = base();
        let deep = b.path().join("d".repeat(90));
        std::fs::create_dir(&deep).unwrap();
        std::fs::set_permissions(&deep, std::fs::Permissions::from_mode(0o700)).unwrap();
        let reg = UnixRegistry::new(&deep).unwrap();
        assert!(matches!(reg.claim(&key(1)), Err(ClaimError::Unsafe(_))));
    }

    #[test]
    fn a_second_claim_on_a_held_key_is_busy_until_released() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let first = reg.claim(&key(1)).unwrap();
        assert!(matches!(reg.claim(&key(1)), Err(ClaimError::Busy)));
        assert!(reg.claim(&key(2)).is_ok(), "another key is independent");
        drop(first);
        assert!(reg.claim(&key(1)).is_ok());
    }

    #[tokio::test]
    async fn a_stale_socket_is_replaced_only_under_the_lock() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let short = monitor_core::plugin::key::short_key(&key(1)).to_owned();
        let sock = run_dir(b.path()).join(format!("{short}.sock"));
        let held = reg.claim(&key(1)).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&sock).unwrap()); // dead owner's file
        let ino = std::fs::symlink_metadata(&sock).unwrap().ino();
        let rival = UnixRegistry::new(b.path()).unwrap();
        assert!(matches!(rival.claim(&key(1)), Err(ClaimError::Busy)));
        assert_eq!(std::fs::symlink_metadata(&sock).unwrap().ino(), ino);
        let live = reg.bind(&held).expect("replaced under the lock");
        assert_ne!(std::fs::symlink_metadata(&sock).unwrap().ino(), ino);
        assert!(reg.connect(&key(1)).is_some());
        drop(live);
        assert!(!sock.exists(), "dropping the listener removes the socket");
    }

    #[tokio::test]
    async fn bind_refuses_to_replace_a_file_that_is_not_a_socket() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let claim = reg.claim(&key(1)).unwrap();
        let short = monitor_core::plugin::key::short_key(&key(1)).to_owned();
        let sock = run_dir(b.path()).join(format!("{short}.sock"));
        std::fs::write(&sock, b"x").unwrap();
        assert!(reg.bind(&claim).is_err());
        assert!(sock.exists());
    }

    #[tokio::test]
    async fn connect_is_none_without_a_monitor() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        assert!(reg.connect(&key(1)).is_none());
        let _claim = reg.claim(&key(1)).unwrap();
        assert!(reg.connect(&key(1)).is_none(), "claimed but not bound");
    }

    #[test]
    fn the_peer_uid_check_is_exact() {
        assert!(peer_allowed(501, 501));
        assert!(!peer_allowed(502, 501));
        assert!(!peer_allowed(0, 501), "root is not special-cased");
    }
}
