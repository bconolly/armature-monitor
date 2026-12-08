//! Spike: proves a headless Chrome can be driven against the real server.
//! Skips with a message when no Chrome is installed, so CI without one stays green.

mod common;

use common::browser::Browser;
use common::rig::Rig;

#[tokio::test]
async fn headless_chrome_reads_the_live_page() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_smoke: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    // The follower starts at the end of each transcript, so write after the page connects.
    rig.append_text("working");
    page.wait_for_text("developer").await;
    rig.append_edit("src/parser.rs", "fn parse() { todo!() }");

    // DOM text, and the agent's name beside its state.
    page.wait_for_text("src/parser.rs").await;
    let text = page.text().await;
    assert!(text.contains("developer"), "{text}");

    // Accessibility tree: roles and names, not only text.
    let ax = page.ax_nodes().await;
    assert!(
        ax.iter().any(|(r, n)| r == "heading" && n == "Agents"),
        "{ax:?}"
    );
    assert!(ax.iter().any(|(r, _)| r == "status"), "{ax:?}");

    // The page updates without a reload when the transcript grows (AC-13 mechanism),
    // and the new text is the file being written (AC-6 mechanism: file plus agent).
    rig.append_edit("src/second.rs", "fn second() {}");
    page.wait_for_text("src/second.rs").await;

    // Keyboard: a tall page scrolls on PageDown, and Home takes it back (AC-13 keyboard scroll).
    page.eval("document.body.style.minHeight='5000px'; window.scrollY")
        .await;
    page.press_key("PageDown").await;
    page.wait_for_js("window.scrollY > 0").await;
    page.press_key("Home").await;
    page.wait_for_js("window.scrollY === 0").await;

    let shot = rig.dir().join("smoke.png");
    page.screenshot(&shot).await;
    let png = std::fs::read(&shot).unwrap();
    assert_eq!(&png[1..4], b"PNG");

    // The server has no favicon, so Chrome logs one 404 for it. That is the only
    // console error the S1 page may produce; any other one fails the test.
    let errors: Vec<_> = page
        .console_errors()
        .await
        .into_iter()
        .filter(|e| !e.contains("/favicon.ico"))
        .collect();
    assert!(errors.is_empty(), "console errors: {errors:?}");
}

/// A mistyped `CHROME` must fail the run loudly, not skip every browser test.
#[test]
#[should_panic(expected = "is not a file")]
fn a_bad_explicit_chrome_path_panics() {
    common::browser::resolve_chrome(Some("/no/such/chrome".into()));
}

#[test]
fn no_explicit_chrome_path_falls_back_to_the_search() {
    // Whatever the machine has, an unset variable never panics.
    let _ = common::browser::resolve_chrome(None);
}
