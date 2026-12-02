# Armature Monitor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A localhost Rust app that opens in a browser and shows a live Claude Code session under the Armature harness: agents, task progress, and the code being edited, with a WebGPU scene, plus approve-gate and plan-doc editing.

**Architecture:** Cargo workspace of three crates. `monitor-core` holds the shared event model and the pure `progress.md` parser. `monitor-server` (axum/tokio) tails transcripts, watches plan files, merges optional hook events, redacts, and pushes snapshot-then-delta over a WebSocket. `monitor-client` (wasm-bindgen, `wgpu` WebGPU backend, `web-sys`) draws the constellation on a canvas and the code panel, task lane and editor in the DOM.

**Tech Stack:** Rust 1.93, axum, tokio, notify, serde/serde_json, sha2, rand, wgpu (webgpu feature), wasm-bindgen, web-sys, wasm-pack (`--target web`), wasm32-unknown-unknown (installed).

**Spec:** `docs/superpowers/specs/2026-12-02-armature-monitor-design.md`

## Global Constraints

- Server binds `127.0.0.1` only; WS and POST require per-run token, an `Origin` of `http://127.0.0.1:<port>` or `http://localhost:<port>`, and a matching `Host`.
- Redaction happens in the server before any event is emitted, stored or logged.
- Write actions only inside `<project>/docs/plan/`, canonicalised, from the allow-list `plan.md intent.md ux.md architecture.md security.md` plus creating `APPROVED`. Never `progress.md`, `.progress-seen`, `learnings.md`, `.claude/**`, `CLAUDE.md`.
- No agent prompting, no tool-permission approval, no WebGL fallback, no history database.
- No patient data or secrets in fixtures, logs or test output. Use obviously fake strings.
- Task states: `building`, `built`, `reviewed`, `done`; review turn 0-4 (matches Armature `progress-check.sh`).
- CLI: `armature-monitor --project <dir> [--session <id>] [--port <n>] [--open]`.
- Look: Armature dark with amber for the approval gate (`docs/brand` in `bc-guides-factory`).

## Review Focus

- Transcript line is half-written when read: tailer must buffer, not drop or crash.
- Transcript contains a 20 MB tool result or a binary blob: events truncate content to a cap (16 KiB) and never stall the stream.
- `docs/plan/` absent (non-Armature project): agents and diffs still work, task lane shows "no plan".
- Browser editor opened, agent edits `plan.md`, then user saves: save is rejected with a hash mismatch, nothing is overwritten.
- Edit path is `../CLAUDE.md`, a symlink out of `docs/plan/`, or `docs/plan/learnings.md`: rejected.
- Another local web page POSTs to `/hook` or opens `/ws`: rejected (token, Origin, Host).
- Session ends or browser reconnects: client gets a fresh snapshot and no duplicate agent nodes.
- WebGPU unavailable: page shows a clear message and the DOM panels still work from the same state.

---

### Task 1: Workspace and event model

**Files:**
- Create: `Cargo.toml` (workspace), `crates/monitor-core/Cargo.toml`, `crates/monitor-core/src/lib.rs`, `crates/monitor-core/src/event.rs`
- Test: `crates/monitor-core/src/event.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces (`monitor-core`):
  - `enum AgentStatus { Active, Idle, Done }`
  - `struct AgentState { id: String, name: String, parent: Option<String>, status: AgentStatus, last_tool: Option<String> }`
  - `enum TaskState { Building, Built, Reviewed, Done }`
  - `struct TaskRow { id: String, state: TaskState, turn: u8, owner_accepted: bool }`
  - `struct Edit { id: String, path: String, agent: Option<String>, old: String, new: String, ts_ms: u64 }`
  - `enum Event { Agent(AgentState), Tasks(Vec<TaskRow>), PlanPresent(bool), Edit(Edit), Gate { approved: bool } }` with `#[serde(tag = "kind")]`
  - `struct Snapshot { agents: Vec<AgentState>, tasks: Vec<TaskRow>, plan_present: bool, recent_edits: Vec<Edit>, gate_approved: bool }`
  - `impl Snapshot { fn apply(&mut self, e: &Event) }` (idempotent: agent upsert by id, edit de-dup by `Edit.id`, edits capped at 50)

