# Architecture

Sources: `docs/plan/intent.md`, `docs/plan/ux.md` (owner-approved, AC-1 to AC-42), the approved design `docs/superpowers/specs/2026-12-02-armature-monitor-design.md`, the earlier 10-task plan `docs/superpowers/plans/2026-12-02-armature-monitor.md` (reused where it still holds), the Armature hooks `.claude/hooks/plan-gate.sh`, `.claude/hooks/progress-check.sh`, `.claude/skills/plan-approval/SKILL.md` and `check-owners.sh` (read as data, to match their formats), and the existing code in `crates/monitor-core` and `crates/monitor-server`.

## Shape in one paragraph

A Cargo workspace of three crates. `monitor-core` is the domain crate: every rule, parser, state machine, hash, diff, layout and redaction lives here, with no IO, and it compiles both natively (where all unit and property tests run) and to `wasm32` (so the client reuses the same types and view logic). `monitor-server` (axum and tokio) owns the adapters: transcript tailing, file watching, the plan document store, clock, entropy and the HTTP and WebSocket API, which only validates and maps. `monitor-client` (wasm-bindgen, web-sys, wgpu on the WebGPU backend) is a thin adapter over the DOM, the GPU and the socket. The server binds `127.0.0.1` only and is the single trust anchor: content is capped and redacted there before anything is serialised to the browser.

## Domains and their language

| Domain (bounded context) | Owns | Language |
|---|---|---|
| Session activity | which agents exist, whether each is working, the edits they make | **Agent**: one named role (subagent type, or the main session). **Spawn**: one run of an agent, keyed by tool-use id. **Activity**: any transcript or hook record attributed to an agent. **Active window**: how recent activity must be for the agent to count as working. **Working / Reviewing / Asleep**: the agent's displayed state. **Edit**: one Edit, Write or MultiEdit tool use, with path, old and new text, already redacted. **Persona**: the accessory and colour for an agent name. |
| Plan progress | slices and tasks and their state | Armature's own terms: **Slice**, **Task**, task **state** (`building`, `built`, `reviewed`, `done`), review **turn** (0 to 4), **owner accepted**. **Lane**: the ordered view of slices and tasks with plain names first, ids second. |
| Plan gate | whether the plan is approved for its current bytes | **Plan hash**: git blob SHA-1 of `docs/plan/plan.md` bytes. **Marker**: `docs/plan/APPROVED`, line 1 `dd/mm/yyyy`, line 2 plan hash. **Gate state**: Hidden, Review and approve, Approved (date), Plan changed. **Approval line**: the single `- [ ] Plan approved` line in the `## Planning gate checklist` section. **Ticked plan**: the plan bytes with only that line's `[ ]` turned into `[x]`. **Source hash**: hash of plan.md as on disk when the dialog opened. **Approved hash**: hash of the ticked plan, the bytes the owner sees and approves. **Approval nonce**: one-time ticket issued when the dialog opens, bound to the source hash and the approved hash. |
| Plan documents | owner edits to the five plan documents | **Editable doc**: one of `plan.md`, `intent.md`, `ux.md`, `architecture.md`, `security.md` in `docs/plan/`. **Base hash**: the hash the editor opened with. **Conflict**: the file on disk no longer has the base hash. **Audit line**: one log line per write, never content. |
| Redaction (policy, shared kernel) | what may leave the server | **Secret shape**, **denied path**, **cap**, **margin**, `[REDACTED]`. Applied to transcript-derived and hook-derived events only (Session activity). Plan documents in the editor and dialog are shown as exact bytes (owner decision D-2). |
| Presentation (client) | how state is drawn | **Scene**, **bench**, **stage**, **beam**, **roster** (DOM mirror of the scene), **code panel**, **tab**, **activity chip**, **connection state** (Connecting, Live, Reconnecting with attempt), **last known**. |

## Tiers and the APIs between them

```
Browser: monitor-client (WASM)  DOM panels + WebGPU scene, view logic from monitor-core
   |  HTTP JSON + one WebSocket (server to client only)
API layer: monitor-server/http  guard (token, Host, Origin), size limits, JSON shape, map errors to status
   |  plain Rust calls
Application services: monitor-server/app  state actor, gate service, doc service, ingest service
   |  calls pure functions in monitor-core, and ports
Domain: monitor-core  rules, parsers, state machines, redaction, hash, diff, layout
Adapters (behind ports): file tail, notify watcher + poll, fs plan store, clock, entropy, browser opener, audit log
```

### HTTP and WebSocket API

All routes are served on `127.0.0.1:<port>` only. "Guard" means: `Host` is exactly `127.0.0.1:<port>` or `localhost:<port>`; `Origin` is exactly `http://127.0.0.1:<port>` or `http://localhost:<port>`, except that a `GET` may also carry no `Origin` (browsers omit it on same-origin GET fetches; owner ruling at T24, T10-code-3), while `PUT`, `POST` and the approve route always require the exact `Origin`; the browser token, sent in the `x-monitor-token` header on `/api` routes, matches in constant time. No route emits CORS headers, so foreign origins fail preflight on every JSON request.

| Route | Guard | Purpose | Responses |
|---|---|---|---|
| `GET /?launch=<code>` | Host; single-use launch code (see D-4) | Serves `index.html` with the browser token in the `monitor-token` meta tag, once; the code is burned, so a reload of that page has no token (open the new launch URL) | 200, 403 |
| `GET /` | Host | Serves a bootstrap page with no token; the page carries no token, so the client finds none in its `monitor-token` meta tag and tells the owner to open the launch URL | 200 |
| `GET /pkg/*`, `/style.css` | Host | Static client assets, embedded in the binary; no secrets in them | 200, 404 |
| `GET /ws` | Guard; token in `Sec-WebSocket-Protocol` (`monitor.<token>`) so it never appears in a URL | First message `snapshot`, then deltas; client frames other than ping/close close the socket; at most 8 sockets | 101, 403 |
| `POST /hook` | Host; hook token header `x-monitor-hook-token` (a separate token, see decisions); Origin absent or exact | Ingest one hook event; can only produce Session activity events and hook-sourced edits; POST only and `Content-Type: application/json` | 204, 400, 403, 405 (other method), 413, 415 (other content type) |
| `GET /api/docs` | Guard | List editable docs that exist, with hash | 200, 404 when no `docs/plan/` |
| `GET /api/docs/{name}` | Guard | `{content, hash}`, exact bytes, not redacted (D-2) | 200, 403 (name not allowed), 404, 413, 422 `{error: "not_utf8"}` when the file is not valid UTF-8 |
| `PUT /api/docs/{name}` | Guard; `Content-Type: application/json`; body cap 256 KiB | `{content, base_hash}` compare-and-write | 200 `{hash}`, 409 `{current_hash}`, 403, 413 |
| `POST /api/gate/dialog` | Guard; JSON | Read plan.md, compute the ticked plan, issue the nonce bound to both hashes, return the ticked bytes (exactly what will be written and hashed) | 200 `{nonce, plan_text, hash, short_hash, ticked_line}` where `hash` is the approved hash; 409 when the gate is Hidden or Approved; 422 `{reason: "approval_line_missing" or "approval_line_duplicated"}` |
| `POST /api/gate/approve` | Guard; JSON; `Sec-Fetch-Site: same-origin` required (defence in depth only, forgeable) | `{nonce, hash}`; writes the ticked plan.md, then the marker | 200 `{date}`, 409 `{reason: "plan_changed" or "nonce_invalid"}`, 403 |

WebSocket messages use adjacent tagging `{"kind": ..., "data": ...}` (as `Event` already does in commit 48af9b6). Kinds: `snapshot`, `agent`, `edit`, `tasks`, `plan`, `gate`, `gate_state` (the gate state the server derives from `plan.md` and the marker on disk; the gate feed polls every 1 s through `gate_from_disk`), `activity`, `tool` (an agent used the named tool: an identifier only, kept as `AgentActivity.last_tool`), `tick`, `lane` (the task lane built from `plan.md` and `progress.md`; a snapshot carries it as `lane`). Every delta is an input to `Snapshot::apply`, including `activity` and `tick`. A client ignores a kind it does not know. Every message carries a `seq`; on a broadcast lag the server sends a fresh `snapshot` instead of deltas. Content in `edit` is capped and redacted before serialisation.

