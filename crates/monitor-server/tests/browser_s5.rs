//! Slice S5 verification in a real headless Chrome against the real server, on temp projects
//! with fake content: the vendored axe-core in every state AC-30 names, then widths, the
//! keyboard walk, contrast, a dropped socket and no plan. Skips with a message when no Chrome
//! is installed. Chrome cannot start inside a macOS sandbox.

mod common;

use std::process::Command;

use common::browser::{Browser, Page, AXE_PATH};
use common::rig::Rig;
use common::shared::{contrast_js, drop_link, ready, ready_with, settle, with_wcag};
use serde_json::{json, Value};

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s5: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

const VENDOR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vendor");
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

// ---- the vendored file: integrity, notices, and that nothing serves or ships it ----------

fn hash_check(dir: &str, record: &str) -> std::process::Output {
    // The same shell hashing as scripts/dist-hash.sh: sha256sum, else shasum -a 256.
    let script = "if command -v sha256sum >/dev/null 2>&1; then sha256sum -c \"$1\"; \
                  else shasum -a 256 -c \"$1\"; fi";
    Command::new("sh")
        .args(["-c", script, "sh", record])
        .current_dir(dir)
        .output()
        .expect("run the hash check")
}

#[test]
fn the_vendored_axe_file_matches_its_recorded_sha256_and_keeps_its_notices() {
    let o = hash_check(VENDOR, &format!("{VENDOR}/axe-core.sha256"));
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let src = std::fs::read_to_string(AXE_PATH).unwrap();
    assert!(src.starts_with("/*! axe v4.14.1"), "version banner");
    // The notice wraps across comment lines, so compare the header with the comment marks gone.
    let header: String = src[..src.find("*/").unwrap()]
        .split_whitespace()
        .filter(|w| *w != "*")
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        header.contains("Mozilla Public License, v. 2.0"),
        "MPL notice kept"
    );
    assert!(header.contains("This entire copyright notice must appear in every copy"));
    let dir = format!("{VENDOR}/axe-core-4.14.1");
    let lic = std::fs::read_to_string(format!("{dir}/LICENSE")).unwrap();
    assert!(lic.starts_with("Mozilla Public License, version 2.0"));
    assert!(
        !std::fs::read_to_string(format!("{dir}/LICENSE-3RD-PARTY.txt"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_changed_axe_file_fails_the_hash_check() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("axe-core-4.14.1");
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = std::fs::read(AXE_PATH).unwrap();
    bytes.push(b' ');
    std::fs::write(dir.join("axe.min.js"), bytes).unwrap();
    let rec = format!("{VENDOR}/axe-core.sha256");
    let o = hash_check(scratch.path().to_str().unwrap(), &rec);
    assert!(!o.status.success(), "a one-byte change must fail");
}

#[test]
fn the_server_embeds_no_vendor_or_axe_path_and_only_tests_read_the_file() {
    let src = |p: &str| std::fs::read_to_string(format!("{ROOT}/{p}")).unwrap();
    let assets = src("crates/monitor-server/src/http/static_files.rs");
    for needle in ["vendor", "axe.min", "axe-core", "axe_core"] {
        assert!(
            !assets.contains(needle),
            "static_files.rs mentions {needle}"
        );
    }
    for page in ["web/index.html", "web/boot.js"] {
        assert!(
            !src(page).contains("axe-core") && !src(page).contains("axe.min"),
            "{page}"
        );
    }
    // No server or client source reads the vendor tree.
    for dir in ["crates/monitor-server/src", "crates/monitor-client/src"] {
        let out = Command::new("grep")
            .args(["-rIl", "tests/vendor", &format!("{ROOT}/{dir}")])
            .output()
            .unwrap();
        assert!(out.stdout.is_empty(), "{dir} reads the vendor tree");
    }
    // Nothing the server serves carries the axe banner.
    let out = Command::new("grep")
        .args(["-rIl", "axe v4", &format!("{ROOT}/web")])
        .output()
        .unwrap();
    assert!(out.stdout.is_empty(), "axe found under web/");
}

#[tokio::test]
async fn the_running_server_answers_404_for_axe_and_vendor_paths() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    for path in [
        "/axe.min.js",
        "/vendor/axe-core-4.14.1/axe.min.js",
        "/tests/vendor/axe-core-4.14.1/axe.min.js",
        "/pkg/axe.min.js",
    ] {
        let js = format!("fetch({}).then(r => r.status)", json!(path));
        assert_eq!(page.eval(&js).await, json!(404), "{path}");
    }
    assert_eq!(page.eval("typeof window.axe").await, json!("undefined"));
}

// ---- axe in every state ------------------------------------------------------------------

/// The serious or critical entries of one axe result list.
fn blocking(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array()
        .unwrap()
        .iter()
        .filter(|v| matches!(v["impact"].as_str(), Some("serious" | "critical")))
}

/// Fails on serious or critical violations; reports the rest. Also proves axe ran and the
/// page is not blank, so a missing injection cannot read as zero violations.
async fn assert_axe_clean(page: &mut Page, state: &str) -> Value {
    let r = page.axe(state).await;
    assert!(r["passes"].as_u64().unwrap() > 10, "{state}: axe ran: {r}");
    assert!(page.text().await.len() > 40, "{state}: page is blank");
    let bad: Vec<String> = blocking(&r["violations"])
        .map(|v| {
            let nodes: Vec<String> = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .take(3)
                .map(|n| format!("{} {}", n["target"], n["message"]))
                .collect();
            format!("{} {} {}: {:?}", v["id"], v["impact"], v["help"], nodes)
        })
        .collect();
    assert!(bad.is_empty(), "{state}: serious or critical: {bad:#?}");
    // "Needs review" items are not passes: a serious or critical one fails too.
    let unsure: Vec<String> = blocking(&r["incomplete"])
        .map(|v| format!("{} {}: {}", v["id"], v["impact"], v["help"]))
        .collect();
    assert!(unsure.is_empty(), "{state}: needs review: {unsure:#?}");
    eprintln!(
        "AXE {state}: passes={} violations={} incomplete={}\n  violations: {}\n  incomplete: {}",
        r["passes"],
        r["violations"].as_array().unwrap().len(),
        r["incomplete"].as_array().unwrap().len(),
        r["violations"],
        r["incomplete"]
    );
    r
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_in_monitor_dialog_and_editor_states() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    assert_axe_clean(&mut page, "monitor").await;

    page.click("#gate-button").await;
    page.wait_for_js(
        "document.getElementById('gate-dialog').open \
         && document.getElementById('gate-plan').innerText.length > 0",
    )
    .await;
    assert_axe_clean(&mut page, "dialog open").await;
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;

    common::shared::open_doc(&mut page, "plan.md").await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    assert_axe_clean(&mut page, "editor").await;
    assert!(page.console_errors().await.is_empty());
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_while_reconnecting() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    drop_link(&mut page).await;
    assert_axe_clean(&mut page, "reconnecting").await;
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_with_no_plan() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.append_edit_by(common::rig::DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.getElementById('banner').textContent.includes('No plan found in docs/plan/') \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    assert_axe_clean(&mut page, "no plan").await;
}

#[tokio::test]
async fn axe_finds_no_serious_or_critical_issue_with_no_webgpu() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let page = ready_with(
        &browser,
        &rig,
        vec!["delete Navigator.prototype.gpu;".into()],
    );
    let mut page = page.await;
    page.wait_for_js("document.querySelectorAll('#stage [role=alert]').length === 1")
        .await;
    assert_axe_clean(&mut page, "no WebGPU").await;
}

#[tokio::test]
async fn axe_reports_a_known_fault_so_the_check_can_fail() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    // DOM calls and CSSOM, because the page's CSP blocks inline style attributes.
    page.eval(
        "(() => { const top = document.getElementById('top'); \
         const img = document.createElement('img'); img.src = 'data:,x'; top.append(img); \
         top.append(document.createElement('button')); \
         const p = document.createElement('p'); p.textContent = 'faint words'; \
         p.style.color = '#ccc'; p.style.backgroundColor = '#fff'; top.append(p); return true; })()",
    )
    .await;
    let r = page.axe("positive control").await;
    let impact = |id: &str| {
        r["violations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .map(|v| v["impact"].clone())
    };
    assert_eq!(impact("image-alt"), Some(json!("critical")), "{r}");
    assert_eq!(impact("button-name"), Some(json!("critical")), "{r}");
    assert_eq!(impact("color-contrast"), Some(json!("serious")), "{r}");
}

// ---- widths (AC-33 to AC-37) ---------------------------------------------------------------

const RECT: &str = "(id) => { const r = document.querySelector(id).getBoundingClientRect(); \
    return [r.left, r.top, r.width, r.height]; }";

/// One named width: no sideways scroll, the stacking order, touch targets and the code box.
async fn assert_layout_at(page: &mut Page, w: u32, h: u32, rects: &str) {
    page.set_viewport(w, h).await;
    // The wide edit is on show, so the checks below judge the 400-character line.
    page.eval("document.querySelector('#code [role=tab]:last-of-type').click()")
        .await;
    settle(page).await;
    // AC-33: no horizontal scroll at page level.
    let v = page
        .eval("[document.documentElement.scrollWidth, document.documentElement.clientWidth, window.innerWidth]")
        .await;
    // innerWidth includes a classic scrollbar; clientWidth does not.
    assert_eq!(v[2], json!(w), "width {w}: {v}");
    assert!(
        v[0].as_u64() <= v[1].as_u64(),
        "sideways scroll at {w}: {v}"
    );
    // AC-34: header, scene, code, lane in that order when stacked; side by side above 840.
    let r = page.eval(rects).await;
    let f = |i: usize, j: usize| r[i][j].as_f64().unwrap();
    if w > 840 {
        assert!(f(1, 0) + f(1, 2) <= f(2, 0) + 1.0, "{w} side by side: {r}");
        assert!(f(3, 1) >= f(2, 1) + f(2, 3) - 1.0, "{w} lane below: {r}");
    } else {
        assert!(f(0, 1) < f(1, 1), "{w}: {r}");
        assert!(
            f(1, 1) + f(1, 3) <= f(2, 1) + 1.0,
            "{w} scene above code: {r}"
        );
        assert!(
            f(2, 1) + f(2, 3) <= f(3, 1) + 1.0,
            "{w} code above lane: {r}"
        );
    }
    // AC-36: touch targets at least 40px high on tablet and phone.
    if w <= 768 {
        let small = page
            .eval(
                "[...document.querySelectorAll('button, #code [role=tab], a[href]')] \
                 .filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 40) \
                 .map(e => e.id || e.className || e.tagName)",
            )
            .await;
        assert_eq!(small, json!([]), "targets under 40px at {w}");
    }
    // AC-37: the code panel scrolls inside its own region.
    let code = page
        .eval(
            "(() => { const c = document.querySelector('#code .code'); \
             return [getComputedStyle(c).overflowX, c.scrollWidth > c.clientWidth, \
             document.querySelector('#code [role=tab][aria-selected=true]').textContent]; })()",
        )
        .await;
    assert_eq!(code[0], json!("auto"), "{w}: {code}");
    assert_eq!(
        code[1],
        json!(true),
        "{w}: the long line scrolls inside the code box: {code}"
    );
    common::shared::shot(page, &format!("s5-width-{w}.png"), "").await;
}

/// AC-35: the gate button and the task rows at 900 and 520 wide.
async fn assert_narrow_rules(page: &mut Page, rig: &Rig) {
    // AC-35: at 520 and below the gate button spans the width and a task row wraps its parts
    // onto lines; just above 520 neither happens. Three tasks with long names, so a row has
    // something to wrap.
    let long = "Parse every transcript line into typed events and keep each unknown field";
    rig.write_plan(&format!(
        "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
         | T1 | S1 Walking skeleton | AC-1 | {long} one | planned |\n\
         | T2 | S1 Walking skeleton | AC-1 | {long} two | planned |\n\
         | T3 | S1 Walking skeleton | AC-1 | {long} three | planned |\n\n\
         ## Planning gate checklist\n\n- [ ] Plan approved\n"
    ));
    page.wait_for_js("document.querySelectorAll('#lane li').length >= 3")
        .await;
    let measure = "(() => { const b = document.querySelector('#gate-button').getBoundingClientRect(); \
         const g = document.querySelector('#gate').getBoundingClientRect(); \
         const rows = [...document.querySelectorAll('#lane li')].map(li => { \
           const tops = [...li.children].map(c => Math.round(c.getBoundingClientRect().top)); \
           return Math.max(...tops) - Math.min(...tops); }); \
         return { full: Math.abs(b.width - g.width) < 1, height: b.height, wrapped: rows.filter(r => r > 0).length, rows: rows.length }; })()";
    page.set_viewport(900, 900).await;
    settle(page).await;
    let wide = page.eval(measure).await;
    assert_eq!(
        wide["full"],
        json!(false),
        "above 520 the button is not full width: {wide}"
    );
    assert_eq!(
        wide["wrapped"],
        json!(0),
        "above 520 task rows stay on one line: {wide}"
    );
    page.set_viewport(520, 900).await;
    settle(page).await;
    let v = page.eval(measure).await;
    assert_eq!(v["full"], json!(true), "{v}");
    assert!(v["rows"].as_u64().unwrap() >= 3, "{v}");
    assert_eq!(v["wrapped"], v["rows"], "every task row wraps at 520: {v}");
    assert!(v["height"].as_f64().unwrap() >= 44.0, "{v}");
}

#[tokio::test]
async fn every_named_width_has_no_sideways_scroll_the_right_stacking_and_big_targets() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    // A very wide edit must never widen the page (AC-37).
    rig.append_edit_by(
        common::rig::DEV_ID,
        "src/wide.rs",
        "x",
        &format!("fn wide() {{ let s = \"{}\"; }}", "x".repeat(400)),
    );
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 3")
        .await;
    let rects = format!(
        "(() => {{ const f = {RECT}; return ['#top', '#stage', '#code', '#lane'].map(f); }})()"
    );
    for (w, h) in [(1440u32, 900u32), (900, 900), (768, 1024), (390, 844)] {
        assert_layout_at(&mut page, w, h, &rects).await;
    }
    assert_narrow_rules(&mut page, &rig).await;
}