- [ ] **Step 1: Write failing tests** `apply_upserts_agent_by_id`, `apply_dedupes_edit_by_id` (same id twice gives one edit), `apply_caps_edits_at_50`, `event_json_roundtrip` (tagged `kind`).
- [ ] **Step 2: Run** `cargo test -p monitor-core` — Expected: FAIL (types missing).
- [ ] **Step 3: Implement** the types and `Snapshot::apply` in `event.rs` with serde derives; `lib.rs` re-exports.
- [ ] **Step 4: Run** `cargo test -p monitor-core` — Expected: PASS.
- [ ] **Step 5: Commit** `git add -A && git commit -m "feat: workspace and core event model"` (run `git init` first; this folder is not yet a repo).

### Task 2: progress.md parser

**Files:**
- Create: `crates/monitor-core/src/progress.rs`
- Modify: `crates/monitor-core/src/lib.rs`
- Test: `crates/monitor-core/src/progress.rs`

**Interfaces:**
- Consumes: `TaskRow`, `TaskState` (Task 1)
- Produces: `fn parse_progress(md: &str) -> Vec<TaskRow>`. Rows look like `| T1 | building | 2 | base: <40 hex> |`. Skip header, separator, and rows whose first cell starts with `slice `. Turn above 4 or unknown state: row skipped. `owner_accepted` true when the cell contains `msg: "`. Task id reduced to `[A-Za-z0-9._-]`.

- [ ] **Step 1: Write failing tests** `parses_task_rows`, `skips_header_separator_and_slice_rows`, `ignores_unknown_state_and_turn_above_4`, `detects_owner_quote`, `sanitises_id`, `empty_input_gives_empty_vec`.
- [ ] **Step 2: Run** `cargo test -p monitor-core progress` — Expected: FAIL.
- [ ] **Step 3: Implement** `parse_progress` by splitting each line on `|`; no regex crate.
- [ ] **Step 4: Run** the same — Expected: PASS.
- [ ] **Step 5: Commit** `feat: progress.md parser`.

### Task 3: Redactor

**Files:**
- Create: `crates/monitor-server/Cargo.toml`, `crates/monitor-server/src/main.rs` (stub), `crates/monitor-server/src/redact.rs`
- Test: `crates/monitor-server/src/redact.rs`

**Interfaces:**
- Produces: `fn redact(text: &str) -> String` (replaces matches with `[REDACTED]`; truncates to 16 KiB with a `…[truncated]` suffix) and `fn path_denied(path: &str) -> bool` (true for `.env*`, `.dev.vars*`, `*.pem`, `*.key`, `id_rsa*`, `.ssh/`, `.aws/`, `secrets.*`, `credentials*.json`, `.git/`, `*.tfstate`).
- Patterns: `sk-` / `ghp_` / `AKIA` token shapes, `Bearer <20+ chars>`, `password|secret|token|api_key` assignments, Medicare-like 10-digit groups and `\d{4} \d{5} \d` forms. Hand-written scanners, no regex crate.

