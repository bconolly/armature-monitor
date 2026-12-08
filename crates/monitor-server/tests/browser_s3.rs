//! Slice S3 in a real headless Chrome against the real server: the plan gate and its
//! approval dialog (AC-14 to AC-21) and the plan editor (AC-22 to AC-25). Every test
//! works on a temp project copy, never this repo's plan or approval marker. Skips with
//! a message when no Chrome is installed. Chrome cannot start inside a macOS sandbox.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::browser::{Browser, Page};
use common::rig::Rig;
use serde_json::json;

const PLAN: &str = "# Plan\n\nBuild the thing.\n\n## Planning gate checklist\n\n\
- [ ] Plan approved\n- [x] Other item\n";
const TICKED: &str = "# Plan\n\nBuild the thing.\n\n## Planning gate checklist\n\n\
- [x] Plan approved\n- [x] Other item\n";

macro_rules! chrome_or_skip {
    () => {
        match Browser::launch() {
            Some(b) => b,
            None => {
                eprintln!("SKIP browser_s3: no Chrome found (set CHROME=/path/to/chrome)");
                return;
            }
        }
    };
}

/// The hash cross-check needs git itself; without it the test skips with a message.
macro_rules! git_or_skip {
    () => {
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("SKIP browser_s3: git not found, the hash cross-check needs it");
            return;
        }
    };
}

/// Git's own blob hash of some bytes; the oracle the marker is checked against. Used
/// here only: the monitor never shells out to git.
fn git_hash_stdin(bytes: &[u8]) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git is needed for the hash cross-check");
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git_hash_file(path: &Path) -> String {
    let out = Command::new("git")
        .arg("hash-object")
        .arg(path)
        .output()
        .expect("git is needed for the hash cross-check");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn plan_path(rig: &Rig) -> PathBuf {
    rig.project().join("docs/plan/plan.md")
}

fn marker_path(rig: &Rig) -> PathBuf {
    rig.project().join("docs/plan/APPROVED")
}

fn proof_dir(rig: &Rig) -> PathBuf {
    let out = std::env::var_os("ARMATURE_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rig.dir().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    out
}

async fn shot(page: &mut Page, rig: &Rig, name: &str) {
    let png = proof_dir(rig).join(name);
    page.screenshot(&png).await;
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
}

/// Counts the page's XHRs at `send`, in a list the page itself keeps, so a request still in
/// flight is counted (Resource Timing only lists finished ones). Call once the page is up.
async fn track_requests(page: &mut Page) {
    page.eval(
        "(() => { window.__sent = []; const o = XMLHttpRequest.prototype.open, s = XMLHttpRequest.prototype.send; \
         XMLHttpRequest.prototype.open = function (m, u) { this.__u = String(u); return o.apply(this, arguments); }; \
         XMLHttpRequest.prototype.send = function () { window.__sent.push(this.__u); return s.apply(this, arguments); }; \
         return true; })()",
    )
    .await;
}

/// Requests sent since `track_requests` whose URL contains `path`. The short pause lets an
/// event handler queued by the last click or key run before the count is read.
async fn requests(page: &mut Page, path: &str) -> u64 {
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let js = format!(
        "window.__sent.filter(u => u.includes({})).length",
        json!(path)
    );
    page.eval(&js).await.as_u64().unwrap()
}

async fn gate_text(page: &mut Page) -> String {
    page.eval("document.querySelector('#gate').innerText.trim()")
        .await
        .as_str()
        .unwrap()
        .to_string()
}

/// Console errors must be exactly the ones listed: a request the test made the server
/// refuse is logged by Chrome as a failed resource, and nothing else may appear. Each
/// entry in `expected` is a substring that one error must carry (favicon aside, T15-code-6).
async fn assert_console_errors(page: &mut Page, expected: &[&str]) {
    let errors: Vec<_> = page
        .console_errors()
        .await
        .into_iter()
        .filter(|e| !e.contains("/favicon.ico"))
        .collect();
    let mut unexplained = errors.clone();
    for want in expected {
        let at = unexplained.iter().position(|e| e.contains(want));
        assert!(
            at.is_some(),
            "expected a console error about {want}: {errors:?}"
        );
        unexplained.remove(at.unwrap());
    }
    assert!(unexplained.is_empty(), "console errors: {unexplained:?}");
}

async fn dialog_open(page: &mut Page) -> bool {
    page.eval("document.getElementById('gate-dialog').open")
        .await
        .as_bool()
        .unwrap()
}

async fn active_id(page: &mut Page) -> String {
    page.eval("document.activeElement.id")
        .await
        .as_str()
        .unwrap()
        .to_string()
}

async fn open_dialog(page: &mut Page) {
    page.click("#gate-button").await;
    page.wait_for_js("document.getElementById('gate-dialog').open && document.getElementById('gate-plan').innerText.length > 0")
        .await;
}

/// Line 1 and line 2 of the marker on disk.
fn marker_lines(rig: &Rig) -> (String, String) {
    let m = std::fs::read_to_string(marker_path(rig)).expect("marker exists");
    assert!(m.ends_with('\n') && m.lines().count() == 2, "{m:?}");
    let mut l = m.lines();
    (l.next().unwrap().to_string(), l.next().unwrap().to_string())
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 2 || i == 5 {
                *c == b'/'
            } else {
                c.is_ascii_digit()
            }
        })
}

