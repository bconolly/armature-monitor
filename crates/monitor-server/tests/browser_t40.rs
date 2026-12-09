//! No `docs/plan/` in a real headless Chrome against the real server (AC-39): the banner says
//! so, no gate button and no editor are offered, the lane explains how to get a plan, agents
//! and edits still update, and a plan created later brings everything in without a reload.
//! Skips with a message when no Chrome is installed.

mod common;

use std::path::PathBuf;

use common::browser::{Browser, Page};
use common::rig::{Rig, DEV_ID};

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n";
const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | building | 0 | base: abc |\n";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_t40: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

async fn shot(page: &mut Page, name: &str) {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&out).unwrap();
    let png = out.join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

/// True when the element is in the page's layout, which `hidden` or an absent node is not.
const SHOWN: &str = "((s) => { const e = document.querySelector(s); \
    return !!e && e.getClientRects().length > 0; })";

#[tokio::test]
async fn with_no_plan_dir_the_page_offers_no_approval_and_a_plan_created_later_brings_it_in() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.append_edit_by(DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.querySelectorAll('#code [role=tab]').length === 1 \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    page.eval("window.__marker = 'no reload'").await;

    // The explanation is on the page, and nothing offers Approve or Save.
    let banner = page
        .eval("document.getElementById('banner').textContent")
        .await;
    assert!(banner
        .as_str()
        .unwrap()
        .contains("No plan found in docs/plan/"));
    let lane = page
        .eval("document.getElementById('lane').textContent")
        .await;
    assert!(lane.as_str().unwrap().contains("docs/plan/plan.md"));
    assert_eq!(
        page.eval("document.getElementById('gate').children.length")
            .await,
        0
    );
    for sel in ["#gate-button", "#editor", "#editor-save", "#editor-text"] {
        let js = format!("{SHOWN}({})", serde_json::json!(sel));
        assert_eq!(
            page.eval(&js).await,
            false,
            "{sel} is on screen with no plan"
        );
    }
    assert!(page.console_errors().await.is_empty());
    shot(&mut page, "t40-no-plan.png").await;

    // Agents and edits still update.
    rig.append_edit_by(DEV_ID, "src/a.rs", "let a = 1;", "let a = 2;");
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 2")
        .await;

    // The plan appears after start: no reload, and the explanation goes.
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    page.wait_for_js(
        "!!document.querySelector('#gate-button') \
         && document.getElementById('banner').textContent === '' \
         && document.querySelectorAll('#editor-docs button').length > 0 \
         && document.querySelectorAll('#lane li').length > 0",
    )
    .await;
    assert_eq!(
        page.eval("window.__marker").await,
        "no reload",
        "the page was reloaded"
    );
    for sel in ["#gate-button", "#editor", "#editor-text"] {
        let js = format!("{SHOWN}({})", serde_json::json!(sel));
        assert_eq!(
            page.eval(&js).await,
            true,
            "{sel} is missing once a plan exists"
        );
    }
    assert!(page.console_errors().await.is_empty());
    shot(&mut page, "t40-plan-appears.png").await;

    // The plan goes away while focus is in the editor: focus must land on the banner, not drop
    // to the page body.
    page.eval("document.querySelector('#editor-docs button').click()")
        .await;
    page.wait_for_js("!document.getElementById('editor-text').disabled")
        .await;
    page.eval("document.getElementById('editor-text').focus()")
        .await;
    assert_eq!(
        page.eval("document.activeElement.id").await,
        "editor-text",
        "the textarea took focus"
    );
    std::fs::remove_dir_all(rig.project().join("docs/plan")).unwrap();
    page.wait_for_js(
        "!document.querySelector('#gate-button') \
         && document.getElementById('banner').textContent.includes('No plan found')",
    )
    .await;
    assert_eq!(
        page.eval("document.activeElement.id").await,
        "banner",
        "focus fell out of the hidden editor"
    );
    assert!(page.console_errors().await.is_empty());
}