## Ports (traits)

Port traits live in `monitor-server/src/ports.rs` (the client ports in `monitor-client/src/ports.rs`). Each has a real adapter and an in-memory fake used by tests. No test touches a real external account.

| Port | Kind | Methods (shape, final names left to the builder) | Real adapter | Fake |
|---|---|---|---|---|
| `TranscriptSource` | platform | `poll() -> io::Result<Chunk { bytes, rotated }>`, reads at most 1 MiB per call | file tail from a remembered offset; detects truncation and rotation | in-memory byte queue |
| `SessionLocator` | platform | `newest(project, claude_home) -> Option<SessionFiles>` | directory scan of `~/.claude/projects/<slug>/` per the T5 spike | fixed list |
| `ChangeFeed` | platform | stream of changed paths under watched roots | `notify` watcher plus a 1 s poll fallback | channel the test pushes into |
| `PlanStore` | storage | `present()`, `list()`, `read(name) -> Doc { bytes, hash }`, `compare_and_write(name, bytes, base_hash)`, `read_marker()`, `write_marker(marker)` | filesystem under the canonical `docs/plan/` with the rules in "Data stores" | in-memory map with injectable concurrent writes |
| `Clock` | scheduler | `now_ms()`, `today_local() -> DdMmYyyy` | system clock, local time zone | settable |
| `Ticker` | scheduler | periodic tick for active-window expiry and nonce expiry | tokio interval | manual tick |
| `Entropy` | platform | `fill(&mut [u8])` for tokens, launch code and nonces | OS RNG | deterministic bytes |
| `AuditLog` | platform | `record(AuditLine)` where `AuditLine` holds name and short hashes only | `tracing` to stderr | captures lines so tests can assert no content |
| `BrowserOpener` | platform | `open(url)` | OS default browser | records the call |
| `Transport` (client) | platform | connect, receive message, close | `web_sys::WebSocket` | scripted message list |
| `Renderer` (client) | platform | `init(canvas) -> Result<_, Unavailable>`, `frame(view)` | wgpu WebGPU | no-op renderer that records frames |

## Data stores and transaction boundaries

There is no database (out of scope). Three kinds of state:

