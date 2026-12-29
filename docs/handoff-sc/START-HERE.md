# Slice SC: start here in the cloud session

Written 30/12/2026 when the owner moved the build from their Mac to the cloud. It is a guide only: git, `docs/plan/progress.md` and `docs/plan/deferred.md` are the record. Quotes in these notes are not owner approval; the build-slice skill needs the owner to confirm the record again.

## Setup
- Branches on GitHub: `feat/crab-activity` (record, T70, T71), `sc-t73`, `sc-t74` (contains T73, T74 part built), `sc-t75`. This branch, `sc-handoff`, only carries notes: never merge it.
- The notes name Mac paths. `target/wt/t74` there means a checkout of `sc-t74` here, and `target/handoff-*.md` means the files beside this one.
- The current record is on `feat/crab-activity`. The copy of `progress.md` on the sc-t* branches is older, so keep one worktree on `feat/crab-activity` and another on `sc-t74`.
- First check the tools: Rust 1.97.0 (rust-toolchain.toml), wasm32 target, cargo-nextest, wasm-bindgen as scripts/build.sh needs it, and Chrome for the browser tests. If Chrome is missing, say so: do not skip those tests silently.

## Next
1. T74 on `sc-t74`: finish the spawn link (inferred in the page), browser proof and checks. See handoff-t74.md. Its 4 owner questions are answered in its progress.md row, except that committing there is already done as wip commits.
2. T72 on `feat/crab-activity`: it can start, T71 is in.
3. The owner joins `sc-t74` and `sc-t75` into `feat/crab-activity` (`git merge` is blocked for agents).
4. T76 needs a screenshot of a real session and the web/dist rebuild; the advice was to do it on the Mac.

## Limits
- One builder or one pair of reviewers at a time, as the owner asked.
- Uncommitted on the Mac and not part of SC: docs/plan/ux.md (AC-66 to AC-79) and the page-real-scale mockups.