#[tokio::test]
async fn gate_runs_from_hidden_through_approval_and_back_to_plan_changed() {
    git_or_skip!();
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    track_requests(&mut page).await;

    // AC-14: no plan.md, no control in the DOM and no space kept for it.
    let hidden = page
        .eval("(() => { const g = document.querySelector('#gate'); return [g.children.length, g.innerText.trim(), g.getBoundingClientRect().height, document.querySelectorAll('#gate button, #gate p').length]; })()")
        .await;
    assert_eq!(hidden, json!([0, "", 0, 0]), "{hidden}");
    shot(&mut page, &rig, "s3-gate-hidden.png").await;

    // AC-15: plan.md and no marker: an enabled button, "Review and approve plan".
    rig.write_plan(PLAN);
    page.wait_for_text("Review and approve plan").await;
    let b = page
        .eval("(() => { const b = document.querySelector('#gate-button'); return [b.tagName, b.disabled, b.innerText]; })()")
        .await;
    assert_eq!(
        b,
        json!(["BUTTON", false, "Review and approve plan"]),
        "{b}"
    );
    shot(&mut page, &rig, "s3-gate-review-and-approve.png").await;

    // AC-18, AC-19: opening the dialog asks for the dialog and sends no approval.
    open_dialog(&mut page).await;
    assert_eq!(requests(&mut page, "/api/gate/dialog").await, 1);
    assert_eq!(requests(&mut page, "/api/gate/approve").await, 0);
    // The dialog is a native modal that shows the ticked plan read-only with its short
    // hash and both buttons, with focus on Cancel (D-5).
    let d = page
        .eval("(() => { const d = document.getElementById('gate-dialog'); return [d.tagName, d.open, d.matches(':modal'), document.getElementById('gate-plan').innerText, document.getElementById('gate-info').innerText, [...d.querySelectorAll('button')].map(b => b.innerText), document.activeElement.id]; })()")
        .await;
    let ticked_hash = git_hash_stdin(TICKED.as_bytes());
    assert_eq!(d[0], json!("DIALOG"));
    assert_eq!(d[1], json!(true));
    assert_eq!(d[2], json!(true), "opened with showModal: {d}");
    assert_eq!(d[3], json!(TICKED), "shows the ticked plan");
    let info = d[4].as_str().unwrap();
    assert!(
        info.contains(&format!("Plan hash {}", &ticked_hash[..8])),
        "short hash of the ticked bytes: {info}"
    );
    assert!(info.contains("ticks line 7"), "{info}");
    assert_eq!(d[5], json!(["Cancel", "Approve plan"]));
    assert_eq!(d[6], json!("gate-cancel"));
    shot(&mut page, &rig, "s3-gate-dialog.png").await;

    // AC-19, AC-21: Cancel sends nothing and returns focus to the gate button.
    page.click("#gate-cancel").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    assert_eq!(active_id(&mut page).await, "gate-button");
    assert_eq!(requests(&mut page, "/api/gate/approve").await, 0);

    // AC-19, AC-21: so does Esc.
    open_dialog(&mut page).await;
    assert_eq!(requests(&mut page, "/api/gate/dialog").await, 2);
    page.press_key("Escape").await;
    page.wait_for_js("!document.getElementById('gate-dialog').open")
        .await;
    assert_eq!(active_id(&mut page).await, "gate-button");
    assert_eq!(requests(&mut page, "/api/gate/approve").await, 0);
    // Nothing reached the disk.
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), PLAN);
    assert!(!marker_path(&rig).exists());

    // Only a click on Approve plan inside the dialog sends the approval, once.
    open_dialog(&mut page).await;
    assert_eq!(requests(&mut page, "/api/gate/approve").await, 0);
    page.click("#gate-approve").await;
    page.wait_for_js("document.querySelector('#gate').innerText.startsWith('Plan approved')")
        .await;
    assert_eq!(requests(&mut page, "/api/gate/approve").await, 1);
    assert!(!dialog_open(&mut page).await);

    // Tick then hash: plan.md is the ticked bytes and marker line 2 is git's hash of the
    // bytes on disk; line 1 is the date, which AC-16 shows as status text.
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), TICKED);
    let (date, hash) = marker_lines(&rig);
    assert!(is_date(&date), "{date}");
    assert_eq!(hash, git_hash_file(&plan_path(&rig)));
    assert_eq!(hash, ticked_hash);

    // AC-16: approved is text with the date, not a button, and a click does not open the dialog.
    let status = page
        .eval("(() => { const g = document.querySelector('#gate'); return [g.querySelectorAll('button').length, g.firstElementChild.tagName, g.innerText.trim()]; })()")
        .await;
    assert_eq!(status, json!([0, "P", format!("Plan approved {date}")]));
    shot(&mut page, &rig, "s3-gate-approved.png").await;
    page.click("#gate p").await;
    assert!(!dialog_open(&mut page).await);
    assert_eq!(requests(&mut page, "/api/gate/dialog").await, 3);

    // AC-17: plan.md changes after approval: the marker's hash no longer matches.
    let edited = format!("{TICKED}\nOne more line.\n");
    rig.write_plan(&edited);
    page.wait_for_text("Plan changed: re-approve").await;
    let b = page
        .eval("(() => { const b = document.querySelector('#gate-button'); return [b.tagName, b.disabled]; })()")
        .await;
    assert_eq!(b, json!(["BUTTON", false]));
    shot(&mut page, &rig, "s3-gate-plan-changed.png").await;

    // Re-approving binds the new bytes: nothing to tick, the marker names the edited file.
    open_dialog(&mut page).await;
    page.click("#gate-approve").await;
    page.wait_for_js("document.querySelector('#gate').innerText.startsWith('Plan approved')")
        .await;
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), edited);
    assert_eq!(marker_lines(&rig).1, git_hash_file(&plan_path(&rig)));
    assert_console_errors(&mut page, &[]).await;
}

