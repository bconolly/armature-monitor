//! Rig for running the real plugin scripts against a local fixture server, with a
//! throwaway HOME and a throwaway copy of the plugin directory. Nothing here touches
//! the owner's HOME or network.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const VERSION: &str = "1.2.3";
pub const MARKER: &str = "LAUNCHCODE-SECRET-MARKER";
pub const OPEN_LINE: &str = "Monitor ready (fixture)";
pub const ASSET: &str = "armature-monitor-aarch64-apple-darwin";
pub const REFUSED_HASH: &str =
    "armature-monitor: download refused: SHA-256 does not match release.lock";

/// True when the scripts can run here. Off macOS arm64 a test prints a reason and skips,
/// which reads as a pass; set ARMATURE_MONITOR_REQUIRE_PLUGIN_TESTS=1 (the owner, or a
/// macOS CI job) to turn that skip into a failure so the run cannot be silently empty.
pub fn supported() -> bool {
    let uname = |f: &str| {
        let o = Command::new("/usr/bin/uname").arg(f).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let ok = uname("-s") == "Darwin" && uname("-m") == "arm64";
    if !ok {
        let reason = "the plugin scripts only run on macOS on Apple Silicon";
        let required = std::env::var("ARMATURE_MONITOR_REQUIRE_PLUGIN_TESTS").as_deref() == Ok("1");
        assert!(
            !required,
            "ARMATURE_MONITOR_REQUIRE_PLUGIN_TESTS=1 but {reason}"
        );
        eprintln!("SKIPPED: {reason}");
    }
    ok
}

/// Property-test cases. Each case spawns processes, so PROPTEST_CASES is honoured but capped.
pub fn cases() -> u32 {
    let asked = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok());
    asked.unwrap_or(24).clamp(1, 64)
}

/// What the fixture server answers with.
#[derive(Clone)]
pub enum Serve {
    Body(Vec<u8>),
    /// Waits, then serves the body (a download that is slow but within the caps).
    Delay(u64, Vec<u8>),
    /// Far more bytes than any cap, announced by Content-Length or not.
    Oversize {
        content_length: bool,
    },
    /// Sends a few bytes, then stalls.
    Stall,
}

pub struct Fixture {
    pub port: u16,
    hits: Arc<AtomicUsize>,
    mode: Arc<Mutex<Serve>>,
    stop: Arc<AtomicBool>,
}

impl Fixture {
    pub fn start(mode: Serve) -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let mode = Arc::new(Mutex::new(mode));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, m, s) = (hits.clone(), mode.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(c) = conn {
                    let (h, m) = (h.clone(), m.clone());
                    std::thread::spawn(move || handle(c, &h, &m));
                }
            }
        });
        Fixture {
            port,
            hits,
            mode,
            stop,
        }
    }
    pub fn requests(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
    pub fn set(&self, mode: Serve) {
        *self.mode.lock().unwrap() = mode;
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn handle(mut c: TcpStream, hits: &AtomicUsize, mode: &Mutex<Serve>) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut line = String::new();
    while r.read_line(&mut line).is_ok_and(|n| n > 0) {
        if line == "\r\n" {
            break;
        }
        line.clear();
    }
    hits.fetch_add(1, Ordering::SeqCst);
    let mode = mode.lock().unwrap().clone();
    let head = |len: Option<usize>| match len {
        Some(n) => format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n"),
        None => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string(),
    };
    match mode {
        Serve::Body(b) => {
            let _ = c.write_all(head(Some(b.len())).as_bytes());
            let _ = c.write_all(&b);
        }
        Serve::Delay(ms, b) => {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = c.write_all(head(Some(b.len())).as_bytes());
            let _ = c.write_all(&b);
        }
        Serve::Oversize { content_length } => {
            const TOTAL: usize = 4 << 20;
            let _ = c.write_all(head(content_length.then_some(TOTAL)).as_bytes());
            let chunk = vec![b'x'; 64 << 10];
            for _ in 0..TOTAL / chunk.len() {
                if c.write_all(&chunk).is_err() {
                    break;
                }
            }
        }
        Serve::Stall => {
            let _ = c.write_all(head(Some(1_000_000)).as_bytes());
            let _ = c.write_all(b"#!/bin/sh\n");
            let _ = c.flush();
            std::thread::sleep(Duration::from_secs(8));
        }
    }
}

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
    pub took: Duration,
}

impl Ran {
    pub fn refusal_line(&self) -> &str {
        assert_eq!(self.out, "", "stdout must be empty on refusal");
        assert_eq!(self.code, 1, "stderr: {}", self.err);
        let line = self.err.strip_suffix('\n').unwrap_or(&self.err);
        assert!(
            line.starts_with("armature-monitor: ") && !line.contains('\n'),
            "not exactly one refusal line: {:?}",
            self.err
        );
        line
    }
}

