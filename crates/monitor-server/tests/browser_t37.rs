//! Keyboard use, focus ring, tablist, skip link, outline and symbols beside colour
//! (AC-26, AC-31, AC-32) in a real headless Chrome against the real server, on a temp
//! project with fake content. Skips with a message when no Chrome is installed.

mod common;

use std::path::PathBuf;

use common::browser::{Browser, Page};
use common::rig::{Rig, DEV_ID};
use serde_json::json;

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | done |\n\
| T2 | S1 Walking skeleton | AC-2 | Serve the page | planned |\n\
| T3 | S1 Walking skeleton | AC-3 | Draw the lane | planned |\n\n\
## Planning gate checklist\n\n- [ ] Plan approved\n";
const PROGRESS: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 1 | ok |\n| T2 | building | 0 | base: abc |\n| T3 | reviewing | 1 | code: pending |\n";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_t37: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

async fn ready(browser: &Browser, rig: &Rig) -> Page {
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS);
    rig.append_edit_by(DEV_ID, "src/b.rs", "", "fn b() {}");
    rig.append_edit_by(DEV_ID, "src/c.rs", "", "fn c() {}");
    // Last, so its removed and added lines are the ones on show.
    rig.append_edit_by(
        DEV_ID,
        "src/a.rs",
        "let a = 1;\nlet b = 2;",
        "let a = 1;\nlet c = 3;",
    );
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js(
        "document.querySelectorAll('#code [role=tab]').length === 3 \
         && !!document.querySelector('#gate-button') \
         && document.querySelectorAll('#lane li').length === 3 \
         && document.getAnimations().every(a => a.playState !== 'running')",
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

const ACTIVE: &str = "(() => { const e = document.activeElement; \
    return e.id || e.getAttribute('role') || e.className || e.tagName; })()";

#[tokio::test]
async fn the_skip_link_is_first_in_tab_order_and_lands_on_the_code_panel() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    page.press_key("Tab").await;
    assert_eq!(page.eval(ACTIVE).await, json!("skip-link"));
    let r = page
        .eval("(() => { const r = document.activeElement.getBoundingClientRect(); return [r.top >= 0, r.height]; })()")
        .await;
    assert_eq!(r[0], json!(true), "visible when focused: {r}");
    page.press_key("Enter").await;
    page.wait_for_js("location.hash === '#code-h' && document.activeElement.id === 'code-h'")
        .await;
    // The next Tab continues inside the code panel, not at the top of the page.
    page.press_key("Tab").await;
    let inside = page
        .eval("document.querySelector('.panel-code').contains(document.activeElement)")
        .await;
    assert_eq!(inside, json!(true));
}

#[tokio::test]
async fn every_control_is_reached_by_tab_in_screen_order_with_a_3px_ring() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let mut seen = Vec::new();
    for _ in 0..16 {
        page.press_key("Tab").await;
        let v = page
            .eval(
                "(() => { const e = document.activeElement; const c = getComputedStyle(e); \
                 const lab = e.id || e.getAttribute('role') || e.className || e.tagName; \
                 return [lab, parseFloat(c.outlineWidth), c.outlineStyle, e.matches(':focus-visible')]; })()",
            )
            .await;
        // Tabbing past the last control leaves the page (focus is on the body).
        if v[0] == json!("BODY") {
            break;
        }
        assert!(v[1].as_f64().unwrap() >= 3.0, "ring under 3px: {v}");
        assert_ne!(v[2], json!("none"), "{v}");
        assert_eq!(v[3], json!(true), "{v}");
        seen.push(v[0].as_str().unwrap().to_string());
    }
    let pos = |n: &str| {
        seen.iter()
            .position(|s| s == n)
            .unwrap_or_else(|| panic!("{n} not reached: {seen:?}"))
    };
    assert_eq!(seen[0], "skip-link", "{seen:?}");
    assert!(pos("gate-button") < pos("tab"), "{seen:?}");
    assert!(
        pos("tab") < pos("tabpanel"),
        "scroll region after the tabs: {seen:?}"
    );
    // The plan editor's document buttons come last, after every panel above them.
    assert!(pos("tabpanel") < seen.len() - 1, "{seen:?}");
    assert_eq!(seen.last().unwrap(), "BUTTON", "{seen:?}");
    assert!(seen.len() >= 5, "{seen:?}");
}