#[tokio::test]
async fn approving_a_plan_that_changed_after_the_dialog_opened_is_refused() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    rig.write_plan(PLAN);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Review and approve plan").await;
    open_dialog(&mut page).await;

    // AC-20: the plan changes on disk while the dialog is open.
    let moved = format!("{PLAN}Late edit.\n");
    rig.write_plan(&moved);
    page.click("#gate-approve").await;
    page.wait_for_js("document.getElementById('gate-note').innerText.includes('reopen')")
        .await;
    let note = page
        .eval("[document.getElementById('gate-note').innerText, document.getElementById('gate-approve').disabled, document.getElementById('gate-dialog').open]")
        .await;
    assert!(
        note[0]
            .as_str()
            .unwrap()
            .contains("Close this dialog and reopen it"),
        "{note}"
    );
    assert_eq!(note[1], json!(true), "Approve stays off until reopened");
    assert_eq!(note[2], json!(true));
    // Nothing was written: the owner's late edit stands and there is no marker.
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), moved);
    assert!(!marker_path(&rig).exists());

    // Reopening shows the current plan, and the spent nonce cannot be replayed.
    page.click("#gate-cancel").await;
    open_dialog(&mut page).await;
    let shown = page
        .eval("document.getElementById('gate-plan').innerText")
        .await;
    assert!(shown.as_str().unwrap().contains("Late edit."), "{shown}");
    let replay = page
        .eval(
            "(async () => { const t = document.querySelector('meta[name=monitor-token]').content; \
             const h = {'content-type': 'application/json', 'x-monitor-token': t}; \
             const d = await (await fetch('/api/gate/dialog', {method: 'POST', headers: h, body: '{}'})).json(); \
             const bad = '0'.repeat(40); \
             const wrong = await fetch('/api/gate/approve', {method: 'POST', headers: h, body: JSON.stringify({nonce: d.nonce, hash: bad})}); \
             const again = await fetch('/api/gate/approve', {method: 'POST', headers: h, body: JSON.stringify({nonce: d.nonce, hash: d.hash})}); \
             return [wrong.status, again.status, (await again.json()).reason]; })()",
        )
        .await;
    // A wrong hash is refused and burns the nonce, so even the right hash then fails.
    assert_eq!(replay, json!([409, 409, "nonce_invalid"]), "{replay}");
    assert!(!marker_path(&rig).exists());
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), moved);
    // Chrome logs each refused request as a failed resource: the stale approve and the
    // two replays.
    assert_console_errors(
        &mut page,
        &[
            "/api/gate/approve",
            "/api/gate/approve",
            "/api/gate/approve",
        ],
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_crash_after_the_plan_write_never_reads_approved() {
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    rig.write_plan(PLAN);
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Review and approve plan").await;
    open_dialog(&mut page).await;

    // The fault, injected while the dialog is open: the marker cannot be written (the
    // store refuses a linked APPROVED), so the transaction stops after the ticked
    // plan.md is on disk, as a crash between the two writes would.
    let decoy = rig.dir().join("decoy");
    std::fs::write(&decoy, "untouched\n").unwrap();
    std::os::unix::fs::symlink(&decoy, marker_path(&rig)).unwrap();
    page.click("#gate-approve").await;
    page.wait_for_js("document.getElementById('gate-note').innerText.length > 0")
        .await;

    // The plan was written first and the marker never was; nothing reads Approved.
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), TICKED);
    assert_eq!(std::fs::read_to_string(&decoy).unwrap(), "untouched\n");
    assert!(std::fs::symlink_metadata(marker_path(&rig))
        .unwrap()
        .file_type()
        .is_symlink());
    let note = page
        .eval("document.getElementById('gate-note').innerText")
        .await;
    assert!(note.as_str().unwrap().contains("not accepted"), "{note}");

    // With the fault gone, the ticked plan and no marker read Plan changed, never Approved.
    std::fs::remove_file(marker_path(&rig)).unwrap();
    rig.write_plan(TICKED); // same bytes: wakes the watcher
    page.click("#gate-cancel").await;
    page.wait_for_text("Plan changed: re-approve").await;
    assert_eq!(gate_text(&mut page).await, "Plan changed: re-approve");
    assert!(!page.text().await.contains("Plan approved 0"));
    // The refused approval is the one failed request Chrome logs.
    assert_console_errors(&mut page, &["/api/gate/approve"]).await;
}

