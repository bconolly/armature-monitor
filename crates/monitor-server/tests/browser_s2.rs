//! Slice S2 in a real headless Chrome against the real server: the task lane
//! (AC-11, AC-12, AC-13) and the code panel (AC-6, AC-7, AC-8). Skips with a message
//! when no Chrome is installed. Chrome cannot start inside a macOS sandbox.

mod common;

use common::browser::{Browser, Page};
use common::rig::{Rig, DEV_ID, SECOND_ID};
use common::shared::shot;
use serde_json::json;

const PLAN: &str =
    "# Plan\n\n| Task id | Slice | AC ids | Name | Status |\n|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Parse the transcript | done |\n\
| T2 | S1 Walking skeleton | AC-2 | Serve the page | done |\n\
| T3 | S2 Tasks and code | AC-11 | Task lane view | planned |\n\
| T4 | S2 Tasks and code | AC-12 | Code panel tabs | planned |\n\
| T5 | S3 Gate | AC-14 | Approval dialog | planned |\n";

const PROGRESS_A: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 1 | ok |\n| T2 | done | 2 | ok |\n| T3 | building | 0 | base: abc |\n";

const PROGRESS_B: &str = "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 1 | ok |\n| T2 | done | 2 | ok |\n| T3 | built | 2 | base: abc, head: def |\n\
| T4 | building | 0 | base: def |\n";

const PROGRESS_REVIEWING: &str =
    "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 1 | ok |\n| T2 | done | 2 | ok |\n| T3 | reviewing | 2 | base: abc |\n\
| T4 | building | 0 | base: def |\n";

const RUST_OLD: &str = "let total = 1;";
const RUST_NEW: &str = "let total = 42; // answer\nlet name = \"crab\";\nfn main() { loop {} }";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s2: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

/// Lane rows as (slice heading, [(name, id, state)]) read from the DOM in order.
async fn lane_rows(page: &mut Page) -> serde_json::Value {
    page.eval(
        "[...document.querySelectorAll('#lane section')].map(s => [s.querySelector('h3').innerText, \
         [...s.querySelectorAll('li')].map(li => [...li.children].map(c => c.innerText))])",
    )
    .await
}

#[tokio::test]
async fn lane_lists_slices_in_plan_order_with_state_text_and_follows_progress_md() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS_A);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Parse the transcript").await;

    // AC-11: slices in plan order, plain name first and id second.
    // AC-12: every state is spelled out as text, including not started.
    let rows = lane_rows(&mut page).await;
    assert_eq!(
        rows,
        json!([
            [
                "S1 Walking skeleton",
                [
                    ["Parse the transcript", "T1", "done"],
                    ["Serve the page", "T2", "done"]
                ]
            ],
            [
                "S2 Tasks and code",
                [
                    ["Task lane view", "T3", "building"],
                    ["Code panel tabs", "T4", "not started"]
                ]
            ],
            ["S3 Gate", [["Approval dialog", "T5", "not started"]]],
        ]),
        "{rows}"
    );

    // AC-13: the lane follows progress.md without a reload. The window marker would
    // vanish on a navigation.
    page.eval("window.__noReload = 1").await;
    rig.write_progress(PROGRESS_B);
    page.wait_for_text("in review, turn 2").await;
    page.wait_for_js("document.querySelector('#lane').innerText.includes('building')")
        .await;
    let rows = lane_rows(&mut page).await;
    assert_eq!(
        rows[1][1][0],
        json!(["Task lane view", "T3", "in review, turn 2"])
    );
    assert_eq!(rows[1][1][1], json!(["Code panel tabs", "T4", "building"]));
    assert_eq!(
        page.eval("window.__noReload").await,
        json!(1),
        "page reloaded"
    );

    // The plan itself changing also reaches the page.
    rig.write_plan(&PLAN.replace("Approval dialog", "Approve the plan"));
    page.wait_for_text("Approve the plan").await;
    assert_eq!(page.eval("window.__noReload").await, json!(1));
    assert_no_console_errors(&mut page).await;
}

