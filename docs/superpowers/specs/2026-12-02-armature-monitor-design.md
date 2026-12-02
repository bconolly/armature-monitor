# Armature Monitor: design

## Intent and why
A browser view that shows a live Claude Code session working under the Armature harness (`bc-guides-factory`): which agents are active, how far each task has got, and the code being written as it changes. It should look striking and use WebGPU. The owner wants to watch agents work, not read logs.

## Goals
- Live agent view: developer, code-reviewer, security-reviewer, judge, designer, architect, reader (plus subagents spawned in the session). Active, idle, and handoffs.
- Task progress from `docs/plan/progress.md` (building, built, reviewed, done; review turn 0-4) and `docs/plan/plan.md` (slices, AC ids), with slice completion.
- Live artefact view: files being edited, shown as a syntax-coloured diff that "types in" as edits land.
- Opens in a browser tab from one command. Rust throughout (server and client).
- WebGPU is the hero visual: agent constellation, task flow lanes, pulse/particle/bloom effects.

## Non-goals
- No prompting the session and no approving tool-permission prompts. (Owner amendment 2026-12-02: the monitor MAY approve the Armature plan gate and edit `docs/plan/*.md`; see "Write actions".)
- No remote or multi-user access. No auth beyond localhost binding.
- No WebGL2 fallback in v1 (page states WebGPU is required).
- No persistence/history database in v1 (in-memory ring buffer, replay from transcript on start).

## Anti-goals (failure even if it works)
- Leaking secrets or patient data to the browser or to disk.
- Pretty but misleading: showing an agent as active when it is not.
- A view that only works for Armature projects (it must degrade to agents + diffs when no `docs/plan/` exists).

## Constraints
- Rust toolchain: cargo 1.93, wasm-pack present, `wasm32-unknown-unknown` target to be confirmed.
- Server binds `127.0.0.1` only. Read-only access to the project and `~/.claude/projects/<slug>/*.jsonl`.
- Redaction (secret patterns, `.env`-style values, the Armature deny-list paths) happens in the server before any event is emitted. PHI patterns: server drops content from files matching the deny-list and flags, rather than forwarding.
- Hook endpoint accepts POSTs from localhost only, with a per-run random token to stop other local pages posting events (CSRF/DNS rebinding: also check the Host header).
- Magentus brand not required (personal BC Guides tool); use the Armature amber/dark look from `docs/brand`.

## Approaches considered
- A. Everything on the GPU incl. GPU text for code (glyphon). Most work; poor selection/accessibility.
- B. WebGPU scene + DOM code panel, both driven by one Rust WASM client. **Chosen by owner.** Crisp selectable code; WebGPU where it shows.
- C. TypeScript WebGPU client. Rejected: not Rust.

Data source (owner chose both): tail transcript JSONL and watch `progress.md`/`plan.md` by default; optionally accept hook events pushed by a template hook, merged and de-duplicated by tool-use id.

## Design
Workspace with three crates:
- `monitor-core` (shared): event model (`AgentState`, `TaskRow`, `Edit`, `Event`), serde, no IO.
- `monitor-server` (axum + tokio): `notify` file watchers; transcript tailer (JSONL incremental, tolerant of partial lines); `progress.md` table parser; redactor; `/ws` WebSocket pushing a snapshot then deltas; `POST /hook` (token + host check); serves the built client; auto-selects the newest session for the given project dir (or `--session`); `--open` launches the browser. Replays recent history on connect.
- `monitor-client` (wasm-bindgen + `wgpu` WebGPU backend + `web-sys`): WebSocket client, state store, WebGPU renderer, DOM code panel and task lane.

Write actions (owner-approved): (1) Approve the plan gate: create `docs/plan/APPROVED`. (2) Edit `docs/plan/*.md` from the browser (plain editor in the code panel). Safeguards: writes only inside the project's `docs/plan/`, canonicalised (no traversal or symlink escape); a path allow-list (never `progress.md` owner-quote rows, `.progress-seen`, `learnings.md`, `.claude/**`, `CLAUDE.md`); per-run random token, `Origin` and `Host` checks on WS and POST; a confirm step in the UI that shows the diff before write; optimistic concurrency (file hash must match what the editor loaded) so it never clobbers the agent's edits; an audit line per write in the server log. The Armature `plan-gate.sh` hook and the `ask` rule on `docs/plan/APPROVED` remain in force for the agent; this is the human path.

Visuals (WebGPU): instanced node sprites for agents on a force-laid-out constellation, glowing edges for handoffs with travelling pulses, additive bloom pass, task lane as animated progress cells, subtle starfield/grid background. DOM: code panel (diff with line-by-line reveal, file tabs), agent/task side labels, status bar. Amber plank highlights the human-approval gate.

Agent activity inference: subagent spawn (Task/Agent tool_use) opens a node active; its tool_result closes it. Idle after timeout. Mapping to Armature agent names from the subagent type.

Testing: unit tests for the parser, tailer (partial lines, rotation), redactor (secret fixtures), event merge/dedupe, and hook auth; a recorded-session fixture replays through the server for a client smoke test; visual check in the in-app browser (WebGPU).

## Left to the builder
Layout algorithm and shader details; exact WS message schema; colour palette within the Armature look; CLI flags beyond `--project`, `--session`, `--port`, `--open`; hook script wording (shipped as an optional snippet, not auto-installed into the template).

## Calls made without the owner (check these)
- Crate location: this folder; workspace name `armature-monitor`.
- Localhost-only plus token, Origin and Host checks (now covering write endpoints too).
- Approval and edits limited to the plan gate and `docs/plan/*.md` (owner chose this scope).
- No history persistence in v1; no WebGL fallback.
- Hook script is shipped as an optional snippet, not a template change in `bc-guides-factory`.
- Builder check done by me reading it as the builder, not by a subagent.
