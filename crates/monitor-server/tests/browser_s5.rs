//! Slice S5 verification in a real headless Chrome against the real server, on temp projects
//! with fake content: the vendored axe-core in every state AC-30 names, then widths, the
//! keyboard walk, contrast, a dropped socket and no plan. Skips with a message when no Chrome
//! is installed. Chrome cannot start inside a macOS sandbox.

mod common;

use std::process::Command;

use common::browser::{Browser, Page, AXE_PATH};
use common::rig::Rig;
use common::shared::{drop_link, ready, ready_with};
use serde_json::{json, Value};

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s5: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

const VENDOR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vendor");
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

// ---- the vendored file: integrity, notices, and that nothing serves or ships it ----------

fn hash_check(dir: &str, record: &str) -> std::process::Output {
    // The same shell hashing as scripts/dist-hash.sh: sha256sum, else shasum -a 256.
    let script = "if command -v sha256sum >/dev/null 2>&1; then sha256sum -c \"$1\"; \
                  else shasum -a 256 -c \"$1\"; fi";
    Command::new("sh")
        .args(["-c", script, "sh", record])
        .current_dir(dir)
        .output()
        .expect("run the hash check")
}

#[test]
fn the_vendored_axe_file_matches_its_recorded_sha256_and_keeps_its_notices() {
    let o = hash_check(VENDOR, &format!("{VENDOR}/axe-core.sha256"));
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let src = std::fs::read_to_string(AXE_PATH).unwrap();
    assert!(src.starts_with("/*! axe v4.14.1"), "version banner");
    // The notice wraps across comment lines, so compare the header with the comment marks gone.
    let header: String = src[..src.find("*/").unwrap()]
        .split_whitespace()
        .filter(|w| *w != "*")
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        header.contains("Mozilla Public License, v. 2.0"),
        "MPL notice kept"
    );
    assert!(header.contains("This entire copyright notice must appear in every copy"));
    let dir = format!("{VENDOR}/axe-core-4.14.1");
    let lic = std::fs::read_to_string(format!("{dir}/LICENSE")).unwrap();
    assert!(lic.starts_with("Mozilla Public License, version 2.0"));
    assert!(
        !std::fs::read_to_string(format!("{dir}/LICENSE-3RD-PARTY.txt"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_changed_axe_file_fails_the_hash_check() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("axe-core-4.14.1");
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = std::fs::read(AXE_PATH).unwrap();
    bytes.push(b' ');
    std::fs::write(dir.join("axe.min.js"), bytes).unwrap();
    let rec = format!("{VENDOR}/axe-core.sha256");
    let o = hash_check(scratch.path().to_str().unwrap(), &rec);
    assert!(!o.status.success(), "a one-byte change must fail");
}

#[test]
fn the_server_embeds_no_vendor_or_axe_path_and_only_tests_read_the_file() {
    let src = |p: &str| std::fs::read_to_string(format!("{ROOT}/{p}")).unwrap();
    let assets = src("crates/monitor-server/src/http/static_files.rs");
    for needle in ["vendor", "axe.min", "axe-core", "axe_core"] {
        assert!(
            !assets.contains(needle),
            "static_files.rs mentions {needle}"
        );
    }
    for page in ["web/index.html", "web/boot.js"] {
        assert!(
            !src(page).contains("axe-core") && !src(page).contains("axe.min"),
            "{page}"
        );
    }
    // No server or client source reads the vendor tree.
    for dir in ["crates/monitor-server/src", "crates/monitor-client/src"] {
        let out = Command::new("grep")
            .args(["-rIl", "tests/vendor", &format!("{ROOT}/{dir}")])
            .output()
            .unwrap();
        assert!(out.stdout.is_empty(), "{dir} reads the vendor tree");
    }
    // Nothing the server serves carries the axe banner.
    let out = Command::new("grep")
        .args(["-rIl", "axe v4", &format!("{ROOT}/web")])
        .output()
        .unwrap();
    assert!(out.stdout.is_empty(), "axe found under web/");
}

#[tokio::test]
async fn the_running_server_answers_404_for_axe_and_vendor_paths() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    for path in [
        "/axe.min.js",
        "/vendor/axe-core-4.14.1/axe.min.js",
        "/tests/vendor/axe-core-4.14.1/axe.min.js",
        "/pkg/axe.min.js",
    ] {
        let js = format!("fetch({}).then(r => r.status)", json!(path));
        assert_eq!(page.eval(&js).await, json!(404), "{path}");
    }
    assert_eq!(page.eval("typeof window.axe").await, json!("undefined"));
}

// ---- axe in every state ------------------------------------------------------------------

/// Fails on serious or critical violations; reports the rest. Also proves axe ran and the
/// page is not blank, so a missing injection cannot read as zero violations.
async fn assert_axe_clean(page: &mut Page, state: &str) -> Value {
    let r = page.axe(state).await;
    assert!(r["passes"].as_u64().unwrap() > 10, "{state}: axe ran: {r}");
    assert!(page.text().await.len() > 40, "{state}: page is blank");
    let bad: Vec<String> = r["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| matches!(v["impact"].as_str(), Some("serious" | "critical")))
        .map(|v| {
            let nodes: Vec<String> = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .take(3)
                .map(|n| format!("{} {}", n["target"], n["message"]))
                .collect();
            format!("{} {} {}: {:?}", v["id"], v["impact"], v["help"], nodes)
        })
        .collect();
    assert!(bad.is_empty(), "{state}: serious or critical: {bad:#?}");
    eprintln!(
        "AXE {state}: passes={} violations={} incomplete={}\n  violations: {}\n  incomplete: {}",
        r["passes"],
        r["violations"].as_array().unwrap().len(),
        r["incomplete"].as_array().unwrap().len(),
        r["violations"],
        r["incomplete"]
    );
    r
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_in_monitor_dialog_and_editor_states() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    assert_axe_clean(&mut page, "monitor").await;

    page.click("#gate-button").await;
    page.wait_for_js(
        "document.getElementById('gate-dialog').open \
         && document.getElementById('gate-plan').innerText.length > 0",
    )
    .await;
    assert_axe_clean(&mut page, "dialog open").await;
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;

    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    assert_axe_clean(&mut page, "editor").await;
    assert!(page.console_errors().await.is_empty());
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_while_reconnecting() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    drop_link(&mut page).await;
    assert_axe_clean(&mut page, "reconnecting").await;
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_with_no_plan() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.append_edit_by(common::rig::DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.getElementById('banner').textContent.includes('No plan found in docs/plan/') \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    assert_axe_clean(&mut page, "no plan").await;
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_with_no_webgpu() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let page = ready_with(
        &browser,
        &rig,
        vec!["delete Navigator.prototype.gpu;".into()],
    );
    let mut page = page.await;
    page.wait_for_js("document.querySelectorAll('#stage [role=alert]').length === 1")
        .await;
    assert_axe_clean(&mut page, "no WebGPU").await;
}

#[tokio::test]
async fn axe_reports_a_known_fault_so_the_check_can_fail() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    // DOM calls and CSSOM, because the page's CSP blocks inline style attributes.
    page.eval(
        "(() => { const top = document.getElementById('top'); \
         const img = document.createElement('img'); img.src = 'data:,x'; top.append(img); \
         top.append(document.createElement('button')); \
         const p = document.createElement('p'); p.textContent = 'faint words'; \
         p.style.color = '#ccc'; p.style.backgroundColor = '#fff'; top.append(p); return true; })()",
    )
    .await;
    let r = page.axe("positive control").await;
    let impact = |id: &str| {
        r["violations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .map(|v| v["impact"].clone())
    };
    assert_eq!(impact("image-alt"), Some(json!("critical")), "{r}");
    assert_eq!(impact("button-name"), Some(json!("critical")), "{r}");
    assert_eq!(impact("color-contrast"), Some(json!("serious")), "{r}");
}