#[tokio::test]
async fn a_400_character_line_in_the_editor_and_its_diff_never_widens_the_page_at_390() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    page.set_viewport(390, 844).await;
    settle(&mut page).await;
    common::shared::open_doc(&mut page, "plan.md").await;
    page.type_into("#editor-text", &format!("{}\n", "w".repeat(400)))
        .await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("document.getElementById('editor-diff').textContent.includes('wwww')")
        .await;
    let v = page
        .eval(
            "(() => { const d = document.getElementById('editor-diff'), r = d.getBoundingClientRect(); \
             return [document.documentElement.scrollWidth <= document.documentElement.clientWidth, \
             r.right <= document.documentElement.clientWidth + 1, d.scrollWidth <= d.clientWidth + 1, \
             document.getElementById('editor-text').scrollWidth <= document.documentElement.clientWidth]; })()",
        )
        .await;
    // The diff view wraps the long line inside its own box; the page does not scroll sideways.
    assert_eq!(v, json!([true, true, true, true]), "{v}");
}

// ---- contrast, computed in Chrome (AC-27) -----------------------------------------------

/// Judges every visible text node (WCAG 1.4.3: 4.5:1) and fails on any under it.
async fn assert_text_contrast(page: &mut Page, state: &str, at_least_judged: usize) {
    settle(page).await;
    let r = page.eval(&contrast_js()).await;
    let rows = r["out"].as_array().unwrap();
    assert!(
        rows.len() >= at_least_judged,
        "{state}: only {} text nodes judged",
        rows.len()
    );
    let low: Vec<_> = rows
        .iter()
        .filter(|x| x[1].as_f64().unwrap() < 4.5)
        .collect();
    assert!(low.is_empty(), "{state}: under 4.5:1: {low:?}");
    let min = rows
        .iter()
        .map(|x| x[1].as_f64().unwrap())
        .fold(f64::MAX, f64::min);
    eprintln!(
        "CONTRAST {state}: judged={} lowest={min} skipped(disabled control or background image)={:?}",
        rows.len(),
        r["skipped"]
    );
}