#[tokio::test]
async fn the_gate_button_shows_a_visible_ring_on_the_keyboard() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    for _ in 0..4 {
        page.press_key("Tab").await;
        if page.eval(ACTIVE).await == json!("gate-button") {
            break;
        }
    }
    assert_eq!(page.eval(ACTIVE).await, json!("gate-button"));
    shot(&mut page, &rig, "t37-focus-ring.png").await;
}

const RING: &str = "(() => { const e = document.activeElement; \
    return [e.id, getComputedStyle(e).outlineStyle, e.matches(':focus-visible')]; })()";

#[tokio::test]
async fn the_gate_and_its_status_keep_the_ring_when_focus_arrives_from_the_keyboard() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    // A key press makes a script focus count as keyboard focus.
    page.press_key("Tab").await;
    page.eval("document.getElementById('gate').focus()").await;
    assert_eq!(page.eval(RING).await, json!(["gate", "solid", true]));

    // Approve by keyboard: focus lands on the status text, which shows the ring.
    for _ in 0..4 {
        if page.eval(ACTIVE).await == json!("gate-button") {
            break;
        }
        page.press_key("Tab").await;
    }
    page.press_enter_to_activate().await;
    page.wait_for_js("document.getElementById('gate-dialog').open")
        .await;
    page.press_key("Tab").await;
    page.press_enter_to_activate().await;
    page.wait_for_js("!!document.getElementById('gate-status')")
        .await;
    assert_eq!(
        page.eval(RING).await,
        json!(["gate-status", "solid", true]),
        "the status text shows a ring after a keyboard approval"
    );
    shot(&mut page, &rig, "t38-status-focus-ring.png").await;
}

#[tokio::test]
async fn the_tablist_has_roles_one_tab_stop_and_arrow_home_end_keys() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let v = page
        .eval(
            "(() => { const l = document.querySelector('#code [role=tablist]'); \
             const t = [...l.querySelectorAll('[role=tab]')]; \
             return [t.length, t.filter(x => x.tabIndex === 0).length, \
             t.filter(x => x.getAttribute('aria-selected') === 'true').length, \
             !!document.querySelector('#code [role=tabpanel]')]; })()",
        )
        .await;
    assert_eq!(v, json!([3, 1, 1, true]), "{v}");
    page.eval("(() => { document.querySelector('#code [role=tab][tabindex=\"0\"], #code [role=tab][aria-selected=true]').focus(); return true; })()")
        .await;
    let idx = "(() => [...document.querySelectorAll('#code [role=tab]')].indexOf(document.activeElement))()";
    let start = page.eval(idx).await.as_i64().unwrap();
    page.press_key("ArrowRight").await;
    assert_eq!(page.eval(idx).await.as_i64().unwrap(), (start + 1) % 3);
    page.press_key("Home").await;
    assert_eq!(page.eval(idx).await, json!(0));
    page.press_key("End").await;
    assert_eq!(page.eval(idx).await, json!(2));
    page.press_key("ArrowRight").await;
    assert_eq!(page.eval(idx).await, json!(0), "wraps");
    page.press_key("ArrowLeft").await;
    assert_eq!(page.eval(idx).await, json!(2), "wraps back");
}

const TAB_STATE: &str = "[...document.querySelectorAll('#code [role=tab]')].map(t => \
    [t.dataset.path, t.getAttribute('aria-selected')])";
const FIRST_ROW: &str = "document.querySelector('#code [role=tabpanel] .ln').textContent";
const FOCUSED_PATH: &str = "(document.activeElement.dataset || {}).path";

