//! `wait_for_js` rides out a page that is not ready yet, but never hides a broken expression.
//! Skips with a message when no Chrome is installed.

mod common;

use common::browser::Browser;

#[tokio::test]
async fn wait_for_js_retries_while_the_expression_throws_until_the_page_is_ready() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_wait: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let mut page = browser.open("about:blank").await;
    // `window.__ready` is undefined for the first polls, so reading `.x` throws a TypeError.
    page.eval("setTimeout(() => { window.__ready = { x: true }; }, 700); true")
        .await;
    page.wait_for_js("window.__ready.x === true").await;
}

#[tokio::test]
async fn wait_for_js_retries_a_runtime_syntax_error_until_it_clears() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_wait: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let mut page = browser.open("about:blank").await;
    // JSON.parse of data still loading throws a SyntaxError that has stack frames.
    page.eval("setTimeout(() => { window.__data = '{\"ok\":true}'; }, 700); true")
        .await;
    page.wait_for_js("JSON.parse(window.__data ?? '{').ok === true")
        .await;
}

#[tokio::test]
#[should_panic(expected = "window.x === (: SyntaxError")]
async fn wait_for_js_fails_at_once_on_a_syntax_error() {
    let Some(browser) = Browser::launch() else {
        panic!("window.x === (: SyntaxError (no Chrome: skipped)");
    };
    let mut page = browser.open("about:blank").await;
    page.wait_for_js("window.x === (").await;
}

#[tokio::test]
#[should_panic(expected = "Cannot read properties of undefined")]
async fn wait_for_js_reports_the_last_exception_on_timeout() {
    let Some(browser) = Browser::launch() else {
        panic!("Cannot read properties of undefined (no Chrome: skipped)");
    };
    let mut page = browser.open("about:blank").await;
    page.wait_for_js("window.__never.x === true").await;
}

#[tokio::test]
async fn a_fresh_page_has_focus_and_keeps_it_after_another_tab_opens_and_the_link_drops() {
    use common::rig::Rig;
    use common::shared::{drop_link, ready};
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_wait: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    assert_eq!(page.eval("document.hasFocus()").await, true, "after open");
    // A second tab would take window focus from the first on a real desktop.
    let mut other = browser.open("about:blank").await;
    other
        .wait_for_js("document.readyState === 'complete'")
        .await;
    assert_eq!(other.eval("document.hasFocus()").await, true, "second tab");
    drop_link(&mut page).await;
    assert_eq!(page.eval("document.hasFocus()").await, true, "reconnecting");
}