/// Opens plan.md in the editor, adds a line and reviews the diff, so every editor control and
/// the diff colours are on screen.
async fn open_editor_with_diff(page: &mut Page) {
    common::shared::open_doc(page, "plan.md").await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
}

async fn open_dialog(page: &mut Page) {
    page.click("#gate-button").await;
    page.wait_for_js(
        "document.getElementById('gate-dialog').open \
         && document.getElementById('gate-plan').innerText.length > 0",
    )
    .await;
}

#[tokio::test]
async fn text_contrast_is_at_least_4_5_to_1_as_rendered_in_every_state() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    assert_text_contrast(&mut page, "monitor", 16).await;
    open_dialog(&mut page).await;
    assert_text_contrast(&mut page, "dialog open", 15).await;
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    open_editor_with_diff(&mut page).await;
    assert_text_contrast(&mut page, "editor with diff", 15).await;
    drop_link(&mut page).await;
    assert_text_contrast(&mut page, "reconnecting", 16).await;

    let rig = Rig::start();
    rig.append_edit_by(common::rig::DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.getElementById('banner').textContent.includes('No plan found in docs/plan/') \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    assert_text_contrast(&mut page, "no plan", 5).await;

    let rig = Rig::start_with_plan_dir();
    let mut page = ready_with(
        &browser,
        &rig,
        vec!["delete Navigator.prototype.gpu;".into()],
    )
    .await;
    page.wait_for_js("document.querySelectorAll('#stage [role=alert]').length === 1")
        .await;
    assert_text_contrast(&mut page, "no WebGPU", 15).await;
}