#[tokio::test]
async fn a_ticked_plan_with_no_marker_or_an_old_one_reads_plan_changed_never_approved() {
    git_or_skip!();
    let browser = chrome_or_skip!();
    let rig = Rig::start_with_plan_dir();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;

    // The state a crash leaves after step 4: ticked plan.md, no marker yet.
    rig.write_plan(TICKED);
    page.wait_for_text("Plan changed: re-approve").await;
    assert_eq!(gate_text(&mut page).await, "Plan changed: re-approve");

    // Or the previous marker, whose hash cannot be the ticked plan's. Move the gate to
    // another state first so waiting for Plan changed proves a fresh push.
    rig.write_plan(PLAN);
    page.wait_for_text("Review and approve plan").await;
    let old = git_hash_stdin(PLAN.as_bytes());
    std::fs::write(marker_path(&rig), format!("01/12/2026\n{old}\n")).unwrap();
    rig.write_plan(&format!("{TICKED}x\n"));
    page.wait_for_text("Plan changed: re-approve").await;
    assert!(!gate_text(&mut page).await.starts_with("Plan approved"));

    // A marker that matches the bytes on disk is the one way to Approved.
    let now = git_hash_file(&plan_path(&rig));
    std::fs::write(marker_path(&rig), format!("01/12/2026\n{now}\n")).unwrap();
    rig.write_plan(&format!("{TICKED}x\n")); // same bytes: touch only
    page.wait_for_text("Plan approved 01/12/2026").await;
    assert_console_errors(&mut page, &[]).await;
}