/// AC-12 and AC-13: a task whose reviewers are running stays in the lane as text.
#[tokio::test]
async fn lane_shows_a_task_under_review_as_in_review_with_its_turn_and_not_done() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS_A);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Parse the transcript").await;

    page.eval("window.__noReload = 1").await;
    rig.write_progress(PROGRESS_REVIEWING);
    page.wait_for_text("in review, turn 2").await;
    let rows = lane_rows(&mut page).await;
    assert_eq!(
        rows[1][1][0],
        json!(["Task lane view", "T3", "in review, turn 2"])
    );
    assert_eq!(page.eval("window.__noReload").await, json!(1));
    if let Some(out) = std::env::var_os("ARMATURE_PROOF_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        page.eval("document.getElementById('lane').scrollIntoView()")
            .await;
        page.screenshot(&out.join("s4-fix2-lane-reviewing.png"))
            .await;
    }
    assert_no_console_errors(&mut page).await;
}

async fn assert_no_console_errors(page: &mut Page) {
    // The server has no favicon, so Chrome logs one 404 for it (T15-code-6).
    let errors: Vec<_> = page
        .console_errors()
        .await
        .into_iter()
        .filter(|e| !e.contains("/favicon.ico"))
        .collect();
    assert!(errors.is_empty(), "console errors: {errors:?}");
}

/// WCAG contrast of every syntax-coloured span against what it sits on: the panel
/// background, with the line's translucent added or removed tint laid over it. Also the
/// inactive tab label and the chip label against what is behind them, and each chip
/// fill against the page. Computed from the browser's own styles.
const CONTRAST_JS: &str = r#"(() => {
  /*WCAG*/
  const rgba = c => { const n = c.match(/[\d.]+/g).map(Number);
    return { rgb: n.slice(0, 3), a: n.length > 3 ? n[3] : 1 }; };
  const over = (f, base) => f.rgb.map((v, i) => v * f.a + base[i] * (1 - f.a));
  const solid = el => { const c = rgba(getComputedStyle(el).backgroundColor);
    return c.a === 1 ? c.rgb : over(c, [255, 255, 255]); };
  const code = rgba(getComputedStyle(document.querySelector('#code .code')).backgroundColor).rgb;
  const spans = [...document.querySelectorAll('#code .code span[class^=tok-]')];
  const under = s => { const ln = s.closest('.ln'); const t = rgba(getComputedStyle(ln).backgroundColor);
    return t.a === 0 ? code : over(t, code); };
  const colours = new Set(spans.map(s => getComputedStyle(s).color));
  const lowest = Math.min(...spans.map(s => ratio(rgba(getComputedStyle(s).color).rgb, under(s))));
  const tinted = spans.filter(s => /\b(add|del)\b/.test(s.closest('.ln').className)).length;
  const page = [255, 255, 255];
  const tabs = [...document.querySelectorAll('#code [role=tab][aria-selected=false]')];
  const tabLowest = Math.min(...tabs.map(t => ratio(rgba(getComputedStyle(t).color).rgb, page)));
  const chips = [...document.querySelectorAll('#code .chip')];
  const chipText = Math.min(...chips.map(c => ratio(rgba(getComputedStyle(c).color).rgb, solid(c))));
  const chipFill = Math.min(...chips.map(c => ratio(solid(c), page)));
  return { lowest, colours: colours.size, spans: spans.length, tinted, tabs: tabs.length,
    tabLowest, chips: chips.length, chipText, chipFill };
})()"#;