const ALL_CONTROLS: &str = "button, #code [role=tab], a.skip-link, textarea";

/// The ring is drawn outside the element, so its backdrop is the parent's background.
/// `scope` is a selector list of the controls to judge.
fn ring_probe(scope: &str) -> String {
    let script = r#"(() => {
      const cv = document.createElement('canvas'); cv.width = cv.height = 1;
      const cx = cv.getContext('2d', { willReadFrequently: true });
      const rgb = c => { cx.clearRect(0, 0, 1, 1); cx.fillStyle = c; cx.fillRect(0, 0, 1, 1);
        const d = cx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2]]; };
      /*WCAG*/
      const back = e => { for (let n = e.parentElement; n; n = n.parentElement) {
        const c = getComputedStyle(n).backgroundColor; const v = rgb(c);
        if (!/rgba\(.*, 0\)|transparent/.test(c)) return v; } return [255, 255, 255]; };
      const rows = [], unfocused = [];
      for (const e of document.querySelectorAll(SCOPE)) {
        if (e.getClientRects().length === 0) continue;
        e.focus({ focusVisible: true });
        // Without a keyboard-focus ring the outline falls back to the text colour, which says
        // nothing about the ring, so the row records whether the ring was really on. A disabled
        // control cannot take focus and is judged on what it draws, as before.
        if (!e.disabled && (document.activeElement !== e || !e.matches(':focus-visible'))) unfocused.push(e.id || e.className || e.tagName);
        const s = getComputedStyle(e), bg = back(e);
        rows.push([e.id || e.className || e.tagName, 'ring', ratio(rgb(s.outlineColor), bg)]);
        if (parseFloat(s.borderTopWidth) > 0) rows.push([e.id || e.className || e.tagName, 'border', ratio(rgb(s.borderTopColor), bg)]);
      }
      document.activeElement.blur();
      return { rows, unfocused }; })()"#;
    with_wcag(&script.replace("SCOPE", &json!(scope).to_string()))
}

/// Puts keyboard focus on the first control in `scope` with a real Tab press, which is what
/// makes script focus count as keyboard focus. It starts from the first control because Tab
/// from the last one (or from the body after a reconnect dropped focus there) leaves the page
/// for the browser, which loses focus.
async fn tab_into_scope(page: &mut Page, scope: &str) {
    let first = format!("document.querySelector({scope:?}).focus() || true");
    page.eval(&first).await;
    page.press_key("Tab").await;
}

/// Focuses each control in `scope` and judges its ring and border against its backdrop.
async fn assert_rings(page: &mut Page, state: &str, scope: &str, at_least: usize) {
    settle(page).await;
    // A reading counts only when every control really showed a keyboard-focus ring; a run
    // where focus did not land is read again, and a ratio below 3:1 is never retried.
    let mut out = Value::Null;
    for attempt in 1..=5 {
        tab_into_scope(page, scope).await;
        // Focus emulation is on for every page, so this is always true here; it only guards a
        // run without emulation, where a page that lost focus would draw no ring.
        page.wait_for_js("document.hasFocus()").await;
        out = page.eval(&ring_probe(scope)).await;
        if out["unfocused"].as_array().unwrap().is_empty() {
            break;
        }
        eprintln!(
            "RING-RETRY {state}: attempt {attempt}, unfocused {}",
            out["unfocused"]
        );
        settle(page).await;
    }
    assert!(
        out["unfocused"].as_array().unwrap().is_empty(),
        "{state}: no keyboard-focus ring on {}",
        out["unfocused"]
    );
    let rows = out["rows"].as_array().unwrap();
    assert!(
        rows.iter().filter(|r| r[1] == "ring").count() >= at_least,
        "{state}: {rows:?}"
    );
    let low: Vec<_> = rows
        .iter()
        .filter(|r| r[2].as_f64().unwrap() < 3.0)
        .collect();
    assert!(low.is_empty(), "{state}: under 3:1: {low:?}");
    eprintln!(
        "NONTEXT {state}: judged={} lowest={:?}",
        rows.len(),
        rows.iter()
            .map(|r| r[2].as_f64().unwrap())
            .fold(f64::MAX, f64::min)
    );
}

