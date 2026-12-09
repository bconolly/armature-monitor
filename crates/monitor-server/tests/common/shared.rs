//! Helpers used by more than one browser test: the socket watcher, the monitor page wait,
//! the dropped-link step and the screenshot writer.

use std::path::PathBuf;

use super::browser::{Browser, Page, PageSetup};
use super::rig::{Rig, DEV_ID};

/// Records every socket and every request the page opens, and lets a test choose whether new
/// sockets can reach the server (while `__down` is set each new socket offers no token, so the
/// server refuses the upgrade and the client's own back-off and retry code is what runs).
pub const WATCH: &str = "(() => { \
  const O = window.WebSocket; window.__down = false; window.__socks = []; window.__urls = []; window.__reqs = []; \
  window.WebSocket = function (u, p) { window.__urls.push(u); \
    const s = new O(u, window.__down ? ['monitor'] : p); window.__socks.push(s); return s; }; \
  window.WebSocket.prototype = O.prototype; \
  for (const k of ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED']) window.WebSocket[k] = O[k]; \
  const open = XMLHttpRequest.prototype.open; \
  XMLHttpRequest.prototype.open = function (m, u) { window.__reqs.push(m + ' ' + u); return open.apply(this, arguments); }; \
})();";

pub const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n";
pub const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | building | 0 | base: abc |\n";

/// Page condition for a fully loaded monitor: live, two edit tabs, a gate button, the editor's
/// document list, a crab, a lane row and no running animation.
pub const MONITOR_READY: &str = "document.documentElement.dataset.connection === 'live' \
    && document.querySelectorAll('#code [role=tab]').length === 2 \
    && !!document.querySelector('#gate-button') \
    && document.querySelectorAll('#editor-docs button').length > 0 \
    && document.querySelectorAll('#roster li').length > 0 \
    && document.querySelectorAll('#lane li').length > 0 \
    && document.getAnimations().every(a => a.playState !== 'running')";

/// A plan, a progress file and two edits, then the page open with `init_scripts` and waited on.
pub async fn ready_with(browser: &Browser, rig: &Rig, init_scripts: Vec<String>) -> Page {
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    rig.append_edit_by(DEV_ID, "src/b.rs", "", "fn b() {}");
    rig.append_edit_by(DEV_ID, "src/a.rs", "let a = 1;", "let a = 2;");
    let setup = PageSetup {
        init_scripts,
        ..PageSetup::default()
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    page.wait_for_js(MONITOR_READY).await;
    page.eval("window.__marker = 'no reload'").await;
    page
}

/// `ready_with` plus the socket watcher.
pub async fn ready(browser: &Browser, rig: &Rig) -> Page {
    ready_with(browser, rig, vec![WATCH.to_string()]).await
}

/// Closes the live socket; every retry fails until `__down` is cleared.
pub async fn drop_link(page: &mut Page) {
    page.eval("(() => { window.__down = true; window.__socks[window.__socks.length - 1].close(); return true; })()")
        .await;
    page.wait_for_js(
        "/Reconnecting \\(attempt [2-9]\\)/.test(document.getElementById('status').textContent)",
    )
    .await;
}

/// The proof directory: `ARMATURE_PROOF_DIR`, else the system temp directory.
pub fn proof_dir() -> PathBuf {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&out).unwrap();
    out
}

/// A screenshot with `selector` scrolled to the top of the window (the page itself when empty).
pub async fn shot(page: &mut Page, name: &str, selector: &str) {
    let js = format!(
        "(() => {{ const e = document.querySelector({} || 'body'); e.scrollIntoView(); return true; }})()",
        serde_json::json!(selector)
    );
    page.eval(&js).await;
    let png = proof_dir().join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}
