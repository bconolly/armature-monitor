//! A dropped socket in a real headless Chrome against the real server (AC-40, AC-41, AC-42):
//! the header and banner, "last known" marks, Approve and Save disabled, no write sent while
//! down or after the link returns, and a fresh snapshot putting everything back without a
//! reload. The drop is made by a page-side wrapper around `WebSocket` (installed before the
//! page's own scripts): it closes the live socket and, while `__down` is set, offers each new
//! socket no token, so the server refuses the upgrade and the client's own back-off and retry
//! code is what runs. Skips with a message when no Chrome is installed.

mod common;

use std::path::PathBuf;

use common::browser::{Browser, Page, PageSetup};
use common::rig::{Rig, DEV_ID};
use serde_json::json;

const PLAN: &str =
    "# Plan\n\nBuild the thing.\n\n## Planning gate checklist\n\n- [ ] Plan approved\n";
const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | building | 0 | base: abc |\n";

/// Records every socket and every request the page opens, and lets a test choose whether new
/// sockets can reach the server.
const WATCH: &str = "(() => { \
  const O = window.WebSocket; window.__down = false; window.__socks = []; window.__urls = []; window.__reqs = []; \
  window.WebSocket = function (u, p) { window.__urls.push(u); \
    const s = new O(u, window.__down ? ['monitor'] : p); window.__socks.push(s); return s; }; \
  window.WebSocket.prototype = O.prototype; \
  for (const k of ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED']) window.WebSocket[k] = O[k]; \
  const open = XMLHttpRequest.prototype.open; \
  XMLHttpRequest.prototype.open = function (m, u) { window.__reqs.push(m + ' ' + u); return open.apply(this, arguments); }; \
})();";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_t39: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