- [ ] **Step 1: Write failing tests**: `redacts_api_key_shapes`, `redacts_assignments` (`password = "hunter2"`), `redacts_bearer`, `redacts_medicare_like_number`, `leaves_ordinary_code_alone`, `truncates_to_cap`, `path_denied_covers_env_pem_ssh_git`, `path_denied_false_for_src_main_rs`.
- [ ] **Step 2: Run** `cargo test -p monitor-server redact` — Expected: FAIL.
- [ ] **Step 3: Implement** in `redact.rs`.
- [ ] **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat: redactor`.

### Task 4: Transcript tailer and event extraction

**Files:**
- Create: `crates/monitor-server/src/transcript.rs`
- Create: `crates/monitor-server/tests/fixtures/session.jsonl` (hand-made, fake content)
- Test: `crates/monitor-server/src/transcript.rs`

**Interfaces:**
- Consumes: `Event`, `AgentState`, `Edit` (Task 1), `redact`, `path_denied` (Task 3)
- Produces:
  - `struct Tailer { fn new() -> Self; fn feed(&mut self, bytes: &[u8]) -> Vec<Event> }` — buffers an incomplete trailing line between calls.
  - `fn newest_session(project: &Path, claude_home: &Path) -> Option<PathBuf>` — maps the project path to `~/.claude/projects/<slug>` (slug = path with `/` replaced by `-`) and returns the newest `*.jsonl`.
- Extraction rules: `assistant` lines with `tool_use` named `Agent`/`Task` open an `AgentState` (id = tool_use id, name = `input.subagent_type`, status Active); the matching `tool_result` sets Done. Edit/Write/MultiEdit `tool_use` give `Edit { id: tool_use id, path, old, new }` (Write: old empty). Paths where `path_denied` is true emit no edit content. All text passes through `redact`. Unknown line types and malformed JSON are skipped.

- [ ] **Step 1: Write failing tests**: `partial_line_is_buffered_then_completed`, `agent_spawn_and_result_open_then_close`, `edit_becomes_edit_event_with_old_and_new`, `denied_path_emits_no_content`, `huge_result_is_truncated`, `malformed_and_unknown_lines_skipped`, `newest_session_picks_latest_mtime`.
- [ ] **Step 2: Run** `cargo test -p monitor-server transcript` — Expected: FAIL.
- [ ] **Step 3: Implement** with `serde_json::Value` navigation; no schema crate (the transcript format is unversioned).
- [ ] **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat: transcript tailer`.

### Task 5: Auth guard and hook ingest

**Files:**
- Create: `crates/monitor-server/src/guard.rs`
- Test: `crates/monitor-server/src/guard.rs`

**Interfaces:**
- Produces: `struct Guard { token: String, port: u16 }`; `Guard::new(port) -> Guard` (32 random bytes hex); `fn check(&self, host: Option<&str>, origin: Option<&str>, token: Option<&str>) -> Result<(), GuardError>`; constant-time token compare. Hook payload `struct HookEvent { tool_use_id: String, tool: String, path: Option<String>, old: Option<String>, new: Option<String>, agent: Option<String> }` and `fn hook_to_event(h: HookEvent) -> Option<Event>` (same `Edit.id` as transcript so Task 1 de-dup merges them).

- [ ] **Step 1: Write failing tests**: `rejects_missing_or_wrong_token`, `rejects_foreign_origin`, `rejects_foreign_host` (rebinding), `accepts_localhost_variants_with_port`, `absent_origin_allowed_only_for_hook_with_token`, `hook_and_transcript_edit_share_id`.
- [ ] **Step 2: Run** `cargo test -p monitor-server guard` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat: guard and hook ingest`.

### Task 6: Plan writer (approve and edit)

**Files:**
- Create: `crates/monitor-server/src/planwrite.rs`
- Test: `crates/monitor-server/src/planwrite.rs` (uses `tempfile`)

**Interfaces:**
- Produces:
  - `fn read_plan_doc(project: &Path, name: &str) -> Result<(String, String), WriteError>` returns `(content, sha256_hex)`.
  - `fn save_plan_doc(project: &Path, name: &str, content: &str, expected_sha: &str) -> Result<String, WriteError>` returns the new sha; writes atomically (temp file plus rename).
  - `fn approve_gate(project: &Path) -> Result<(), WriteError>` creates `docs/plan/APPROVED` if absent (idempotent).
  - `enum WriteError { NotAllowed, Conflict, TooLarge, Io(String) }`. Content cap 256 KiB.
- Rules: `name` must be exactly one of the allow-list names; the canonicalised `docs/plan` directory must stay inside the canonicalised project; a symlinked target is `NotAllowed`; each write logs one audit line `plan-write <name> <old_sha8>-><new_sha8>` (no content).

- [ ] **Step 1: Write failing tests**: `save_with_matching_sha_succeeds`, `save_with_stale_sha_conflicts_and_leaves_file`, `traversal_name_rejected` (`../CLAUDE.md`), `learnings_and_progress_rejected`, `symlinked_doc_rejected`, `symlinked_plan_dir_escape_rejected`, `oversize_rejected`, `approve_creates_file_once`, `approve_requires_plan_dir_present`.
- [ ] **Step 2: Run** `cargo test -p monitor-server planwrite` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat: plan writer with safeguards`.