pub fn good_binary() -> Vec<u8> {
    format!(
        "#!/bin/sh\n# {MARKER}\nprintf '%s\\n' \"$*\" >> \"$HOME/calls.log\"\n\
         if [ \"$1\" = open ]; then echo '{OPEN_LINE}'; echo {MARKER}; echo {MARKER} >&2; exit 0; fi\n\
         cat >> \"$HOME/stdin.log\"; echo {MARKER}; echo {MARKER} >&2\n"
    )
    .into_bytes()
}

pub fn sha256(bytes: &[u8]) -> String {
    let mut child = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let o = child.wait_with_output().unwrap();
    String::from_utf8(o.stdout).unwrap()[..64].to_string()
}

pub fn lock_text(version: &str, sha: &str) -> String {
    format!(
        "version={version}\nsha256={sha}\nurl=https://github.com/o/armature-monitor/releases/download/v{version}/{ASSET}\n"
    )
}

pub struct Rig {
    pub tmp: tempfile::TempDir,
    pub home: PathBuf,
    pub plugin: PathBuf,
    pub fx: Fixture,
    pub good: Vec<u8>,
    pub env: Vec<(String, String)>,
}

impl Rig {
    /// The pin names `good`; the fixture serves `serve`.
    pub fn new(serve: Serve) -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        std::fs::create_dir(&home).unwrap();
        let plugin = root.join("plugin");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin");
        std::fs::create_dir_all(plugin.join("scripts")).unwrap();
        for f in ["bootstrap", "session-start", "session-end", "open"] {
            let name = format!("scripts/{f}.sh");
            std::fs::copy(src.join(&name), plugin.join(&name)).unwrap();
        }
        let good = good_binary();
        let fx = Fixture::start(serve);
        let rig = Rig {
            tmp,
            home,
            plugin,
            fx,
            good,
            env: Vec::new(),
        };
        rig.write_lock(&lock_text(VERSION, &sha256(&rig.good)));
        rig
    }
    pub fn good() -> Rig {
        let r = Rig::new(Serve::Body(Vec::new()));
        r.fx.set(Serve::Body(r.good.clone()));
        r
    }
    pub fn write_lock(&self, text: &str) {
        std::fs::write(self.plugin.join("release.lock"), text).unwrap();
    }
    pub fn cache(&self) -> PathBuf {
        self.home.join("Library/Caches/armature-monitor")
    }
    pub fn dir(&self) -> PathBuf {
        self.cache().join(VERSION)
    }
    pub fn bin(&self) -> PathBuf {
        self.dir().join("armature-monitor")
    }
    pub fn run(&self, script: &str, args: &[&str], stdin: &str, extra: &[(&str, &str)]) -> Ran {
        self.run_in(script, args, stdin, extra, &self.home)
    }
    pub fn run_in(
        &self,
        script: &str,
        args: &[&str],
        stdin: &str,
        extra: &[(&str, &str)],
        cwd: &Path,
    ) -> Ran {
        let mut cmd = Command::new(self.plugin.join("scripts").join(script));
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("ARMATURE_MONITOR_TEST_MODE", "1")
            .env(
                "ARMATURE_MONITOR_TEST_RELEASE_BASE",
                format!("http://127.0.0.1:{}", self.fx.port),
            );
        for (k, v) in self.env.iter() {
            cmd.env(k, v);
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let start = Instant::now();
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        let o = child.wait_with_output().unwrap();
        let ran = Ran {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
            took: start.elapsed(),
        };
        // The launch code must never reach a script's output.
        assert!(!ran.out.contains(MARKER) && !ran.err.contains(MARKER));
        ran
    }
    pub fn fetch(&self) -> Ran {
        self.run("bootstrap.sh", &["fetch"], "", &[])
    }
    pub fn cached(&self) -> Ran {
        self.run("bootstrap.sh", &["cached"], "", &[])
    }
    /// Install the good binary through the real script.
    pub fn install(&self) {
        self.fx.set(Serve::Body(self.good.clone()));
        let r = self.fetch();
        assert_eq!(r.code, 0, "{}", r.err);
    }
    /// Names left in the version directory (temp dirs, lock dirs, the binary).
    pub fn leftovers(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(self.dir()) else {
            return Vec::new();
        };
        let mut v: Vec<String> = rd
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
    pub fn last_refusal(&self) -> Option<String> {
        std::fs::read_to_string(self.cache().join("last-refusal")).ok()
    }
    pub fn calls(&self) -> String {
        std::fs::read_to_string(self.home.join("calls.log")).unwrap_or_default()
    }
}

pub fn private_dir(p: &Path) {
    std::fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}

pub fn wait_for(what: &str, secs: u64, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}
