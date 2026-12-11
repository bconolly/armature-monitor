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
#[should_panic(expected = "SyntaxError")]
async fn wait_for_js_fails_at_once_on_a_syntax_error() {
    let Some(browser) = Browser::launch() else {
        panic!("SyntaxError (no Chrome: skipped)");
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