#[tokio::test]
async fn the_focus_ring_and_control_borders_are_at_least_3_to_1_against_their_surroundings() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    assert_rings(&mut page, "monitor", ALL_CONTROLS, 5).await;
    // An open modal makes the rest of the page inert, so only its own controls take focus.
    open_dialog(&mut page).await;
    assert_rings(
        &mut page,
        "dialog open",
        "#gate-dialog button, #gate-plan",
        3,
    )
    .await;
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    open_editor_with_diff(&mut page).await;
    assert_rings(&mut page, "editor with diff", ALL_CONTROLS, 8).await;
    drop_link(&mut page).await;
    assert_rings(&mut page, "reconnecting", ALL_CONTROLS, 5).await;

    let rig = Rig::start();
    rig.append_edit_by(common::rig::DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.getElementById('banner').textContent.includes('No plan found in docs/plan/') \
         && document.querySelectorAll('#code [role=tab]').length > 0",
    )
    .await;
    assert_rings(&mut page, "no plan", ALL_CONTROLS, 1).await;
}

// ---- the keyboard walk (AC-26, AC-31, AC-32) --------------------------------------------------

/// Also records `fetch`, so a write by any route shows in `__reqs`.
const WATCH_FETCH: &str = "(() => { const f = window.fetch; \
    window.fetch = function (u, o) { (window.__reqs = window.__reqs || []).push(((o || {}).method || 'GET') + ' ' + u); \
    return f.apply(this, arguments); }; })();";

/// Counts `close` events anywhere (they do not bubble, so the capture phase), to tell when the
/// dialog's close has been dispatched to the page.
const COUNT_CLOSES: &str = "document.addEventListener('close', () => { \
    window.__closes = (window.__closes || 0) + 1; }, true);";

const ACTIVE: &str = "(() => { const e = document.activeElement; \
    return e.id || e.getAttribute('role') || e.className || e.tagName; })()";

fn writes(reqs: &Value) -> Vec<String> {
    reqs.as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .filter(|r| !r.starts_with("GET "))
        .collect()
}

#[tokio::test]
async fn tab_order_follows_the_screen_with_a_visible_ring_and_the_dialog_never_approves_on_esc_or_cancel(
) {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready_with(
        &browser,
        &rig,
        vec![
            common::shared::WATCH.into(),
            WATCH_FETCH.into(),
            COUNT_CLOSES.into(),
        ],
    )
    .await;
    page.set_viewport(390, 844).await;
    settle(&mut page).await;
    let plan = rig.project().join("docs/plan/plan.md");
    let before = std::fs::read_to_string(&plan).unwrap();

    // The skip link first, then every control top to bottom, each with a 3px ring.
    let mut seen: Vec<(String, f64)> = Vec::new();
    for _ in 0..16 {
        page.press_key("Tab").await;
        let v = page
            .eval(
                "(() => { const e = document.activeElement; const c = getComputedStyle(e); \
                 const lab = e.id || e.getAttribute('role') || e.className || e.tagName; \
                 return [lab, e.getBoundingClientRect().top + window.scrollY, \
                 parseFloat(c.outlineWidth), c.outlineStyle, e.matches(':focus-visible')]; })()",
            )
            .await;
        if v[0] == json!("BODY") {
            break;
        }
        assert!(v[2].as_f64().unwrap() >= 3.0, "ring under 3px: {v}");
        assert_ne!(v[3], json!("none"), "{v}");
        assert_eq!(v[4], json!(true), "{v}");
        if seen.is_empty() {
            common::shared::shot(&mut page, "s5-keyboard-skip-link.png", "").await;
        }
        seen.push((v[0].as_str().unwrap().to_string(), v[1].as_f64().unwrap()));
    }
    let names: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(names[0], "skip-link", "{names:?}");
    assert!(
        names.contains(&"gate-button") && names.contains(&"tab"),
        "{names:?}"
    );
    // Stacked at 390: after the skip link, tab order never moves up the page.
    for w in seen[1..].windows(2) {
        assert!(
            w[0].1 <= w[1].1 + 1.0,
            "tab order leaves screen order: {seen:?}"
        );
    }

    // Esc and Cancel close the dialog and send nothing.
    page.set_viewport(1280, 900).await;
    settle(&mut page).await;
    // Tabbing past the last control left the page; a click gives it keyboard focus back.
    page.click("#status").await;
    page.eval("document.getElementById('gate-button').focus()")
        .await;
    page.press_key("Tab").await; // key press first so the ring shows
    page.eval("document.getElementById('gate-button').focus()")
        .await;
    assert_eq!(page.eval(ACTIVE).await, json!("gate-button"));
    page.press_enter_to_activate().await;
    page.wait_for_js("document.getElementById('gate-dialog').open")
        .await;
    common::shared::shot(&mut page, "s5-dialog-open.png", "").await;
    page.press_key("Escape").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    assert_eq!(
        page.eval(ACTIVE).await,
        json!("gate-button"),
        "focus returns"
    );
    // The dialog's `close` event is queued, and the page only learns of the close when it is
    // dispatched; a click on the button before then is dropped as a click on a dialog that is
    // still open. Wait for the dispatch, then reopen with the keyboard alone.
    page.wait_for_js("window.__closes === 1").await;
    assert_eq!(page.eval(ACTIVE).await, json!("gate-button"));
    page.press_enter_to_activate().await;
    page.wait_for_js("document.getElementById('gate-dialog').open")
        .await;
    assert_eq!(
        page.eval(ACTIVE).await,
        json!("gate-cancel"),
        "Cancel has focus"
    );
    page.press_enter_to_activate().await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    let reqs = page.eval("window.__reqs").await;
    // Opening the dialog posts a request for the plan text; nothing else is written.
    assert_eq!(
        writes(&reqs),
        ["POST /api/gate/dialog", "POST /api/gate/dialog"],
        "no approval: {reqs}"
    );
    assert_eq!(
        std::fs::read_to_string(&plan).unwrap(),
        before,
        "plan untouched"
    );
    assert!(
        !rig.project().join("docs/plan/APPROVED").exists(),
        "no approval marker written"
    );
    assert!(
        page.eval("!!document.getElementById('gate-button')")
            .await
            .as_bool()
            .unwrap(),
        "the gate is still offered"
    );
}

