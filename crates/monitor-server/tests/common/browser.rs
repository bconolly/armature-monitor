//! A thin Chrome DevTools Protocol client: headless Chrome started from the command
//! line, spoken to over a websocket. No browser download, no WebDriver, no new crates.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

// Only the sandbox rule is used here; the folder helpers belong to other tests.
#[path = "short_dir.rs"]
mod short_dir;

/// The vendored axe-core, read from the test tree only; nothing serves or embeds it.
pub const AXE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/vendor/axe-core-4.14.1/axe.min.js"
);
const WAIT: Duration = Duration::from_secs(15);
const LAUNCH_WAIT: Duration = Duration::from_secs(8);
const LAUNCH_ATTEMPTS: u32 = 4;
// Inside the Bash sandbox on macOS only `chrome-headless-shell` starts, and only as one
// process; it then draws WebGPU in software.
const SINGLE_PROCESS: &str = "--single-process";
const SOFTWARE_DRAWING: [&str; 3] = [
    "--enable-unsafe-webgpu",
    "--use-webgpu-adapter=swiftshader",
    "--use-angle=swiftshader",
];

/// An explicit path that is not a file is a mistake to report, not a reason to skip: a
/// skip would let a typo pass every browser test.
pub fn resolve_chrome(explicit: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(c) = explicit {
        let path = PathBuf::from(c);
        assert!(
            path.is_file(),
            "CHROME={} is not a file; unset it to search the usual places",
            path.display()
        );
        return Some(path);
    }
    [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// The only extra Chrome flags a test may ask for. A closed list in test code: nothing
/// from the environment or a string reaches the command line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LaunchFlag {
    /// No GPU: `navigator.gpu` is present but `requestAdapter()` resolves to `null`.
    DisableGpu,
}

impl LaunchFlag {
    fn arg(self) -> &'static str {
        match self {
            LaunchFlag::DisableGpu => "--disable-gpu",
        }
    }
}

/// `ARMATURE_CLASSIC_SCROLLBARS=1` makes headless Chrome use classic 15 px scrollbars as
/// Linux does, so a macOS run can reproduce a Linux layout. Only a fixed list of flags is
/// ever passed; the variable is just a switch. Off by default.
fn classic_scrollbar_features() -> &'static [&'static str] {
    if std::env::var_os("ARMATURE_CLASSIC_SCROLLBARS").is_some_and(|v| v == "1") {
        &[
            "OverlayScrollbar",
            "FluentOverlayScrollbar",
            "OverlayScrollbarFlashAfterAnyScrollUpdate",
        ]
    } else {
        &[]
    }
}

/// The one `--disable-features` flag for every feature a launch turns off. Chrome may apply
/// only one such flag when it is given twice, so a new source of disabled features is added
/// to the list here and never as a second flag.
fn disable_features_arg() -> Option<String> {
    let features = classic_scrollbar_features();
    (!features.is_empty()).then(|| format!("--disable-features={}", features.join(",")))
}

/// What a launch runs, apart from the throwaway profile of each attempt.
pub struct Launch {
    program: PathBuf,
    args: Vec<&'static str>,
}

impl Launch {
    pub fn command(&self, profile: &Path) -> Command {
        // An empty value would leave Chrome on the owner's own profile.
        assert!(!profile.as_os_str().is_empty(), "no throwaway profile");
        let mut cmd = Command::new(&self.program);
        cmd.args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
        ])
        // Keep Chrome offline: no update, component or ping traffic during a test.
        .args([
            "--disable-background-networking",
            "--disable-component-update",
            "--no-pings",
        ])
        .args(["--no-default-browser-check", "--window-size=1280,900"])
        .args(&self.args)
        .args(disable_features_arg())
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank");
        cmd
    }
}

/// Where `scripts/get-test-chrome.sh` installs the pinned shell under the repository root.
/// A test checks this against what the script prints.
pub fn shell_in(root: &Path) -> PathBuf {
    root.join("target/chrome-headless-shell-159.0.8154.112")
        .join("chrome-headless-shell-mac-arm64/chrome-headless-shell")
}