/// Approved plan, an intent file, and files the editor must never offer.
fn approved_rig() -> Rig {
    let rig = Rig::start_with_plan_dir();
    rig.write_plan(PLAN);
    rig.write_plan_file("intent.md", "# Intent\n");
    rig.write_plan_file("progress.md", "# Progress\n");
    rig.write_plan_file("learnings.md", "# Learnings\n");
    rig.write_plan_file("deferred.md", "# Deferred\n");
    // Approval is written by the test, in a temp project: the monitor's approve route
    // is covered above.
    let ticked = TICKED.as_bytes();
    std::fs::write(plan_path(&rig), ticked).unwrap();
    std::fs::write(
        marker_path(&rig),
        format!("01/12/2026\n{}\n", git_hash_stdin(ticked)),
    )
    .unwrap();
    rig
}

#[tokio::test]
async fn editor_lists_opens_types_reviews_saves_and_a_saved_approved_plan_needs_re_approval() {
    let browser = chrome_or_skip!();
    let rig = approved_rig();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Plan approved 01/12/2026").await;
    page.wait_for_js("document.querySelectorAll('#editor-docs button').length > 0")
        .await;

    // AC-22: only the allow-listed files that exist are offered; progress, learnings and
    // deferred are not, and the box is a native textarea with a visible label.
    let docs = page
        .eval("[...document.querySelectorAll('#editor-docs button')].map(b => b.innerText)")
        .await;
    assert_eq!(docs, json!(["plan.md", "intent.md"]), "{docs}");
    let t = page
        .eval("(() => { const t = document.getElementById('editor-text'); const l = document.querySelector('label[for=editor-text]'); return [t.tagName, t.disabled, !!l, l && l.getBoundingClientRect().height > 0]; })()")
        .await;
    assert_eq!(t[0], json!("TEXTAREA"));
    assert_eq!(t[2], json!(true), "label exists");
    assert_eq!(t[3], json!(true), "label is visible");

    // Open: the text is the file's bytes, the label names it, Save is off.
    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    let s = page
        .eval("[document.getElementById('editor-text').value, document.getElementById('editor-label').innerText, document.getElementById('editor-save').disabled, document.getElementById('editor-review').disabled]")
        .await;
    assert_eq!(s[0], json!(PLAN.replace("[ ]", "[x]")));
    assert_eq!(s[1], json!("Edit plan.md"));
    assert_eq!(s[2], json!(true), "Save waits for a review");

    // Type, then review: AC-23 shows the edit against disk with signs, before Save.
    // Replace one line and append another, so the diff has a removed row and added rows.
    page.eval("(() => { const t = document.getElementById('editor-text'); t.focus(); \
         const i = t.value.indexOf('Build the thing.'); t.setSelectionRange(i, i + 'Build the thing.'.length); return true; })()")
        .await;
    page.insert_text("Build it.").await;
    page.type_into("#editor-text", "A new line.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    assert_eq!(
        page.eval("document.getElementById('editor-save').disabled")
            .await,
        json!(true)
    );
    page.click("#editor-review").await;
    page.wait_for_js("document.querySelectorAll('#editor-diff div').length > 0")
        .await;
    let diff = page
        .eval("[...document.querySelectorAll('#editor-diff div')].map(d => [d.className, d.innerText])")
        .await;
    let rows = diff.as_array().unwrap();
    assert!(rows.contains(&json!(["add", "+ A new line."])), "{diff}");
    assert!(rows.contains(&json!(["add", "+ Build it."])), "{diff}");
    assert!(
        rows.contains(&json!(["del", "- Build the thing."])),
        "{diff}"
    );
    assert!(
        rows.iter()
            .all(|r| (r[0] == json!("add")) == r[1].as_str().unwrap().starts_with("+ ")),
        "only the added line is marked: {diff}"
    );
    assert_eq!(
        std::fs::read_to_string(plan_path(&rig)).unwrap(),
        TICKED,
        "reviewing writes nothing"
    );

    // Save writes the owner's text, and AC-25: the approved plan is now a changed plan.
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;
    page.click("#editor-save").await;
    page.wait_for_text("Plan changed: re-approve").await;
    let saved = std::fs::read_to_string(plan_path(&rig)).unwrap();
    assert_eq!(
        saved,
        format!(
            "{}A new line.\n",
            TICKED.replace("Build the thing.", "Build it.")
        )
    );
    assert!(!gate_text(&mut page).await.starts_with("Plan approved"));
    assert_console_errors(&mut page, &[]).await;
}