#[tokio::test]
async fn the_editor_opens_edits_reviews_and_saves_by_keyboard_alone() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    let plan = rig.project().join("docs/plan/plan.md");
    let before = std::fs::read_to_string(&plan).unwrap();
    page.press_key("Tab").await; // a key press first, so the focus counts as keyboard focus
    page.eval("document.querySelector('#editor-docs button[data-doc=\\'plan.md\\']').focus()")
        .await;
    assert_eq!(
        page.eval("document.activeElement.dataset.doc").await,
        json!("plan.md")
    );
    page.press_enter_to_activate().await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    // Tab on to the text box (the other document buttons sit between), then type there.
    for _ in 0..6 {
        if page.eval(ACTIVE).await == json!("editor-text") {
            break;
        }
        page.press_key("Tab").await;
    }
    assert_eq!(page.eval(ACTIVE).await, json!("editor-text"));
    page.eval("(() => { const t = document.getElementById('editor-text'); t.setSelectionRange(t.value.length, t.value.length); return true; })()")
        .await;
    page.insert_text("Typed by keyboard.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.press_key("Tab").await;
    assert_eq!(page.eval(ACTIVE).await, json!("editor-review"));
    page.press_enter_to_activate().await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    assert!(
        page.eval(
            "document.getElementById('editor-diff').textContent.includes('Typed by keyboard.')"
        )
        .await
        .as_bool()
        .unwrap(),
        "the diff shows the change"
    );
    page.press_key("Tab").await;
    assert_eq!(page.eval(ACTIVE).await, json!("editor-save"));
    page.press_enter_to_activate().await;
    let want = format!("{before}Typed by keyboard.\n");
    for _ in 0..50 {
        if std::fs::read_to_string(&plan).unwrap() == want {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!(
        "saved file on disk is {:?}, wanted {want:?}",
        std::fs::read_to_string(&plan).unwrap()
    );
}

#[tokio::test]
async fn the_tablist_moves_with_arrows_and_selects_with_enter_and_space_and_states_carry_symbols() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    let st = "[...document.querySelectorAll('#code [role=tab]')].map(t => t.getAttribute('aria-selected'))";
    let focused =
        "[...document.querySelectorAll('#code [role=tab]')].indexOf(document.activeElement)";
    // `a.rs` is the newest edit, so it is the tab on show (index 1).
    assert_eq!(page.eval(st).await, json!(["false", "true"]));
    page.eval("document.querySelectorAll('#code [role=tab]')[1].focus()")
        .await;
    page.press_key("ArrowLeft").await;
    assert_eq!(page.eval(focused).await, json!(0));
    assert_eq!(
        page.eval(st).await,
        json!(["false", "true"]),
        "arrows only move focus"
    );
    page.press_key("Enter").await;
    assert_eq!(
        page.eval(st).await,
        json!(["true", "false"]),
        "Enter selects"
    );
    page.press_key("ArrowRight").await;
    page.press_key(" ").await;
    assert_eq!(
        page.eval(st).await,
        json!(["false", "true"]),
        "Space selects"
    );
    // The roles AC-31 names.
    assert_eq!(
        page.eval("[document.documentElement.lang, !!document.querySelector('#code [role=tablist]'), !!document.querySelector('#code [role=tabpanel]')]").await,
        json!(["en", true, true])
    );
    // AC-32: a task state carries text and a symbol; diff lines carry + or -.
    let states = page
        .eval("[...document.querySelectorAll('#lane .state')].map(e => [e.textContent, getComputedStyle(e, '::before').content])")
        .await;
    let row = &states[0];
    assert!(!row[0].as_str().unwrap().is_empty(), "{states}");
    assert!(
        !["none", "normal", "\"\""].contains(&row[1].as_str().unwrap()),
        "{states}"
    );
    let signs = page
        .eval("[...document.querySelectorAll('#code .ln.add s, #code .ln.del s')].map(e => e.textContent.trim())")
        .await;
    assert!(
        !signs.as_array().unwrap().is_empty()
            && signs
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s == "+" || s == "-"),
        "{signs}"
    );
}

// ---- the dropped socket (AC-40, AC-41, AC-42) -----------------------------------------------