#[tokio::test]
async fn enter_space_and_click_select_a_tab_and_never_reach_approval() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let before = std::fs::read_to_string(rig.project().join("docs/plan/plan.md")).unwrap();
    // The newest edit is in src/a.rs, so tab 0 (src/b.rs) is not the one on show.
    assert_eq!(
        page.eval(&format!("({TAB_STATE})[2][1]")).await,
        json!("true")
    );
    page.eval("(() => { document.querySelectorAll('#code [role=tab]')[0].focus(); return 1; })()")
        .await;
    // Arrow keys only move focus: manual activation.
    page.press_key("ArrowRight").await;
    assert_eq!(page.eval(FOCUSED_PATH).await, json!("/work/src/c.rs"));
    assert_eq!(
        page.eval(&format!("({TAB_STATE})[2][1]")).await,
        json!("true")
    );
    page.press_key("Home").await;
    page.press_key("Enter").await;
    let st = page.eval(TAB_STATE).await;
    assert_eq!(
        st,
        json!([
            ["/work/src/b.rs", "true"],
            ["/work/src/c.rs", "false"],
            ["/work/src/a.rs", "false"]
        ])
    );
    assert!(page
        .eval(FIRST_ROW)
        .await
        .as_str()
        .unwrap()
        .contains("fn b()"));
    assert_eq!(
        page.eval(FOCUSED_PATH).await,
        json!("/work/src/b.rs"),
        "focus stays"
    );
    page.press_key("ArrowRight").await;
    page.press_key(" ").await;
    assert!(page
        .eval(FIRST_ROW)
        .await
        .as_str()
        .unwrap()
        .contains("fn c()"));
    page.click("#code [role=tab][data-path=\"/work/src/a.rs\"]")
        .await;
    assert!(page
        .eval(FIRST_ROW)
        .await
        .as_str()
        .unwrap()
        .contains("let a"));
    // A newer edit to another file keeps the owner's choice.
    page.click("#code [role=tab][data-path=\"/work/src/c.rs\"]")
        .await;
    rig.append_edit_by(DEV_ID, "src/d.rs", "", "fn d() {}");
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 4")
        .await;
    let st = page.eval(TAB_STATE).await;
    assert_eq!(st[1], json!(["/work/src/c.rs", "true"]), "{st}");
    assert_eq!(st[3], json!(["/work/src/d.rs", "false"]), "{st}");
    // Neither key approved anything: the plan is untouched and the gate is still offered.
    let after = std::fs::read_to_string(rig.project().join("docs/plan/plan.md")).unwrap();
    assert_eq!(before, after);
    assert!(page
        .eval("!!document.querySelector('#gate-button')")
        .await
        .as_bool()
        .unwrap());
}

#[tokio::test]
async fn focus_stays_on_the_same_file_when_an_old_tab_drops_off() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    page.eval("(() => { document.querySelectorAll('#code [role=tab]')[1].focus(); return 1; })()")
        .await;
    assert_eq!(page.eval(FOCUSED_PATH).await, json!("/work/src/c.rs"));
    // 48 more files push the 50-edit list past its cap, so src/b.rs leaves and every index shifts.
    for i in 0..48 {
        rig.append_edit_by(DEV_ID, &format!("src/x{i}.rs"), "", "fn x() {}");
    }
    page.wait_for_js("!document.querySelector('#code [role=tab][data-path=\"/work/src/b.rs\"]')")
        .await;
    assert_eq!(page.eval(FOCUSED_PATH).await, json!("/work/src/c.rs"));
}

#[tokio::test]
async fn language_and_headings_form_a_valid_outline() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let v = page
        .eval(
            "[document.documentElement.lang, [...document.querySelectorAll('h1,h2,h3,h4,h5,h6')] \
             .map(h => +h.tagName[1])]",
        )
        .await;
    assert_eq!(v[0], json!("en"));
    let levels: Vec<i64> = v[1]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_i64().unwrap())
        .collect();
    assert_eq!(levels.iter().filter(|l| **l == 1).count(), 1, "{levels:?}");
    assert_eq!(levels[0], 1, "{levels:?}");
    for w in levels.windows(2) {
        assert!(w[1] <= w[0] + 1, "heading level skips: {levels:?}");
    }
}

#[tokio::test]
async fn task_states_and_diff_lines_carry_a_symbol_or_text_beside_colour() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = ready(&browser, &rig).await;
    let v = page
        .eval(
            "[...document.querySelectorAll('#lane .state')].map(e => \
             [e.textContent, getComputedStyle(e, '::before').content])",
        )
        .await;
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 3, "{v}");
    let mut symbols = std::collections::BTreeSet::new();
    for r in rows {
        assert!(!r[0].as_str().unwrap().is_empty(), "{v}");
        let c = r[1].as_str().unwrap();
        assert!(
            c.len() > 2 && c != "none" && c != "normal",
            "no symbol: {v}"
        );
        symbols.insert(c.to_string());
    }
    assert_eq!(symbols.len(), 3, "each state has its own symbol: {v}");
    let signs = page
        .eval("[...document.querySelectorAll('#code .ln.add s, #code .ln.del s')].map(e => e.textContent)")
        .await;
    let signs: Vec<_> = signs
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().trim().to_string())
        .collect();
    assert!(
        signs.iter().all(|s| s == "+" || s == "-") && !signs.is_empty(),
        "{signs:?}"
    );
    let status = page
        .eval("document.getElementById('status').textContent")
        .await;
    assert!(!status.as_str().unwrap().is_empty());
    page.set_viewport(1280, 1000).await;
    shot(&mut page, &rig, "t37-symbols.png").await;
}