/// Which Chrome to run and with what flags. `None` means skip. It only looks at whether
/// files exist, so the macOS case can be tested anywhere.
pub fn plan_launch(
    sandboxed: bool,
    macos: bool,
    flags: &[LaunchFlag],
    explicit: Option<std::ffi::OsString>,
    shell: &Path,
) -> Option<Launch> {
    let inside = in_mac_sandbox(sandboxed, macos);
    let program = if inside && explicit.is_none() {
        // A skip here would pass every browser test without running one.
        assert!(
            shell.is_file(),
            "{} is missing: run scripts/get-test-chrome.sh once, outside the sandbox",
            shell.display()
        );
        shell.to_path_buf()
    } else {
        resolve_chrome(explicit)?
    };
    let mut args: Vec<_> = flags.iter().map(|f| f.arg()).collect();
    if inside {
        args.push(SINGLE_PROCESS);
        if !flags.contains(&LaunchFlag::DisableGpu) {
            args.extend(SOFTWARE_DRAWING);
        }
    }
    Some(Launch { program, args })
}

/// Inside the Bash sandbox on macOS, where a browser test must really run and draw.
fn in_mac_sandbox(sandboxed: bool, macos: bool) -> bool {
    sandboxed && macos
}

/// This run's two facts for `in_mac_sandbox`: sandboxed, and on macOS.
pub fn this_run() -> (bool, bool) {
    (short_dir::sandboxed(), cfg!(target_os = "macos"))
}

/// Whether a drawing test runs, from the page's WebGPU probe. Without an adapter it is skipped,
/// except in the macOS sandbox, where that is the failure returned.
pub fn drawing_runs(probe: &Value, sandboxed: bool, macos: bool) -> Result<bool, String> {
    let runs = *probe == json!("ok");
    if !runs && in_mac_sandbox(sandboxed, macos) {
        return Err(format!(
            "no WebGPU adapter in the macOS Bash sandbox: {probe}"
        ));
    }
    Ok(runs)
}

/// What a page needs set before its first script runs.
#[derive(Default, Clone)]
pub struct PageSetup {
    /// Scripts run in every new document before the page's own (test-authored text).
    pub init_scripts: Vec<String>,
    /// Emulates `prefers-reduced-motion: reduce`.
    pub reduced_motion: bool,
}

pub struct Browser {
    child: Child,
    ws_url: String,
    _profile: tempfile::TempDir,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Chrome's helper processes share its group; kill the group so none are orphaned.
        // A child already reaped has a pid that may be reused, so only signal a live one.
        #[cfg(unix)]
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = Command::new("kill")
                .args(["-KILL", "--"])
                .arg(format!("-{}", self.child.id()))
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Browser {
    /// Starts headless Chrome with a throwaway profile and a free debugging port.
    /// `None` when there is no Chrome. Chrome sometimes exits or never writes
    /// `DevToolsActivePort` on a cold start, so a failed start is retried with a fresh
    /// profile before the test is failed; nothing else about the test is relaxed.
    pub fn launch() -> Option<Browser> {
        Browser::launch_with(&[])
    }

    /// As `launch`, with some of the allow-listed extra flags.
    pub fn launch_with(flags: &[LaunchFlag]) -> Option<Browser> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (sandboxed, macos) = this_run();
        let plan = plan_launch(
            sandboxed,
            macos,
            flags,
            std::env::var_os("CHROME"),
            &shell_in(&root),
        )?;
        for attempt in 1..=LAUNCH_ATTEMPTS {
            if let Some(b) = Browser::try_launch(&plan) {
                return Some(b);
            }
            eprintln!("Chrome start {attempt}/{LAUNCH_ATTEMPTS} gave no DevToolsActivePort");
        }
        panic!("Chrome did not publish DevToolsActivePort in {LAUNCH_ATTEMPTS} attempts");
    }

