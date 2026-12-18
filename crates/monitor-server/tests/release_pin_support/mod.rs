//! Rig for scripts/check-release-pin.sh against a local fixture server: the CI cross-check of
//! plugin/release.lock with the published asset and its .sha256 file. Runs on any Unix
//! with bash, curl and sha256sum or shasum. The script's PATH, HOME, TMPDIR and cwd are
//! throwaway directories, so a stray write shows up as a leftover file.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub const ASSET: &str = "armature-monitor-aarch64-apple-darwin";
pub const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone)]
pub enum Serve {
    Body(Vec<u8>),
    /// Far more bytes than any cap.
    Oversize,
}

pub struct Fixture {
    pub port: u16,
    pub routes: Arc<Mutex<HashMap<String, Serve>>>,
    pub hits: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    pub fn start() -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Serve>>> = Arc::default();
        let hits: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r, h) = (routes.clone(), hits.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (r, h) = (r.clone(), h.clone());
                std::thread::spawn(move || handle(conn, &r, &h));
            }
        });
        Fixture { port, routes, hits }
    }
    pub fn set(&self, path: &str, s: Serve) {
        self.routes.lock().unwrap().insert(path.to_string(), s);
    }
    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }
}

fn handle(mut c: TcpStream, routes: &Mutex<HashMap<String, Serve>>, hits: &Mutex<Vec<String>>) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut first = String::new();
    let _ = r.read_line(&mut first);
    let mut line = String::new();
    while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
        line.clear();
    }
    let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
    hits.lock().unwrap().push(path.clone());
    let route = routes.lock().unwrap().get(&path).cloned();
    match route {
        Some(Serve::Body(b)) => {
            let _ = c.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    b.len()
                )
                .as_bytes(),
            );
            let _ = c.write_all(&b);
        }
        Some(Serve::Oversize) => {
            let total = 4usize << 20;
            let _ = c.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            );
            let chunk = vec![b'x'; 65536];
            for _ in 0..total / chunk.len() {
                if c.write_all(&chunk).is_err() {
                    break;
                }
            }
        }
        None => {
            let _ = c.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    for (prog, args) in [("sha256sum", &[][..]), ("shasum", &["-a", "256"][..])] {
        if let Ok(mut child) = Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
        {
            child.stdin.take().unwrap().write_all(bytes).unwrap();
            let out = child.wait_with_output().unwrap();
            return String::from_utf8(out.stdout)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .to_string();
        }
    }
    panic!("neither sha256sum nor shasum is installed");
}

pub fn lock_text(version: &str, sha: &str) -> String {
    format!(
        "version={version}\nsha256={sha}\nurl=https://github.com/o/armature-monitor/releases/download/v{version}/{ASSET}\n"
    )
}

pub struct Out {
    pub code: i32,
    pub out: String,
    pub err: String,
}

pub struct Rig {
    pub tmp: tempfile::TempDir,
    pub fx: Fixture,
    pub good: Vec<u8>,
}

impl Rig {
    /// A matching release is served and pinned.
    pub fn new() -> Rig {
        let rig = Rig {
            tmp: tempfile::tempdir().unwrap(),
            fx: Fixture::start(),
            good: b"#!/bin/sh\necho fixture binary\n".to_vec(),
        };
        for d in ["cwd", "home", "tmp", "lock"] {
            std::fs::create_dir(rig.tmp.path().join(d)).unwrap();
        }
        rig.serve(&rig.good, &format!("{}  {ASSET}\n", sha256(&rig.good)));
        rig.write_lock(&lock_text("1.2.3", &sha256(&rig.good)));
        rig
    }
    pub fn serve(&self, asset: &[u8], sumfile: &str) {
        self.fx
            .set(&format!("/{ASSET}"), Serve::Body(asset.to_vec()));
        self.fx.set(
            &format!("/{ASSET}.sha256"),
            Serve::Body(sumfile.as_bytes().to_vec()),
        );
    }
    pub fn lock(&self) -> PathBuf {
        self.tmp.path().join("lock/release.lock")
    }
    pub fn write_lock(&self, text: &str) {
        std::fs::write(self.lock(), text).unwrap();
    }
    pub fn script() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-release-pin.sh")
    }
    /// Runs the script with a throwaway environment and no test override at all.
    pub fn run_raw(&self, args: &[&str], extra: &[(&str, &str)]) -> Out {
        let mut cmd = Command::new("bash");
        cmd.arg(Self::script())
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
            .env("HOME", self.tmp.path().join("home"))
            .env("TMPDIR", self.tmp.path().join("tmp"))
            .current_dir(self.tmp.path().join("cwd"))
            .stdin(Stdio::null());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let o = cmd.output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
    /// As `run_raw`, with the loopback test override pointing at the fixture (or `base`).
    pub fn run(&self, args: &[&str], base: Option<&str>, extra: &[(&str, &str)]) -> Out {
        let default_base = format!("http://127.0.0.1:{}", self.fx.port);
        let mut env = vec![
            ("ARMATURE_MONITOR_TEST_MODE", "1"),
            (
                "ARMATURE_MONITOR_TEST_RELEASE_BASE",
                base.unwrap_or(&default_base),
            ),
        ];
        env.extend_from_slice(extra);
        self.run_raw(args, &env)
    }
    pub fn check(&self) -> Out {
        let lock = self.lock();
        self.run(&["--lock", lock.to_str().unwrap()], None, &[])
    }
    /// Nothing was left in, or written outside, the throwaway directories.
    pub fn assert_clean(&self) {
        for d in ["cwd", "home", "tmp"] {
            let n = std::fs::read_dir(self.tmp.path().join(d)).unwrap().count();
            assert_eq!(n, 0, "{d} was written to");
        }
        let lock_dir: Vec<_> = std::fs::read_dir(self.tmp.path().join("lock"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(lock_dir, ["release.lock"]);
    }
}

pub fn refusal(o: &Out, line: &str) {
    assert_eq!(
        (o.code, o.out.as_str(), o.err.as_str()),
        (1, "", format!("release-pin: {line}\n").as_str())
    );
}
