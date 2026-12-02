# Plan

The single plan for this project. The approval gate checks it. Do not write code until it is approved.

## Intent

Armature Monitor is a localhost web app (axum server and a WASM/WebGPU client, Rust throughout) for the owner. It shows a live Claude Code session under the Armature harness: agents as cel-shaded crabs (one persona each, idle ones asleep on a bench), task and slice progress with plain names, and live code edits. The owner can also approve the plan gate and edit the plan documents from the browser. Out of scope: prompting the session, approving tool-permission prompts, remote or multi-user use, a WebGL fallback, a history database. Success: the owner watches a real session end to end, no secret reaches the browser or disk, no agent is shown active when idle, and the write actions cannot touch anything outside the allowed plan documents or clobber an agent's edit. Full text: `docs/plan/intent.md`.

## UX and acceptance criteria

Mockups: `docs/plan/mockups/` (screenshots in `docs/plan/mockups/screenshots/`). Owner answers: accessible app yes, native controls yes, desktop plus tablet and phone, stacking at 840px, dates dd/mm/yyyy, approve dialog opens with Cancel focused. Full text: `docs/plan/ux.md`.

- AC-1: The scene shows exactly one crab per agent currently known to the session, each with a distinct persona accessory and colour (checked by screenshot against the five personas).
- AC-2: An agent with no activity in the current window renders asleep (closed eyes, greyed, visibly smaller than a working crab) resting on the bench with no gap between crab and shelf; an agent with activity renders awake off the bench (checked by test on the state-to-view mapping and by screenshot).
- AC-3: Every crab has a DOM label showing the agent name and its state as real text; a working crab (active or reviewing) also shows its role line, and a sleeping crab shows the name and "asleep" only, with no role line; the label is not drawn only in the canvas (checked by test on the DOM and by screenshot).
- AC-4: No agent is shown active unless the server reported activity for it within the active window (checked by test with a fake event stream: silence turns it asleep).
- AC-5: While an agent is writing a file, a beam is drawn from its crab to the code panel (checked by screenshot).
- AC-6: The code panel shows one tab per file being edited, and the tab for the file currently being written carries an activity chip with the agent's name and persona colour (checked by test and screenshot).
- AC-7: Added lines and removed lines are marked with a `+` or `-` sign in the gutter in addition to colour (checked by test on the DOM).
- AC-8: Code is syntax-coloured, and the colours meet the contrast rule in AC-27 (checked by test).
- AC-9: New edits appear in the panel without a page reload, and the panel stays scrollable by keyboard (checked by test).
- AC-10: File paths and code shown are redacted by the server before reaching the browser; no secret pattern appears in the DOM (checked by test with a planted fake secret).
- AC-11: The lane lists slices in plan order, and each slice lists its tasks with the plain task name first and the id (for example T4) second (checked by test against a sample `plan.md` and `progress.md`).
- AC-12: Each task shows its state as text (done, in review with turn number, building, not started) and not by colour alone (checked by test).
- AC-13: The task lane updates when `progress.md` changes, without reload (checked by test with a fake file watcher).
- AC-14: With no `docs/plan/plan.md`, no approve control is in the DOM and no space is reserved for it.
- AC-15: With `plan.md` whose approval line is not ticked and no approval marker, the control reads "Review and approve plan" and is an enabled `button`. With the approval line ticked and no marker, the gate is never Approved and reads as AC-17 (D-8, option b).
- AC-16: With a marker whose hash matches `plan.md`, the control reads "Plan approved" followed by the approval date (dd/mm/yyyy) and does not open the dialog.
- AC-17: With a marker whose hash differs from `plan.md`, or with the Plan approved line ticked in `plan.md` but no marker (an approval interrupted between its two writes, or a marker deleted after a plan change), the control reads "Plan changed: re-approve" and is an enabled `button` (checked by test for both states).
- AC-18: Activating the control opens a native `dialog` via `showModal()` showing the current `plan.md` text read-only and its short hash, with Cancel and Approve plan buttons.
- AC-19: No approval request is sent on opening the dialog, on Cancel or on Esc. It is sent only by a click on Approve plan inside the dialog (checked by test that counts requests).
- AC-20: The approval is bound to the hash shown in the dialog; if `plan.md` changed after the dialog opened, the server rejects it and the dialog tells the owner to reopen (checked by test).
- AC-21: Closing the dialog returns focus to the gate button.
- AC-22: The editor lists only the `docs/plan/*.md` files and edits one at a time in a native `textarea` with a visible `label` (checked by test: no other path is offered or accepted).
- AC-23: Review diff shows the owner's edit against the current file on disk, with `+` and `-` signs, before Save is used.
- AC-24: Save sends the base hash the editor opened with. If the file on disk changed, nothing is written, a message with role alert says the file changed on disk, the owner's text is kept, and Save stays disabled until Reload from disk or a new base is chosen (checked by test with a concurrent write).
- AC-25: After a successful save of an approved `plan.md`, the gate shows "Plan changed: re-approve" (checked by test).
- AC-26: Every control (gate, dialog buttons, tabs, editor buttons, file list, view links) is reachable and operable by keyboard alone, with a visible focus ring of at least 3px (checked by test and screenshot).
- AC-27: Text contrast is at least 4.5:1 and non-text boundaries (button borders, focus ring) at least 3:1 in every mockup state (checked by a contrast script over the palette tokens).
- AC-28: The crab scene canvas is `aria-hidden` and not focusable; agent state changes are announced through a polite live region (for example "Developer started editing src/parser.rs") (checked by test).
- AC-29: Under `prefers-reduced-motion: reduce`, no hop, glow, beam flow or typing-in animation runs; new code and state changes appear at once (checked by test with the media query emulated).
- AC-30: The page passes an automated axe-style check with zero serious or critical violations in each state (monitor, dialog open, editor, each degraded state).
- AC-31: Page language is set, headings form a valid outline, tabs use `role=tablist`/`tab`, and a skip link reaches the code panel.
- AC-32: No state is conveyed by colour alone (task states, diff lines, connection state, gate states each also carry text or a symbol).
- AC-33: At 1440, 900, 768 and 390 pixel widths the page has no horizontal scroll at page level (checked by test at each width).
- AC-34: At 840px and below the panels stack in the order header, scene, code, task lane; above 840px scene and code sit side by side with the lane below (checked by screenshot).
- AC-35: At 520px and below the task lane becomes a single column of rows, and the gate button spans the full width.
- AC-36: Touch targets are at least 40px high on tablet and phone.
- AC-37: The code panel and diff view scroll inside their own region on narrow screens so wide lines never widen the page.
- AC-38: With no WebGPU, a banner with role alert reads "WebGPU required", the canvas is not created, and the roster, code panel, lane, gate and editor all still work (checked by test with `navigator.gpu` absent).
- AC-39: With no `docs/plan/`, a banner says so, the gate and editor link are absent, the lane shows an empty-state message, and agents and diffs still update.
- AC-40: When the live connection drops, the header shows "Reconnecting" with the attempt number, a banner with the last-data time appears, crabs and tabs are marked "last known", and the gate and Save are disabled (checked by test with a dropped socket).
- AC-41: When the connection returns, the banner clears, state is replaced from the server, and controls re-enable without reload.
- AC-42: Reconnect uses a capped back-off and never sends an approval or save on its own after reconnecting.

