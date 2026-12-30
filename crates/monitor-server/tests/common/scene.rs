//! Helpers for the S4 browser tests: reading the drawn scene back from a screenshot and
//! the page checks both S4 test files share.

use std::path::PathBuf;
use std::time::Duration;

use super::browser::{drawing_runs, this_run, Page};
use super::rig::Rig;
use monitor_client::gpu::{CrabSpec, FrameView, CANVAS_H, CANVAS_W};
use monitor_core::palette::SHELF;
use monitor_core::persona::persona_for;
use monitor_core::scene::AgentState;
use serde_json::{json, Value};

pub const WAIT: Duration = Duration::from_secs(20);
/// The page background the scene is drawn over (the renderer's clear colour).
pub const BACKGROUND: [u8; 3] = [15, 26, 36];
/// Allowed per-channel distance when matching a drawn colour.
pub const TOLERANCE: u8 = 30;
/// Body-colour pixels a settled worker shows in its box (a crab fills a few thousand).
pub const WORKER_PIXELS: u64 = 300;
pub const COUNT_RAF: &str =
    "window.__raf = 0; const raf = window.requestAnimationFrame.bind(window); \
     window.requestAnimationFrame = cb => { window.__raf++; return raf(cb); };";

pub const REVIEWER_ID: &str = "a0000000000000002";
pub const SECURITY_ID: &str = "a0000000000000003";
pub const DESIGNER_ID: &str = "a0000000000000004";
pub const READER_ID: &str = "a0000000000000005";
pub const ARCHITECT_ID: &str = "a0000000000000006";

/// True when this Chrome can hand out a WebGPU adapter. Prints why not, for the SKIP line, or
/// fails the test where `drawing_runs` allows no skip.
pub async fn has_adapter(page: &mut Page) -> bool {
    let probe = page
        .eval(
            "(async () => { if (!navigator.gpu) return 'navigator.gpu is missing'; \
             try { return (await navigator.gpu.requestAdapter()) ? 'ok' : 'requestAdapter gave null'; } \
             catch (e) { return 'requestAdapter threw'; } })()",
        )
        .await;
    let (sandboxed, macos) = this_run();
    let runs = drawing_runs(&probe, sandboxed, macos).unwrap_or_else(|why| panic!("{why}"));
    if !runs {
        eprintln!("SKIP browser_s4 drawing: no WebGPU adapter here ({probe})");
    }
    runs
}

/// Where screenshots go: the rig's temp dir, or `ARMATURE_PROOF_DIR` when the owner sets it.
/// That variable is for the owner's own shell only; it lets a run write anywhere, so CI and
/// scripts must not take it from untrusted input.
pub fn proof_dir(rig: &Rig) -> PathBuf {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rig.dir().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    out
}

/// Counts, per box (canvas pixels), the screenshot pixels near each colour, and the lowest
/// row inside each box that is neither background nor shelf. The screenshot is decoded in the page.
pub const PROBE: &str = r#"(async (b64, boxes, colours, bg, shelf, tol) => {
  const u8 = Uint8Array.from(atob(b64), c => c.charCodeAt(0));
  const bmp = await createImageBitmap(new Blob([u8], {type: 'image/png'}));
  const cv = new OffscreenCanvas(bmp.width, bmp.height);
  const ctx = cv.getContext('2d', {willReadFrequently: true});
  ctx.drawImage(bmp, 0, 0);
  const r = document.querySelector('#stage canvas').getBoundingClientRect(), k = devicePixelRatio;
  const near = (d, i, c) => Math.abs(d[i] - c[0]) <= tol && Math.abs(d[i+1] - c[1]) <= tol && Math.abs(d[i+2] - c[2]) <= tol;
  return boxes.map(b => {
    const sx = r.width / 960 * k, sy = r.height / 360 * k;
    const x0 = Math.round(r.x * k + b[0] * sx), y0 = Math.round(r.y * k + b[1] * sy);
    // A box never shrinks under 3 screen pixels, so a scene drawn below full size still has room to count a thin line.
    const w = Math.max(3, Math.round((b[2] - b[0]) * sx)), h = Math.max(3, Math.round((b[3] - b[1]) * sy));
    const d = ctx.getImageData(x0, y0, w, h).data;
    const counts = colours.map(() => 0);
    let lowest = -1;
    for (let i = 0; i < d.length; i += 4) {
      colours.forEach((c, j) => { if (near(d, i, c)) counts[j]++; });
      if (!near(d, i, bg) && !near(d, i, shelf)) lowest = Math.max(lowest, Math.floor(i / 4 / w));
    }
    return {counts, lowest, height: h, area: w * h};
  });
})"#;