/// AC-40: attempt number, banner with the last-data time, last-known marks, writes off.
async fn assert_marked_down(page: &mut Page) {
    let down = page
        .eval(
            "(() => { const q = s => document.querySelector(s); \
             const mark = e => getComputedStyle(e, '::after').content; \
             return { root: document.documentElement.dataset.connection, status: q('#status').textContent, \
             banner: q('#banner').innerText, shown: q('#banner').offsetParent !== null, \
             gate: q('#gate-button').disabled, save: q('#editor-save').disabled, \
             crab: mark(q('#roster li')), tab: mark(q('#code [role=tab]')), \
             tabs: document.querySelectorAll('#code [role=tab]').length }; })()",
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
    assert!(
        down["banner"]
            .as_str()
            .unwrap()
            .contains("Showing last known state from "),
        "{down}"
    );
    assert!(down["banner"].as_str().unwrap().contains(" UTC."), "{down}");
    assert_eq!(down["shown"], json!(true), "{down}");
    assert_eq!(
        (&down["gate"], &down["save"]),
        (&json!(true), &json!(true)),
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
}

#[tokio::test]
async fn a_dropped_socket_marks_the_page_disables_writes_and_restores_without_a_reload() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready_with(
        &browser,
        &rig,
        vec![common::shared::WATCH.into(), WATCH_FETCH.into()],
    )
    .await;
    common::shared::open_doc(&mut page, "plan.md").await;
    page.type_into("#editor-text", "More.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    let reqs_before = page.eval("window.__reqs.length").await;

    drop_link(&mut page).await;
    assert_marked_down(&mut page).await;
    common::shared::shot(&mut page, "s5-reconnecting.png", "").await;

    // Real clicks on the disabled controls send nothing.
    page.click("#gate-button").await;
    page.click("#editor-save").await;
    assert_eq!(page.eval("window.__reqs.length").await, reqs_before);

    // The server moves on while the page cannot hear it; the back-off grows and is capped.
    rig.append_edit_by(common::rig::DEV_ID, "src/c.rs", "", "fn c() {}");
    page.wait_for_js("/attempt [4-9]\\)/.test(document.getElementById('status').textContent)")
        .await;
    page.eval("window.__down = false").await;
    // AC-41: a fresh snapshot clears the banner, re-enables controls and shows the new file.
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.querySelectorAll('#code [role=tab]').length === 3",
    )
    .await;
    let up = page
        .eval(
            "(() => { const q = s => document.querySelector(s); return [q('#status').textContent, \
             q('#banner').offsetParent !== null, q('#gate-button').disabled, q('#editor-save').disabled, \
             window.__marker]; })()",
        )
        .await;
    assert_eq!(up, json!(["Connected.", false, false, false, "no reload"]));
    // AC-42: nothing was written on its own, down or after, and no token rode a URL.
    let after = page
        .eval(&format!("window.__reqs.slice({reqs_before})"))
        .await;
    assert_eq!(writes(&after), Vec::<String>::new(), "{after}");
    let urls = page.eval("window.__urls").await;
    let urls = urls.as_array().unwrap();
    assert!(urls.len() >= 5, "retried several times: {urls:?}");
    assert!(
        urls.iter()
            .all(|u| !u.as_str().unwrap().contains(['?', '='])),
        "{urls:?}"
    );
    common::shared::shot(&mut page, "s5-reconnected.png", "").await;
}

#[tokio::test]
async fn a_dropped_socket_closes_the_open_dialog_without_approving_and_focus_stays_on_the_page() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready_with(
        &browser,
        &rig,
        vec![common::shared::WATCH.into(), WATCH_FETCH.into()],
    )
    .await;
    page.click("#gate-button").await;
    page.wait_for_js("document.getElementById('gate-dialog').open && !document.getElementById('gate-approve').disabled")
        .await;
    let before = page.eval("window.__reqs.length").await;
    drop_link(&mut page).await;
    let down = page
        .eval("[document.getElementById('gate-dialog').open, document.getElementById('gate-approve').disabled, document.activeElement.id]")
        .await;
    assert_eq!(down, json!([false, true, "gate"]), "{down}");
    page.eval("window.__down = false").await;
    page.wait_for_js("document.documentElement.dataset.connection === 'live'")
        .await;
    let after = page.eval(&format!("window.__reqs.slice({before})")).await;
    assert_eq!(
        writes(&after),
        Vec::<String>::new(),
        "no approval sent: {after}"
    );
}

#[tokio::test]
async fn a_dropped_socket_moves_focus_off_the_gate_button_it_disables_and_keeps_it_on_the_page() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    page.press_key("Tab").await; // a key press first, so the focus counts as keyboard focus
    page.eval("document.getElementById('gate-button').focus()")
        .await;
    assert_eq!(page.eval(ACTIVE).await, json!("gate-button"));
    drop_link(&mut page).await;
    let v = page
        .eval("[document.getElementById('gate-button').disabled, document.activeElement.id]")
        .await;
    assert_eq!(v, json!([true, "gate"]), "focus left the gate: {v}");
}

#[tokio::test]
async fn killing_the_real_server_shows_reconnecting_and_a_restart_on_the_same_port_sends_no_write()
{
    let browser = chrome_or_skip!();
    let mut rig = Rig::start_with_plan_dir();
    let mut page = ready_with(
        &browser,
        &rig,
        vec![common::shared::WATCH.into(), WATCH_FETCH.into()],
    )
    .await;
    let before = page.eval("window.__reqs.length").await;
    rig.stop_server();
    page.wait_for_js(
        "/Reconnecting \\(attempt [2-9]\\)/.test(document.getElementById('status').textContent)",
    )
    .await;
    assert_eq!(
        page.eval("[document.getElementById('gate-button').disabled, document.getElementById('banner').offsetParent !== null]").await,
        json!([true, true])
    );
    let url = rig.restart_on_same_port();
    // A new server has new secrets, so the old page's token is refused: the page keeps trying
    // (the attempt number keeps rising) and never writes. A reload through the new launch URL
    // works.
    let n = page
        .eval("+/attempt (\\d+)/.exec(document.getElementById('status').textContent)[1]")
        .await
        .as_i64()
        .unwrap();
    page.wait_for_js(&format!(
        "+(/attempt (\\d+)/.exec(document.getElementById('status').textContent) || [0, 0])[1] > {n}"
    ))
    .await;
    assert_eq!(
        page.eval("document.documentElement.dataset.connection")
            .await,
        json!("reconnecting")
    );
    let after = page.eval(&format!("window.__reqs.slice({before})")).await;
    assert_eq!(writes(&after), Vec::<String>::new(), "{after}");
    let mut fresh = browser.open(&url).await;
    fresh
        .wait_for_js("document.documentElement.dataset.connection === 'live'")
        .await;
}