## Architecture

Three crates. `monitor-core` is the domain crate with no IO: every rule, parser, state machine, hash, diff, layout and the redactor (moved here in T6). `monitor-server` (axum, tokio) is the API layer and the adapters behind ports (transcript tail, file watcher, plan store, clock, entropy, audit log, browser opener); it only validates and maps. `monitor-client` (wasm-bindgen, wgpu on WebGPU, web-sys) is a thin adapter over the DOM, the GPU and the socket. There is no database: one actor owns the in-memory snapshot, and each plan-document write and the approval are atomic temp-file-and-rename steps. Bounded contexts: session activity, plan progress, plan gate, plan documents, redaction, presentation. Internal domain events feed one state actor; lifecycles (agent activity, gate state, approval nonce, approval transaction, editor, connection) are enums with tested transition functions. Approval is tick, then hash, then marker (`docs/plan/APPROVED`: line 1 dd/mm/yyyy, line 2 git blob SHA-1 of the plan as written), human click only through a one-time nonce bound to the hash shown. Eight owner decisions (D-1 to D-8) are recorded in `docs/plan/architecture.md`.

## Security

No sign-in: one local owner, a per-run browser token delivered by a single-use launch code, loopback bind, exact Host and Origin checks, and a separate ingest-only hook token. Writes are limited to five plan documents (plus the approval marker through the approve action), hash-checked, canonicalised, atomic, audited without content. Redaction runs in the domain crate on raw text before serialisation. 16 STRIDE rows in `docs/plan/security.md`: 2 accepted by the owner (a same-user process can drive the approve endpoint; plan documents are shown as exact bytes), 14 open, each with a planned mitigation and a named test, to be closed by the security reviewer per task. OWASP Top 10 and NIST SSDF notes, and the SBOM approach, are in `security.md`.

