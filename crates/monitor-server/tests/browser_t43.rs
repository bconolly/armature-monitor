//! A hook-posted edit is marked "hook edit" in the code panel, and a transcript edit is not
//! (real Chrome, real server, fake hook token). Skips with a message when no Chrome is installed.

mod common;

use common::browser::Browser;
use common::rig::{Rig, DEV_ID};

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
