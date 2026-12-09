//! Responsive layout (AC-33 to AC-37) in a real headless Chrome against the real server, on
//! a temp project with fake content. Skips with a message when no Chrome is installed.
//! Chrome cannot start inside a macOS sandbox.

mod common;

use std::path::PathBuf;

use common::browser::{Browser, Page};
use common::rig::{Rig, DEV_ID};
use serde_json::json;

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | done |\n\
| T2 | S1 Walking skeleton | AC-2 | Serve the page | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n";
const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 1 | ok |\n| T2 | building | 0 | base: abc |\n";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_t36: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

async fn ready(browser: &Browser, rig: &Rig) -> Page {
    // A very wide line must never widen the page (AC-37).
    let wide = format!("fn wide() {{ let s = \"{}\"; }}", "x".repeat(400));
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    rig.append_edit_by(DEV_ID, "src/wide.rs", "x", &wide);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.querySelectorAll('#code [role=tab]').length === 1 \
         && !!document.querySelector('#gate-button') \
         && document.querySelectorAll('#lane li').length === 2",
    )
    .await;
    page
}

async fn shot(page: &mut Page, rig: &Rig, name: &str) {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rig.dir().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    let png = out.join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

/// Waits for the typing-in animation to finish, then two animation frames, so a shot after a
/// resize sees a fully painted page.
async fn settle(page: &mut Page) {
    page.wait_for_js("document.getAnimations().every(a => a.playState !== 'running')")
        .await;
    page.eval(
        "new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r(true))))",
    )
    .await;
}

async fn shot_at(page: &mut Page, rig: &Rig, w: u32, h: u32, name: &str) {
    page.set_viewport(w, h).await;
    settle(page).await;
    shot(page, rig, name).await;
}

const RECT: &str = "(id) => { const r = document.querySelector(id).getBoundingClientRect(); \
    return [r.left, r.top, r.width, r.height]; }";

#[tokio::test]
async fn the_page_never_scrolls_sideways_at_any_named_width() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    for w in [1440u32, 900, 768, 390] {
        page.set_viewport(w, 900).await;
        let v = page
            .eval("[document.documentElement.scrollWidth, document.documentElement.clientWidth]")
            .await;
        assert!(v[0].as_u64() <= v[1].as_u64(), "width {w}: {v}");
        assert_eq!(v[1], json!(w), "width {w}: {v}");
    }
}

#[tokio::test]
async fn panels_sit_side_by_side_above_840_and_stack_at_or_below() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let rects = format!(
        "(() => {{ const f = {RECT}; return ['#top', '#stage', '#code', '#lane'].map(f); }})()"
    );
    page.set_viewport(900, 900).await;
    let r = page.eval(&rects).await;
    let (top, stage, code, lane) = (&r[0], &r[1], &r[2], &r[3]);
    let f = |v: &serde_json::Value, i: usize| v[i].as_f64().unwrap();
    assert!(
        f(stage, 0) + f(stage, 2) <= f(code, 0) + 1.0,
        "side by side: {r}"
    );
    assert!((f(stage, 1) - f(code, 1)).abs() < 40.0, "same row: {r}");
    assert!(
        f(lane, 1) >= f(code, 1) + f(code, 3) - 1.0,
        "lane below: {r}"
    );
    assert!(f(top, 1) < f(stage, 1));
    settle(&mut page).await;
    shot(&mut page, &rig, "t36-900.png").await;

    for w in [840u32, 768, 390] {
        page.set_viewport(w, 900).await;
        let r = page.eval(&rects).await;
        let (top, stage, code, lane) = (&r[0], &r[1], &r[2], &r[3]);
        assert!(f(top, 1) < f(stage, 1), "{w}: {r}");
        assert!(
            f(stage, 1) + f(stage, 3) <= f(code, 1) + 1.0,
            "{w} scene above code: {r}"
        );
        assert!(
            f(code, 1) + f(code, 3) <= f(lane, 1) + 1.0,
            "{w} code above lane: {r}"
        );
    }
}