#[tokio::test]
async fn code_panel_shows_tabs_chip_signs_and_readable_colour() {
    let browser = chrome_or_skip!();
    // A short window so the chip can be seen to go away when the agent goes quiet, long
    // enough that a slow runner still reads it before it expires.
    let rig = Rig::start_with(8, &[]);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    rig.append_text("starting");
    page.wait_for_text("developer").await;
    rig.append_edit_by(common::rig::DEV_ID, "src/old.rs", "x", "fn old() {}");
    page.wait_for_text("src/old.rs").await;
    rig.append_edit_by(common::rig::DEV_ID, "src/lib.rs", RUST_OLD, RUST_NEW);
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 2")
        .await;

    // AC-6: one tab per file; the newest file's tab is selected and carries the chip
    // with the agent's name and persona colour.
    let tabs = page
        .eval("[...document.querySelectorAll('#code [role=tab]')].map(t => [t.firstChild.innerText, t.getAttribute('aria-selected'), t.querySelector('.chip') ? t.querySelector('.chip').innerText : null])")
        .await;
    assert_eq!(
        tabs,
        json!([
            ["/work/src/old.rs", "false", null],
            ["/work/src/lib.rs", "true", "developer: writing"]
        ]),
        "{tabs}"
    );
    let ax = page.ax_nodes().await;
    assert!(
        ax.iter()
            .any(|(r, n)| r == "tab" && n.contains("src/lib.rs")),
        "{ax:?}"
    );
    let chip = page
        .eval("(() => { const c = document.querySelector('#code .chip'); const s = getComputedStyle(c); return [c.className, s.color, s.borderTopColor]; })()")
        .await;
    assert_eq!(chip[0], json!("chip p-developer"));
    assert_eq!(
        chip[1],
        json!("rgb(217, 150, 43)"),
        "persona colour: {chip}"
    );
    assert_eq!(chip[2], json!("rgb(217, 150, 43)"));

    // AC-7: removed and added lines carry a - or + in the gutter, besides colour.
    let signs = page
        .eval("[...document.querySelectorAll('#code .ln')].map(l => [l.className.replace(' typing',''), l.querySelector('s').innerText])")
        .await;
    let signs = signs.as_array().unwrap();
    assert!(signs.contains(&json!(["ln del", "-"])), "{signs:?}");
    let added = signs
        .iter()
        .filter(|s| s == &&json!(["ln add", "+"]))
        .count();
    assert_eq!(added, 3, "three new lines each carry +: {signs:?}");
    assert!(signs.iter().all(|s| match s[0].as_str().unwrap() {
        "ln add" => s[1] == "+",
        "ln del" => s[1] == "-",
        _ => s[1].as_str().unwrap().trim().is_empty(),
    }));

    // AC-8: syntax colours exist and each meets 4.5:1 on the panel background.
    let c = page.eval(&common::shared::with_wcag(CONTRAST_JS)).await;
    assert!(c["spans"].as_u64().unwrap() >= 8, "{c}");
    assert!(
        c["colours"].as_u64().unwrap() >= 4,
        "several token colours: {c}"
    );
    assert!(c["lowest"].as_f64().unwrap() >= 4.5, "contrast: {c}");
    // AC-27: the tinted lines were measured, and the inactive tab and the chip read on
    // the page background (T21-code-1, T21-code-2).
    assert!(c["tinted"].as_u64().unwrap() >= 3, "tinted spans: {c}");
    assert_eq!(c["tabs"], json!(1), "{c}");
    assert!(c["tabLowest"].as_f64().unwrap() >= 4.5, "inactive tab: {c}");
    assert!(c["chips"].as_u64().unwrap() >= 1, "{c}");
    assert!(c["chipText"].as_f64().unwrap() >= 4.5, "chip text: {c}");
    assert!(c["chipFill"].as_f64().unwrap() >= 3.0, "chip fill: {c}");
    if let Some(out) = std::env::var_os("ARMATURE_PROOF_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        page.eval("document.getElementById('code').scrollIntoView()")
            .await;
        // The typing-in animation clips new rows until it ends.
        page.wait_for_js(
            "document.querySelector('#code').getAnimations({subtree: true}).every(a => a.playState === 'finished') && !!document.querySelector('#code .chip')",
        )
        .await;
        page.screenshot(&out.join("t38-tabs-chip-tinted-lines.png"))
            .await;
    }

    // The chip shows only while the agent is working: it goes when the window passes.
    page.wait_for_js("!document.querySelector('#code .chip')")
        .await;
    let tabs = page
        .eval("document.querySelectorAll('#code [role=tab]').length")
        .await;
    assert_eq!(tabs, json!(2), "the tabs stay after the chip goes");
    assert_no_console_errors(&mut page).await;
}

