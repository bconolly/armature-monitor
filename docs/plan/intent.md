# Intent

Source: the owner-approved design `docs/superpowers/specs/2026-12-02-armature-monitor-design.md`, confirmed by the owner in the intent step.

## The user and who else is affected
The owner, a single local user running Claude Code under the Armature harness. No one else uses it. It is a personal BC Guides tool.

## The problem being solved
Following a live Armature session means reading logs and transcripts. The owner wants to watch agents work: who is active, how far each task has got, and the code being written as it changes.

## Must-haves
- Agents shown as cel-shaded crabs in the BC Guides crab style, one distinct persona per agent. Idle crabs sleep greyed on a bench and hop up when working.
- Task and slice progress from `docs/plan/progress.md` and `plan.md`, with plain names and ids secondary.
- Live syntax-coloured code view that types in as edits land, with an activity chip in the active file tab and a beam from the crab to the code panel.
- WebGPU scene as the hero visual, with a DOM code panel.
- Approve the plan gate and edit `docs/plan/*.md` from the browser. The approve control appears only when there is something to approve: hidden, review and approve, approved, plan changed re-approve. Approval is a human click only.
- One command starts the server and opens a browser tab. Rust throughout.
- Degrades to agents and diffs when `docs/plan/` is absent.

## Out of scope
Prompting the session, approving tool-permission prompts, remote or multi-user access, a WebGL fallback, a history database, auth beyond a localhost token.

## Platform
Localhost web app: axum server and a WASM/WebGPU client. Binds 127.0.0.1 only. Not deployed.

## How success is measured
The owner watches a real session end to end. No secret or patient data reaches the browser or disk. No agent is shown active when it is not. The write actions cannot touch anything outside the allowed `docs/plan` documents and cannot clobber an agent's concurrent edit.