## Cost

| Item | Figure | Source |
|---|---|---|
| Hosting and runtime | none, local only | design doc: not deployed |
| GitHub Actions minutes | unknown | not checked; depends on repository visibility and account plan |
| Crates and tools | unknown | licences and maintenance checked per dependency at task time |

## CI and deployment

GitHub Actions on every push and pull request (T4): `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, `cargo audit`, an SBOM with `cargo cyclonedx`, and a `wasm32-unknown-unknown` build. Browser tests join CI once the T15 spike proves a headless harness. Deployment: none, localhost tool run on the owner's machine.

## Slices and tasks

The judge scores only the AC ids listed against a task of the slice. A per-slice check (for example a real-app screenshot) needs a task that owns it.

S1 is the walking skeleton: the server tails a fixture transcript and shows agents and one edit in a plain page over a guarded WebSocket, with a real screenshot (T14). The owner approves S1 before S2 starts. T1, T2 and T3 were built before Armature and keep their ids; the review is their work and runs as a real Armature review. T45 and T46 sit in their slice at their build position. The plain task name is in the `Name` column after `AC ids`.

| Task id | Slice | AC ids | Name | Files | Size estimate (lines) | Properties | Status |
|---|---|---|---|---|---|---|---|
| T1 | S1 Walking skeleton | AC-4, AC-9 | Review the event model | crates/monitor-core/src/event.rs, lib.rs | 0 new (the work is the Armature code and security review; fixes and missing property tests are counted in the review turn) | `Snapshot::apply` is idempotent (twice equals once); edits never exceed 50; `Event` and `Snapshot` JSON round trip with adjacent `{kind,data}` tagging | built outside Armature (48af9b6), review queued |
| T3 | S1 Walking skeleton | AC-10 | Review the redactor | crates/monitor-server/src/redact.rs | 0 new (review is the work) | `redact` never panics on any `&str`; idempotent; output length at most cap plus suffix; ordinary code without secret shapes is unchanged | built outside Armature (3bb0f67, 663ec2c, 3c9e569), review queued |
| T4 | S1 Walking skeleton | AC-10 | CI workflow | .github/workflows/ci.yml | 90 | n/a: configuration, no logic | planned |
| T5 | S1 Walking skeleton | AC-4 | Spike: transcript shape and session discovery | docs/dev/transcript-shape.md, crates/monitor-server/tests/fixtures/session.jsonl | 120 | n/a: spike; records field names and structure only, never content | planned |
| T6 | S1 Walking skeleton | AC-10 | Redactor in the domain crate, bounded input, PEM blocks, URL userinfo, next-line YAML values | crates/monitor-core/src/redact/{mod,scan}.rs, crates/monitor-server/src/redact.rs (removed) | 350 | never panics on any input; idempotent; input above the cap is truncated by the caller before the scan (scan input length is at most cap plus margin); a planted fixture secret wrapped in arbitrary text never survives; a PEM BEGIN with no END redacts to end of input | planned |
| T7 | S1 Walking skeleton | AC-10 | Redactor token shapes: JWT, Stripe, Slack, Authorization Basic, x-api-key | crates/monitor-core/src/redact/tokens.rs | 300 | each shape in arbitrary surrounding text is redacted; never panics; idempotent; fixtures are built at test run time so no literal secret shape is committed | planned |
| T8 | S1 Walking skeleton | AC-3, AC-4 | Agent activity model | crates/monitor-core/src/activity.rs, event.rs | 350 | transition function only yields defined states; after any sequence, Working or Reviewing implies activity within the window; a tick never wakes an agent; one entry per agent name for any event sequence; apply stays idempotent | planned |
| T9 | S1 Walking skeleton | AC-4, AC-10 | Transcript ingest: line buffer and extraction | crates/monitor-core/src/ingest/{lines,extract}.rs | 380 | feeding bytes in any chunking gives the same events as one feed; never panics on arbitrary bytes; buffer never exceeds the line cap; no output field contains a planted secret; denied paths emit no content; redaction runs on raw text before JSON serialisation | planned |
| T10 | S1 Walking skeleton | AC-10 | Guard and launch bootstrap | crates/monitor-server/src/http/{guard,bootstrap,headers}.rs | 350 | guard accepts if and only if Host, Origin and token all match (checked against a reference predicate on generated headers); never panics on arbitrary header bytes; a launch code is accepted at most once | planned |
| T11 | S1 Walking skeleton | AC-4, AC-9 | State actor, ports, transcript tail adapter and /ws | crates/monitor-server/src/{ports,app/state,adapters/tail,adapters/clock,http/ws}.rs | 380 | n/a for adapters; the actor's ordering rule is tested: a socket's first message is a snapshot whose seq is one below the next delta | planned |
| T12 | S1 Walking skeleton | AC-9 | CLI, session discovery, embedded static serving, --open | crates/monitor-server/src/{main,cli,adapters/session,http/static_files}.rs | 250 | slug mapping never panics and is total on any path (rule from T5) | planned |
| T13 | S1 Walking skeleton | AC-3, AC-9 | Client skeleton: socket, roster and plain code panel | crates/monitor-client/{Cargo.toml,src/lib.rs,src/net.rs,src/roster.rs,src/code.rs}, web/index.html, web/style.css, scripts/build.sh | 380 | n/a: DOM and socket wiring; state logic is in monitor-core and covered by T1 and T8 properties. All text set with `textContent`, never `innerHTML` | planned |
| T14 | S1 Walking skeleton | AC-3, AC-4, AC-9, AC-10 | VERIFY: end-to-end test and real screenshot | crates/monitor-server/tests/e2e.rs, scripts/replay.sh, scripts/verify-s1.sh, docs/proof/s1-walking-skeleton.png, docs/proof/s1-dom.txt | 300 | n/a: integration test and evidence capture | planned |
| T2 | S2 Tasks and code panel | AC-12 | Review the progress.md parser | crates/monitor-core/src/progress.rs | 0 new (review is the work) | never panics on any input; turn above 4 rejected (matches `progress-check.sh`); parse of rendered rows round trips; ids contain only `[A-Za-z0-9._-]` | built outside Armature (5878f21, 013452a), review queued |
| T15 | S2 Tasks and code panel | AC-6, AC-13 | Spike: browser test harness | docs/dev/browser-tests.md, crates/monitor-server/tests/browser_smoke.rs | 150 | n/a: spike; chooses and proves one harness (candidates wasm-bindgen-test, chromiumoxide, fantoccini, each to be checked for existence and maintenance) | planned |
| T16 | S2 Tasks and code panel | AC-11, AC-12 | plan.md parser and lane view model | crates/monitor-core/src/{plan,lane}.rs | 350 | never panics; slice order equals order of first appearance; each plan task appears exactly once; state text is never empty; missing Name column falls back to the id | planned |
| T17 | S2 Tasks and code panel | AC-11, AC-12, AC-13 | Plan watcher and lane UI | crates/monitor-server/src/adapters/watch.rs, app/plan.rs, crates/monitor-client/src/lane.rs | 350 | debounce: N rapid changes give between 1 and N re-parses and the final lane equals a parse of the final files | planned |
| T18 | S2 Tasks and code panel | AC-7 | Line diff | crates/monitor-core/src/diff.rs | 250 | applying the diff to old gives new; identical inputs give only context lines; never panics; inputs over the line cap fall back to whole replace | planned |
| T19 | S2 Tasks and code panel | AC-8 | Syntax highlighter and contrast function | crates/monitor-core/src/{highlight,contrast}.rs, palette.rs | 350 | concatenated spans equal the input line; never panics; contrast is symmetric and within 1 to 21; every syntax colour is at least 4.5:1 on the code background | planned |
| T20 | S2 Tasks and code panel | AC-6, AC-7, AC-8 | Code panel: tabs, activity chip, gutter signs, typing-in | crates/monitor-core/src/code_view.rs, crates/monitor-client/src/code.rs | 380 | one tab per distinct path; active tab is the path of the latest edit; chip present only while its agent is Working | planned |
| T21 | S2 Tasks and code panel | AC-6, AC-7, AC-8, AC-11, AC-12, AC-13 | VERIFY: browser tests and screenshot | crates/monitor-server/tests/browser_s2.rs, docs/proof/s2-tasks-code.png | 250 | n/a: integration test and evidence | planned |
| T22 | S3 Plan gate and editor | AC-14, AC-15, AC-16, AC-17 | Gate domain: blob hash, marker, derive_gate, nonce lifecycle | crates/monitor-core/src/gate/{hash,marker,state,nonce}.rs | 300 | hash equals known git vectors (empty blob `e69de29...`) and is 40 lowercase hex; `parse(format(m)) == m`; derive_gate is total on any marker bytes and agrees with a reference model over random sequences of plan edits, approvals and marker deletions; Approved only when line 2 equals the current hash; a ticked approval line with no marker gives PlanChanged, never Approved or ReviewAndApprove (example test and a case in the reference model); nonce transitions stay legal and a nonce is consumed at most once | planned |
| T46 | S3 Plan gate and editor | AC-18, AC-20 | Approval tick and approval transaction model | crates/monitor-core/src/gate/{tick,approval}.rs | 300 | tick is total and never panics on any bytes; idempotent (`tick(tick(x)) == tick(x)`); when changed, output differs from input in exactly one byte (the space in `[ ]`) and has the same length; every byte outside the approval line is identical, including CRLF; `Missing` exactly when there is no approval line and `Duplicated` exactly when there are two or more; transaction transitions stay legal; with a crash injected at every step against a model store, the derived gate is never Approved unless `MarkerWritten` was reached, and a crash after `PlanTicked` gives Plan changed (previous marker) or Review and approve (none) | planned (added for D-6; built after T22) |
| T23 | S3 Plan gate and editor | AC-22, AC-24 | Plan store adapter: safe paths, atomic compare-and-write, marker write | crates/monitor-server/src/adapters/plan_store.rs | 380 | allow-list predicate accepts exactly the five names on generated strings; compare-and-write succeeds if and only if base hash equals current hash (model test with injected concurrent writes) | planned |
| T24 | S3 Plan gate and editor | AC-22, AC-24, AC-25 | Docs API | crates/monitor-server/src/http/docs.rs, app/docs.rs | 250 | n/a: validation and mapping only; name rules reuse T23; documents are returned as exact bytes, with no redaction (D-2) | planned |
| T25 | S3 Plan gate and editor | AC-19, AC-20, AC-25 | Approve API: nonce, tick write, marker write, audit | crates/monitor-server/src/http/gate.rs, app/gate.rs | 380 | approval succeeds only with a live nonce whose approved hash equals the request hash and whose source hash equals the current plan.md hash; the marker's line 2 equals the hash of the bytes written; never panics on arbitrary JSON bodies; approve-shaped transcript or hook content never writes plan.md or the marker; orchestration follows the T46 transaction function step by step | planned |
| T26 | S3 Plan gate and editor | AC-14, AC-15, AC-16, AC-17, AC-18, AC-19, AC-20, AC-21 | Gate control and approval dialog (initial focus on Cancel, D-5; shows the ticked plan and names the ticked line, D-6) | crates/monitor-core/src/gate/label.rs, crates/monitor-client/src/gate.rs | 350 | label is never empty; a button exists only in ReviewAndApprove and PlanChanged; the ticked-line-with-no-marker state renders "Plan changed: re-approve" as an enabled button (example test) | planned |
| T27 | S3 Plan gate and editor | AC-22, AC-23, AC-24, AC-25 | Plan editor UI | crates/monitor-core/src/editor.rs, crates/monitor-client/src/editor.rs | 380 | Save is enabled only in Reviewed and never in Conflict; no transition except Reload discards the owner's text; transitions stay legal | planned |
| T28 | S3 Plan gate and editor | AC-14, AC-15, AC-16, AC-17, AC-18, AC-19, AC-20, AC-21, AC-22, AC-23, AC-24, AC-25 | VERIFY: request-counting, stale-hash, concurrent-write, tick-then-hash and crash-ordering tests and screenshots | crates/monitor-server/tests/browser_s3.rs, docs/proof/s3-gate-*.png, docs/proof/s3-editor-conflict.png | 300 | n/a: integration test. In the test only, the marker is cross-checked against `git hash-object` of the ticked plan.md on disk; a fault-injected store stops after the plan write and the gate must not read Approved | planned |
| T29 | S4 Crab scene and WebGPU | AC-1, AC-5 | Spike: WebGPU under headless Chrome for screenshots, wgpu wasm build size | docs/dev/webgpu-proof.md | 100 | n/a: spike | planned |
| T30 | S4 Crab scene and WebGPU | AC-1 | Personas: the five from ux.md plus Designer (beret and brush) and Reader (book); generic crab for the rest including the main session (D-3) | crates/monitor-core/src/persona.rs | 170 | lookup is total (unknown names, including the main session, get the generic persona); the seven named personas have distinct colours; chip colours meet 3:1 | planned |
| T31 | S4 Crab scene and WebGPU | AC-2, AC-5 | Scene layout: bench, stage, beam endpoints | crates/monitor-core/src/scene.rs | 300 | no two crabs overlap; a sleeper's bottom equals the shelf top exactly; asleep scale is below working scale; all positions finite for 0 to 32 agents and any viewport of at least 1 px; deterministic | planned |
| T32 | S4 Crab scene and WebGPU | AC-1, AC-2, AC-38 | GPU init, cel-shaded crab body, "WebGPU required" fallback | crates/monitor-client/src/gpu/{mod,crab}.rs, shaders/crab.wgsl | 380 | n/a: GPU adapter; geometry inputs come from T31 | planned |
| T33 | S4 Crab scene and WebGPU | AC-1, AC-5, AC-29 | Accessories, beam, hop and glow, reduced motion | crates/monitor-client/src/gpu/{accessory,beam,anim}.rs, shaders/*.wgsl | 380 | animation curve is pure in core: with reduced motion every curve returns its end value at t = 0 | planned |
| T45 | S4 Crab scene and WebGPU | AC-1 | Designer and Reader accessories and the generic crab | crates/monitor-client/src/gpu/accessory_extra.rs, shaders/accessory_extra.wgsl | 120 | n/a: GPU adapter; persona lookup is covered by T30 | planned (added for D-3; built after T33) |
| T34 | S4 Crab scene and WebGPU | AC-3, AC-28 | DOM mirror labels and polite live region | crates/monitor-core/src/announce.rs, crates/monitor-client/src/roster.rs | 250 | an announcement is produced only on a state change; text is deterministic and uses the redacted path | planned |
| T35 | S4 Crab scene and WebGPU | AC-1, AC-2, AC-3, AC-5, AC-28, AC-29, AC-38 | VERIFY: persona screenshot, reduced-motion and no-WebGPU tests | crates/monitor-server/tests/browser_s4.rs, docs/proof/s4-scene.png, docs/proof/s4-no-webgpu.png | 200 | n/a: integration test and evidence | planned |
| T36 | S5 Responsive, a11y, degraded | AC-33, AC-34, AC-35, AC-36, AC-37 | Responsive layout | web/style.css, web/index.html | 300 | n/a: CSS | planned |
| T37 | S5 Responsive, a11y, degraded | AC-26, AC-31, AC-32 | Keyboard, focus ring, tablist, skip link, outline, symbols beside colour | web/*, crates/monitor-client/src/{code,lane,gate}.rs | 300 | n/a: DOM wiring | planned |
| T38 | S5 Responsive, a11y, degraded | AC-27 | Contrast script over palette tokens | web/tokens.css, crates/monitor-core/tests/contrast_tokens.rs | 200 | token parser never panics; every text pair is at least 4.5:1 and every non-text pair at least 3:1 | planned |
| T39 | S5 Responsive, a11y, degraded | AC-40, AC-41, AC-42 | Connection state machine and reconnect | crates/monitor-core/src/connection.rs, crates/monitor-client/src/net.rs | 350 | back-off is non-decreasing and never above the cap; transitions stay legal; writes enabled only when Live; no transition emits a write | planned |
| T40 | S5 Responsive, a11y, degraded | AC-39 | No-plan degraded state | crates/monitor-client/src/{lane,gate,editor}.rs | 150 | n/a: view wiring; presence is derived in core (T22) | planned |
| T41 | S5 Responsive, a11y, degraded | AC-30 | Spike: axe-style check in the chosen harness | docs/dev/axe-check.md | 100 | n/a: spike; checks the candidate (axe-core, vendored) exists, is maintained and its licence fits | planned |
| T42 | S5 Responsive, a11y, degraded | AC-26, AC-27, AC-30, AC-31, AC-32, AC-33, AC-34, AC-35, AC-36, AC-37, AC-39, AC-40, AC-41, AC-42 | VERIFY: widths, keyboard walk, axe in every state, dropped socket | crates/monitor-server/tests/browser_s5.rs, docs/proof/s5-*.png | 350 | n/a: integration test and evidence | planned |
| T43 | S6 Polish and integration | AC-9, AC-10 | Hook ingest and optional snippet | crates/monitor-core/src/ingest/hook.rs, crates/monitor-server/src/http/hook.rs, snippets/armature-monitor-hook.sh | 300 | hook mapping can only yield activity or edit events; merging transcript and hook events in any interleaving gives the same snapshot; never panics on arbitrary JSON | planned |
| T44 | S6 Polish and integration | AC-1, AC-4, AC-10 | VERIFY on a real session, README, SBOM | README.md, sbom.cdx.json, docs/proof/s6-real-session.png | 250 | n/a: documentation and evidence | planned |

## Deferred acceptance criteria

None. Every AC from AC-1 to AC-42 is owned by a task above.

## Planning gate checklist

- [x] Intent framed through the interview: `docs/plan/intent.md`, owner confirmed 02/12/2026
- [x] UX mocked up: `docs/plan/mockups/` and screenshots, owner approved
- [x] Goals and acceptance criteria written from the mockups: AC-1 to AC-42 above, all owned (check-owners.sh)
- [x] Architecture uses DDD and vertical slices: bounded contexts and slices S1 to S6 in `architecture.md`
- [x] SOLID principles applied: logic in the domain crate, ports and adapters, fakes per port
- [x] ACID transactions wherever there is a data store: no database; each plan-document write and the approval transaction are atomic (temp file, sync, rename) under a mutex with compare-and-write and crash ordering (T23, T25, T46)
- [x] APIs separate the tiers, with logic in the right tier: tier diagram and route table in `architecture.md`
- [x] Event driven where more than one domain is involved: domain events table in `architecture.md`
- [x] Authentication answered, including social logins and MFA: `security.md` (token only, no social login or MFA, owner confirmed)
- [x] Authorisation and roles answered: `security.md` (owner role plus ingest-only hook token, owner confirmed)
- [x] NIST and OWASP guidance applied: section in `security.md`
- [x] STRIDE table filled in for each trust boundary: 16 rows in `security.md` (2 accepted by you, 14 open pending tests)
- [ ] SBOM kept, and trusted libraries only: planned in T4 and T44, no SBOM exists yet
- [ ] CI security checks in place before PR acceptance: planned in T4 (audit, SBOM, clippy); the workflow does not exist yet
- [x] Costs considered: Cost section (hosting none; Actions minutes and crate details unknown)
- [x] CI planned and deployment assessed: CI and deployment section
- [x] Plan approved