#[tokio::test]
async fn a_new_file_draws_only_added_rows_and_keeps_lifetimes_as_code() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with(60, &[]);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    rig.append_text("writing");
    page.wait_for_text("developer").await;
    let new = "fn f<'a>(x: &'a str) -> &'a str { x }\nlet raw = r#\"x\"#; // note\nlet c = 'y';\n";
    rig.append_edit_by(common::rig::DEV_ID, "src/new.rs", "", new);
    page.wait_for_text("src/new.rs").await;

    // Three lines and a trailing newline: three added rows, nothing removed.
    let rows = page
        .eval(
            "[...document.querySelectorAll('#code .ln')].map(l => l.querySelector('s').innerText)",
        )
        .await;
    assert_eq!(rows, json!(["+", "+", "+"]), "{rows}");
    let strings = page
        .eval("[...document.querySelectorAll('#code .tok-string')].map(s => s.textContent)")
        .await;
    assert_eq!(strings, json!(["\"x\"", "'y'"]), "{strings}");
    let comments = page
        .eval("[...document.querySelectorAll('#code .tok-comment')].map(s => s.textContent)")
        .await;
    assert_eq!(comments, json!(["// note"]), "{comments}");
    if let Some(out) = std::env::var_os("ARMATURE_PROOF_DIR").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        page.eval("document.querySelector('#code').scrollIntoView()")
            .await;
        // The typing-in animation clips new rows until it ends.
        page.wait_for_js(
            "document.querySelector('#code').getAnimations({subtree: true}).every(a => a.playState === 'finished')",
        )
        .await;
        page.screenshot(&out.join("t51-code-panel.png")).await;
    }
    assert_no_console_errors(&mut page).await;
}

#[tokio::test]
async fn tasks_and_code_together_with_two_agents_leave_proof() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with(60, &[(SECOND_ID, "architect")]);
    rig.write_plan(PLAN);
    rig.write_progress(PROGRESS_B);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    page.wait_for_text("Code panel tabs").await;
    rig.append_text("building");
    rig.append_text_by(SECOND_ID, "planning");
    page.wait_for_text("architect").await;
    rig.append_edit_by(common::rig::DEV_ID, "src/lane.rs", RUST_OLD, RUST_NEW);
    page.wait_for_text("src/lane.rs").await;
    rig.append_edit_by(
        SECOND_ID,
        "src/design.rs",
        "x",
        "// notes\nfn check() { 1 }",
    );
    page.wait_for_js("document.querySelectorAll('#code [role=tab]').length === 2")
        .await;

    // Each working agent has the chip on its own newest file, in its own persona colour
    // (a reviewer shows Reviewing, not Working, so it carries no chip).
    let chips = page
        .eval("[...document.querySelectorAll('#code .tab')].map(t => [t.firstChild.innerText, t.querySelector('.chip') && t.querySelector('.chip').innerText, t.querySelector('.chip') && t.querySelector('.chip').className])")
        .await;
    assert_eq!(
        chips,
        json!([
            [
                "/work/src/lane.rs",
                "developer: writing",
                "chip p-developer"
            ],
            [
                "/work/src/design.rs",
                "architect: writing",
                "chip p-architect"
            ]
        ]),
        "{chips}"
    );

    // Proof: a screenshot and the text of the page, with the lane and the code panel.
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| rig.dir().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    let text = page.text().await;
    assert!(
        text.contains("Parse the transcript") && text.contains("T3"),
        "{text}"
    );
    assert!(
        text.contains("in review, turn 2") && text.contains("src/design.rs"),
        "{text}"
    );
    std::fs::write(out.join("s2-tasks-code.txt"), &text).unwrap();
    let png = out.join("s2-tasks-code.png");
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
    assert_no_console_errors(&mut page).await;
}