/// Canvas-pixel box `[left, top, right, bottom]` of a clip-space rect.
pub fn canvas_box(rect: [f32; 4]) -> [f32; 4] {
    let (w, h) = (CANVAS_W as f32, CANVAS_H as f32);
    [
        (rect[0] + 1.0) / 2.0 * w,
        (1.0 - rect[1]) / 2.0 * h,
        (rect[2] + 1.0) / 2.0 * w,
        (1.0 - rect[3]) / 2.0 * h,
    ]
}

/// A sleeper's colour as the shader draws it: pulled most of the way to its own grey.
pub fn greyed(c: [u8; 3]) -> [u8; 3] {
    let g = 0.3 * f32::from(c[0]) + 0.59 * f32::from(c[1]) + 0.11 * f32::from(c[2]);
    c.map(|v| (f32::from(v) + (g - f32::from(v)) * 0.75).round() as u8)
}

pub fn body(name: &str) -> [u8; 3] {
    let b = persona_for(name).body;
    [b.0, b.1, b.2]
}

pub fn shelf_rgb() -> [u8; 3] {
    [SHELF.0, SHELF.1, SHELF.2]
}

/// Screenshots the viewport and probes the canvas.
pub async fn probe(page: &mut Page, boxes: &[[f32; 4]], colours: &[[u8; 3]]) -> Vec<Value> {
    let shot = page.screenshot_base64().await;
    let js = format!(
        "{PROBE}({}, {}, {}, {}, {}, {TOLERANCE})",
        json!(shot),
        json!(boxes),
        json!(colours),
        json!(BACKGROUND),
        json!(shelf_rgb())
    );
    page.eval(&js).await.as_array().unwrap().clone()
}

pub fn count(entry: &Value, colour: usize) -> u64 {
    entry["counts"][colour].as_u64().unwrap()
}

