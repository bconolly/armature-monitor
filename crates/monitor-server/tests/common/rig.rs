//! The real `armature-monitor` binary on 127.0.0.1:0 over a temp project and Claude home.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub const DEV_ID: &str = "a0000000000000001";
/// A made-up hook token, only ever sent to the rig's own loopback server.
pub const HOOK_TOKEN: &str = "rigrigrigrigrigrigrigrigrigrigri0";
pub const SECOND_ID: &str = "a0000000000000002";

pub struct Rig {
    dir: tempfile::TempDir,
    child: Child,
    agents: Vec<(String, PathBuf)>,
    project: PathBuf,
    home: PathBuf,
    window: u32,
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
        Rig::start_with(30, &[])
    }

    /// As `start`, with a custom active window in seconds and extra subagents
    /// given as (agent id, agent type). Their transcripts are empty until appended to.
    pub fn start_with(active_window_secs: u32, extra: &[(&str, &str)]) -> Rig {
        Rig::start_inner(active_window_secs, extra, false)
    }

    /// As `start`, with an empty `docs/plan/` already there. The server decides at boot
    /// whether the plan documents exist, so a test of the gate or the editor needs this.
    pub fn start_with_plan_dir() -> Rig {
        Rig::start_inner(30, &[], true)
    }

    fn start_inner(active_window_secs: u32, extra: &[(&str, &str)], plan_dir: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let project = root.join("app");
        std::fs::create_dir_all(&project).unwrap();
        if plan_dir {
            std::fs::create_dir_all(project.join("docs/plan")).unwrap();
        }
        let slug: String = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let home = root.join("home");
        let subs = home.join("projects").join(slug).join("s1/subagents");
        std::fs::create_dir_all(&subs).unwrap();
        std::fs::write(subs.ancestors().nth(2).unwrap().join("s1.jsonl"), "").unwrap();
        let mut agents = Vec::new();
        for (id, kind) in std::iter::once((DEV_ID, "developer")).chain(extra.iter().copied()) {
            let file = subs.join(format!("agent-{id}.jsonl"));
            std::fs::write(&file, "").unwrap();
            std::fs::write(
                subs.join(format!("agent-{id}.meta.json")),
                format!(r#"{{"agentType":"{kind}"}}"#),
            )
            .unwrap();
            agents.push((id.to_string(), file));
        }
        let (child, url) = spawn_server(0, active_window_secs, &project, &home);
        Rig {
            dir,
            child,
            agents,
            project,
            home,
            window: active_window_secs,
            url,
        }
    }

    /// Kills the server and starts a new one on the same port over the same project. Its
    /// secrets are new, so the old page's token no longer works; the returned URL is the new
    /// launch URL.
    pub fn restart_on_same_port(&mut self) -> String {
        let port: u16 = self
            .url
            .split("127.0.0.1:")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .and_then(|p| p.parse().ok())
            .expect("port in the launch url");
        self.stop_server();
        // Between the kill and the bind another local process could take the port, which
        // makes the new server exit at once; try again a few times before failing the test.
        const BIND_ATTEMPTS: u32 = 5;
        for attempt in 1..=BIND_ATTEMPTS {
            match try_spawn_server(port, self.window, &self.project, &self.home) {
                Ok((child, url)) => {
                    self.child = child;
                    self.url = url.clone();
                    return url;
                }
                Err(Spawn::Exited) if attempt < BIND_ATTEMPTS => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => panic!("the server did not restart on port {port}: {e:?}"),
            }
        }
        unreachable!("the last attempt returns or panics")
    }

    /// Kills the server; the project and its files stay.
    pub fn stop_server(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// POSTs `body` to `/hook` with the rig's hook token and returns the status code.
    pub fn post_hook(&self, body: &str) -> u16 {
        use std::io::Read;
        let host = self
            .url
            .split("//")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .expect("host in the launch url")
            .to_string();
        let mut s = std::net::TcpStream::connect(&host).unwrap();
        write!(
            s,
            "POST /hook HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n\
             X-Monitor-Hook-Token: {HOOK_TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap()
    }

    /// The one-shot launch URL. The code works once, so a rig serves one page load.
    pub fn launch_url(&self) -> String {
        self.url.clone()
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// The project directory the server watches (`docs/plan/` lives under it).
    pub fn project(&self) -> &Path {
        &self.project
    }

    /// Writes `docs/plan/<name>`, creating the directory. Change the length of the
    /// text between writes: the watcher compares size and modified time.
    pub fn write_plan_file(&self, name: &str, text: &str) {
        let d = self.project.join("docs/plan");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(name), text).unwrap();
    }

    pub fn write_plan(&self, text: &str) {
        self.write_plan_file("plan.md", text);
    }

    pub fn write_progress(&self, text: &str) {
        self.write_plan_file("progress.md", text);
    }

    /// Appends one plain assistant line by the developer, which wakes the agent.
    pub fn append_text(&self, text: &str) {
        self.append_text_by(DEV_ID, text);
    }

    pub fn append_text_by(&self, id: &str, text: &str) {
        let line = serde_json::json!({"type":"assistant","timestamp":chrono_free_now(),
            "agentId":id,"message":{"role":"assistant",
            "content":[{"type":"text","text":text}]}});
        self.append(id, &line);
    }

    fn append(&self, id: &str, line: &serde_json::Value) {
        let file = &self.agents.iter().find(|(i, _)| i == id).expect("agent").1;
        let mut f = std::fs::OpenOptions::new().append(true).open(file).unwrap();
        writeln!(f, "{line}").unwrap();
    }

    /// Appends one `Edit` tool call by the developer, stamped now.
    pub fn append_edit(&self, file: &str, new: &str) {
        self.append_edit_by(DEV_ID, file, "x", new);
    }

    pub fn append_edit_by(&self, id: &str, file: &str, old: &str, new: &str) {
        let input = serde_json::json!({"file_path":format!("/work/{file}"),
            "old_string":old,"new_string":new});
        self.append_tool_by(id, "Edit", input);
    }

    /// Appends one call of the tool `name` by the agent `id`, stamped now.
    pub fn append_tool_by(&self, id: &str, name: &str, input: serde_json::Value) {
        let ts = chrono_free_now();
        let tool_use = format!("toolu_{id}_{name}_{input}_{ts}");
        let line = serde_json::json!({"type":"assistant","timestamp":ts,"agentId":id,
            "message":{"role":"assistant","content":[
            {"type":"tool_use","id":tool_use,"name":name,"input":input}]}});
        self.append(id, &line);
    }
}

/// Starts the binary on `port` (0 picks one) and returns it with the launch URL it printed.
fn spawn_server(port: u16, window: u32, project: &Path, home: &Path) -> (Child, String) {
    match try_spawn_server(port, window, project, home) {
        Ok(started) => started,
        Err(e) => panic!("the server did not print a launch line: {e:?}"),
    }
}

/// Why a server start gave no launch line.
#[derive(Debug)]
enum Spawn {
    /// The process ended before printing it, as when its port is already taken.
    Exited,
    /// It was still running 20 s later.
    TimedOut,
}

fn try_spawn_server(
    port: u16,
    window: u32,
    project: &Path,
    home: &Path,
) -> Result<(Child, String), Spawn> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_armature-monitor"))
        .args(["--port", &port.to_string(), "--active-window"])
        .arg(window.to_string())
        .arg("--project")
        .arg(project)
        .arg("--claude-home")
        .arg(home)
        .env("ARMATURE_MONITOR_HOOK_TOKEN", HOOK_TOKEN)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(out).lines();
        if let Some(Ok(first)) = lines.next() {
            let _ = tx.send(first);
        }
        // Keep reading to the end so a later server write never hits a closed pipe.
        for _ in lines {}
    });
    let line = match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(l) => l,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(match e {
                mpsc::RecvTimeoutError::Disconnected => Spawn::Exited,
                mpsc::RecvTimeoutError::Timeout => Spawn::TimedOut,
            });
        }
    };
    // "armature-monitor: open http://127.0.0.1:PORT/?launch=CODE"
    Ok((child, line.trim().rsplit(' ').next().unwrap().to_string()))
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