### Task 7: Server, WebSocket and CLI

**Files:**
- Create: `crates/monitor-server/src/app.rs`, `crates/monitor-server/src/watch.rs`
- Modify: `crates/monitor-server/src/main.rs`
- Test: `crates/monitor-server/tests/e2e.rs`

**Interfaces:**
- Consumes: Tasks 1-6.
- Produces routes: `GET /` and static client files; `GET /ws?token=` (first message `{"kind":"snapshot",...}`, then `Event` JSON); `POST /hook` (token header `x-monitor-token`); `GET /api/plan/:name` returns `{content, sha}`; `PUT /api/plan/:name` body `{content, expected_sha}`; `POST /api/gate/approve`. All guarded by `Guard::check`. `watch.rs`: `notify` watcher on the session file and `docs/plan/`; on change, feed new bytes to `Tailer`, re-parse `progress.md`, emit `Event::Tasks`, `PlanPresent`, `Gate`. The token is embedded into the served `index.html`. `--open` launches the default browser; the server prints the URL with the token.
- A single `tokio::sync::broadcast` channel carries events; a shared `Snapshot` is updated by `apply` and sent to new sockets.

- [ ] **Step 1: Write failing e2e tests** (tokio test starting the app on an ephemeral port against a temp project and the fixture transcript): `ws_sends_snapshot_then_deltas`, `ws_without_token_rejected`, `foreign_origin_rejected`, `hook_event_dedupes_with_transcript`, `put_plan_conflict_returns_409`, `approve_creates_APPROVED`, `no_plan_dir_reports_plan_present_false`.
- [ ] **Step 2: Run** `cargo test -p monitor-server --test e2e` — Expected: FAIL.
- [ ] **Step 3: Implement** app, watcher, CLI; bind `127.0.0.1` explicitly.
- [ ] **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat: server, ws, cli`.

### Task 8: Client state and DOM panels

**Files:**
- Create: `crates/monitor-client/Cargo.toml` (cdylib), `src/lib.rs`, `src/net.rs`, `src/panels.rs`, `web/index.html`, `web/style.css`
- Test: `crates/monitor-client/src/panels.rs` (pure functions, `cargo test`; browser checks in Task 10)

**Interfaces:**
- Consumes: `monitor-core` types.
- Produces: `#[wasm_bindgen(start)] fn start()`; `net::connect(token)` handling snapshot/delta/reconnect with backoff; `fn diff_lines(old: &str, new: &str) -> Vec<DiffLine>` (`DiffLine { kind: Add|Del|Ctx, text }`, line-based LCS) and `fn highlight(path: &str, line: &str) -> Vec<(Span, Class)>` (keyword/string/comment classes for Rust, TS, MD, JSON); DOM: code panel with file tabs and line-by-line reveal (`requestAnimationFrame`, 30 ms/line), task lane, agent list, status bar; plan editor with textarea, "Review diff" then "Save" (sends `expected_sha`, shows conflict), and an amber "Approve gate" button with confirm.

- [ ] **Step 1: Write failing tests**: `diff_lines_marks_added_and_removed`, `diff_lines_identical_is_all_context`, `highlight_rust_keywords_and_strings`, `highlight_unknown_ext_is_plain`.
- [ ] **Step 2: Run** `cargo test -p monitor-client` — Expected: FAIL.
- [ ] **Step 3: Implement** the pure functions first, then the web-sys DOM wiring (not unit-tested).
- [ ] **Step 4: Run** `cargo test -p monitor-client && wasm-pack build crates/monitor-client --target web --out-dir ../../web/pkg` — Expected: tests PASS, build succeeds.
- [ ] **Step 5: Commit** `feat: client state and panels`.

### Task 9: WebGPU constellation

