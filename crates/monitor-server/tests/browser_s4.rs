//! Slice S4 in a real headless Chrome against the real server: the crab scene on WebGPU
//! (AC-1, AC-2, AC-3, AC-5, AC-28, AC-29, including the code panel's typing-in). `browser_s4_fallback.rs` has AC-38. Skips with a
//! message when no Chrome is installed or Chrome has no GPU adapter. Chrome cannot start
//! inside a macOS sandbox.
//!
//! The tests read the real compositor output: a screenshot is decoded in the page and its
//! pixels are counted inside boxes computed from the client's own scene layout.

mod common;

use std::time::{Duration, Instant};

use common::browser::{Browser, Page, PageSetup};
use common::rig::{Rig, DEV_ID};
use common::scene::*;
use monitor_core::persona::NAMED;
use serde_json::{json, Value};

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s4: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

/// The five-persona session of the scene test: two sleepers first, then four workers, the
/// developer writing. Returns the rig and the page, scrolled to the scene.
async fn persona_session(browser: &Browser) -> (Rig, Page) {
    // A short window so the two sleepers can be seen to fall asleep before the workers wake.
    let rig = Rig::start_with(
        6,
        &[
            (REVIEWER_ID, "code-reviewer"),
            (SECURITY_ID, "security-reviewer"),
            (DESIGNER_ID, "designer"),
            (READER_ID, "reader"),
            (ARCHITECT_ID, "architect"),
        ],
    );
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    if !has_adapter(&mut page).await {
        return (rig, page);
    }
    rig.append_text_by(READER_ID, "reading");
    rig.append_text_by(ARCHITECT_ID, "designing");
    page.wait_for_js("document.querySelectorAll('#roster li').length === 2")
        .await;
    page.wait_for_js(
        "[...document.querySelectorAll('#roster li span')].every(s => s.innerText === 'asleep')",
    )
    .await;
    (rig, page)
}

const WORKERS: [&str; 3] = [REVIEWER_ID, SECURITY_ID, DESIGNER_ID];

