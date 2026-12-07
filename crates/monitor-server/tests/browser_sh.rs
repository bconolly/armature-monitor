//! Hardening proof screenshots in a real headless Chrome against the real server: an owner
//! acceptance in progress.md shown as claimed, and the gate with an unreadable approval
//! marker. Fake content only, on a temp project. Skips with a message when no Chrome is
//! installed. Chrome cannot start inside a macOS sandbox.

mod common;

use std::path::PathBuf;

use common::browser::{Browser, Page};
use common::rig::Rig;
use serde_json::json;

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | done |\n\
| T2 | S1 Walking skeleton | AC-2 | Serve the page | planned |\n\
| T3 | S1 Walking skeleton | AC-3 | Draw the lane | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n";

const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 2 | owner accepted sec-1, msg: \"looks fine\" |\n\
| T2 | done | 1 | code: PASS, sec: PASS |\n| T3 | building | 0 | base: abc |\n";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_sh: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

/// Screenshots go to `ARMATURE_PROOF_DIR` when the owner sets it in their own shell, else the rig's temp dir.
async fn shot(page: &mut Page, rig: &Rig, name: &str) {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rig.dir().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    let png = out.join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

#[tokio::test]
async fn an_owner_acceptance_row_is_labelled_claimed_and_an_unaccepted_done_row_is_not() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("owner acceptance claimed").await;
    let rows = page
        .eval(
            "[...document.querySelectorAll('#lane li')].map(li => [...li.children].map(c => c.innerText))",
        )
        .await;
    assert_eq!(
        rows,
        json!([
            [
                "Parse the transcript",
                "T1",
                "done, owner acceptance claimed"
            ],
            ["Serve the page", "T2", "done"],
            ["Draw the lane", "T3", "building"],
        ]),
        "{rows}"
    );
    page.eval("document.querySelector('#lane').scrollIntoView({block: 'start'})")
        .await;
    shot(&mut page, &rig, "sh-lane-claimed.png").await;
}

#[tokio::test]
async fn an_unreadable_approval_marker_is_one_distinct_status_with_no_button() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    rig.write_plan(PLAN);
    // A directory where the marker file belongs: the store refuses to read it.
    std::fs::create_dir(rig.project().join("docs/plan/APPROVED")).unwrap();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Approval marker unreadable").await;
    let gate = page
        .eval("document.querySelector('#gate').innerText.trim()")
        .await;
    assert_eq!(
        gate,
        json!("Approval marker unreadable: check docs/plan/APPROVED")
    );
    assert_eq!(
        page.eval("document.querySelectorAll('#gate button').length")
            .await,
        json!(0)
    );
    page.eval("window.scrollTo(0, 0)").await;
    shot(&mut page, &rig, "sh-gate-unreadable.png").await;
}