async fn ready(browser: &Browser, rig: &Rig) -> Page {
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    rig.append_edit_by(DEV_ID, "src/b.rs", "", "fn b() {}");
    rig.append_edit_by(DEV_ID, "src/a.rs", "let a = 1;", "let a = 2;");
    let setup = PageSetup {
        init_scripts: vec![WATCH.to_string()],
        ..PageSetup::default()
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.querySelectorAll('#code [role=tab]').length === 2 \
         && !!document.querySelector('#gate-button') \
         && document.querySelectorAll('#editor-docs button').length > 0 \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    page.eval("window.__marker = 'no reload'").await;
    page
}

/// Closes the live socket; every retry fails until `__down` is cleared.
async fn drop_link(page: &mut Page) {
    page.eval("(() => { window.__down = true; window.__socks[window.__socks.length - 1].close(); return true; })()")
        .await;
    page.wait_for_js(
        "/Reconnecting \\(attempt [2-9]\\)/.test(document.getElementById('status').textContent)",
    )
    .await;
}

/// A screenshot with `selector` scrolled to the top of the window (the page itself when empty).
async fn shot(page: &mut Page, name: &str, selector: &str) {
    let js = format!(
        "(() => {{ const e = document.querySelector({} || 'body'); e.scrollIntoView(); return true; }})()",
        json!(selector)
    );
    page.eval(&js).await;
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&out).unwrap();
    let png = out.join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

#[tokio::test]
async fn a_dropped_socket_marks_the_page_and_disables_writes_and_a_fresh_snapshot_restores_it() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;

    // A reviewed edit, so Save is enabled while the link is up.
    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    assert_eq!(
        page.eval("document.getElementById('banner').offsetParent === null")
            .await,
        json!(true),
        "no banner while live"
    );
    let reqs_before = page.eval("window.__reqs.length").await;

    drop_link(&mut page).await;
    // AC-40: header with the attempt, banner with the last-data time, controls off.
    let down = page
        .eval(
            "(() => { const q = s => document.querySelector(s); \
             const mark = e => getComputedStyle(e, '::after').content; \
             return { root: document.documentElement.dataset.connection, \
               status: q('#status').textContent, banner: q('#banner').innerText, \
               shown: q('#banner').offsetParent !== null, \
               gate: q('#gate-button').disabled, save: q('#editor-save').disabled, \
               crab: mark(q('#roster li')), tab: mark(q('#code [role=tab]')), \
               tabs: document.querySelectorAll('#code [role=tab]').length, \
               crabs: document.querySelectorAll('#roster li').length }; })()",
        )
        .await;
    assert_eq!(down["root"], json!("reconnecting"), "{down}");
    assert!(
        down["status"]
            .as_str()
            .unwrap()
            .starts_with("Reconnecting (attempt "),
        "{down}"
    );
    let banner = down["banner"].as_str().unwrap();
    assert!(
        banner.contains("Connection lost. Showing last known state from "),
        "{down}"
    );
    assert!(banner.contains(" UTC."), "{down}");
    assert_eq!(down["shown"], json!(true), "{down}");
    assert_eq!(
        (down["gate"].clone(), down["save"].clone()),
        (json!(true), json!(true)),
        "{down}"
    );
    assert!(
        down["crab"].as_str().unwrap().contains("last known"),
        "{down}"
    );
    assert!(
        down["tab"].as_str().unwrap().contains("last known"),
        "{down}"
    );
    assert_eq!(down["tabs"], json!(2), "last known state stays on screen");
    shot(&mut page, "t39-reconnecting-banner.png", "").await;
    shot(&mut page, "t39-reconnecting-save-disabled.png", "#editor").await;

    // Real clicks on the disabled controls send nothing.
    page.click("#gate-button").await;
    page.click("#editor-save").await;
    assert_eq!(page.eval("window.__reqs.length").await, reqs_before);

    // The server moves on while the page cannot hear it.
    rig.append_edit_by(DEV_ID, "src/c.rs", "", "fn c() {}");
    page.eval("window.__down = false").await;
    // AC-41: the next try reaches the server; its snapshot clears the banner and re-enables
    // the controls, with the new file shown, and the page was never reloaded.
    page.wait_for_js("document.documentElement.dataset.connection === 'live'")
        .await;
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 3")
        .await;
    let up = page
        .eval(
            "(() => { const q = s => document.querySelector(s); return { \
             status: q('#status').textContent, shown: q('#banner').offsetParent !== null, \
             gate: q('#gate-button').disabled, save: q('#editor-save').disabled, \
             marker: window.__marker, crab: getComputedStyle(q('#roster li'), '::after').content }; })()",
        )
        .await;
    assert_eq!(up["status"], json!("Connected."), "{up}");
    assert_eq!(up["shown"], json!(false), "{up}");
    assert_eq!(
        (up["gate"].clone(), up["save"].clone()),
        (json!(false), json!(false)),
        "{up}"
    );
    assert_eq!(up["marker"], json!("no reload"), "{up}");
    assert!(!up["crab"].as_str().unwrap().contains("last known"), "{up}");

    // AC-42: nothing was sent on its own, down or after, and the token never rode a URL.
    let after = page
        .eval(&format!("window.__reqs.slice({reqs_before})"))
        .await;
    let writes: Vec<_> = after
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| !r.as_str().unwrap().starts_with("GET "))
        .collect();
    assert!(writes.is_empty(), "writes sent: {writes:?}");
    let urls = page.eval("window.__urls").await;
    let urls = urls.as_array().unwrap();
    assert!(urls.len() >= 3, "retried more than once: {urls:?}");
    assert!(
        urls.iter()
            .all(|u| !u.as_str().unwrap().contains(['?', '='])),
        "no token in a URL: {urls:?}"
    );
    shot(&mut page, "t39-reconnected.png", "").await;
    shot(&mut page, "t39-reconnected-save-enabled.png", "#editor").await;
}

#[tokio::test]
async fn an_open_approval_dialog_is_closed_by_a_drop_and_does_not_come_back() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    page.click("#gate-button").await;
    page.wait_for_js("document.getElementById('gate-dialog').open && !document.getElementById('gate-approve').disabled")
        .await;
    let reqs_before = page.eval("window.__reqs.length").await;

    drop_link(&mut page).await;
    let down = page
        .eval("[document.getElementById('gate-dialog').open, document.getElementById('gate-approve').disabled, document.getElementById('gate').innerText]")
        .await;
    assert_eq!(down[0], json!(false), "{down}");
    assert_eq!(down[1], json!(true), "{down}");
    assert!(
        down[2].as_str().unwrap().contains("connection dropped"),
        "{down}"
    );
    let focus = page
        .eval("[document.activeElement === document.body, document.activeElement.id]")
        .await;
    assert_eq!(
        focus,
        json!([false, "gate"]),
        "focus fell to the page: {focus}"
    );
    shot(&mut page, "t39-dialog-closed-by-drop.png", "").await;

    page.eval("window.__down = false").await;
    page.wait_for_js("document.documentElement.dataset.connection === 'live'")
        .await;
    let up = page
        .eval("[document.getElementById('gate-dialog').open, document.getElementById('gate-button').disabled]")
        .await;
    assert_eq!(up, json!([false, false]));
    let after = page
        .eval(&format!(
            "window.__reqs.slice({reqs_before}).filter(r => !r.startsWith('GET '))"
        ))
        .await;
    assert_eq!(after, json!([]), "no approval sent");
}