// ---- no plan (AC-39) ------------------------------------------------------------------------

#[tokio::test]
async fn with_no_plan_the_banner_says_so_nothing_offers_approval_and_agents_still_update() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.append_edit_by(common::rig::DEV_ID, "src/b.rs", "", "fn b() {}");
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.documentElement.dataset.connection === 'live' \
         && document.getElementById('banner').textContent.includes('No plan found in docs/plan/') \
         && document.querySelectorAll('#roster li').length > 0 \
         && document.getAnimations().every(a => a.playState !== 'running')",
    )
    .await;
    let v = page
        .eval(
            "[...['#gate-button', '#editor', '#editor-save', '#editor-text']].map(s => { \
             const e = document.querySelector(s); return !!e && e.getClientRects().length > 0; })",
        )
        .await;
    assert_eq!(
        v,
        json!([false, false, false, false]),
        "nothing to approve or edit"
    );
    let lane = page
        .eval("document.getElementById('lane').textContent")
        .await;
    assert!(
        lane.as_str().unwrap().contains("docs/plan/plan.md"),
        "{lane}"
    );
    rig.append_edit_by(common::rig::DEV_ID, "src/a.rs", "let a = 1;", "let a = 2;");
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 2")
        .await;
    assert!(page.console_errors().await.is_empty());
    common::shared::shot(&mut page, "s5-no-plan.png", "").await;
}

/// A throwaway page whose button colour eases over two seconds once `go` is added.
const TRANSITION_PAGE: &str = "data:text/html,<style>button{background:rgb(255,0,0);\
    transition:background-color 2s linear}button.go{background:rgb(0,0,255)}</style>\
    <button id=b>x</button>";

#[tokio::test]
async fn settle_waits_out_a_running_transition_so_a_probe_reads_the_steady_colour() {
    let browser = chrome_or_skip!();
    let mut page = browser.open(TRANSITION_PAGE).await;
    page.wait_for_js("!!document.getElementById('b')").await;
    let bg = "getComputedStyle(document.getElementById('b')).backgroundColor";
    page.eval("(document.getElementById('b').classList.add('go'), getComputedStyle(document.getElementById('b')).backgroundColor, true)")
        .await;
    page.wait_for_js(&format!("{bg} !== 'rgb(255, 0, 0)'"))
        .await;
    let mid = page.eval(bg).await;
    assert_ne!(
        mid,
        json!("rgb(0, 0, 255)"),
        "the probe must land mid-transition"
    );
    settle(&mut page).await;
    assert_eq!(page.eval(bg).await, json!("rgb(0, 0, 255)"));
}

#[tokio::test]
async fn tabbing_in_after_focus_left_the_last_control_keeps_focus_inside_the_page() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = ready(&browser, &rig).await;
    // The state a ring check can start from: focus was on the last control and then left it.
    let last = "(() => { const all = [...document.querySelectorAll(ALL)]\
        .filter(e => e.getClientRects().length > 0 && !e.disabled); \
        const e = all[all.length - 1]; e.focus(); e.blur(); return all.length; })()";
    let n = page
        .eval(&last.replace("ALL", &json!(ALL_CONTROLS).to_string()))
        .await;
    assert!(n.as_u64().unwrap() >= 5, "controls found: {n}");
    tab_into_scope(&mut page, ALL_CONTROLS).await;
    let at = page
        .eval(&format!(
            "[document.activeElement !== document.body, \
             !!document.activeElement.matches({}), document.hasFocus()]",
            json!(ALL_CONTROLS)
        ))
        .await;
    assert_eq!(at, json!([true, true, true]), "focus left the page: {at}");
}

/// A page that changes a colour from a script on every frame, with no CSS animation or
/// transition for `getAnimations` to see. It runs for `FRAMES` frames, or for ever when 0.
fn frame_loop_page(frames: u32) -> String {
    let script = format!(
        "const b = document.getElementById('b'); let n = 0; \
         const step = () => {{ n++; b.style.backgroundColor = `rgb(${{n % 256}}, 0, 0)`; \
         if ({frames} === 0 || n < {frames}) requestAnimationFrame(step); \
         else {{ b.style.backgroundColor = 'rgb(0, 0, 255)'; window.__done = true; }} }}; \
         requestAnimationFrame(step);"
    );
    format!("data:text/html,<button id=b>x</button><script>{script}</script>")
}

#[tokio::test]
async fn settle_waits_for_a_script_driven_colour_change_that_has_no_animation_object() {
    let browser = chrome_or_skip!();
    let mut page = browser.open(&frame_loop_page(90)).await;
    page.wait_for_js("!!document.getElementById('b').style.backgroundColor")
        .await;
    assert_eq!(
        page.eval("document.getAnimations({ subtree: true }).length")
            .await,
        json!(0),
        "nothing for the animation wait to see"
    );
    settle(&mut page).await;
    assert_eq!(
        page.eval("getComputedStyle(document.getElementById('b')).backgroundColor")
            .await,
        json!("rgb(0, 0, 255)"),
        "read while the script was still changing the colour"
    );
}

#[tokio::test]
#[should_panic(expected = "never came to rest")]
async fn settle_fails_when_the_colours_never_come_to_rest() {
    let Some(browser) = Browser::launch() else {
        panic!("never came to rest (no Chrome: skipped)");
    };
    let mut page = browser.open(&frame_loop_page(0)).await;
    page.wait_for_js("!!document.getElementById('b').style.backgroundColor")
        .await;
    settle(&mut page).await;
}
