//! The real `armature-monitor` binary on 127.0.0.1:0 over a temp project and Claude home.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub const DEV_ID: &str = "a0000000000000001";

pub struct Rig {
    dir: tempfile::TempDir,
    child: Child,
    developer: PathBuf,
    url: String,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Rig {
    /// One session with a developer subagent whose transcript the test appends to.
    pub fn start() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let project = root.join("app");
        std::fs::create_dir_all(&project).unwrap();
        let slug: String = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let home = root.join("home");
        let subs = home.join("projects").join(slug).join("s1/subagents");
        std::fs::create_dir_all(&subs).unwrap();
        std::fs::write(subs.ancestors().nth(2).unwrap().join("s1.jsonl"), "").unwrap();
        let developer = subs.join(format!("agent-{DEV_ID}.jsonl"));
        std::fs::write(&developer, "").unwrap();
        std::fs::write(
            subs.join(format!("agent-{DEV_ID}.meta.json")),
            r#"{"agentType":"developer"}"#,
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_armature-monitor"))
            .args(["--port", "0", "--active-window", "30", "--project"])
            .arg(&project)
            .arg("--claude-home")
            .arg(&home)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(out).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        // "armature-monitor: open http://127.0.0.1:PORT/?launch=CODE"
        let url = line.trim().rsplit(' ').next().unwrap().to_string();
        Rig {
            dir,
            child,
            developer,
            url,
        }
    }

    /// The one-shot launch URL. The code works once, so a rig serves one page load.
    pub fn launch_url(&self) -> String {
        self.url.clone()
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Appends one plain assistant line by the developer, which wakes the agent.
    pub fn append_text(&self, text: &str) {
        let line = serde_json::json!({"type":"assistant","timestamp":chrono_free_now(),
            "agentId":DEV_ID,"message":{"role":"assistant",
            "content":[{"type":"text","text":text}]}});
        self.append(&line);
    }

    fn append(&self, line: &serde_json::Value) {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.developer)
            .unwrap();
        writeln!(f, "{line}").unwrap();
    }

    /// Appends one `Edit` tool call by the developer, stamped now.
    pub fn append_edit(&self, file: &str, new: &str) {
        let ts = chrono_free_now();
        let line = serde_json::json!({"type":"assistant","timestamp":ts,"agentId":DEV_ID,
            "message":{"role":"assistant","content":[{"type":"tool_use",
            "id":format!("toolu_{file}"),"name":"Edit","input":{
            "file_path":format!("/work/{file}"),"old_string":"x","new_string":new}}]}});
        self.append(&line);
    }
}

/// ISO 8601 UTC with milliseconds, from the system clock (Hinnant's civil-date algorithm).
fn chrono_free_now() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let (days, rem) = (ms / 86_400_000, ms % 86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}