    fn try_launch(plan: &Launch) -> Option<Browser> {
        let profile = tempfile::tempdir().unwrap();
        let mut cmd = plan.command(profile.path());
        // Its own process group, so Drop can signal the helpers with the main process.
        // Trade-off: Chrome is then outside the test's group, so a group signal to a killed
        // test run (Ctrl-C, nextest timeout) does not reach it and Drop does not run; such
        // a run can leave headless Chrome behind until its temp profile is cleaned up.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut b = Browser {
            child,
            ws_url: String::new(),
            _profile: profile,
        };
        // Chrome writes the chosen port and the browser websocket path here.
        let file = b._profile.path().join("DevToolsActivePort");
        let start = Instant::now();
        while start.elapsed() < LAUNCH_WAIT {
            if let Ok(s) = std::fs::read_to_string(&file) {
                let mut lines = s.lines();
                if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                    b.ws_url = format!("ws://127.0.0.1:{port}{path}");
                    return Some(b);
                }
            }
            if let Ok(Some(status)) = b.child.try_wait() {
                eprintln!("Chrome exited at once with {status}");
                return None; // Drop reaps it
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    /// The main Chrome process id, which is also its process group id.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Opens a new tab at `url` and returns it, ready to query.
    pub async fn open(&self, url: &str) -> Page {
        self.open_with(url, &PageSetup::default()).await
    }

    /// As `open`, with the setup applied before the page loads.
    pub async fn open_with(&self, url: &str, setup: &PageSetup) -> Page {
        let (ws, _) = tokio_tungstenite::connect_async(&self.ws_url)
            .await
            .unwrap();
        let mut page = Page {
            ws,
            next_id: 0,
            session: None,
            errors: Vec::new(),
        };
        let t = page
            .send("Target.createTarget", json!({"url": "about:blank"}))
            .await;
        let target = t["targetId"].as_str().unwrap().to_string();
        let a = page
            .send(
                "Target.attachToTarget",
                json!({"targetId": target, "flatten": true}),
            )
            .await;
        page.session = Some(a["sessionId"].as_str().unwrap().to_string());
        for domain in ["Runtime", "Log", "Page"] {
            page.send(&format!("{domain}.enable"), json!({})).await;
        }
        // Headless Chrome on Linux sometimes never gives a tab window focus, so script focus()
        // and Tab would not draw :focus-visible rings. Emulating focus makes it deterministic.
        let on = json!({"enabled": true});
        page.send("Emulation.setFocusEmulationEnabled", on).await;
        page.send("Page.bringToFront", json!({})).await;
        for source in &setup.init_scripts {
            let p = json!({"source": source});
            page.send("Page.addScriptToEvaluateOnNewDocument", p).await;
        }
        if setup.reduced_motion {
            let features = json!([{"name": "prefers-reduced-motion", "value": "reduce"}]);
            page.send("Emulation.setEmulatedMedia", json!({"features": features}))
                .await;
        }
        page.send("Page.navigate", json!({"url": url})).await;
        page
    }
}

/// Why `try_eval` did not produce a value.
struct EvalFailure {
    text: String,
    compile_error: bool,
}

pub struct Page {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    session: Option<String>,
    errors: Vec<String>,
}

impl Page {
    /// Sends one command and returns its result, recording console errors seen meanwhile.
    async fn send(&mut self, method: &str, params: Value) -> Value {
        match self.try_send(method, params).await {
            Ok(result) => result,
            Err(e) => panic!("{method}: {e}"),
        }
    }

    /// As `send`, but a protocol-level error comes back as its text instead of a panic.
    async fn try_send(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = &self.session {
            msg["sessionId"] = json!(s);
        }
        self.ws.send(Message::text(msg.to_string())).await.unwrap();
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let m = tokio::time::timeout(left, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {method}"))
                .unwrap()
                .unwrap();
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["id"] == id {
                if v.get("error").is_some() {
                    return Err(v["error"].to_string());
                }
                return Ok(v["result"].clone());
            }
            self.note_event(&v);
        }
    }

    fn note_event(&mut self, v: &Value) {
        let p = &v["params"];
        match v["method"].as_str() {
            Some("Runtime.exceptionThrown") => {
                self.errors.push(p["exceptionDetails"]["text"].to_string());
            }
            Some("Runtime.consoleAPICalled") if p["type"] == "error" => {
                self.errors.push(p["args"].to_string());
            }
            Some("Log.entryAdded") if p["entry"]["level"] == "error" => {
                let (text, url) = (&p["entry"]["text"], &p["entry"]["url"]);
                self.errors.push(format!("{text} {url}"));
            }
            _ => {}
        }
    }

