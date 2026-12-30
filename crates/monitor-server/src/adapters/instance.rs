//! Unix adapter for the instance registry: run directory, per-key lock, the
//! control socket and the notes of ended sessions.
//!
//! The socket is the one door into a running monitor, so every limit sits
//! here: owner-only directory, one lock per key, same-uid peers, four
//! connections, a 2 s read and 257 bytes read before anything is parsed.
//! Nothing here prints.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use monitor_core::plugin::control::{self, InstanceKey, MAX_REQUEST_BYTES};
use monitor_core::plugin::key::short_key;
use monitor_core::plugin::SessionId;
use tokio::net::UnixStream;
use tokio::sync::Semaphore;

use super::log::Log;
use crate::ports::{ClaimError, ControlHandler, EndedMarks, InstanceRegistry, Reply};

const RUN_DIR_NAME: &str = "armature-monitor";
const ENDED_SUFFIX: &str = ".ended";
/// `sockaddr_un.sun_path` is 104 bytes on macOS, including the terminator.
const MAX_SOCKET_PATH: usize = 103;
const MAX_CONNECTIONS: usize = 4;
const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// One byte over the cap, so an oversize line is seen as oversize by `parse`.
const READ_CAP: usize = MAX_REQUEST_BYTES + 1;

#[derive(Clone)]
pub struct UnixRegistry {
    base: PathBuf,
    pub(crate) uid: u32,
}

/// Holds the key's lock file; the lock goes when this is dropped.
pub struct UnixClaim {
    _lock: File,
    sock: PathBuf,
    short: String,
}

/// The bound socket. Dropping it unlinks the socket, so a clean exit leaves none.
pub struct UnixListener {
    inner: tokio::net::UnixListener,
    path: PathBuf,
    pub(crate) uid: u32,
    /// A duplicate of the claim's lock descriptor. Both share one `flock`, which
    /// is held until the last copy closes, so the unlink in `drop` always runs
    /// while the key is still ours, whichever of the two is dropped first.
    _lock: File,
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
    let f = create_private(&probe)?;
    let uid = f.metadata().map(|m| m.uid());
    drop(f);
    let _ = std::fs::remove_file(&probe);
    uid
}

/// A new 0600 file. Anything already at the name, a link included, is refused.
pub(super) fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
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