**Files:**
- Create: `crates/monitor-client/src/gpu.rs`, `src/layout.rs`, `src/shaders/node.wgsl`, `src/shaders/edge.wgsl`, `src/shaders/bloom.wgsl`
- Modify: `crates/monitor-client/src/lib.rs`
- Test: `crates/monitor-client/src/layout.rs`

**Interfaces:**
- Consumes: `AgentState`, `TaskRow`.
- Produces: `struct Layout { fn new() -> Self; fn sync(&mut self, agents: &[AgentState]); fn step(&mut self, dt: f32); fn positions(&self) -> &[Vec2] }` (force-directed: repulsion, spring to parent, centring; no NaN for zero agents or coincident points); `async fn Gpu::init(canvas: HtmlCanvasElement) -> Result<Gpu, GpuError>` (`GpuError::Unavailable` when `navigator.gpu` is missing); `fn Gpu::frame(&mut self, t: f32, layout: &Layout, agents: &[AgentState])`.
- Visuals: instanced soft-glow sprites (active agents pulse, idle dim, done fade), edges parent to child with travelling pulses, additive bloom (half-resolution blur and composite), starfield/grid background, amber ring when the gate is unapproved. Handles canvas resize and device loss. On `Unavailable` the DOM banner "WebGPU required" shows and DOM panels keep working.

- [ ] **Step 1: Write failing tests**: `layout_no_nan_with_zero_and_one_agent`, `layout_separates_coincident_nodes`, `layout_keeps_child_near_parent`, `layout_converges_energy_decreases`.
- [ ] **Step 2: Run** `cargo test -p monitor-client layout` — Expected: FAIL.
- [ ] **Step 3: Implement** `layout.rs`, then `gpu.rs` and the WGSL shaders.
- [ ] **Step 4: Run** `cargo test -p monitor-client && wasm-pack build crates/monitor-client --target web --out-dir ../../web/pkg` — Expected: PASS and builds.
- [ ] **Step 5: Commit** `feat: webgpu constellation`.

### Task 10: Integration, hook snippet and visual verification

**Files:**
- Create: `scripts/build.sh` (wasm-pack then `cargo build --release`), `scripts/replay.sh` (appends the fixture transcript to a temp session at human speed), `snippets/armature-monitor-hook.sh` (PostToolUse hook that POSTs to `/hook` with the token from `$ARMATURE_MONITOR_URL`), `README.md`
- Modify: `crates/monitor-server/src/app.rs` to serve `web/` from an embedded directory (`include_dir`).

- [ ] **Step 1: Build** `bash scripts/build.sh` — Expected: a single `armature-monitor` binary, no warnings under `cargo clippy --workspace -- -D warnings`.
- [ ] **Step 2: Run** `cargo test --workspace` — Expected: all PASS.
- [ ] **Step 3: Start** `./target/release/armature-monitor --project <temp project with docs/plan/> --port 7878`, run `scripts/replay.sh`, open the printed URL in the in-app browser.
- [ ] **Step 4: Verify** in the browser (screenshots): agents appear and pulse, task lane updates, diff types in, console has no errors; edit `plan.md` in the UI and save; stale-edit conflict shows; Approve gate creates `docs/plan/APPROVED`; wrong-token URL is refused.
- [ ] **Step 5: Run** `cargo audit && cargo cyclonedx` — Expected: no advisories, SBOM written. Commit `feat: integration, hook snippet, docs`.

---

## Self-review

- Spec coverage: agents (T4, T9), task progress (T2, T8), live code (T4, T8), WebGPU (T9), both data sources (T4, T5, T7), write actions and safeguards (T5, T6, T7, T8), redaction (T3), localhost and token (T5, T7), no-plan degradation (T7), WebGPU-missing message (T9), hook snippet not a template change (T10). No gaps.
- Types: `Edit.id` is shared by the transcript and hook paths (T4, T5) so `Snapshot::apply` de-dups (T1). `Guard::check` is used by all routes (T7).
- Assumption to confirm during T4: the exact transcript shape for subagent spawns (`Agent` vs `Task` tool name). The tailer accepts both; the fixture in T4 is built from a real transcript with the content replaced by fake text.
