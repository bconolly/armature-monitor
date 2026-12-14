//! Helpers used by more than one browser test: the socket watcher, the monitor page wait,
//! the dropped-link step and the screenshot writer.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;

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

/// Colours of every element, joined to one string, to compare two frames.
const COLOUR_SNAPSHOT: &str = "[...document.querySelectorAll('*')].map(e => { \
    const s = getComputedStyle(e); \
    return [s.color, s.backgroundColor, s.outlineColor, s.outlineStyle, s.borderTopColor, \
    s.borderTopStyle, s.opacity].join('/'); }).join('|')";

/// Waits until the page is at rest, so a computed-colour read is the steady-state value: no
/// animation or transition (including `CSSTransition`) is running or pending, and the colours
/// of every element are the same in two consecutive frames.
pub async fn settle(page: &mut Page) {
    page.wait_for_js(
        "document.getAnimations({ subtree: true }).every(a => a.playState === 'finished' \
         || a.playState === 'idle')",
    )
    .await;
    let stable = format!(
        "new Promise(done => {{ const snap = () => {COLOUR_SNAPSHOT}; let last = snap(), n = 0, frames = 0, t0 = performance.now(); \
         const step = () => {{ requestAnimationFrame(() => {{ const now = snap(); \
         if (++frames > 600 || performance.now() - t0 > 8000) return done(false); \
         if (now === last && ++n >= 2) return done(true); \
         if (now !== last) {{ last = now; n = 0; }} step(); }}); }}; step(); }})"
    );
    assert_eq!(
        page.eval(&stable).await,
        serde_json::json!(true),
        "the page's colours never came to rest"
    );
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

/// WCAG relative luminance and contrast ratio as JS (`lin`, `lum`, `ratio`, over `[r, g, b]`
/// arrays of 0..255). A script marks where it wants them with `/*WCAG*/`; `with_wcag` fills it in.
const WCAG: &str = "const lin = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; \
  const lum = c => 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]); \
  const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };";

pub fn with_wcag(script: &str) -> String {
    script.replace("/*WCAG*/", WCAG)
}

/// Every visible text node's colour against its composited background, as contrast ratios.
/// Elements over an image or gradient are listed apart, not judged. Colours of any syntax are
/// resolved through a canvas pixel.
const CONTRAST_SCRIPT: &str = r#"(() => {
  const cv = document.createElement('canvas'); cv.width = cv.height = 1;
  const cx = cv.getContext('2d', { willReadFrequently: true });
  const rgba = c => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = '#000'; cx.fillStyle = c;
    cx.fillRect(0, 0, 1, 1); const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]; };
  /*WCAG*/
  const over = (f, b) => [0, 1, 2].map(i => f[i] * f[3] + b[i] * (1 - f[3])).concat([1]);
  const bgOf = e => { const chain = []; for (let n = e; n; n = n.parentElement) chain.push(n);
    let bg = [255, 255, 255, 1], unknown = false;
    for (const n of chain.reverse()) { const s = getComputedStyle(n);
      if (s.backgroundImage !== 'none') unknown = true;
      const c = rgba(s.backgroundColor); if (c[3] > 0) bg = over(c, bg); }
    return [bg, unknown]; };
  const out = [], skipped = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let t; (t = walker.nextNode());) {
    if (!t.textContent.trim()) continue;
    const e = t.parentElement, s = getComputedStyle(e);
    if (e.closest('canvas, [aria-hidden=true], .visually-hidden, script, style') || e.getClientRects().length === 0
        || s.visibility === 'hidden' || e.closest('dialog:not([open])')) continue;
    // WCAG 1.4.3 exempts text in an inactive (disabled) control.
    if (e.closest('button:disabled, textarea:disabled')) { skipped.push('disabled: ' + (e.id || e.tagName)); continue; }
    const [bg, unknown] = bgOf(e); const fg = over(rgba(s.color), bg);
    const label = (e.id || e.className || e.tagName) + ': ' + t.textContent.trim().slice(0, 24);
    if (unknown) { skipped.push(label); continue; }
    out.push([label, Math.round(ratio(fg, bg) * 100) / 100]);
  }
  return { out, skipped };
})()"#;

/// Opens `name` in the editor and waits for its text. The document buttons exist before the
/// list is settled and go disabled while a (re)list or read is in flight, and a click on a
/// disabled button does nothing, so each try waits for an enabled button, clicks, and gives
/// the text a bounded time to arrive before it tries again.
pub async fn open_doc(page: &mut Page, name: &str) {
    const TRIES: u32 = 4;
    // The name goes into a CSS string and a JS string, so each is escaped for its own syntax.
    let css_name: String = name
        .chars()
        .map(|c| match c {
            '\\' | '"' => format!("\\{c}"),
            c if c.is_control() => format!("\\{:x} ", u32::from(c)),
            c => c.to_string(),
        })
        .collect();
    let button = format!("#editor-docs button[data-doc=\"{css_name}\"]");
    let enabled = format!(
        "!!document.querySelector({})",
        json!(format!("{button}:not(:disabled)"))
    );
    let loaded = format!(
        "document.getElementById('editor-text').value.length > 0 \
         && document.getElementById('editor-label').innerText === {}",
        json!(format!("Edit {name}"))
    );
    for _ in 0..TRIES {
        page.wait_for_js(&enabled).await;
        page.click(&button).await;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if page.eval(&loaded).await == serde_json::json!(true) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    let text = page.text().await;
    panic!("{name} did not open in the editor after {TRIES} clicks; page text:\n{text}");
}

/// `CONTRAST_SCRIPT`, ready to run.
pub fn contrast_js() -> String {
    with_wcag(CONTRAST_SCRIPT)
}
