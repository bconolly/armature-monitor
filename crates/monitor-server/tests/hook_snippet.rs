//! snippets/armature-monitor-hook.sh against a fake monitor on a loopback port. Nothing leaves
//! the machine and no real token is used.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const TOKEN: &str = "snippettokensnippettokensnippet00";
const BODY: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"Edit"}"#;

fn script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../snippets/armature-monitor-hook.sh")
}

/// Answers one request with 204 and sends back what it received.
fn fake_monitor() -> (u16, mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = l.accept() else { return };
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = s.read(&mut buf) {
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if body.len() >= want {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
    });
    (port, rx)
}

fn run(url: &str, token: Option<&str>, stdin: &str) -> std::process::Output {
    let mut cmd = Command::new("bash");
    cmd.arg(script())
        .env_remove("ARMATURE_MONITOR_URL")
        .env_remove("ARMATURE_MONITOR_HOOK_TOKEN")
        .env("ARMATURE_MONITOR_URL", url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(t) = token {
        cmd.env("ARMATURE_MONITOR_HOOK_TOKEN", t);
    }
    let mut child = cmd.spawn().unwrap();
    let wrote = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    // A script that refuses the URL or token exits without reading stdin, so the pipe may
    // already be closed. A test that needs the body delivered asserts what arrived.
    if let Err(e) = wrote {
        assert_eq!(e.kind(), ErrorKind::BrokenPipe, "{e}");
    }
    child.wait_with_output().unwrap()
}

#[test]
fn it_posts_the_hook_body_with_the_token_header_and_prints_nothing() {
    let (port, rx) = fake_monitor();
    let out = run(&format!("http://127.0.0.1:{port}"), Some(TOKEN), BODY);
    assert!(out.status.success());
    let req = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(req.starts_with("POST /hook HTTP/1.1"), "{req}");
    let lower = req.to_lowercase();
    assert!(lower.contains(&format!("x-monitor-hook-token: {TOKEN}")));
    assert!(lower.contains("content-type: application/json"));
    assert!(req.ends_with(BODY), "{req}");
    let shown = [out.stdout, out.stderr].concat();
    assert!(!String::from_utf8_lossy(&shown).contains(TOKEN));
}

#[test]
fn it_never_connects_to_anything_but_a_bare_loopback_origin() {
    let (port, rx) = fake_monitor();
    for url in [
        format!("http://127.0.0.1:{port}/other"),
        format!("http://127.0.0.1:{port}@evil.example"),
        format!("https://127.0.0.1:{port}"),
        format!("http://evil.example:{port}"),
        format!("http://127.0.0.1.evil.example:{port}"),
        "http://203.0.113.9:80".to_string(),
        String::new(),
    ] {
        let out = run(&url, Some(TOKEN), BODY);
        assert!(out.status.success(), "{url}");
        let shown = [out.stdout, out.stderr].concat();
        assert!(!String::from_utf8_lossy(&shown).contains(TOKEN));
    }
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
}

#[test]
fn without_a_token_it_does_nothing_and_still_succeeds() {
    let (port, rx) = fake_monitor();
    let injected = format!("{TOKEN}\"\noutput = \"/tmp/x");
    for t in [None, Some(""), Some("short"), Some(injected.as_str())] {
        assert!(run(&format!("http://127.0.0.1:{port}"), t, BODY)
            .status
            .success());
    }
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
}

#[test]
fn a_monitor_that_is_not_running_never_fails_the_hook() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let out = run(&format!("http://127.0.0.1:{port}"), Some(TOKEN), BODY);
    assert!(out.status.success());
}

#[test]
fn the_script_holds_no_token_and_builds_the_header_off_the_command_line() {
    let text = std::fs::read_to_string(script()).unwrap();
    assert!(!text.contains(TOKEN));
    // A header on argv would show in `ps`.
    assert!(!text.contains("-H \"x-monitor-hook-token"));
    assert!(text.contains("--config"));
}

#[test]
fn curl_skips_the_users_curlrc_and_proxy_variables() {
    let text = std::fs::read_to_string(script()).unwrap();
    // `-q` is only honoured as the first argument.
    assert!(text.contains("curl -q --noproxy '*' "));
}

#[test]
fn a_proxy_variable_does_not_reroute_the_request() {
    let (port, rx) = fake_monitor();
    let (dead, _) = fake_monitor();
    let url = format!("http://127.0.0.1:{port}");
    let proxy = format!("http://127.0.0.1:{dead}");
    let mut cmd = Command::new("bash");
    cmd.arg(script())
        .env("ARMATURE_MONITOR_URL", &url)
        .env("ARMATURE_MONITOR_HOOK_TOKEN", TOKEN)
        .env("http_proxy", &proxy)
        .env("HTTP_PROXY", &proxy)
        .env("ALL_PROXY", &proxy)
        .env("all_proxy", &proxy)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(BODY.as_bytes())
        .unwrap();
    child.wait().unwrap();
    let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(got.starts_with("POST /hook "), "{got}");
}
