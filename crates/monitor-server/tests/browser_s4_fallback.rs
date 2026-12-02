//! AC-38 in a real headless Chrome against the real server: with no WebGPU the page shows
//! one "WebGPU required" banner and no canvas, and everything else still works. Both
//! shapes of "no WebGPU" are covered: `navigator.gpu` missing, and present with no adapter.
//! Chrome cannot start inside a macOS sandbox.

mod common;

use common::browser::Page;
use common::browser::{Browser, LaunchFlag, PageSetup};
use common::rig::Rig;
use common::scene::{assert_console_errors, proof_dir};
use monitor_client::gpu::REQUIRED_TEXT;
use serde_json::json;

const NO_GPU: &str = "delete Navigator.prototype.gpu;";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s4: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Scene | AC-1 | Draw the crabs | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n- [x] Other item\n";
const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | building | 0 | base: abc |\n";

/// AC-38: the banner, no canvas, and the rest of the page working. The roster, code panel,
/// lane, gate and editor are each driven.
async fn assert_banner_and_working_page(page: &mut Page, rig: &Rig) {
    page.wait_for_text("Connected").await;
    page.wait_for_text(REQUIRED_TEXT).await;
    let banner = page
        .eval("[...document.querySelectorAll('[role=alert]')].filter(a => a.innerText.trim() !== '').map(a => [a.tagName, a.innerText, a.parentElement.id])")
        .await;
    assert_eq!(banner, json!([["P", REQUIRED_TEXT, "stage"]]), "{banner}");
    assert_eq!(
        page.eval("document.querySelectorAll('canvas').length")
            .await,
        json!(0),
        "no canvas is created"
    );

    // Roster and code panel follow the session.
    rig.append_text("writing");
    page.wait_for_text("working").await;
    rig.append_edit("src/scene.rs", "fn banner_page_works() {}");
    page.wait_for_text("src/scene.rs").await;
    assert!(page.text().await.contains("developer"));

    // Lane, then gate and editor.
    rig.write_progress(PROGRESS);
    rig.write_plan(PLAN);
    page.wait_for_text("Draw the crabs").await;
    page.wait_for_text("Review and approve plan").await;
    page.click("#gate-button").await;
    page.wait_for_js("document.getElementById('gate-dialog').open && document.getElementById('gate-plan').innerText.length > 0")
        .await;
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    page.wait_for_js("document.querySelectorAll('#editor-docs button').length > 0")
        .await;
    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    // The banner is still the only message about the scene.
    assert_eq!(
        page.eval("document.querySelectorAll('#stage [role=alert]').length")
            .await,
        json!(1)
    );
    assert_console_errors(page).await;
}

#[tokio::test]
async fn with_navigator_gpu_absent_one_banner_replaces_the_canvas_and_the_page_still_works() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let setup = PageSetup {
        init_scripts: vec![NO_GPU.to_string()],
        ..PageSetup::default()
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    assert_banner_and_working_page(&mut page, &rig).await;
    assert_eq!(
        page.eval("'gpu' in navigator").await,
        json!(false),
        "the shape under test"
    );
    page.eval(
        "window.scrollTo(0, 0); document.querySelector('#stage').scrollIntoView({block: 'center'})",
    )
    .await;
    let png = proof_dir(&rig).join("s4-no-webgpu.png");
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

#[tokio::test]
async fn with_navigator_gpu_present_but_no_adapter_the_same_banner_shows() {
    let Some(browser) = Browser::launch_with(&[LaunchFlag::DisableGpu]) else {
        eprintln!("SKIP browser_s4: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start_with_plan_dir();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    let adapter = page
        .eval("(async () => { if (!navigator.gpu) return 'no navigator.gpu'; return (await navigator.gpu.requestAdapter()) === null ? 'null' : 'adapter'; })()")
        .await;
    if adapter != json!("null") {
        eprintln!("SKIP browser_s4 null adapter: --disable-gpu left {adapter} here");
        return;
    }
    assert_banner_and_working_page(&mut page, &rig).await;
}
