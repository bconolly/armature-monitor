//! A hook-posted edit is marked "hook edit" in the code panel, and a transcript edit is not
//! (real Chrome, real server, fake hook token). Skips with a message when no Chrome is installed.

mod common;

use common::browser::Browser;
use common::rig::{Rig, DEV_ID};
use common::shared::contrast_js;
use serde_json::Value;

const HOOK_EDIT: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_use_id":"t1",
    "tool_input":{"file_path":"/p/hooked.rs","old_string":"a","new_string":"b"}}"#;

#[tokio::test]
async fn a_hook_edit_tab_says_hook_edit_and_a_transcript_tab_does_not() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_t43: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start();
    rig.append_edit_by(DEV_ID, "src/real.rs", "", "fn real() {}");
    assert_eq!(rig.post_hook(HOOK_EDIT), 204);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.querySelectorAll('#code [role=tab]').length === 2",
    )
    .await;
    let marks = page
        .eval(
            "[...document.querySelectorAll('#code [role=tab]')].map(t => \
             [t.dataset.path, [...t.querySelectorAll('.src')].map(m => m.textContent)])",
        )
        .await;
    let marks: Vec<(String, Vec<String>)> = serde_json::from_value(marks).unwrap();
    for (path, got) in marks {
        let want: Vec<String> = if path.ends_with("hooked.rs") {
            vec!["hook edit".into()]
        } else {
            vec![]
        };
        assert_eq!(got, want, "{path}");
    }
}

/// Judges the `hook edit` node: contrast as rendered (the S5 script) and axe's colour-contrast.
async fn assert_marker_contrast(page: &mut common::browser::Page, state: &str) {
    let r = page.eval(&contrast_js()).await;
    let rows = r["out"].as_array().unwrap();
    let mark: Vec<&Value> = rows
        .iter()
        .filter(|x| x[0].as_str().unwrap().starts_with("src: hook edit"))
        .collect();
    assert_eq!(
        mark.len(),
        1,
        "{state}: the marker was not judged: {rows:?}"
    );
    let ratio = mark[0][1].as_f64().unwrap();
    assert!(ratio >= 4.5, "{state}: hook edit is {ratio}:1");
    let low: Vec<_> = rows
        .iter()
        .filter(|x| x[1].as_f64().unwrap() < 4.5)
        .collect();
    assert!(low.is_empty(), "{state}: under 4.5:1: {low:?}");
    let axe = page.axe(state).await;
    let bad: Vec<_> = axe["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["id"] == "color-contrast")
        .collect();
    assert!(bad.is_empty(), "{state}: axe color-contrast: {bad:?}");
}

#[tokio::test]
async fn the_hook_edit_marker_is_readable_on_a_selected_and_an_unselected_tab() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_t43: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start();
    assert_eq!(rig.post_hook(HOOK_EDIT), 204);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.querySelectorAll('#code [role=tab]').length === 1",
    )
    .await;
    let sel =
        "document.querySelector('#code [data-path$=\"hooked.rs\"]').getAttribute('aria-selected')";
    assert_eq!(page.eval(sel).await, "true");
    assert_marker_contrast(&mut page, "hook tab selected").await;

    // A later edit to another file takes the active tab, leaving the hook tab unselected.
    rig.append_edit_by(DEV_ID, "src/real.rs", "", "fn real() {}");
    page.wait_for_js(
        "document.querySelectorAll('#code [role=tab]').length === 2 \
         && document.querySelector('#code [data-path$=\"hooked.rs\"]').getAttribute('aria-selected') === 'false'",
    )
    .await;
    assert_marker_contrast(&mut page, "hook tab unselected").await;
}