/// The scene's roster order and state, as the page shows them.
pub async fn roster(page: &mut Page) -> Vec<(String, String)> {
    let rows = page
        .eval("[...document.querySelectorAll('#roster li')].map(li => [li.children[0].innerText, li.children[1].innerText])")
        .await;
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r[0].as_str().unwrap().to_string(),
                r[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The frame the client builds for these roster rows, with `writer` writing.
pub fn expected_view(rows: &[(String, String)], writer: &str) -> FrameView {
    let specs: Vec<CrabSpec> = rows
        .iter()
        .map(|(name, state)| CrabSpec {
            look: persona_for(name),
            state: match state.as_str() {
                "asleep" => AgentState::Asleep,
                _ if name == writer => AgentState::Writing,
                _ => AgentState::Working,
            },
            // A settled frame reads neither.
            key: 0,
            kind: Default::default(),
        })
        .collect();
    FrameView::build(CANVAS_W as f32, CANVAS_H as f32, &specs)
}

/// Keeps the awake agents awake and the writer writing: both lapse after a few seconds.
pub fn keep_busy(rig: &Rig, awake: &[&str]) {
    for id in awake {
        rig.append_text_by(id, "still working");
    }
    rig.append_edit("src/scene.rs", &format!("fn tick_{}() {{}}", rand_tag()));
}

pub fn rand_tag() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// What the pixels must show once the crabs have settled: each worker in its own colour and
/// no other persona's, each sleeper greyed and resting on the shelf (AC-1, AC-2).
pub fn judge_scene(
    rows: &[(String, String)],
    named: &[[u8; 3]],
    found: &[Value],
) -> Result<(), String> {
    for (n, (name, state)) in rows.iter().enumerate() {
        let f = &found[n];
        let own_body = named.iter().position(|c| *c == body(name)).unwrap();
        if state == "asleep" {
            let grey = named.len() + n;
            if count(f, grey) < 30 || count(f, own_body) != 0 {
                return Err(format!("{name} is not a greyed sleeper: {f}"));
            }
            let drop = f["height"].as_f64().unwrap() - f["lowest"].as_f64().unwrap();
            if drop > 4.0 {
                return Err(format!("{name} floats {drop}px above the shelf"));
            }
            continue;
        }
        if count(f, own_body) < WORKER_PIXELS {
            return Err(format!("{name} is not drawn in its colour: {f}"));
        }
        // The judge's cream also colours every pair of eyes, and the writer's beam crosses
        // other boxes in its own colour.
        for (other, colour) in named.iter().enumerate() {
            let skip =
                other == own_body || *colour == body("judge") || *colour == body("developer");
            if !skip && count(f, other) * 3 > count(f, own_body) {
                return Err(format!("{name} looks like another persona: {f}"));
            }
        }
    }
    Ok(())
}

/// `found` pairs up: (sleeper box, strip under it) per sleeper, then a strip above
/// and a strip below the shelf's top edge away from any crab. The strips under must be solid
/// shelf, each sleeper must reach down to its box's bottom, and nothing sits above the edge.
pub fn judge_shelf(found: &[Value]) -> Result<(), String> {
    // Nine tenths of the strip, to forgive the compositor's rounding at its two ends.
    let solid = |i: usize| {
        let area = found[i]["area"].as_f64().unwrap();
        count(&found[i], 0) as f64 >= area * 0.9
    };
    let last = found.len() - 1;
    for n in (0..last - 1).step_by(2) {
        if !solid(n + 1) {
            return Err(format!(
                "no shelf under sleeper {}: {}",
                n / 2,
                found[n + 1]
            ));
        }
        let f = &found[n];
        let drop = f["height"].as_f64().unwrap() - f["lowest"].as_f64().unwrap();
        if drop > 4.0 {
            return Err(format!("sleeper {} floats {drop}px above the shelf", n / 2));
        }
    }
    if count(&found[last - 1], 0) != 0 || !solid(last) {
        return Err(format!(
            "the shelf's top edge is off: above {}, below {}",
            found[last - 1],
            found[last]
        ));
    }
    Ok(())
}

/// A drawn beam over the background: the beam colour at 0.9 alpha.
pub fn blend(c: [u8; 3]) -> [u8; 3] {
    let mix = |v: u8, b: u8| (f32::from(v) * 0.9 + f32::from(b) * 0.1).round() as u8;
    [
        mix(c[0], BACKGROUND[0]),
        mix(c[1], BACKGROUND[1]),
        mix(c[2], BACKGROUND[2]),
    ]
}

pub async fn assert_console_errors(page: &mut Page) {
    // The server has no favicon, so Chrome logs one 404 for it (T15-code-6).
    let errors: Vec<_> = page
        .console_errors()
        .await
        .into_iter()
        .filter(|e| !e.contains("/favicon.ico"))
        .collect();
    assert!(errors.is_empty(), "console errors: {errors:?}");
}

pub async fn frames_requested(page: &mut Page) -> u64 {
    page.eval("window.__raf").await.as_u64().unwrap()
}

/// The beam's sample boxes, as in the scene test.
pub fn beam_points(view: &FrameView) -> Vec<[f32; 4]> {
    let seg = view.beams[0];
    let a = canvas_box(seg.line);
    (2..=18)
        .map(|n| {
            let t = n as f32 / 20.0;
            let (x, y) = (a[0] + (a[2] - a[0]) * t, a[1] + (a[3] - a[1]) * t);
            [x - 1.0, y - 1.0, x + 2.0, y + 2.0]
        })
        .collect()
}