    /// Emulates a viewport of `width` by `height` CSS pixels. Headless Chrome will not open a
    /// window under about 500px, so the narrow widths come from the emulation override.
    pub async fn set_viewport(&mut self, width: u32, height: u32) {
        let p = json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false});
        self.send("Emulation.setDeviceMetricsOverride", p).await;
    }

    /// Evaluates JavaScript in the page and returns its value.
    pub async fn eval(&mut self, expr: &str) -> Value {
        let r = self
            .send(
                "Runtime.evaluate",
                json!({"expression": expr, "returnByValue": true, "awaitPromise": true}),
            )
            .await;
        assert!(r.get("exceptionDetails").is_none(), "{expr}: {r}");
        r["result"]["value"].clone()
    }

    /// As `eval`, for a long script (the vendored axe source): a failure names `label` and
    /// the error, never the 650 KB expression.
    pub async fn eval_labelled(&mut self, label: &str, expr: &str) -> Value {
        let r = self
            .send(
                "Runtime.evaluate",
                json!({"expression": expr, "returnByValue": true, "awaitPromise": true}),
            )
            .await;
        assert!(
            r.get("exceptionDetails").is_none(),
            "{label}: {}",
            r["exceptionDetails"]["exception"]["description"]
        );
        r["result"]["value"].clone()
    }

    /// Runs the vendored axe-core over the live page (injected over CDP, so the page's CSP and
    /// served files are untouched) and returns its report. The source is read from the test
    /// tree only; it is injected once per page load.
    pub async fn axe(&mut self, label: &str) -> Value {
        let have = self.eval("typeof window.axe === 'object'").await;
        if have != json!(true) {
            let src = std::fs::read_to_string(AXE_PATH).expect("vendored axe.min.js");
            self.eval_labelled("inject axe-core", &src).await;
        }
        assert_eq!(self.eval("axe.version").await, json!("4.14.1"), "{label}");
        let run = "axe.run(document, { runOnly: { type: 'tag', values: \
            ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] }, \
            resultTypes: ['violations', 'incomplete'] }).then(r => JSON.stringify({ \
            violations: r.violations.map(v => ({ id: v.id, impact: v.impact, help: v.help, \
              nodes: v.nodes.map(n => ({ html: n.html.slice(0, 300), target: n.target, \
              message: n.failureSummary })) })), \
            incomplete: r.incomplete.map(v => ({ id: v.id, impact: v.impact, help: v.help, \
              nodes: v.nodes.map(n => ({ html: n.html.slice(0, 300), target: n.target })) })), \
            passes: r.passes.length }))";
        let text = self.eval_labelled(&format!("axe.run {label}"), run).await;
        serde_json::from_str(text.as_str().expect("axe report text")).expect("axe report json")
    }

    pub async fn text(&mut self) -> String {
        self.eval("document.body.innerText")
            .await
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    pub async fn wait_for_js(&mut self, expr: &str) {
        let start = Instant::now();
        let mut last_error = String::from("none");
        while start.elapsed() < WAIT {
            // A fresh tab has no document yet, so a throw is "not ready", not a failure. A
            // syntax error can never become ready, so it fails at once.
            match self.try_eval(expr).await {
                Ok(Value::Bool(true)) => return,
                Ok(_) => {}
                Err(e) => {
                    assert!(!e.compile_error, "{expr}: {}", e.text);
                    last_error = e.text;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let text = self.try_eval("document.body.innerText").await;
        let text = text.ok().and_then(|v| v.as_str().map(String::from));
        panic!(
            "timed out waiting for `{expr}`; last exception: {last_error}; page text:\n{}",
            text.unwrap_or_default()
        );
    }

    /// As `eval`, but a thrown exception comes back as its text instead of a panic.
    /// A protocol error (no execution context while the first navigation commits) counts as
    /// "not ready" too.
    async fn try_eval(&mut self, expr: &str) -> Result<Value, EvalFailure> {
        let params = json!({"expression": expr, "returnByValue": true, "awaitPromise": true});
        let r = self
            .try_send("Runtime.evaluate", params)
            .await
            .map_err(|text| EvalFailure {
                text,
                compile_error: false,
            })?;
        if r.get("exceptionDetails").is_some() {
            let d = &r["exceptionDetails"];
            let text = d["exception"]["description"]
                .as_str()
                .or_else(|| d["text"].as_str());
            // A script that fails to compile is a SyntaxError with no stack frames. A
            // SyntaxError thrown while it runs (JSON.parse of data still loading) has frames
            // and may clear once the page settles.
            let compile_error = d["exception"]["className"] == "SyntaxError"
                && d["stackTrace"]["callFrames"]
                    .as_array()
                    .is_none_or(|f| f.is_empty());
            return Err(EvalFailure {
                text: text.unwrap_or("unknown exception").to_string(),
                compile_error,
            });
        }
        Ok(r["result"]["value"].clone())
    }

    pub async fn wait_for_text(&mut self, needle: &str) {
        // `body` is null until the first parse, and a fresh tab can be asked before that.
        let js = format!(
            "document.body !== null && document.body.innerText.includes({})",
            json!(needle)
        );
        self.wait_for_js(&js).await;
    }

    /// (role, name) of every node in the accessibility tree that has a name or a
    /// meaningful role.
    pub async fn ax_nodes(&mut self) -> Vec<(String, String)> {
        let r = self.send("Accessibility.getFullAXTree", json!({})).await;
        let pick = |n: &Value, k: &str| n[k]["value"].as_str().unwrap_or("").to_string();
        r["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (pick(n, "role"), pick(n, "name")))
            .collect()
    }

    /// Presses and releases one named key (a `KeyboardEvent.key` value).
    pub async fn press_key(&mut self, key: &str) {
        let (code, vk) = match key {
            "PageDown" => ("PageDown", 34),
            "PageUp" => ("PageUp", 33),
            "End" => ("End", 35),
            "Home" => ("Home", 36),
            "ArrowDown" => ("ArrowDown", 40),
            "ArrowUp" => ("ArrowUp", 38),
            "Tab" => ("Tab", 9),
            "ArrowRight" => ("ArrowRight", 39),
            "ArrowLeft" => ("ArrowLeft", 37),
            "Enter" => ("Enter", 13),
            " " => ("Space", 32),
            "Escape" => ("Escape", 27),
            _ => panic!("press_key: add {key} to the table"),
        };
        for kind in ["rawKeyDown", "keyUp"] {
            let p = json!({"type": kind, "key": key, "code": code, "windowsVirtualKeyCode": vk});
            self.send("Input.dispatchKeyEvent", p).await;
        }
    }

    /// Enter as a keyboard user presses it on a focused button: the key event carries
    /// its text, so Chrome runs the button's activation (a bare raw key down does not).
    pub async fn press_enter_to_activate(&mut self) {
        for kind in ["keyDown", "keyUp"] {
            let mut p =
                json!({"type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13});
            if kind == "keyDown" {
                p["text"] = json!("\r");
            }
            self.send("Input.dispatchKeyEvent", p).await;
        }
    }

    /// A real (trusted) mouse click at the centre of the first element matching
    /// `selector`, as a person's click: `element.click()` is not trusted and the page
    /// ignores it.
    pub async fn click(&mut self, selector: &str) {
        let js = format!(
            "(() => {{ const e = document.querySelector({sel}); e.scrollIntoView({{block: 'center'}}); \
             const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }})()",
            sel = json!(selector)
        );
        let at = self.eval(&js).await;
        let (x, y) = (at[0].as_f64().unwrap(), at[1].as_f64().unwrap());
        for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
            let p = json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1});
            self.send("Input.dispatchMouseEvent", p).await;
        }
    }

    /// Types `text` into the element matching `selector`, at the end of what it holds,
    /// as the browser's own text insertion (fires a trusted `input` event).
    pub async fn type_into(&mut self, selector: &str, text: &str) {
        let js = format!(
            "(() => {{ const e = document.querySelector({sel}); e.focus(); \
             e.setSelectionRange(e.value.length, e.value.length); return true; }})()",
            sel = json!(selector)
        );
        self.eval(&js).await;
        self.send("Input.insertText", json!({"text": text})).await;
    }

    /// Inserts `text` at the current selection of the focused element.
    pub async fn insert_text(&mut self, text: &str) {
        self.send("Input.insertText", json!({"text": text})).await;
    }

    /// Saves a PNG of the viewport to `path`.
    pub async fn screenshot(&mut self, path: &Path) {
        let data = self.screenshot_base64().await;
        std::fs::write(path, base64_decode(&data)).unwrap();
    }

    /// The viewport as base64 PNG, for a test that decodes it in the page.
    pub async fn screenshot_base64(&mut self) -> String {
        let r = self
            .send("Page.captureScreenshot", json!({"format": "png"}))
            .await;
        r["data"].as_str().unwrap().to_string()
    }

    /// Console errors and uncaught exceptions seen so far. A round trip first, then
    /// whatever is still queued on the socket, so late events are not missed.
    pub async fn console_errors(&mut self) -> Vec<String> {
        self.send("Runtime.evaluate", json!({"expression": "0"}))
            .await;
        while let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_millis(300), self.ws.next()).await
        {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                self.note_event(&v);
            }
        }
        self.errors.clone()
    }
}

fn base64_decode(s: &str) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("bad base64"),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}