1. **In-memory snapshot.** One state actor task owns `Snapshot` (agents, tasks, plan presence, gate state, last 50 edits). All mutations go through it as messages; it applies the event with the pure `Snapshot::apply`, bumps `seq` and broadcasts in the same step, so a new socket always gets a snapshot consistent with the next delta. On start the server replays at most the last 8 MiB of the transcript, then follows it.
2. **Plan documents (owner's repo files).** Transaction boundary is one file. A write is: resolve the name against the allow-list, refuse symlinks (directory and file, via `symlink_metadata`) and files with more than one hard link, check the canonical `docs/plan/` is inside the canonical project root, take the store mutex, re-read and hash the current bytes, compare with `base_hash`, write a temp file opened with create-new in the same directory, `sync_all`, rename over the target, sync the directory, release the mutex, write the audit line `plan-write <name> <old8>-><new8>`. The mutex only serialises the monitor's own writes. An agent's Edit tool can still land between the re-read and the rename; that window is microseconds and is stated as residual risk.
3. **Approval (tick, then hash, then marker; owner decision D-6).** Transaction boundary is the approve call, under the gate mutex and the store mutex:
   1. Validate the nonce (live, unused, not expired) and require the request hash to equal the nonce's approved hash.
   2. Re-read `plan.md`. Its hash must equal the nonce's source hash; otherwise 409 `plan_changed` (AC-20).
   3. Recompute `tick_plan_approved(current)` in monitor-core. Because it is deterministic, its hash equals the approved hash; the server checks this anyway and refuses on mismatch.
   4. If the tick changed the bytes, write the ticked plan.md through `PlanStore::compare_and_write` with base equal to the source hash (temp file, `sync_all`, rename, directory sync), and audit `plan-write plan.md <old8>-><new8> approval-tick`. If the line was already ticked, the bytes are unchanged and nothing is written.
   5. Refuse if `APPROVED` is a symlink. Write `"<dd/mm/yyyy>\n<hash of the bytes just written>\n"` by temp file and rename. This is the same format the `plan-approval` skill writes with `printf '%s\n%s\n'`.
   6. Consume the nonce (on success or failure, so a failure needs a fresh dialog), audit `gate-approve <hash8> <date>`, then recompute gate state from disk.

   Crash ordering: plan.md is written before the marker, never the reverse. A crash after step 4 and before step 5 leaves the ticked plan.md and either no marker or the previous marker, whose line 2 cannot equal the ticked hash. `derive_gate` then gives Plan changed in both cases (previous marker, or a ticked line with no marker; D-8 option b), and never Approved. Writing the marker first was rejected: Armature's `plan-gate.sh` checks only that `APPROVED` exists, so a crash would unblock agents for a plan that was never written as approved.

   This tick is the only server-side write to `plan.md` outside the editor.

The transcript and `~/.claude` are read-only. Nothing is written outside `docs/plan/`. No content is ever written to disk or logs by the server.

## Events

More than one domain is involved, so the server uses internal domain events between services (plain enum messages to the state actor) and the wire events above to the client.

| Event | Raised by | Consumed by |
|---|---|---|
| `ActivityObserved { agent, spawn, ts }` | ingest (transcript, hook) | Session activity |
| `EditLanded(Edit)` | ingest | Session activity |
| `Tick(now)` | `Ticker` | Session activity (expiry), Plan gate (nonce expiry) |
| `PlanFilesChanged(paths)` | `ChangeFeed` | Plan progress (re-parse), Plan gate (recompute), presence |
| `DocSaved { name, hash }` | doc service | Plan gate (recompute when `plan.md`) |
| `MarkerWritten` | gate service | Plan gate (recompute) |

The gate state is always derived from disk (`plan.md` hash against marker line 2), never from an event payload, so no transcript line or hook can set it.

## Lifecycles modelled as enums (in `monitor-core`, each with a tested transition function)

- **Agent activity**: `Asleep`, `Working`, `Reviewing`. Inputs `Activity(ts)` and `Tick(now)`. A tick never wakes an agent; silence longer than the active window always ends in `Asleep` (AC-4). Reviewer roles show `Reviewing`, others `Working`.
- **Activity kind** (SC, AC-102): `Idle`, `Thinking`, `Reading`, `Searching`, `Running`, `Editing`, `Delegating`, `Error`, `Waiting`, held per awake agent beside the lifecycle above, never instead of it. A pure `derive_kind(prev, observation, now)` in `monitor-core` applies the priority in AC-102 and the 1.5 s and 4 s holds in AC-107; `Asleep` from the lifecycle always wins (AC-109). The detail string (AC-103) is built in `monitor-core/src/ingest` from the raw tool input: the redactor runs on the raw text first, then the cap, then the denied-path check for Read paths. `AgentState` gains `kind` and an optional `detail`, held in a type that can only be built from redacted, capped text and does not print its content in `Debug`; `ActivityObserved` gains the same two fields and `tool: Option<ToolLink>`, the id of the tool use this record starts or finishes. Ingest must set `tool` for every tool use and tool result, cleaned and capped, so that a tool's kind ends only on its own result or a newer signal. The transcript and the hook map through the same function, so both sources give the same kind and the same redaction.
- **Gate state**: `Hidden`, `ReviewAndApprove`, `Approved { date }`, `PlanChanged`, derived by `derive_gate(plan_hash: Option<Hash>, approval_ticked: bool, marker: Option<&[u8]>)`. No `plan.md` gives `Hidden`; line 2 equal to the plan hash gives `Approved`; no marker, or a marker that does not parse, gives `PlanChanged` when the approval line is ticked and `ReviewAndApprove` when it is not; any other marker gives `PlanChanged`. A ticked line never yields `Approved` without a matching marker (D-8, option b).
- **Approval nonce**: `Issued { source_hash, approved_hash, expires_at }` to `Consumed`, `Expired` or `Superseded` (a new dialog supersedes an older nonce; one outstanding at a time). TTL 10 minutes.
- **Approval tick** (pure, no lifecycle): `tick_plan_approved(bytes) -> Result<Ticked { bytes, changed }, TickError>`. It finds the approval line inside `## Planning gate checklist`: `- [ ] Plan approved` becomes `- [x] Plan approved`, and every other byte, including line endings, is kept. An already ticked line (`[x]` or `[X]`) returns the bytes unchanged with `changed = false`. It refuses with `Missing` when there is no approval line, `Duplicated` when there is more than one (ticked or not), and `NotUtf8` for invalid text.
- **Approval transaction**: `Validated` to `PlanTicked` (or `PlanUnchanged`) to `MarkerWritten` to `Done`, with `Failed(reason)` reachable from any step before `MarkerWritten`. The transition function takes the store results, so a crash or IO failure can be injected at every step. Invariant: the derived gate is Approved only after `MarkerWritten`.
- **Editor**: `Clean`, `Dirty`, `Reviewed` (diff shown, Save enabled), `Saving`, `Conflict` (Save disabled until Reload from disk). No transition discards the owner's text except Reload.
- **Connection**: `Connecting { attempt }`, `Live`, `Reconnecting { attempt, last_data_ms }`. Back-off doubles from 500 ms to a 10 s cap with jitter. Writes are enabled only in `Live`. No transition emits a write; pending writes are dropped on disconnect and need a new click (AC-42).

## Plan gate approval: "human click only"

What the server enforces:

- The approve endpoint accepts only a live one-time nonce, issued by `POST /api/gate/dialog`, which the client calls when the dialog opens. The nonce is bound to the source hash and to the approved hash, the hash of the ticked bytes returned for display. It expires after 10 minutes, is single use, and a newer dialog supersedes it.
- "Hash of what the owner saw" still holds with the tick (D-6). The dialog shows the ticked plan, which is exactly the bytes that will be written and hashed, and names the one line the approval ticks. Because the tick is a deterministic pure function, the server can recompute it on confirm and check that it gives the same hash.
- The request must carry the hash shown in the dialog. The server re-reads `plan.md` and refuses if its bytes changed from the source hash since the dialog loaded (AC-20).
- The browser token, `Origin`, `Host`, JSON content type and `Sec-Fetch-Site: same-origin` are all required.
- The hook path and transcript ingest have no handle to the gate service. This is enforced by construction: the ingest state type does not contain the gate or doc services, so no hook payload or transcript line can reach an approval. A test feeds approve-shaped content through both and asserts no marker appears.
- The client sends the approve request only from the Approve plan button's click handler, only when `event.isTrusted` is true, and never from reconnect, Esc, Cancel or dialog open (AC-19, AC-42).
- The hash is computed in Rust (`sha1` of `"blob <len>\0" + bytes`), never by shelling out to git.

What is defended: other web pages in any browser (CSRF), DNS rebinding, other OS users on the machine (they cannot read the in-memory token, and with D-4 the launch code they might see in a process list is already burned), accidental agent paths (hooks, transcript content), stale approvals of bytes the owner did not see, and the client's own reconnect logic.

What is not defended, and accepted by the owner (D-1): a process running as the owner's own user. An agent with shell access can start its own copy of the monitor, read the token it prints, and curl the approve endpoint, or simply run the same `printf` the `plan-approval` skill runs. The monitor adds no capability that same-user shell access does not already have. The controls against that are Claude Code's permission rules on Bash and the `ask` rule on `docs/plan/APPROVED`, not this server. Also not defended: the microsecond window between the final hash check and the rename. Note too that Armature's `plan-gate.sh` checks only that `APPROVED` exists, so "Plan changed: re-approve" in the monitor is information for the owner; agents are not blocked by it until the marker is removed.

Note on `--open`: the launch URL is passed to the OS opener as a command-line argument, and the browser it starts may keep it in its own arguments, so the code can show in the process list before it has been redeemed. Another OS user who reads it and redeems it first gets the browser token; the owner's page is then refused and the terminal prints the "already used" hint, so restart. Starting without `--open` keeps the URL off any command line until the owner opens it.

## How to run it

- Optional hook: run the monitor with `ARMATURE_MONITOR_HOOK_TOKEN` (32 or more characters from `A-Za-z0-9._~-`) and give Claude Code the same variable plus `ARMATURE_MONITOR_URL=http://127.0.0.1:<port>`; see `snippets/armature-monitor-hook.sh` and `README.md`.
- Boot: `bash scripts/build.sh && ./target/release/armature-monitor --project <dir> --open` (flags: `--project`, `--port`, `--open`, `--claude-home` for tests and replays, `--active-window` default 30 s).
- One flow end to end (S1): `scripts/replay.sh` writes the fake-content fixture transcript (built in T5, with a planted fake secret generated at run time) into a temp Claude home at human speed; the server tails it; the browser page shows the Developer agent as working with its role line, then the edit to `src/parser.rs` appears without reload with the planted secret shown as `[REDACTED]`; after the active window the Developer shows asleep.
- Where the proof lands: `docs/proof/s1-walking-skeleton.png` (headless Chrome screenshot of the real app), `docs/proof/s1-dom.txt` (dumped DOM, grepped for the planted secret) and the `cargo nextest run --workspace` summary including `monitor-server` test `e2e`. Later slices write `docs/proof/s<n>-*.png` in the same way.

## Slices in build order

S1 is the walking skeleton. The owner approves S1 before S2 starts. Every criterion checked at the end of a slice is listed against a task in that slice. Task ids follow build order, with two exceptions. T1 to T3 keep their original ids. T45 and T46 were added after the owner's decisions, so their ids are out of order: they sit in their slice in the row order shown, which is also the build order.

Plan table note: `check-owners.sh` reads AC ids from the third table column, so the plain task name goes in a `Name` column after `AC ids`. The lane parser finds columns by header name and falls back to the id when there is no `Name` column. Slice cells are written as `S1 Walking skeleton` (id, then plain name).

### S1 Walking skeleton
Server tails a fixture transcript and shows agents and one edit in a plain page over a guarded WebSocket, end to end, with a real screenshot. Closes the redactor gaps first, because this is the first slice that sends content to the browser.

### S2 Tasks and the live code panel
Task lane from `plan.md` and `progress.md`, live update on file change, code panel with tabs, activity chip, diff gutter signs and syntax colour.

### S3 Plan gate and editor
Gate states, approval dialog with nonce and hash binding, marker writing, plan document editor with optimistic concurrency.

### S4 Crab scene and WebGPU
Cel-shaded crabs with personas, bench and stage, hop and beam, reduced motion, "WebGPU required" fallback, DOM mirror and live region.

### S5 Responsive, accessibility and degraded states
Breakpoints, keyboard and screen reader, contrast script, axe check, no-plan state, reconnect.

### S6 Polish and integration
Hook ingest and snippet, README, SBOM and audit, VERIFY against a real session.

### S7 Claude Code plugin
Package the built monitor as a Claude Code plugin installed from this repo's marketplace: a SessionStart hook downloads a pinned, hash-checked Apple Silicon binary on first use and starts (or reuses) one monitor per project, which opens its own browser tab; a SessionEnd hook stops it; `/armature-monitor:open` makes the running monitor open a fresh tab. A tag push builds and publishes the binary. Design in "Plugin addendum (S7)" below. Added 17/12/2026; nothing above is renumbered.

### SC Crab activity
Added 29/12/2026 at the owner's request, after S6. Working crabs get a looping idle animation, and each crab acts out what its agent is doing (direction A in `mockups/crab-activity.html`). New in the domain: the activity kind and its redacted detail (see Lifecycles). New across the browser boundary: the kind, and for reading, searching and running a redacted, capped detail string (owner decision D-17). No new route, port, store or dependency. Tasks T85 to T91 in `plan.md`.

## Slices and tasks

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
| T22 | S3 Plan gate and editor | AC-14, AC-15, AC-16, AC-17 | Gate domain: blob hash, marker, derive_gate, nonce lifecycle | crates/monitor-core/src/gate/{hash,marker,state,nonce}.rs | 300 | hash equals known git vectors (empty blob `e69de29...`) and is 40 lowercase hex; `parse(format(m)) == m`; derive_gate is total on any marker bytes and agrees with a reference model over random sequences of plan edits, approvals and marker deletions; Approved only when line 2 equals the current hash; nonce transitions stay legal and a nonce is consumed at most once | planned |
| T46 | S3 Plan gate and editor | AC-18, AC-20 | Approval tick and approval transaction model | crates/monitor-core/src/gate/{tick,approval}.rs | 300 | tick is total and never panics on any bytes; idempotent (`tick(tick(x)) == tick(x)`); when changed, output differs from input in exactly one byte (the space in `[ ]`) and has the same length; every byte outside the approval line is identical, including CRLF; `Missing` exactly when there is no approval line and `Duplicated` exactly when there are two or more; transaction transitions stay legal; with a crash injected at every step against a model store, the derived gate is never Approved unless `MarkerWritten` was reached, and a crash after `PlanTicked` gives Plan changed (previous marker) or Review and approve (none) | planned (added for D-6; built after T22) |
| T23 | S3 Plan gate and editor | AC-22, AC-24 | Plan store adapter: safe paths, atomic compare-and-write, marker write | crates/monitor-server/src/adapters/plan_store.rs | 380 | allow-list predicate accepts exactly the five names on generated strings; compare-and-write succeeds if and only if base hash equals current hash (model test with injected concurrent writes) | planned |
| T24 | S3 Plan gate and editor | AC-22, AC-24, AC-25 | Docs API | crates/monitor-server/src/http/docs.rs, app/docs.rs | 250 | n/a: validation and mapping only; name rules reuse T23; documents are returned as exact bytes, with no redaction (D-2) | planned |
| T25 | S3 Plan gate and editor | AC-19, AC-20, AC-25 | Approve API: nonce, tick write, marker write, audit | crates/monitor-server/src/http/gate.rs, app/gate.rs | 380 | approval succeeds only with a live nonce whose approved hash equals the request hash and whose source hash equals the current plan.md hash; the marker's line 2 equals the hash of the bytes written; never panics on arbitrary JSON bodies; approve-shaped transcript or hook content never writes plan.md or the marker; orchestration follows the T46 transaction function step by step | planned |
| T26 | S3 Plan gate and editor | AC-14, AC-15, AC-16, AC-17, AC-18, AC-19, AC-20, AC-21 | Gate control and approval dialog (initial focus on Cancel, D-5; shows the ticked plan and names the ticked line, D-6) | crates/monitor-core/src/gate/label.rs, crates/monitor-client/src/gate.rs | 350 | label is never empty; a button exists only in ReviewAndApprove and PlanChanged | planned |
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
| T70 | S7 Claude Code plugin | AC-52, AC-53, AC-55, AC-56, AC-57 | Spike: Claude Code plugin and hook mechanics | docs/dev/plugin-mechanics.md | 120 | n/a: spike; records mechanics, field names and a yes or no per question, never session content | proposed |
| T71 | S7 Claude Code plugin | AC-55, AC-56, AC-60 | Control protocol and hook input parsers | crates/monitor-core/src/plugin/{mod,control,hook_input}.rs | 320 | `parse(format(r)) == r` for every request; `parse` never panics on arbitrary bytes and refuses input over 256 bytes; a session id is accepted if and only if it matches `[A-Za-z0-9-]{1,64}`; the hook input parser never panics, refuses input over 64 KiB, never returns `transcript_path`, and returns a project only when it is an absolute path with no NUL | proposed |
| T72 | S7 Claude Code plugin | AC-54, AC-55 | Instance lifecycle and instance key | crates/monitor-core/src/plugin/{instance,key}.rs | 300 | transitions stay legal; `Stopped` is terminal; never `Stopped` while a session is attached unless the idle limit passed (D-14); `Attach` in `Draining` returns to `Attached`; `Detach` of an unknown id changes nothing; `Attach` is idempotent; the attached set never exceeds 64; the key is total, deterministic and 24 lowercase hex, and the full 40-hex key is what `attach` checks | proposed |
| T73 | S7 Claude Code plugin | AC-56, AC-57 | Launch code reissue with one live code | crates/monitor-server/src/app/launch.rs | 250 | at most one live code at any time; a superseded code never redeems; any code redeems at most once; an expired code never redeems (fake clock); the browser token is unchanged by a reissue; existing launch tests pass unchanged (classic CLI: one code, no expiry) | proposed |
| T74 | S7 Claude Code plugin | AC-55, AC-56, AC-60 | Instance registry port, run directory and control socket adapter, control service | crates/monitor-server/src/{ports.rs,adapters/instance.rs,app/control.rs} | 380 | for generated requests against a recording opener, no reply ever contains the launch code or the browser token; only the four verbs reach the service; `open` is rate limited to one per second. Adapter: n/a, example tests (symlinked, foreign-owned or group-writable run directory refused; foreign peer uid refused; socket path over 103 bytes refused; stale socket replaced only while holding the lock) | proposed |
| T75 | S7 Claude Code plugin | AC-53, AC-54, AC-55 | Managed mode: subcommands, detached start, quiet output, lifecycle shutdown | crates/monitor-server/src/{cli.rs,main.rs,app/managed.rs,app/boot.rs} | 380 | CLI parse never panics and every subcommand round trips; managed mode writes nothing to stdout (test); the detached child has a cleared environment (HOME, PATH, TMPDIR, TZ only), its own process group and null stdin and stdout; on `Stopped` the socket file is removed and the lock released | proposed |
| T76 | S7 Claude Code plugin | AC-53 | Follow the session the hook named (D-15) | crates/monitor-server/src/adapters/session.rs | 180 | for any directory listing, pinned discovery follows only `<id>.jsonl` and never an older file, and waits while it is absent; unpinned discovery is unchanged (existing tests pass) | proposed |
| T77 | S7 Claude Code plugin | AC-58 | Bootstrap scripts and the release pin | plugin/scripts/{bootstrap,session-start,session-end,open}.sh, plugin/release.lock | 220 | n/a: shell; the release.lock line format and the refusal paths are tested in T78 | proposed |
| T78 | S7 Claude Code plugin | AC-57, AC-58 | Bootstrap tests against a local fixture server | crates/monitor-server/tests/plugin_bootstrap.rs | 380 | any single flipped byte in the served binary is refused (proptest over byte position); on every failure path nothing is left at the install path and stdout is empty | proposed |
| T79 | S7 Claude Code plugin | AC-52 | Marketplace, plugin manifest, hooks and open command | .claude-plugin/marketplace.json, plugin/.claude-plugin/plugin.json, plugin/hooks/hooks.json, plugin/commands/open.md, crates/monitor-server/tests/plugin_manifest.rs | 200 | n/a: configuration; the test checks JSON shape, that each hook command names an executable script in `plugin/scripts`, and that the plugin.json version equals the release.lock version | proposed |
| T80 | S7 Claude Code plugin | AC-53, AC-54, AC-55, AC-56, AC-57, AC-60 | End-to-end plugin flow with fakes | crates/monitor-server/tests/plugin_e2e.rs, docs/proof/s7-plugin-e2e.txt | 380 | n/a: integration test; asserts on the code a fake `open` received | proposed |
| T81 | S7 Claude Code plugin | AC-59 | OWNER APPROVAL REQUIRED: release workflow | .github/workflows/release.yml | 140 | n/a: configuration | proposed |
| T82 | S7 Claude Code plugin | AC-58, AC-59 | OWNER APPROVAL REQUIRED: CI pin cross-check and dependency records | .github/workflows/ci.yml, scripts/check-release-pin.sh, docs/plan/dependencies.md | 150 | n/a: configuration and records | proposed |
| T83 | S7 Claude Code plugin | AC-58, AC-59 | First release and pin (owner pushes the tag) | plugin/release.lock, plugin/.claude-plugin/plugin.json | 10 | n/a: two values copied from the published release | proposed |
| T84 | S7 Claude Code plugin | AC-52, AC-53, AC-54, AC-55, AC-56, AC-57, AC-58, AC-61 | VERIFY: install on a clean Mac, README | README.md, docs/proof/s7-clean-mac.png, docs/proof/s7-verify.txt | 150 | n/a: documentation and evidence | proposed |

## Deferred acceptance criteria

None. Every AC from AC-1 to AC-42 is owned by a task above. The proposed S7 criteria AC-52 to AC-61 are each owned by an S7 task (AC-61 by T84).

## Plugin addendum (S7)

Source: the "Plugin addendum" in `docs/plan/intent.md` (17/12/2026) and the owner's interview answers relayed by the caller. Read with the existing code: `cli.rs` (hand-parsed `--project`, `--port`, `--open`, `--claude-home`, `--active-window`), `app/launch.rs` (one browser token and one single-use launch code per process, no expiry), `app/boot.rs` (`announce` prints `armature-monitor: open <url>` to stdout and calls the `BrowserOpener` only with `--open`), `adapters/opener.rs` (`open <url>` on macOS), `adapters/session.rs` (follows the newest `<slug>/*.jsonl` found at start until restart). There is no instance, lock or pid handling today. Nothing above this section changes.

### Proposed acceptance criteria (to be copied into `plan.md` at the plan step)

- AC-52: The repo is a Claude Code marketplace: in a session, `/plugin marketplace add <owner>/armature-monitor` then `/plugin install armature-monitor@armature-monitor` installs the plugin (checked by a manifest test, and on a clean Mac in T84).
- AC-53: On session start in a project, the plugin starts one monitor for that project, following the session that started it, and the monitor asks the OS to open its launch URL exactly once. The hook writes nothing to stdout (checked by test with a fake `open`).
- AC-54: A session start in a project whose monitor is already running starts no second process and opens no tab (D-10) (checked by test).
- AC-55: When the last attached session ends, the monitor exits within the grace period plus 5 s, leaves no socket behind and holds no lock (an empty `<key>.lock` file may remain in the private run directory); an end followed by a start inside the grace period (for example `/clear`) keeps it running (checked by test).
- AC-56: `/armature-monitor:open` makes the running monitor open a new tab with a new single-use launch code, and the previous unredeemed code stops working; with no monitor running it says so in one line and starts nothing (checked by test).
- AC-57: The launch code never appears in any hook or command stdout or stderr, in the monitor log, or in any file the plugin writes (checked by a test that takes the code a fake `open` received and searches every captured output for it).
- AC-58: The first start downloads the binary named in `plugin/release.lock`, checks its SHA-256 against the hash in that file, and on a mismatch installs nothing, starts nothing and prints one refusal line; a cached binary is hashed again before every start (checked by test with a local fixture server).
- AC-59: Pushing a `v*` tag builds the `aarch64-apple-darwin` binary in CI with the locked toolchain and publishes it with its `.sha256` file to the GitHub release; no secret is stored in the repo, and only the publish job can write (checked by reading the workflow and one real run).
- AC-60: The control socket lives in a run directory owned by the owner with mode 0700, refuses peers with another uid, accepts only `attach`, `detach`, `open` and `ping`, and no reply carries the launch code or the browser token (checked by test).
- AC-61: On a clean Apple Silicon Mac with no Rust installed, the owner installs the plugin in a session, starts a new session, and the monitor page opens by itself; after the session ends, no `armature-monitor` process is left (checked by the owner, screenshot and `ps` output in `docs/proof/`).

### Plugin layout and the Claude Code mechanics it relies on

```
.claude-plugin/marketplace.json      marketplace "armature-monitor", one plugin, source "./plugin"
plugin/.claude-plugin/plugin.json    name "armature-monitor", version (equals release.lock), description
plugin/hooks/hooks.json              SessionStart -> scripts/session-start.sh, SessionEnd -> scripts/session-end.sh
plugin/commands/open.md              /armature-monitor:open -> scripts/open.sh
plugin/scripts/bootstrap.sh          platform check, cache, download, SHA-256 check, atomic install, exec
plugin/scripts/session-start.sh      bootstrap, then exec `armature-monitor hook session-start` (stdin passed through)
plugin/scripts/session-end.sh        if a verified binary is cached: exec `armature-monitor hook session-end`; never downloads
plugin/scripts/open.sh               if a verified binary is cached: exec `armature-monitor open`; never downloads
plugin/release.lock                  version=, sha256=, url= (three lines, strict format)
```

The plugin sits in `plugin/` so installing it copies only these files, not the crates. Mechanics relied on, each confirmed or refuted by the T70 spike before any task that needs it (they are believed to exist from Claude Code's plugin documentation, but not checked in this repo):

| Mechanic | Used for | Status |
|---|---|---|
| `.claude-plugin/marketplace.json` at a git repo root, with a relative `source` for a plugin in a subdirectory; `/plugin marketplace add owner/repo`; `/plugin install name@marketplace` | install (AC-52) | believed, confirm in T70 |
| `.claude-plugin/plugin.json` manifest; `hooks/hooks.json` and `commands/*.md` found by default location | layout | believed, confirm in T70 |
| `${CLAUDE_PLUGIN_ROOT}` expanded in hook commands | finding the scripts | believed, confirm in T70 |
| `${CLAUDE_PLUGIN_ROOT}` usable from a plugin command (the `!` pre-run line or `allowed-tools`) | `/armature-monitor:open` | NOT sure; T70 decides between the `!` line and asking Claude to run the script with Bash. Either way the script prints no code |
| SessionStart and SessionEnd hooks receive JSON on stdin with `session_id`, `cwd`, `source` (startup, resume, clear, compact) and `reason` | attach and detach by session | believed, confirm field names in T70 |
| `CLAUDE_PROJECT_DIR` set in the hook environment | project path | believed, confirm in T70; fallback is the `cwd` field |
| SessionStart hook stdout is added to Claude's context | why the hook prints nothing | believed; designed for regardless (stdout always empty) |
| A per-hook `timeout` in hooks.json | first-start download | believed, confirm in T70 |
| A detached child with its own process group and null stdio outlives the hook and is not killed when the hook returns | the monitor keeps running | NOT sure; T70 checks it on the owner's Mac |
| The transcript file stem equals the hook's `session_id` | D-15 | likely (`docs/dev/transcript-shape.md` names files `<session-id>.jsonl`), confirm in T70 |
| `CLAUDE_PLUGIN_DATA` (a persistent per-plugin data directory) | not used | not relied on: the cache is `~/Library/Caches/armature-monitor/` |

### Finding and reusing the monitor per project

- **Instance key.** `key(canonical project path)` in `monitor-core`: SHA-1 (the `sha1` crate already in use) of the canonical path bytes, shown as 24 lowercase hex for the socket name, with the full 40 hex sent in `attach` and `ping` so a short-key collision is told apart. An identifier, not a security control.
- **Run directory.** `$TMPDIR/armature-monitor/`. On macOS `$TMPDIR` is a per-user directory under `/var/folders`. The monitor creates the run directory with mode 0700 and refuses to use it when it is a symlink, is not owned by the current uid, or is group or world writable; the same check runs on `$TMPDIR`. Unix socket paths are limited to 104 bytes on macOS, so the socket path is checked and refused above 103 bytes rather than truncated. `$TMPDIR` unset is a refusal with one line.
- **Single instance.** `<key>.lock` is held with `File::try_lock` (std, stable since Rust 1.89; to confirm against the 1.97.0 toolchain at task time) for the life of the server. The OS drops the lock when the process dies, so a stale `<key>.sock` is detected reliably and is unlinked only by the process that holds the lock, after an `lstat` shows a socket owned by the uid.
- **Control socket.** `<key>.sock`, a Unix stream socket (tokio `net` feature, already enabled). One request line per connection, at most 256 bytes, 2 s read timeout, at most 4 connections at once. Each accepted connection's peer uid is checked with `peer_cred()` and must equal the server's uid.
- **Verbs** (parsed in `monitor-core`):
  - `ping <key40>`: reply `ok`. Used to tell a live monitor from a stale socket.
  - `attach <key40> <session-id>`: add the session; reply `ok`.
  - `detach <key40> <session-id>`: remove it; reply `ok`.
  - `open <key40>`: the server reissues the launch code and calls `BrowserOpener::open` itself; reply `ok` or `err rate` (one per second). The reply never carries the URL, code or token.
- **`hook session-start`** (new subcommand, run by `session-start.sh`): read stdin (64 KiB cap), take `session_id`, project from `CLAUDE_PROJECT_DIR` or the `cwd` field, canonicalise. `ping`: if live, `attach` and exit 0 with no tab (D-10). If not, spawn `armature-monitor serve --managed --project P --session S` detached (`process_group(0)`, `env_clear` plus HOME, PATH, TMPDIR, TZ, stdin, stdout and stderr null), then poll `ping` for up to 5 s and `attach`. If two sessions start at once, both may spawn; the loser's `try_lock` fails and it exits quietly, and both hooks attach to the winner. Only the process that wins the lock opens a tab. Always exits 0 with empty stdout: a monitor failure never blocks a session.
- **Log.** The monitor, not the hook, opens `<key>.log` (0600) after it takes the project's lock, so a process that loses the start race never touches it. The previous run's log is kept as `<key>.prev.log` instead of being emptied at start, and the same move is made when the next line would take the file past 64 KiB. Each record is one line of at most 1 KiB of text with its local date and time: start, stop, errors after the lock, the operator stream (audit lines included) and the source location of a panic. A link, special file or another user's file at either name is left alone and the monitor runs without a log.
- **`hook session-end`**: read `session_id`, `detach`, exit 0. Never spawns.
- **`open`**: `open <key40>`; prints `Opened a new armature-monitor tab.` or `No armature-monitor is running for this project. Start a new session to start one.` Never spawns.
- **Lifecycle** (`monitor-core`, enum with a tested transition function): `Attached { sessions }`, `Draining { since }`, `Stopped`. Inputs `Attach(id)`, `Detach(id)`, `Activity(now)` (transcript growth or an open page), `Tick(now)`. `Detach` of the last session enters `Draining`; `Attach` within the grace (10 s) returns to `Attached`, which covers `/clear` (SessionEnd `clear` then SessionStart `clear` with a new id); `Tick` past the grace gives `Stopped`. With D-14 (a), `Tick` also gives `Stopped` when there has been no activity for 30 minutes, so a session that crashed without SessionEnd cannot keep the monitor alive for ever. On `Stopped` the server removes the socket, releases the lock and exits 0.

### Issuing a fresh launch code to a running server (the app change)

- **Where.** `crates/monitor-server/src/app/launch.rs` gains `reissue(&mut dyn Entropy, now) -> Result<String, EntropyError>`, returning the launch URL to the caller inside the process only. The browser token stays the same for the life of the process, so open tabs keep working. There is one live code at a time: a reissue replaces any unredeemed code. In managed mode a code expires 120 s after issue (D-12); the classic CLI keeps today's behaviour (one code, printed, no expiry), so existing tests stand.
- **Who calls it.** Only `app/control.rs`, on the `open` verb and once at managed start. It passes the URL straight to `BrowserOpener::open`. In managed mode `announce` prints nothing to stdout and `--open` is implied.
- **Trust boundary.** Hook or command process to the control socket. The code crosses exactly one boundary: server process to the OS opener (`/usr/bin/open <url>`, so it is in that process's argv for its short life, the same exposure as today's `--open`, already accepted on 10/12/2026). It never travels back over the socket, so it can never reach a hook's stdout, Claude's context, the chat or Claude Code's logs. A same-user process can send `open` and get a new tab opened, but it cannot read the code that way.
- **Session pin (D-15).** At SessionStart the new session's transcript file may not exist yet, and today's discovery would then latch onto the previous session's file until restart. `serve --session <id>` makes discovery follow only `<slug>/<id>.jsonl`, waiting until it appears. This changes which file is followed, not what is shown. `transcript_path` from the hook input is ignored: the path is always rebuilt from the Claude home, the slug and a validated id.

### Download and verify

- **Where the checksum comes from (D-9, suggested a).** `plugin/release.lock` is committed in this repo: `version=0.1.0`, `sha256=<64 lowercase hex>`, `url=https://github.com/<owner>/armature-monitor/releases/download/v0.1.0/armature-monitor-aarch64-apple-darwin`. The hash a user's machine trusts arrives with the plugin itself, from the repo at the installed commit, and not from the release page. The release also publishes `armature-monitor-aarch64-apple-darwin.sha256`, and CI (T82) checks that it and the asset match the committed pin whenever `release.lock` changes. The asset is a bare binary, not an archive, so there is no extraction step to attack.
- **Flow (`bootstrap.sh`, macOS built-ins only: `uname`, `curl`, `shasum`, `stat`, `mkdir`, `mv`, `chmod`).**
  1. `uname -sm` must be `Darwin arm64`; otherwise one stderr line and exit 0 (nothing runs).
  2. Parse `release.lock` with a strict line pattern. `url` must start with `https://github.com/` or be `http://127.0.0.1:<port>/` (the loopback form exists for the T78 fixture server; allowing it adds nothing, because whoever can edit `url` can also edit `sha256`).
  3. The cache is `~/Library/Caches/armature-monitor/<version>/`, created with `umask 077`. Refuse it when it is a symlink or not owned by the uid.
  4. If `armature-monitor` is cached, hash it. A match means exec. A mismatch means delete it and download again once.
  5. `curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 --max-filesize 67108864 --max-time 90 --output "$tmp" "$url" </dev/null` into a `mktemp` file in the cache directory (the https flags are dropped only for the loopback form).
  6. `shasum -a 256 "$tmp"` must equal the pin. On a mismatch, remove the temp file, print `armature-monitor: download refused: SHA-256 does not match release.lock` to stderr and exit 1. Nothing is installed and nothing is started.
  7. `chmod 0755`, then `mv -f` onto the final name (same directory, atomic), then exec with stdin passed through.
- **What an attacker can do.**
  - *Network attacker without a trusted CA certificate:* TLS stops them. If TLS were broken, the hash pin still refuses any changed byte.
  - *Attacker who controls the release page or the asset* (a stolen maintainer session, or a workflow compromised through an action): with D-9 (a) they cannot change what installed plugins accept, and CI flags a release that differs from the pin. With D-9 (b) they could replace the binary and its `.sha256` together and every new install would run it. That is the main reason (a) is suggested.
  - *Attacker who controls the repo's default branch:* they control `release.lock` and the hook scripts, so they run code at every session start of every install that updates. No hash scheme defends this. The defences are owner-only push, branch protection on `main` and tag protection on `v*` (the owner turns these on before the first release, Q9) and no auto-update (out of scope by intent). The plugin is only as trusted as the repo.
  - *Same-user process:* it can replace the cached binary between hash and exec, or edit the installed plugin files. This is the same accepted residual as D-1, since a same-user process can already run anything.
- **Not covered.** No code signing or notarisation: `curl` downloads get no quarantine attribute, and arm64 binaries from the Rust toolchain carry an ad-hoc signature. Both are confirmed on a clean Mac in T84. If Gatekeeper still blocks the binary, T84 stops and asks the owner (Q13), and there is never a silent `xattr` workaround.
- **New dependencies: none.** Crates: tokio `net` (UnixListener, `peer_cred`), std `File::try_lock` and `CommandExt::process_group`, and the existing `serde_json` and `sha1`. System tools on macOS: curl, shasum, uname, open. Runner tools: `gh` (preinstalled on GitHub-hosted runners, to confirm in T81). Each use is recorded in `dependencies.md` by T82.

### Release workflow (T81, OWNER APPROVAL REQUIRED, `.github/`)

`.github/workflows/release.yml`, run on `push` of tags `v*` only (never on `pull_request`):
- Job `build` on a GitHub-hosted Apple Silicon macOS runner (label to confirm at task time) has `permissions: contents: read`. It uses the same SHA-pinned `actions/checkout` (with `persist-credentials: false`) and `dtolnay/rust-toolchain` as `ci.yml`, with toolchain `1.97.0` and target `aarch64-apple-darwin`. It checks that the tag equals `v` plus the `monitor-server` package version and the `release.lock` version, runs `bash scripts/dist-hash.sh check`, `cargo nextest run --locked --workspace`, then `cargo build --locked --release -p monitor-server --target aarch64-apple-darwin` with `--remap-path-prefix`, writes `shasum -a 256` output to the `.sha256` file, and uploads both as a run artifact.
- Job `publish` (needs `build`, `ubuntu-26.04`) is the only job with `permissions: contents: write`. It downloads the artifact, checks the hash again, and runs `gh release create "$TAG" --verify-tag` with the two files, using the automatic `GITHUB_TOKEN`. No repository secret, no personal token and no signing key is used or stored.
- The workflow never commits. The pin is committed by T83 as an ordinary reviewed change.

### Ports (new)

| Port | Kind | Methods (shape) | Real adapter | Fake |
|---|---|---|---|---|
| `InstanceRegistry` | platform | `claim(key) -> Result<Claim, Busy>`, `bind(&Claim) -> Listener`, `connect(key) -> Option<Conn>` | run directory checks, `File::try_lock`, tokio `UnixListener` and `UnixStream` with `peer_cred` | in-memory map of keys to channels, with a settable peer uid |
| `Spawner` | platform | `spawn_detached(args)` | `std::process::Command` with `process_group(0)`, `env_clear`, null stdio | records the arguments |
| `BrowserOpener` (existing) | platform | `open(url)` | unchanged | unchanged; T80 also puts a fake `open` executable on PATH |
| `Clock`, `Ticker` (existing) | scheduler | reused for code expiry, the grace period and idle exit | unchanged | unchanged |

### Data stores and transactions (S7)

No database. The cached binary is installed by temp file, hash check and same-directory rename: the transaction boundary is one file, and it is never visible under its final name unless it was verified. The lock file is advisory. The socket is ephemeral. The lifecycle state lives in memory in one task, which is the single writer. Nothing new is written in the project.

### Events (S7)

`SessionAttached(id)`, `SessionDetached(id)` (control service to lifecycle), `OpenRequested` (control service to launch), and `Activity` (state actor to lifecycle, on transcript growth or a connected socket). The lifecycle's `Stopped` triggers shutdown. Ingest still holds no handle to any of these, so no transcript line can stop the monitor or open a tab.

### How to run it (S7)

- Boot: in a Claude Code session, `/plugin marketplace add <owner>/armature-monitor` and `/plugin install armature-monitor@armature-monitor`, then start a new session in any project.
- One flow end to end: session start, then the binary is downloaded and verified, the monitor starts and its page opens. Close the tab and run `/armature-monitor:open` to get a new tab. End the session and the process is gone. In tests, `crates/monitor-server/tests/plugin_e2e.rs` drives the same flow with a fixture server, a fake `open` on PATH and a fake Claude home.
- Where the proof lands: `docs/proof/s7-plugin-e2e.txt` (nextest output of `plugin_bootstrap`, `plugin_manifest` and `plugin_e2e`), `docs/proof/s7-clean-mac.png` (screenshot of the page that opened by itself on a clean Mac), `docs/proof/s7-verify.txt` (`ps` output before and after the session ends, and the refusal line from a tampered download).

### VERIFY per task (S7)

- T70: `docs/dev/plugin-mechanics.md` answers every "confirm in T70" row above with yes or no and a source (doc URL and date, or an observed run); any no goes back to the owner before T74.
- T71, T72: `cargo nextest run -p monitor-core plugin::` green, with property tests listed in the summary.
- T73: `cargo nextest run -p monitor-server launch` green, with the existing launch tests unchanged.
- T74, T75, T76: `cargo nextest run -p monitor-server` green; clippy clean.
- T77, T78: `cargo nextest run -p monitor-server --test plugin_bootstrap` green, including `a_tampered_download_is_refused_and_nothing_is_installed`.
- T79: `cargo nextest run -p monitor-server --test plugin_manifest` green; `claude plugin validate` output too, if T70 finds that command exists.
- T80: `cargo nextest run -p monitor-server --test plugin_e2e` output saved to `docs/proof/s7-plugin-e2e.txt`, including `the_launch_code_reaches_only_the_opener`.
- T81: no test tag is possible (the workflow accepts only `vMAJOR.MINOR.PATCH` tags equal to the monitor-server package version, 0.1.0), so the first real run is the `v0.1.0` tag pushed by the owner after branch and tag protection are on; evidence is the run link showing the two assets and the publish job as the only writer, and a note that the owner has turned on branch protection for `main` and tag protection for `v*` (Q9, required before T83).
- T82: a CI run on the pin pull request showing the cross-check step passed.
- T83: `release.lock` hash equals the published `.sha256` and the CI log.
- T84: `docs/proof/s7-clean-mac.png` and `docs/proof/s7-verify.txt`. If Gatekeeper blocks the binary, T84 stops and asks the owner (Q13).

### Files in sensitive locations (S7)

- `.github/workflows/release.yml`: new (T81). Owner approval required.
- `.github/workflows/ci.yml`: edited, one new step or job for the pin cross-check (T82). Owner approval required.
- `.claude/`: no change. `CLAUDE.md`: no change. `.mcp.json`: none exists and none is added.
- Also flagged, though not on that list: `.claude-plugin/marketplace.json` (new top-level directory read by Claude Code), and `plugin/hooks/hooks.json` with `plugin/scripts/*.sh`, which run as the owner at every session start once installed. These are as sensitive as hooks in `.claude/settings.json`, so owner review of T77 and T79 is recommended too.
- Outside the repo, done by the owner, not by any task: `/plugin` commands change the owner's Claude Code user settings and plugin cache.

### Second-order effects (S7)

- A second session in the same project reuses a monitor that follows the first session's transcript, so its activity is not shown (the existing "another session" hint is logged). The owner accepted this for now (Q12); switching sessions is out of scope.
- `/clear` starts a new transcript file. The pinned monitor keeps following the old one until the monitor restarts. This is the same limit as today, and it is noted for the owner.
- With the plugin installed, every project gets a monitor at every session start, including projects with no `docs/plan/` (which degrade as AC-39 describes). This is the owner's choice (Q11). A later task could add a per-project opt-out.
- Each release needs a pin commit after it, so a release is two steps: tag, then pin.

## Decisions

Decided in this step (from the caller's required changes, the design doc and the Armature formats). The owner can overturn any of them in the decision page notes.

- Event JSON uses adjacent tagging `{kind, data}` (already in 48af9b6). Wire messages add `seq`.
- The progress parser rejects turn above 4, matching `progress-check.sh`.
- Redaction runs on raw text before JSON serialisation. Callers cap each field before redact, because `redact` collects into `Vec<char>`. The caller reads cap plus a 4 KiB margin, redacts, then truncates the output to the cap, so a secret is never cut in half and left partly visible. Cap is 16 KiB per edit field (from the earlier plan).
- The redactor moves into `monitor-core` (T6), because CLAUDE.md puts logic in the domain crate. The move follows the T3 review, so the reviewed code is what moves.
- Redactor gaps closed in S1 (T6, T7) before any content leaves the server: PEM private key blocks, JWT, Stripe and Slack token shapes, URL userinfo, `Authorization: Basic`, `x-api-key`, next-line YAML values. Fake secrets in tests are built at run time so no literal secret shape is committed (avoids tripping secret scanners).
- Approval marker: exactly `"dd/mm/yyyy\n<git blob sha1 of the ticked plan.md as written>\n"`, written only through the approve action, never by agents, never by shelling out to git. Approval date displayed as dd/mm/yyyy (AC-16), which matches marker line 1.
- One hash function for plan identity and editor concurrency: git blob SHA-1. It is a content identifier matching Armature, not a security control.
- Editable docs are the five-file allow-list (plan, intent, ux, architecture, security); AC-22's "docs/plan/*.md" is read as this list. Never `progress.md`, `learnings.md`, `deferred.md`, `.progress-seen`, `APPROVED` (except through approve), `.claude/**`, `CLAUDE.md`.
- Two tokens: the browser token (WebSocket, docs, gate) and a hook token that can only post to `/hook`. The hook token reaches Claude Code's environment, where agents can read it; it must not unlock writes.
- One crab per agent name, not per spawn. Repeated developer spawns are one Developer crab.
- Active window default 30 s, `--active-window` flag.
- Task state text: `building` shows "building"; `built` and `reviewed` show "in review, turn N"; `done` shows "done"; a plan task with no progress row shows "not started".
- Gate "Plan approved dd/mm/yyyy" is rendered as status text, not a button, so it cannot open the dialog (AC-16).
- Startup replays at most the last 8 MiB of the transcript.
- Pure presentation logic (diff, highlight, layout, labels, announcements, connection and editor machines) sits in `monitor-core`, so its property tests run natively under `cargo nextest`.

Answered by the owner (card clicks, 02/12/2026), all eight:

- D-1 (answered): accept and document the residual risk that a same-user process, including an agent with shell access, can drive the approve endpoint or write the marker itself. Recorded in "Plan gate approval" and in `security.md` as accepted by the owner.
- D-2 (answered): plan documents are shown in the editor and approval dialog as exact bytes, with no fail-closed check and no redacted display. The owner chose this because plan docs are owner- or agent-authored local files in the owner's own repo, and the dialog must show the bytes being approved. The redactor applies to transcript-derived and hook-derived events only. The matching STRIDE row is accepted by the owner.
- D-3 (answered, option b): Designer (beret and brush) and Reader (book) personas, and a generic crab for every other agent, including the main session. T30 widened; T45 added.
- D-4 (answered): a single-use launch code in the printed URL, exchanged once for a token the served page keeps in its `monitor-token` meta tag, never in `sessionStorage` (T10; the code is burned, so a reload needs the new launch URL).
- D-5 (answered): the approval dialog's initial focus is Cancel (T26).
- D-6 (answered, tick then hash, overriding the architect's suggestion): the dialog shows plan.md with the approval line already ticked by the pure `tick_plan_approved`; the nonce binds that ticked hash; on confirm the server checks the source hash, writes the ticked plan.md atomically, then writes the marker with the hash of the written bytes. Crash ordering, refusals and properties are in "Data stores", "Lifecycles" and T46, T25, T28. AC-18's "current plan.md text" is read as the ticked text that will be written, with the ticked line named in the dialog.
- D-7 (answered): stack at 840px and below, as in AC-34 (T36).

- D-8 (answered, option b, owner ruling 02/12/2026, supersedes option a): when the approval line is ticked but there is no marker (interrupted approval, or marker deleted after a plan change), the gate is never Approved and shows "Plan changed: re-approve" (AC-17 as refined). `derive_gate` takes the approval-ticked flag as a third input; AC-15 and AC-17 were refined in `plan.md` and the gate-display tasks (T22, T26, T28) test the state.

- D-17 (answered, owner 29/12/2026): crab activity detail is forwarded for Read file paths, Grep and Glob patterns and the first line of Bash commands, redacted then capped at 80 characters, Read paths also through the denied-path check (AC-103). The assistant recommended against forwarding command text, because commands often carry secrets the pattern redactor does not recognise; the owner chose to forward it. The residual risk is a STRIDE row in `security.md`. `docs/dev/transcript-shape.md` ("never forward `command`") is updated in T86 to match.

Decided by the architect for S7 (17/12/2026), all open to the owner's override:

- The plugin is in `plugin/`, and the marketplace file is at the repo root with `source: "./plugin"`, so installing it does not copy the crates.
- The release asset is a bare binary, not an archive, so there is no extraction step.
- The launch code reaches only the OS opener. It is never returned over the control socket and never printed in managed mode.
- Run directory: `$TMPDIR/armature-monitor/`. Binary cache: `~/Library/Caches/armature-monitor/<version>/`. `CLAUDE_PLUGIN_DATA` is not relied on.
- The cached binary is hashed again before every start.
- Hooks always exit 0, except for a refused download, and never write to stdout.

Answered by the owner for S7 (card clicks, 17/12/2026, relayed by the coordinator):

- D-9 (answered, a): the version and SHA-256 are pinned in `plugin/release.lock`, and CI cross-checks the published release against the pin (T82).
- D-10 (answered, a): a second session in the same project opens no tab and reuses the running monitor quietly. `/armature-monitor:open` gives a tab.
- D-11 (answered, a): attach and detach by session id. The monitor stops 10 s after the last session leaves.
- D-12 (answered, a): the monitor hands the code to the `open` command itself. There is one live code at a time, and it expires 120 s after issue in managed mode.
- D-13 (answered, a): no provenance attestation. The hash pin and the CI cross-check are the controls.
- D-14 (answered, a): a crashed session is covered by idle exit after 30 minutes with no transcript growth and no open page.
- D-15 (answered, a): a started monitor follows the session id from the SessionStart hook (T76).
- D-16 (answered, a): the repo is public, so release downloads need no token.

Further owner answers (17/12/2026):

- Q9: the owner turns on branch protection for `main` and tag protection for `v*` tags. **This is an owner action required before the first release (before T83).** T81's VERIFY records that it is in place.
- Q10: accepted by the owner. A process running as the owner's user can open tabs or stop the monitor through the control socket, for the same reasoning as D-1.
- Q11: every project gets the monitor at every session start, with no opt-out for now. A later task could add a per-project opt-out; none is planned.
- Q12: a second session, or `/clear`, in a project whose monitor is already running keeps showing the first session's transcript. This is acceptable for now; switching sessions is out of scope.
- Q13: signing is decided later. If T84 shows that Gatekeeper blocks the binary, T84 stops and asks the owner. There is no workaround (no `xattr`, no bypass).

## CI and deployment

CI (planned in T4, extended as crates arrive): GitHub Actions on every push and pull request runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, `cargo audit`, an SBOM with `cargo cyclonedx`, and a `wasm32-unknown-unknown` build of the client. All must pass before a pull request is accepted. Browser tests join CI once the T15 spike proves the harness runs headless on the runner; WebGPU screenshots stay local unless the T29 spike shows the runner can render them. Tool availability on the runner is unchecked and is confirmed in those spikes.

Deployment: none. It is a localhost tool, built and run on the owner's machine.

S7 (plugin): CI gains a pin cross-check (T82). When `plugin/release.lock` changes, it downloads the named asset and its `.sha256` from the GitHub release and checks that both equal the pin. It is a read-only GET and needs no secret. Distribution is a GitHub release built by `.github/workflows/release.yml` on a `v*` tag (T81), plus the marketplace in this repo. There is still no server deployment. The release is two steps: push the tag (the owner), then commit the pin (T83).

## Cost estimate

| Item | Figure | Source |
|---|---|---|
| Hosting and runtime | none, local only | design doc: not deployed |
| GitHub Actions minutes | unknown | not checked; depends on repository visibility and account plan |
| Crates and tools (axum, tokio, wgpu, cargo-audit, cargo-cyclonedx and others) | unknown | licences and maintenance checked per dependency at task time, as CLAUDE.md requires |
| S7: macOS runner minutes for each release build | unknown | not checked; macOS runner billing depends on repository visibility and account plan |
| S7: GitHub release asset storage and download bandwidth | unknown | not checked |
| S7: Apple code signing or notarisation | not planned; cost unknown | not checked; needed only if T84 shows Gatekeeper blocks the binary |
| S7: new crates | none | design above uses tokio `net`, std, `serde_json` and `sha1`, all already in Cargo.lock |

## Second-order effects

- The transcript format is unversioned. A Claude Code update can change field names and silently empty the scene; T5 records the shape, and ingest logs a count of unrecognised lines (never their content) so drift shows.
- Approving through the monitor ticks the checklist line in plan.md, then hashes, matching the end state of Armature's `plan-approval` skill (D-6). This write changes plan.md under any open editor session, which then sees a conflict on Save. That is intended.
- Large sessions: the 8 MiB replay cap and 50-edit ring keep memory bounded; older history is not shown (no history database by intent).
- Every new secret shape is a redactor change in the domain crate with a property test, so the redactor stays the single choke point.