#[tokio::test]
async fn on_a_phone_the_lane_is_one_column_and_the_gate_button_is_full_width() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    // Only what changes at the 520px and 840px breakpoints, so it fails on the desktop CSS.
    let probe = "(() => { const b = document.querySelector('#gate-button').getBoundingClientRect(); \
         const g = document.querySelector('#gate').getBoundingClientRect(); \
         const li = document.querySelector('#lane li'); \
         const lefts = [...document.querySelectorAll('#lane li')].map(x => x.getBoundingClientRect().left); \
         return [b.width, g.width, new Set(lefts).size, li.getBoundingClientRect().height, \
         getComputedStyle(li).flexWrap, getComputedStyle(li).justifyContent]; })()";
    page.set_viewport(900, 900).await;
    let wide = page.eval(probe).await;
    assert!(
        wide[0].as_f64().unwrap() < wide[1].as_f64().unwrap() - 1.0,
        "gate button is narrower than its box at 900: {wide}"
    );
    assert!(wide[3].as_f64().unwrap() < 44.0, "{wide}");
    assert_eq!(wide[4], json!("nowrap"), "{wide}");

    page.set_viewport(520, 900).await;
    let v = page.eval(probe).await;
    assert!(
        (v[0].as_f64().unwrap() - v[1].as_f64().unwrap()).abs() < 1.0,
        "{v}"
    );
    assert_eq!(v[2], json!(1), "{v}");
    assert!(v[3].as_f64().unwrap() >= 44.0, "{v}");
    assert_eq!(v[4], json!("wrap"), "{v}");
    assert_eq!(v[5], json!("space-between"), "{v}");
    shot_at(&mut page, &rig, 390, 844, "t36-390.png").await;
}

#[tokio::test]
async fn touch_targets_are_40px_high_on_tablet_and_phone() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    for w in [768u32, 390] {
        page.set_viewport(w, 900).await;
        let small = page
            .eval(
                "[...document.querySelectorAll('button, #code [role=tab], a[href]')] \
                 .filter(e => e.getBoundingClientRect().height > 0 && e.getBoundingClientRect().height < 40) \
                 .map(e => e.id || e.className || e.tagName)",
            )
            .await;
        assert_eq!(small, json!([]), "width {w}");
    }
    shot_at(&mut page, &rig, 768, 1024, "t36-768.png").await;
}

#[tokio::test]
async fn wide_code_and_diff_scroll_inside_their_own_region() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    for w in [900u32, 390] {
        page.set_viewport(w, 900).await;
        let v = page
            .eval(
                "(() => { const c = document.querySelector('#code .code'); \
                 return [c.scrollWidth > c.clientWidth, getComputedStyle(c).overflowX, \
                 document.documentElement.scrollWidth <= document.documentElement.clientWidth]; })()",
            )
            .await;
        assert_eq!(v, json!([true, "auto", true]), "width {w}");
    }
    shot_at(&mut page, &rig, 1440, 900, "t36-1440.png").await;
}

#[tokio::test]
async fn a_long_plan_line_never_widens_the_diff_or_the_page() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    page.set_viewport(390, 900).await;
    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    page.eval("(() => { document.getElementById('editor-text').focus(); return true; })()")
        .await;
    page.insert_text(&format!("{}\n", "y".repeat(400))).await;
    page.type_into("#editor-text", "x").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("document.querySelectorAll('#editor-diff div').length > 0")
        .await;
    let v = page
        .eval(
            "(() => { const d = document.querySelector('#editor-diff'); \
             const m = document.querySelector('main').getBoundingClientRect(); \
             const r = d.getBoundingClientRect(); \
             return [r.right <= m.right + 1, r.width <= document.documentElement.clientWidth, \
             document.documentElement.scrollWidth <= document.documentElement.clientWidth]; })()",
        )
        .await;
    assert_eq!(v, json!([true, true, true]), "{v}");
}

#[tokio::test]
async fn tab_and_reading_order_match_the_screen_top_to_bottom() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    // DOM order of the panels, with each box, for a given width.
    let probe =
        "(() => [...document.querySelectorAll('main > header, main > section')].map(e => { \
         const r = e.getBoundingClientRect(); return [e.id || e.className, r.top, r.bottom]; }))()";
    page.set_viewport(390, 900).await;
    let v = page.eval(probe).await;
    let rows = v.as_array().unwrap();
    let names: Vec<_> = rows.iter().map(|r| r[0].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "top",
            "panel-scene",
            "panel-roster",
            "panel-code",
            "panel-lane",
            "editor"
        ],
        "{v}"
    );
    for pair in rows.windows(2) {
        assert!(
            pair[0][2].as_f64().unwrap() <= pair[1][1].as_f64().unwrap() + 1.0,
            "390: not top to bottom: {v}"
        );
    }
    // Two columns: the left column (scene, roster) then the right (code), then the full-width rows.
    page.set_viewport(900, 900).await;
    let v = page.eval(probe).await;
    let r = v.as_array().unwrap();
    let f = |i: usize, j: usize| r[i][j].as_f64().unwrap();
    assert!(f(0, 2) <= f(1, 1) + 1.0 && f(0, 2) <= f(3, 1) + 1.0, "{v}");
    assert!(f(1, 2) <= f(2, 1) + 1.0, "roster under scene: {v}");
    assert!(
        f(3, 2) <= f(4, 1) + 1.0 && f(2, 2) <= f(4, 1) + 1.0,
        "lane last-but-one: {v}"
    );
    assert!(f(4, 2) <= f(5, 1) + 1.0, "editor last: {v}");
}