#[tokio::test]
async fn scene_draws_one_distinct_persona_per_agent_sleepers_on_the_bench_and_a_beam() {
    let browser = chrome_or_skip!();
    let (rig, mut page) = persona_session(&browser).await;
    if page.eval("!!navigator.gpu").await != json!(true) || !has_adapter(&mut page).await {
        return;
    }
    keep_busy(&rig, &WORKERS);
    rig.append_text("developer is working");
    // The live region holds only the latest change, so read it as the workers wake.
    page.wait_for_js("[...document.querySelectorAll('#announcer p')].some(p => / started (working|reviewing|editing src\\/scene\\.rs)$/.test(p.innerText))")
        .await;
    let announced = page
        .eval("[...document.querySelectorAll('#announcer p')].map(p => p.innerText)")
        .await;
    let announced: Vec<String> = announced
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect();
    page.wait_for_js("document.querySelectorAll('#roster li').length === 6 && document.querySelector('#stage canvas') !== null")
        .await;
    page.eval("document.querySelector('#stage').scrollIntoView({block: 'center'})")
        .await;

    let rows = roster(&mut page).await;
    assert_eq!(rows.len(), 6, "{rows:?}");
    let view = expected_view(&rows, "developer");
    // AC-1: one crab per agent, and every persona has its own body colour.
    assert_eq!(view.instances.len(), rows.len());
    let named: Vec<[u8; 3]> = NAMED
        .iter()
        .map(|p| [p.body.0, p.body.1, p.body.2])
        .collect();
    let mut colours = named.clone();
    colours.extend(rows.iter().map(|(n, _)| greyed(body(n))));
    let boxes: Vec<[f32; 4]> = view.instances.iter().map(|i| canvas_box(i.rect)).collect();

    // Native layout facts: a sleeper's box ends on the shelf, an awake crab's is off the bench.
    for (n, (name, state)) in rows.iter().enumerate() {
        if state == "asleep" {
            assert_eq!(
                boxes[n][3], view.scene.shelf_top,
                "{name} rests on the shelf"
            );
        } else {
            assert!(
                boxes[n][3] < view.scene.shelf_top - 40.0,
                "{name} is on the bench"
            );
        }
    }

    // The crabs hop into place; keep the agents busy and look until the pixels agree with
    // the layout everywhere at once.
    let start = Instant::now();
    loop {
        keep_busy(&rig, &WORKERS);
        let found = probe(&mut page, &boxes, &colours).await;
        match judge_scene(&rows, &named, &found) {
            Ok(()) => break,
            Err(why) => assert!(
                start.elapsed() < WAIT,
                "scene never matched the layout: {why}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let sizes: Vec<f32> = view
        .instances
        .iter()
        .map(|i| canvas_box(i.rect)[2] - canvas_box(i.rect)[0])
        .collect();
    let (asleep_w, awake_w) = (sizes[0], sizes[2]);
    assert!(
        asleep_w < awake_w * 0.75,
        "sleepers are visibly smaller: {sizes:?}"
    );

    // AC-5: the writing developer's beam runs from its crab to the code panel corner. Dashes
    // slide, so ask for most points along the line, not every one.
    let points = beam_points(&view);
    let beam_colour = blend(body("developer"));
    let mut lit = 0;
    let start = Instant::now();
    while start.elapsed() < WAIT {
        keep_busy(&rig, &WORKERS);
        let hits = probe(&mut page, &points, &[beam_colour]).await;
        lit = hits.iter().filter(|h| count(h, 0) >= 3).count();
        if lit >= points.len() / 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        lit >= points.len() / 2,
        "beam drawn at {lit} of {} points",
        points.len()
    );

    // AC-3 and AC-28: labels are real DOM text, the sleeper has name and state only, a
    // working crab has its role line, the canvas is hidden and not focusable, and changes
    // are announced politely.
    let labels = page
        .eval("[...document.querySelectorAll('#roster li')].map(li => [...li.children].map(c => c.innerText))")
        .await;
    let labels = labels.as_array().unwrap();
    assert_eq!(labels[0], json!(["reader", "asleep"]), "{labels:?}");
    let dev = labels.iter().find(|l| l[0] == json!("developer")).unwrap();
    assert_eq!(dev[0], json!("developer"), "{dev}");
    assert_eq!(dev[1], json!("working"), "{dev}");
    let role = dev[2].as_str().unwrap_or_default();
    assert!(
        role.starts_with("using "),
        "a working crab shows its role line: {dev}"
    );
    // These two have only ever sent text, so their role line is the persona's static one.
    for (name, role) in [
        ("code-reviewer", "reading the diff"),
        ("security-reviewer", "checking trust edges"),
    ] {
        let l = labels.iter().find(|l| l[0] == json!(name)).unwrap();
        assert_eq!(l, &json!([name, "reviewing", role]), "{labels:?}");
    }
    let canvas = page
        .eval("(() => { const c = document.querySelectorAll('#stage canvas'); const c0 = c[0]; return [c.length, c0.getAttribute('aria-hidden'), c0.tabIndex, c0.hasAttribute('tabindex')]; })()")
        .await;
    assert_eq!(canvas, json!([1, "true", -1, false]), "{canvas}");
    let live = page
        .eval("document.getElementById('announcer').getAttribute('aria-live')")
        .await;
    assert_eq!(live, json!("polite"));
    let line = |l: &String| {
        [" started working", " started reviewing", " went to sleep"]
            .iter()
            .any(|tail| l.ends_with(tail))
            || l == "developer started editing src/scene.rs"
    };
    assert!(announced.iter().all(line), "{announced:?}");
    assert!(
        announced.iter().any(|l| l.contains(" started ")),
        "{announced:?}"
    );

    // The stage goes to the top so every roster row under it is in the proof shot.
    page.eval("document.querySelector('#stage').scrollIntoView({block: 'start'})")
        .await;
    let png = proof_dir(&rig).join("s4-scene.png");
    keep_busy(&rig, &WORKERS);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
    assert_console_errors(&mut page).await;
}

#[tokio::test]
async fn a_bench_shelf_is_drawn_directly_under_each_sleeper_with_no_gap() {
    let browser = chrome_or_skip!();
    let (_rig, mut page) = persona_session(&browser).await;
    if page.eval("!!navigator.gpu").await != json!(true) || !has_adapter(&mut page).await {
        return;
    }
    page.eval("document.querySelector('#stage').scrollIntoView({block: 'center'})")
        .await;
    let rows = roster(&mut page).await;
    assert!(rows.iter().all(|(_, state)| state == "asleep"), "{rows:?}");
    let view = expected_view(&rows, "developer");
    let top = view.scene.shelf_top;
    let shelf = [shelf_rgb()];

    // For each sleeper: its own box, then a 3px strip starting 1px under it. Last, two strips
    // clear of any crab, just above and just below the shelf's top edge.
    let mut boxes = Vec::new();
    for instance in &view.instances {
        let b = canvas_box(instance.rect);
        boxes.push(b);
        boxes.push([b[0], top + 1.0, b[2], top + 4.0]);
    }
    boxes.push([20.0, top - 4.0, 40.0, top - 1.0]);
    boxes.push([20.0, top + 1.0, 40.0, top + 4.0]);

    let start = Instant::now();
    loop {
        let found = probe(&mut page, &boxes, &shelf).await;
        match judge_shelf(&found) {
            Ok(()) => break,
            Err(why) => assert!(start.elapsed() < WAIT, "no bench shelf: {why}"),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_console_errors(&mut page).await;
}

/// A developer writing, a designer working, the scene scrolled into view; the page counts
/// the frames it asks for.
async fn writing_session(browser: &Browser, reduced: bool) -> Option<(Rig, Page)> {
    let rig = Rig::start_with(30, &[(DESIGNER_ID, "designer")]);
    let setup = PageSetup {
        init_scripts: vec![format!("(() => {{ {COUNT_RAF} }})();")],
        reduced_motion: reduced,
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    page.wait_for_text("Connected").await;
    if !has_adapter(&mut page).await {
        return None;
    }
    page.wait_for_js("document.querySelector('#stage canvas') !== null")
        .await;
    // Let the first draw and any start-up frames finish before the window is measured.
    tokio::time::sleep(Duration::from_millis(500)).await;
    rig.append_text_by(DESIGNER_ID, "painting");
    rig.append_text("writing");
    page.wait_for_js("document.querySelectorAll('#roster li').length === 2")
        .await;
    page.eval("document.querySelector('#stage').scrollIntoView({block: 'center'})")
        .await;
    Some((rig, page))
}

#[tokio::test]
async fn reduced_motion_schedules_no_frames_and_draws_a_solid_beam_at_once() {
    let browser = chrome_or_skip!();
    let Some((rig, mut page)) = writing_session(&browser, true).await else {
        return;
    };
    assert_eq!(
        page.eval("matchMedia('(prefers-reduced-motion: reduce)').matches")
            .await,
        json!(true),
        "the emulation took"
    );
    let rows = roster(&mut page).await;
    let view = expected_view(&rows, "developer");
    let points = beam_points(&view);
    let beam = [blend(body("developer"))];

    // AC-29: state changes and new code appear at once, with no frame loop behind them. Edits
    // keep arriving, so the beam stays up, and none of them may ask for an animation frame.
    let before = frames_requested(&mut page).await;
    let start = Instant::now();
    let mut solid = false;
    while start.elapsed() < WAIT && !solid {
        keep_busy(&rig, &[DESIGNER_ID]);
        let hits = probe(&mut page, &points, &beam).await;
        solid = hits.iter().all(|h| count(h, 0) >= 3);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(solid, "a reduced-motion beam is solid from the first draw");
    // Two moments apart: the same solid line, and still no frames asked for.
    tokio::time::sleep(Duration::from_millis(700)).await;
    keep_busy(&rig, &[DESIGNER_ID]);
    let again = probe(&mut page, &points, &beam).await;
    assert!(
        again.iter().all(|h| count(h, 0) >= 3),
        "the beam is static: {again:?}"
    );
    assert_eq!(
        frames_requested(&mut page).await,
        before,
        "reduced motion runs no animation frame loop"
    );
    assert_console_errors(&mut page).await;
}

#[tokio::test]
async fn without_reduced_motion_the_same_session_does_run_a_frame_loop() {
    // The control for the test above: the counter really counts, so zero there means zero.
    let browser = chrome_or_skip!();
    let Some((rig, mut page)) = writing_session(&browser, false).await else {
        return;
    };
    let before = frames_requested(&mut page).await;
    let start = Instant::now();
    while start.elapsed() < WAIT && frames_requested(&mut page).await == before {
        keep_busy(&rig, &[DESIGNER_ID]);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        frames_requested(&mut page).await > before,
        "no frames were asked for without reduced motion"
    );
}

/// Keeps every line the live region is given; a later change replaces the lines on screen.
const WATCH_ANNOUNCER: &str = r#"(() => {
  window.__said = [];
  new MutationObserver(records => {
    for (const r of records) {
      if (r.target.id !== 'announcer') continue;
      for (const n of r.addedNodes) window.__said.push([n.textContent, n.children.length]);
    }
  }).observe(document, {childList: true, subtree: true});
})()"#;

#[tokio::test]
async fn the_live_region_names_the_edited_file_redacted_and_once_per_stint() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with(30, &[(DESIGNER_ID, "designer")]);
    let setup = PageSetup {
        init_scripts: vec![WATCH_ANNOUNCER.to_string()],
        reduced_motion: false,
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    page.wait_for_text("Connected").await;
    rig.append_edit_by(DEV_ID, "src/parser.rs", "x", "y");
    page.wait_for_js(
        "window.__said.some(([t]) => t === 'developer started editing src/parser.rs')",
    )
    .await;
    // A second file in the same stint says nothing; the designer's line below marks that the
    // page has taken it in. Its path has a bidi override, markup, and a secret split by a
    // zero-width space. The secret is built from pieces so none sits in the source.
    rig.append_edit_by(DEV_ID, "src/other.rs", "x", "y");
    let secret = ["sk", "_live_", &"X".repeat(10), "\u{200b}", &"X".repeat(14)].concat();
    rig.append_edit_by(DESIGNER_ID, &format!("{secret}/\u{202e}<b>.rs"), "x", "y");
    page.wait_for_js("window.__said.some(([t]) => t.startsWith('designer started editing'))")
        .await;
    assert_eq!(
        page.eval("window.__said").await,
        json!([
            ["developer started working", 0],
            ["developer started editing src/parser.rs", 0],
            ["designer started working", 0],
            ["designer started editing [REDACTED]/<b>.rs", 0],
        ])
    );
    let shown = page.text().await;
    assert!(!shown.contains(&"X".repeat(12)), "{shown}");
    assert_console_errors(&mut page).await;
}

/// Notes how each code row stands the moment it enters the page once `__armed` is set. Rows
/// are chosen as added diff rows (`.ln.add`), not by the typing class, so a fix that drops the class
/// under reduced motion is still judged on what it shows. The observer runs before the next
/// frame, so a 0.4 s animation cannot finish unseen.
const WATCH_TYPING: &str = r#"(() => {
  window.__typed = [];
  window.__armed = false;
  new MutationObserver(records => {
    if (!window.__armed) return;
    for (const node of records.flatMap(r => [...r.addedNodes])) {
      if (!node.querySelectorAll || !node.isConnected) continue;
      const rows = node.matches('.ln.add') ? [node] : node.querySelectorAll('.ln.add');
      for (const row of rows) {
        const running = row.getAnimations().map(a => [a.animationName, a.playState]);
        const s = getComputedStyle(row), box = row.getBoundingClientRect();
        const shown = s.display !== 'none' && s.visibility === 'visible' && s.opacity === '1'
          && s.clipPath === 'none' && box.width > 0 && box.height > 0;
        window.__typed.push({running, shown});
      }
    }
  }).observe(document, {childList: true, subtree: true});
})()"#;

/// Sends one edit of two added lines to an open page and returns what `WATCH_TYPING` saw.
async fn new_code_rows(browser: &Browser, reduced: bool) -> Vec<Value> {
    let rig = Rig::start_with(30, &[]);
    let setup = PageSetup {
        init_scripts: vec![WATCH_TYPING.to_string()],
        reduced_motion: reduced,
    };
    let mut page = browser.open_with(&rig.launch_url(), &setup).await;
    page.wait_for_text("Connected").await;
    assert_eq!(
        page.eval("matchMedia('(prefers-reduced-motion: reduce)').matches")
            .await,
        json!(reduced),
        "the page has the motion preference this case asks for"
    );
    page.eval("window.__armed = true").await;
    rig.append_edit_by(DEV_ID, "src/lib.rs", "x", "fn fresh() {}\nfn also() {}");
    page.wait_for_js("window.__typed.length >= 2").await;
    let typed = page.eval("window.__typed").await;
    assert_console_errors(&mut page).await;
    typed.as_array().unwrap().clone()
}

#[tokio::test]
async fn reduced_motion_shows_new_code_rows_at_once_with_no_typing_animation() {
    let browser = chrome_or_skip!();
    for row in new_code_rows(&browser, true).await {
        assert_eq!(row, json!({"running": [], "shown": true}));
    }
}

#[tokio::test]
async fn without_reduced_motion_new_code_rows_do_type_in() {
    // The control for the test above: the same watcher sees the animation when it is on.
    let browser = chrome_or_skip!();
    for row in new_code_rows(&browser, false).await {
        assert_eq!(
            row,
            json!({"running": [["typing-in", "running"]], "shown": false})
        );
    }
}

/// The shelf strip is judged against the pixels the probe sampled, not canvas pixels, so a
/// screenshot at another scale than the canvas is not failed for being smaller.
#[test]
fn shelf_solidity_is_judged_in_sampled_pixels() {
    // A 0.5 scale screenshot samples 50 x 5 pixels under the sleeper, all shelf coloured.
    let under = json!({"counts": [250], "lowest": -1, "height": 5, "area": 250});
    let sleeper = json!({"counts": [0], "lowest": 48, "height": 50, "area": 2500});
    let above = json!({"counts": [0], "lowest": -1, "height": 5, "area": 250});
    let found = [sleeper.clone(), under.clone(), above.clone(), under];
    assert_eq!(judge_shelf(&found), Ok(()));

    // A strip that is only 200 of 250 shelf pixels is not solid under the sleeper.
    let thin = json!({"counts": [200], "lowest": -1, "height": 5, "area": 250});
    let err = judge_shelf(&[sleeper, thin.clone(), above, thin]).unwrap_err();
    assert!(err.contains("no shelf under sleeper 0"), "{err}");
}

/// How long the killed processes of the group get to stop running. They were measured at
/// under 20 ms; the rest is room for a loaded machine. The wait ends as soon as they have.
const GROUP_EXIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Members of process group `pgid` that are still running. A zombie has finished and only
/// waits for its parent to collect it, which some machines' PID 1 takes seconds to do.
fn running_in_group(pgid: u32) -> usize {
    let out = std::process::Command::new("ps")
        // One -o per column: BSD ps reads all that follows the first `=` as a header.
        .args(["-A", "-o", "pgid=", "-o", "stat="])
        .output()
        .unwrap();
    assert!(out.status.success(), "ps failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().split_once(' '))
        .filter(|(g, stat)| g.parse() == Ok(pgid) && !stat.trim().starts_with('Z'))
        .count()
}

/// Polls `done` until it is true or the deadline passes.
fn within_deadline(mut done: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + GROUP_EXIT_DEADLINE;
    while !done() {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

#[test]
fn dropping_the_browser_kills_its_whole_process_group() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let browser = chrome_or_skip!();
    let pid = browser.pid();
    let alive = |pid: u32| {
        std::process::Command::new("kill")
            .args(["-0", "--"])
            .arg(format!("-{pid}"))
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(alive(pid), "group {pid} should be running before the drop");
    // Chrome's helpers exit on their own once the main process dies, so their going proves
    // nothing about the group. This member only ends if the group itself is signalled.
    let mut sentinel = std::process::Command::new("sleep")
        .arg("60")
        // A leftover one must not hold the test runner's output pipes open.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(pid as i32)
        .spawn()
        .unwrap();
    assert!(running_in_group(pid) >= 2, "ps does not see group {pid}");
    drop(browser);
    let mut ended = None;
    within_deadline(|| {
        ended = sentinel.try_wait().unwrap();
        ended.is_some()
    });
    if ended.is_none() {
        sentinel.kill().unwrap();
        sentinel.wait().unwrap();
    }
    assert_eq!(
        ended.and_then(|s| s.signal()),
        Some(9),
        "group {pid} was not killed: a member kept running after the drop"
    );
    assert!(
        within_deadline(|| running_in_group(pid) == 0),
        "group {pid} still has running processes after {GROUP_EXIT_DEADLINE:?}"
    );
}
