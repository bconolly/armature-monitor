# Draft slice: Armature parallel items (not approved, not in plan.md)

Status: draft for the owner, 20/12/2026. Not part of `plan.md`, so the current approval marker is untouched.

## Why

Armature (`bconolly/bc-guides-factory`, `template/docs/parallel-items.md`, `template/.claude/hooks/plan-gate.sh`) adds per-item plans. Armature marks the gate change as "planned, not yet active" until the owner applies its task P1-T2. A project with no `docs/plan/items/` folder behaves as before, so this slice is only needed when the owner turns items on for a project the monitor watches.

## Armature facts the slice relies on (read from the hook and guide)

- With `docs/plan/items/` present, the branch `item/<id>` picks `docs/plan/items/<id>/`. `<id>` matches `^[A-Za-z0-9._-]+$`, and `.` and `..` are refused.
- Item folder holds `plan.md`, `APPROVED`, `progress.md`, `deferred.md`.
- Item `APPROVED`: line 1 date, line 2 git blob hash of the item's `plan.md`, line 3 the item id.
- Root `docs/plan/APPROVED` line 2: `git hash-object` of `intent.md`, `architecture.md`, `security.md` (in that order), piped through `git hash-object --stdin`. It no longer hashes `plan.md`.
- Code edits are open only when both markers match. Any unparsable state is closed and never falls back to the root plan.

## What changes in the monitor

| Area | Today | With items |
|---|---|---|
| Mode switch | none | `docs/plan/items/` exists (a link counts as items mode and fails closed, as in the hook) |
| Item choice | none | read the git branch of the project; `item/<id>` only; anything else is "no item" |
| Gate state (`monitor-core` gate) | root marker line 2 vs hash of `plan.md` | two checks: root marker vs shared-files hash, item marker vs item `plan.md` hash plus id match; closed on any failure |
| Approve | writes `plan.md` then root marker | writes the item `plan.md` then the item marker with the id on line 3; shared-file approval is a separate action |
| Progress and findings | `docs/plan/progress.md` | the item's `progress.md` and `deferred.md` |
| Docs list and editor | `docs/plan/*.md` | add the item's files; item path comes from the validated id only |

Pure logic (marker parse, shared-files hash, branch to id, gate decision) goes in `monitor-core` with property tests. Branch read and file access sit behind ports in `monitor-server`.

## Proposed tasks (sizes are estimates, none measured)

1. Domain: parse the 3-line item marker, shared-files hash, branch-to-id, two-marker gate decision. Property tests: id validation never lets `..`, `/` or control characters through; decision is closed on every malformed input.
2. Port and adapter: current branch (detached HEAD, no git, worktree with no branch all map to "no item"); per-item path resolution that refuses links.
3. Wire progress, deferred and docs readers to the resolved item folder.
4. Approve flow for an item, keeping the existing crash ordering (plan file before marker) and compare-and-write.
5. UI: show the item id and which of the two markers is blocking.
6. Fixture test against the real Armature hook: run `plan-gate.sh` and the monitor on the same fixture and assert they agree on open and closed.

## Owner answers (20/12/2026)

- Shared files: show only. The monitor shows that they need approval; approval stays in Armature's `plan-approval` skill. Task 4 therefore covers the item marker only.
- Branch change: follow the branch, as `plan-gate.sh` does on every edit.
- Timing: wait for Armature to apply P1-T2, then build against the final hook. No monitor change until then.

## Gate and security note

Per the harness, this needs the interview, `plan.md` and `security.md` rows (new trust boundary: branch name and item id used to build file paths), and your approval before any code.
