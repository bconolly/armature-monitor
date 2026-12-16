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

# Plugin addendum

Added 17/12/2026 after an owner interview. The sections below extend the intent above; nothing above is changed.

## The user and who else is affected
The owner only. Installed from this GitHub repo as a Claude Code marketplace, from inside a session, with no separate terminal. No other users are planned.

## The problem being solved
Installing and starting the monitor needs cargo, a build and a command line. The owner wants one in-session install that then just works.

## Must-haves
- A session-start hook starts the monitor for the current project and opens a browser tab. A second session in the same project reuses the running monitor.
- A session-end hook stops it, so nothing is left running.
- A `/armature-monitor:open` command opens a fresh tab if the owner closed it. The one-time launch code never appears in the chat or in logs.
- On first start the plugin downloads a prebuilt Apple Silicon binary from a GitHub release, checks its SHA-256 against the published checksum and refuses to run it on a mismatch.
- CI builds and publishes that release. This touches `.github/`, which only the owner can approve.

## Out of scope
Intel Mac, Linux and Windows. A public or multi-user marketplace. Auto-updates. The optional edit hook. Any change to what the monitor shows.

## Platform
A Claude Code plugin and marketplace, with a Rust release binary for macOS on Apple Silicon.

## How success is measured
- On a clean Mac with no Rust installed, the owner installs the plugin in a session, starts a new session, and the monitor page opens by itself.
- When the session ends, the monitor process is gone.
- A tampered download is refused.
- A test shows the one-time launch code never appears in the chat or in logs.