/// A regular file of `uid`, looked at without following a link.
pub(super) fn own_file(path: &Path, uid: u32) -> Option<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(path).ok()?;
    (m.is_file() && m.uid() == uid).then_some(m)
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

    /// The marker's path, built only from the key and a parsed id, when the run directory
    /// is safe to use.
    fn ended_path(&self, key: &InstanceKey, session: &SessionId) -> Option<PathBuf> {
        let dir = self.run_dir();
        check_dir(&dir, self.uid).ok()?;
        let name = format!("{}.{}{ENDED_SUFFIX}", short_key(key), session.as_str());
        Some(dir.join(name))
    }

    /// The project's log. It asks for the claim, so only the holder of the lock opens it.
    pub fn open_log(&self, claim: &UnixClaim) -> Log {
        let dir = self.run_dir();
        if check_dir(&dir, self.uid).is_err() {
            return Log::off();
        }
        let file = |suffix: &str| dir.join(format!("{}.{suffix}", claim.short));
        Log::open(file("log"), file("prev.log"), self.uid)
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

impl EndedMarks for UnixRegistry {
    fn mark_ended(&self, key: &InstanceKey, session: &SessionId) {
        // The session may end before any monitor process has made the directory.
        if self.ensure_run_dir().is_err() {
            return;
        }
        let Some(path) = self.ended_path(key, session) else {
            return;
        };
        // Written anew, so its age counts from this end.
        if own_file(&path, self.uid).is_some() {
            let _ = std::fs::remove_file(&path);
        }
        let _ = create_private(&path);
    }

    fn clear_ended(&self, key: &InstanceKey, session: &SessionId) {
        if let Some(path) = self.ended_path(key, session) {
            if own_file(&path, self.uid).is_some() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn is_ended(&self, key: &InstanceKey, session: &SessionId) -> bool {
        let path = self.ended_path(key, session);
        path.is_some_and(|p| own_file(&p, self.uid).is_some())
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
            Ok(()) => Ok(UnixClaim {
                _lock: lock,
                sock,
                short: short_key(key).to_owned(),
            }),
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
        let lock = claim._lock.try_clone()?;
        let inner = tokio::net::UnixListener::bind(&claim.sock)?;
        std::fs::set_permissions(&claim.sock, std::fs::Permissions::from_mode(0o600))?;
        Ok(UnixListener {
            inner,
            path: claim.sock.clone(),
            uid: self.uid,
            _lock: lock,
        })
    }

    fn connect(&self, key: &InstanceKey) -> Option<Self::Conn> {
        let sock = self.socket_path(key).ok()?;
        check_dir(&self.run_dir(), self.uid).ok()?;
        std::os::unix::net::UnixStream::connect(sock).ok()
    }

    fn sweep_ended(&self, claim: &UnixClaim, min_age: Duration) {
        let dir = self.run_dir();
        if check_dir(&dir, self.uid).is_err() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let prefix = format!("{}.", claim.short);
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let id = name
                .to_str()
                .and_then(|n| n.strip_prefix(&prefix)?.strip_suffix(ENDED_SUFFIX))
                .and_then(SessionId::parse);
            if id.is_none() {
                continue;
            }
            // A time in the future counts as young.
            let old = own_file(&entry.path(), self.uid)
                .and_then(|m| now.duration_since(m.modified().ok()?).ok())
                .is_some_and(|age| age >= min_age);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Where request bytes come from; a seam so a test can count what is read.
trait Source {
    async fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}

impl Source for UnixStream {
    async fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.readable().await?;
            match self.try_read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                other => return other,
            }
        }
    }
}

/// One request line: reads into a buffer of [`READ_CAP`] bytes, so no more than
/// that is ever taken from the peer, and stops at the first newline.
async fn read_request(src: &mut impl Source) -> io::Result<Vec<u8>> {
    let mut buf = [0u8; READ_CAP];
    let mut len = 0;
    while len < READ_CAP {
        let n = src.read_some(&mut buf[len..]).await?;
        if n == 0 {
            break;
        }
        let start = len;
        len += n;
        if let Some(i) = buf[start..len].iter().position(|b| *b == b'\n') {
            len = start + i + 1;
            break;
        }
    }
    Ok(buf[..len].to_vec())
}

async fn write_reply(stream: &UnixStream, reply: Reply) {
    let line = format!("{}\n", reply.line());
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        if stream.writable().await.is_err() {
            return;
        }
        match stream.try_write(rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return,
        }
    }
}

async fn handle_conn(mut stream: UnixStream, uid: u32, handler: Arc<dyn ControlHandler>) {
    match stream.peer_cred() {
        Ok(c) if peer_allowed(c.uid(), uid) => {}
        _ => return,
    }
    let Ok(Ok(bytes)) = tokio::time::timeout(READ_TIMEOUT, read_request(&mut stream)).await else {
        return;
    };
    let reply = match control::parse(&bytes) {
        Ok(request) => handler.handle(request),
        Err(_) => Reply::Err,
    };
    write_reply(&stream, reply).await;
}

impl UnixListener {
    /// Accepts until the future is dropped. A fifth simultaneous connection is
    /// closed unanswered; each connection serves one request.
    pub async fn serve(self, handler: Arc<dyn ControlHandler>) {
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            let Ok((stream, _)) = self.inner.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let (handler, uid) = (handler.clone(), self.uid);
            tokio::spawn(async move {
                handle_conn(stream, uid, handler).await;
                drop(permit);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::Reply;
    use monitor_core::plugin::control::Request;
    use monitor_core::plugin::key::instance_key;
    use std::io::{Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    fn key(n: u32) -> InstanceKey {
        instance_key(&format!("/p/{n}"))
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Request>>);
    impl ControlHandler for Recorder {
        fn handle(&self, r: Request) -> Reply {
            self.0.lock().unwrap().push(r);
            Reply::Ok
        }
    }
    impl Recorder {
        fn count(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    /// Short, because a socket path may not pass 103 bytes.
    fn base() -> tempfile::TempDir {
        crate::short_dir::short_folder("t")
    }

    fn run_dir(b: &Path) -> PathBuf {
        b.join("armature-monitor")
    }

    /// A claimed, bound and serving monitor for key 1.
    struct Served {
        _base: tempfile::TempDir,
        _claim: UnixClaim,
        reg: UnixRegistry,
        rec: Arc<Recorder>,
    }

    async fn serve_with(uid_shift: u32) -> Served {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let claim = reg.claim(&key(1)).unwrap();
        let mut l = reg.bind(&claim).unwrap();
        l.uid += uid_shift;
        let rec = Arc::new(Recorder::default());
        tokio::spawn(l.serve(rec.clone()));
        Served {
            _base: b,
            _claim: claim,
            reg,
            rec,
        }
    }

    /// One connection: send `bytes`, return what comes back until the server closes.
    async fn ask(reg: &UnixRegistry, bytes: Vec<u8>) -> String {
        let mut conn = reg.connect(&key(1)).expect("connect");
        tokio::task::spawn_blocking(move || {
            // macOS refuses the option once the server has already hung up; the read then ends at once.
            let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = conn.write_all(&bytes);
            let mut out = String::new();
            let _ = conn.read_to_string(&mut out);
            out
        })
        .await
        .unwrap()
    }

    fn ping() -> Vec<u8> {
        format!("ping {}\n", key(1).as_str()).into_bytes()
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
    async fn the_listener_keeps_the_lock_so_its_unlink_never_runs_unclaimed() {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        let short = monitor_core::plugin::key::short_key(&key(1)).to_owned();
        let sock = run_dir(b.path()).join(format!("{short}.sock"));
        let claim = reg.claim(&key(1)).unwrap();
        let listener = reg.bind(&claim).unwrap();
        drop(claim);
        assert!(matches!(reg.claim(&key(1)), Err(ClaimError::Busy)));
        assert!(sock.exists());
        drop(listener);
        assert!(!sock.exists(), "the socket goes with the listener");
        assert!(reg.claim(&key(1)).is_ok(), "and then the key is free");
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
        // A second link keeps the old inode allocated, so the new socket file cannot
        // be handed the same number when bind unlinks the stale one (Linux reuses it).
        let keep = b.path().join("stale-socket-link");
        std::fs::hard_link(&sock, &keep).unwrap();
        let rival = UnixRegistry::new(b.path()).unwrap();
        assert!(matches!(rival.claim(&key(1)), Err(ClaimError::Busy)));
        assert_eq!(std::fs::symlink_metadata(&sock).unwrap().ino(), ino);
        let live = reg.bind(&held).expect("replaced under the lock");
        assert_ne!(std::fs::symlink_metadata(&sock).unwrap().ino(), ino);
        assert!(reg.connect(&key(1)).is_some());
        drop(live);
        assert!(!sock.exists(), "dropping the listener removes the socket");
        assert_eq!(std::fs::symlink_metadata(&keep).unwrap().ino(), ino);
        std::fs::remove_file(&keep).unwrap();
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

    #[tokio::test]
    async fn a_valid_request_gets_one_fixed_reply() {
        let s = serve_with(0).await;
        assert_eq!(ask(&s.reg, ping()).await, "ok\n");
        assert_eq!(s.rec.count(), 1);
    }

    #[tokio::test]
    async fn a_foreign_peer_uid_is_refused() {
        let s = serve_with(1).await;
        assert_eq!(ask(&s.reg, ping()).await, "");
        assert_eq!(s.rec.count(), 0);
    }

    #[test]
    fn the_peer_uid_check_is_exact() {
        assert!(peer_allowed(501, 501));
        assert!(!peer_allowed(502, 501));
        assert!(!peer_allowed(0, 501), "root is not special-cased");
    }

    #[tokio::test]
    async fn an_oversize_request_is_refused() {
        let s = serve_with(0).await;
        assert_eq!(ask(&s.reg, vec![b'a'; 5000]).await, "err\n");
        let mut long = ping();
        long.splice(0..0, vec![b'x'; 300]);
        assert_eq!(ask(&s.reg, long).await, "err\n");
        assert_eq!(s.rec.count(), 0);
    }

    struct Counting {
        offered: usize,
        total: usize,
    }
    impl Source for Counting {
        async fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.offered = self.offered.max(buf.len());
            buf.fill(b'a');
            self.total += buf.len();
            Ok(buf.len())
        }
    }

    #[tokio::test]
    async fn the_request_read_never_goes_past_the_cap() {
        let mut src = Counting {
            offered: 0,
            total: 0,
        };
        let got = read_request(&mut src).await.unwrap();
        assert_eq!(got.len(), 257);
        assert_eq!(src.total, 257, "no byte read beyond the cap");
        assert!(src.offered <= 257);
    }

    #[tokio::test]
    async fn only_the_four_verbs_reach_the_service() {
        let s = serve_with(0).await;
        let k = key(1);
        for bad in [
            format!("quit {}\n", k.as_str()),
            format!("PING {}\n", k.as_str()),
            "ping\n".to_owned(),
            format!("ping {} extra\n", k.as_str()),
            format!("attach {}\n", k.as_str()),
            format!("open {} \n", k.as_str()),
            "shutdown\n".to_owned(),
            "\n".to_owned(),
        ] {
            assert_eq!(
                ask(&s.reg, bad.clone().into_bytes()).await,
                "err\n",
                "{bad:?}"
            );
        }
        assert_eq!(s.rec.count(), 0);
        for good in [
            format!("ping {}\n", k.as_str()),
            format!("attach {} s-1\n", k.as_str()),
            format!("detach {} s-1\n", k.as_str()),
            format!("open {}\n", k.as_str()),
        ] {
            assert_eq!(ask(&s.reg, good.into_bytes()).await, "ok\n");
        }
        assert_eq!(s.rec.count(), 4);
    }

    #[tokio::test]
    async fn a_slow_client_is_dropped_after_the_timeout() {
        let s = serve_with(0).await;
        let mut conn = s.reg.connect(&key(1)).unwrap();
        // Half a request and then nothing; the client's own timeout is longer
        // than the server's, so an EOF here is the server hanging up.
        let (res, took) = tokio::task::spawn_blocking(move || {
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            conn.write_all(b"ping 0123").unwrap();
            let t = std::time::Instant::now();
            let mut out = String::new();
            (conn.read_to_string(&mut out).map(|_| out), t.elapsed())
        })
        .await
        .unwrap();
        assert_eq!(res.unwrap(), "");
        assert!(took >= Duration::from_millis(1900), "{took:?}");
        assert!(took < Duration::from_secs(4), "{took:?}");
        assert_eq!(s.rec.count(), 0);
    }

    #[tokio::test]
    async fn a_fifth_concurrent_connection_is_dropped() {
        let s = serve_with(0).await;
        let idle: Vec<_> = (0..4).map(|_| s.reg.connect(&key(1)).unwrap()).collect();
        // Long enough for a loaded machine to accept all four, short of the 2 s read timeout.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(ask(&s.reg, ping()).await, "");
        drop(idle);
        assert_eq!(s.rec.count(), 0);
    }

    fn session(s: &str) -> SessionId {
        SessionId::parse(s).unwrap()
    }

    fn marker(b: &Path, k: u32, s: &str) -> PathBuf {
        run_dir(b).join(format!("{}.{s}.ended", short_key(&key(k))))
    }

    fn backdate(path: &Path, age: Duration) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - age).unwrap();
    }

    fn marks_rig() -> (tempfile::TempDir, UnixRegistry) {
        let b = base();
        let reg = UnixRegistry::new(b.path()).unwrap();
        (b, reg)
    }

    #[test]
    fn a_mark_is_an_empty_private_file_until_cleared() {
        let (b, reg) = marks_rig();
        let (k, s) = (key(1), session("s-1"));
        assert!(!reg.is_ended(&k, &s));
        reg.clear_ended(&k, &s);
        reg.mark_ended(&k, &s);
        let m = std::fs::symlink_metadata(marker(b.path(), 1, "s-1")).unwrap();
        assert!(m.is_file() && m.len() == 0);
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        assert!(reg.is_ended(&k, &s));
        assert!(!reg.is_ended(&key(2), &s) && !reg.is_ended(&k, &session("s-2")));
        reg.clear_ended(&k, &s);
        assert!(!reg.is_ended(&k, &s));
    }

    #[test]
    fn marking_again_renews_the_age() {
        let (b, reg) = marks_rig();
        reg.mark_ended(&key(1), &session("s"));
        backdate(&marker(b.path(), 1, "s"), Duration::from_secs(60));
        reg.mark_ended(&key(1), &session("s"));
        let claim = reg.claim(&key(1)).unwrap();
        reg.sweep_ended(&claim, Duration::from_secs(10));
        assert!(reg.is_ended(&key(1), &session("s")));
    }

    #[test]
    fn a_sweep_removes_only_this_keys_old_marks() {
        let (b, reg) = marks_rig();
        let age = Duration::from_secs(10);
        for (k, s) in [(1, "old"), (1, "young"), (2, "other")] {
            reg.mark_ended(&key(k), &session(s));
        }
        for (k, s) in [(1, "old"), (2, "other")] {
            backdate(&marker(b.path(), k, s), age);
        }
        // Not marker names: left alone however old.
        let odd = run_dir(b.path()).join(format!("{}.a_b.ended", short_key(&key(1))));
        std::fs::write(&odd, "").unwrap();
        backdate(&odd, age);
        let claim = reg.claim(&key(1)).unwrap();
        reg.sweep_ended(&claim, age);
        assert!(!marker(b.path(), 1, "old").exists());
        assert!(marker(b.path(), 1, "young").exists());
        assert!(marker(b.path(), 2, "other").exists() && odd.exists());
    }

    #[test]
    fn a_link_or_non_regular_marker_is_never_followed_or_touched() {
        let (b, reg) = marks_rig();
        let claim = reg.claim(&key(1)).unwrap();
        let target = b.path().join("target");
        std::fs::write(&target, "keep").unwrap();
        backdate(&target, Duration::from_secs(60));
        let link = marker(b.path(), 1, "link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let dangling = marker(b.path(), 1, "dangling");
        std::os::unix::fs::symlink(b.path().join("made"), &dangling).unwrap();
        let dir = marker(b.path(), 1, "dir");
        std::fs::create_dir(&dir).unwrap();
        for name in ["link", "dangling", "dir"] {
            let s = session(name);
            reg.mark_ended(&key(1), &s);
            assert!(!reg.is_ended(&key(1), &s), "{name}");
            reg.clear_ended(&key(1), &s);
        }
        reg.sweep_ended(&claim, Duration::ZERO);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(!b.path().join("made").exists());
        assert!(std::fs::symlink_metadata(&link).is_ok());
        assert!(std::fs::symlink_metadata(&dangling).is_ok() && dir.is_dir());
    }

    #[test]
    fn marks_in_an_unsafe_run_directory_are_neither_written_nor_read() {
        let (b, reg) = marks_rig();
        let elsewhere = b.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, run_dir(b.path())).unwrap();
        reg.mark_ended(&key(1), &session("s"));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        std::fs::write(marker(b.path(), 1, "s"), "").unwrap();
        assert!(!reg.is_ended(&key(1), &session("s")));
        reg.clear_ended(&key(1), &session("s"));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
    }
}