#[tokio::test]
async fn roster_labels_and_the_polite_live_region_announce_a_state_change_once() {
    let browser = chrome_or_skip!();
    let rig = Rig::start();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    // The live region is polite, present from load and silent until an agent changes state.
    let region = page
        .eval("(() => { const r = document.getElementById('announcer'); return [r.getAttribute('aria-live'), r.children.length]; })()")
        .await;
    assert_eq!(region, json!(["polite", 0]));
    rig.append_edit("src/before.rs", "fn before() {}");
    page.wait_for_js("document.querySelectorAll('#announcer p').length === 1")
        .await;
    let said = page
        .eval("[...document.querySelectorAll('#announcer p')].map(p => p.innerText)")
        .await;
    let said = said[0].as_str().unwrap().to_owned();
    assert!(said.ends_with("started editing src/before.rs"), "{said}");
    // Each agent has a text label in the roster, and the canvas (when there is one) is hidden
    // from assistive technology so nothing is read twice.
    let labels = page
        .eval("[...document.querySelectorAll('#roster li')].map(li => li.innerText)")
        .await;
    let first = labels[0].as_str().unwrap().to_lowercase();
    assert!(first.contains("working"), "{labels}");
    let canvas = page
        .eval("[...document.querySelectorAll('#stage canvas')].every(c => c.getAttribute('aria-hidden') === 'true' && c.tabIndex < 0)")
        .await;
    assert_eq!(canvas, json!(true));
    // The same activity again says nothing.
    rig.append_text("still building");
    // Updates reach the page in order, so once a later edit is drawn the same-state line
    // before it has been handled (and ignored).
    rig.append_edit_by(DEV_ID, "src/after.rs", "x", "fn after() {}");
    page.wait_for_text("src/after.rs").await;
    let now = page
        .eval("[...document.querySelectorAll('#announcer p')].map(p => p.innerText)")
        .await;
    assert_eq!(now, json!([said]));
    assert_no_console_errors(&mut page).await;
}

#[tokio::test]
async fn each_crab_is_labelled_with_its_activity_and_the_live_region_never_speaks_a_detail() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with(30, &[("r1", "code-reviewer"), ("s1", "security-reviewer")]);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    page.eval("(() => { window.__said = []; const r = document.getElementById('announcer'); new MutationObserver(() => window.__said.push(r.innerText)).observe(r, {childList: true}); })()")
        .await;
    rig.append_tool_by("r1", "Read", json!({"file_path": "/work/src/parser.rs"}));
    rig.append_tool_by("s1", "Grep", json!({"pattern": "<b>parse_row"}));
    rig.append_tool_by(DEV_ID, "Bash", json!({"command": "cargo test"}));
    // The row's last part is the activity; the roster holds text only, never markup.
    page.wait_for_js(
        "['reading /work/src/parser.rs', 'searching for <b>parse_row', 'running cargo test']\
         .every(w => [...document.querySelectorAll('#roster li span:last-child')]\
         .some(s => s.innerText === w))",
    )
    .await;
    assert_eq!(
        page.eval("document.querySelectorAll('#roster b').length")
            .await,
        json!(0)
    );
    shot(&mut page, "t75-labels.png", "#roster").await;
    rig.append_edit("src/after.rs", "fn after() {}");
    page.wait_for_js("window.__said.some(t => t === 'developer started editing src/after.rs')")
        .await;
    let said = page.eval("window.__said.join(' ')").await.to_string();
    for detail in ["parser.rs", "parse_row", "cargo test"] {
        assert!(!said.contains(detail), "{said}");
    }
    assert_no_console_errors(&mut page).await;
}