#[tokio::test]
async fn a_concurrent_write_keeps_the_owners_text_disables_save_and_reload_recovers() {
    let browser = chrome_or_skip!();
    let rig = approved_rig();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_js("document.querySelectorAll('#editor-docs button').length > 0")
        .await;
    page.click("#editor-docs button[data-doc='plan.md']").await;
    page.wait_for_js("document.getElementById('editor-text').value.length > 0")
        .await;
    page.type_into("#editor-text", "Owner text.\n").await;
    page.wait_for_js("!document.getElementById('editor-review').disabled")
        .await;
    page.click("#editor-review").await;
    page.wait_for_js("!document.getElementById('editor-save').disabled")
        .await;

    // An agent's write lands on disk before Save.
    let theirs = format!("{TICKED}Agent text, longer than before.\n");
    rig.write_plan(&theirs);
    page.wait_for_text("Plan changed: re-approve").await;
    page.click("#editor-save").await;
    page.wait_for_js("document.getElementById('editor-note').innerText.length > 0")
        .await;

    // AC-24: nothing written, an alert says the file changed, the text is kept, Save is off.
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), theirs);
    let c = page
        .eval("(() => { const n = document.getElementById('editor-note'); return [n.getAttribute('role'), n.innerText, document.getElementById('editor-text').value, document.getElementById('editor-save').disabled, document.getElementById('editor-reload').disabled]; })()")
        .await;
    assert_eq!(c[0], json!("alert"));
    assert!(
        c[1].as_str()
            .unwrap()
            .to_lowercase()
            .contains("changed on disk"),
        "{c}"
    );
    assert_eq!(c[2], json!(format!("{TICKED}Owner text.\n")), "text kept");
    assert_eq!(c[3], json!(true), "Save stays disabled");
    assert_eq!(c[4], json!(false), "Reload is offered");
    // Still disabled after more typing.
    page.type_into("#editor-text", "more").await;
    assert_eq!(
        page.eval("document.getElementById('editor-save').disabled")
            .await,
        json!(true)
    );
    page.eval("document.getElementById('editor').scrollIntoView()")
        .await;
    shot(&mut page, &rig, "s3-editor-conflict.png").await;

    // Reload from disk is the one way the owner's text is replaced, by what is on disk.
    page.click("#editor-reload").await;
    page.wait_for_js("document.getElementById('editor-text').value.includes('Agent text')")
        .await;
    let r = page
        .eval("[document.getElementById('editor-text').value, document.getElementById('editor-save').disabled]")
        .await;
    assert_eq!(r[0], json!(theirs));
    assert_eq!(r[1], json!(true));
    assert_eq!(std::fs::read_to_string(plan_path(&rig)).unwrap(), theirs);
    // The refused save is logged by Chrome as one failed request, and nothing else is.
    assert_console_errors(&mut page, &["/api/docs/plan.md"]).await;
}
