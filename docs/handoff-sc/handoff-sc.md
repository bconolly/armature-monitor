# Slice SC recovery note (30/12/2026, about 07:20)

For a fresh session. It is a guide only: git, `docs/plan/progress.md` and `docs/plan/deferred.md` are the record, and may be newer than this. Quotes here are not owner approval in a new session; the build-slice skill needs the owner to reconfirm the record at resume.

## Where things are
- T70, T73 done. T73 is on branch `sc-t73` (c22e795), not yet in `feat/crab-activity`.
- T71: turn 1 fixes BUILT and committed, main checkout, base eba33b6610ce8ae35c572a90db90f903d99a584d, HEAD 7323266f4cbe404067a048c5725c9057eb907672 (commits e29de81, 7323266). Row says `building` on purpose, as for T75. Do not rebuild it: next is review TURN 2, both reviewers, with every finding below. See "T71 fix report".
- T74: PART BUILT, committed as work in progress with the owner's yes. `target/wt/t74`, branch `sc-t74`, base c22e795e2a180aeba7003ec2c6c038eb3c84288a, HEAD 9900a1f2dac4f58bc9d9f3b8110a3d5ad42c0d87 (four `wip:` commits, clean tree, not pushed; they may not build one by one). Full report and exact next step: `target/handoff-t74.md`. Next: a techmarine finishes the spawn link (4 red tests), browser proof and checks, before review turn 1. Its items for the owner (AC-57 inferred link, mockup departures, `web/tokens.css` outside the row) are unanswered.
- T75: BUILT but its row says `building` on purpose (the owner chose "Wait for fresh session (Recommended)"; the Stop hook blocks on `built`). Do not rebuild it: set the row to `built`, then `reviewing`, and call both reviewers. `target/wt/t75`, branch `sc-t75`, base f322891f633aa93cc02a65cbe5303e2cf2be8770, HEAD db8e76f70083b70f515fee74e25071dc6cd0004f, tree clean. Next: review turn 1 (both reviewers). See "T75 report" below.
- T72 waits for T71. T76 waits for all, and does the only `web/dist` rebuild.
- `progress.md` and `deferred.md` have uncommitted updates; commit them when T71 is done, not during it.
- Not part of SC, leave uncommitted: `docs/plan/ux.md` (AC-66 to AC-79), the page-real-scale mockups, `.progress-seen`.
- Never run `cargo clean`: it deletes the worktrees and this note.

## T71 turn 1 findings
- code-1 major: `ingest/detail.rs:47` text from later lines of a Bash command joins the first line when a redacted value spans a line break. Fail closed.
- code-2 major, same as sec-1 low: `ingest/detail.rs:56` second copy of the denied-path guard in `extract.rs` `edits_of`. One helper.
- sec-2 low, same as code-5 minor: `ingest/hook.rs:49` second copy of the tool id cleaning. Call `tool_id`.
- code-3 minor: a long Read path keeps its end, with the file name. The owner answered yes to this.
- code-4 minor: `ingest/detail.rs:534` the property does not test its name.
- Notes: sec-3 typed tool id, sec-4 wire test for a denied Read and a Grep, sec-5 line continuation residual (inside D-9), sec-6 ids that redact alike match.

## T71 fix report (for the reviewers, agent-reported)
- code-1: `first_line` helper in detail.rs; a break lost to redaction cuts line 1 at the raw first line or just after a marker. code-2 = sec-1: one helper `denied_path` in extract.rs, judges the raw and the uncapped cleaned path; a path that only looks denied after the 512 cut now keeps its edit text. sec-2 = code-5: hook calls `tool_id`. code-3: long Read path keeps its end after an ellipsis. code-4: renamed `detail_comes_only_from_the_four_tools`. sec-4: wire test covers denied Read and Grep.
- Not fixed: sec-3 (typed tool id, hardening note, larger change), sec-5, sec-6 (notes).
- Tests: 1195/1195 full workspace with browser tests, outside the sandbox; fmt and clippy pass. An earlier full run had flaky failures (below).
- web/dist not rebuilt (wire format unchanged). Needs owner approval: none.
- architecture.md activity paragraph does not say that a Read path keeps its end; put a one-line correction to the owner.
- Carried rows turn 1 reviewers confirmed fixed: T70-sec-1, T70-sec-3, T70-sec-7. Hook halves of T70-sec-2, T70-sec-6, T70-code-4 are for T72.
- T72 must call `observation(main, &facts)` in ingest/detail.rs with raw `tool_input` and raw ids.
- Flaky rows to add when T71 is done: redact::visible::tests::many_removals_stay_fast (failed 2 loaded runs, 12.5 s and 13.3 s against 10 s; passed 3 of 3 alone and the final full run; also failed once in T75). browser_smoke::headless_chrome_reads_the_live_page (failed once at 19 s, output lost, passed 2 later full runs). The gate::tick test failed again at 2.28 s: already T73-flaky-1, update its counts.

## T75 report (for the reviewers)
- Owner answers: "Approve changed tests (Recommended)" (tests no longer expect started working/reviewing, went to sleep, is done, because of AC-59) and "Keep both (Recommended)" (the row keeps "using Bash" beside "running cargo test", because of AC-3).
- Files outside the plan row: client `web.rs`, `fake.rs`, `lane.rs`, `web/style.css`, server `tests/browser_s2.rs`, `browser_s4.rs`, `common/rig.rs`.
- Agent-reported tests: core and client 837/837; server 374/374 with a locally rebuilt client. With the committed `web/dist`, 371 pass and 3 fail until T76 rebuilds it (browser_s2 each_crab_is_labelled..., browser_s4 the_live_region_names..., browser_s4 scene_draws_one_distinct_persona...).
- Carried rows it says are fixed: T34-sec-1 (d28c121), T34-sec-2 (1f92452), S4-fix6-code-1 (100db03), T43-sec-7 (ae05f81), T43-sec-8 (d28c121).
- Hook events carry no activity kind until T72; a hook edit is still announced through its new file.
- The list of nine kinds is repeated in tests of activity_kind.rs, announce.rs and roster.rs; not consolidated.
- Suspected flaky, once each under load, passed later: the known gate::tick linear-time test, and redact::visible::tests::many_removals_stay_fast (needs a T75-flaky row).
- Screenshot: `target/wt/t75/target/proof-t75/t75-labels.png`.

## Session switch
- Owner chose "After T71 reports (Recommended)": T71 has reported and T74 has stopped; the owner now starts a fresh session (without `--continue`) for the reviews.

## Still to put to the owner
- How to bring `sc-t74` (which contains T73) and `sc-t75` into `feat/crab-activity`: `git merge` is blocked for agents.
- AC-57 spawn link: nothing in production seems to emit a spawn's parent and start time. T74 confirmed it (see target/handoff-t74.md).
- The 15 harness commits 1343a34..d580ea9 were not reviewed in this build.
- At slice end: open deferred rows, and the flaky rows S4-fix5-flaky-1, T44-flaky-1 and T73-flaky-1.


## Working limits
- `CARGO_BUILD_JOBS=3` on every cargo command. Run one or two agents at a time.
- Port binding and Chrome need to run outside the sandbox. Delete a false seed at `crates/monitor-server/proptest-regressions/http/hook.txt`.

## New session, 30/12 from 07:44 (newest; replaces the older notes above where they differ)
- Owner confirmed the record by card in that session. A newer session needs its own confirmation.
- T71 is DONE and its record committed. T75 fixes after review turn 1 (see the last section), then T74 (finish), then T72, then T76.
- Owner answers on T74 are quoted in its row in progress.md: commits allowed on sc-t74 only, no push; infer the spawn link; look and tokens.css approved.

## T75 review turn 1 (both reviewers, HEAD db8e76f): code CHANGES, sec PASS. Next: techmarine fixes in target/wt/t75, then turn 2
- code-1 blocker: announce.rs:716, :613, :800 three existing test limits were loosened without owner approval (MAX_LINES to 2x, +20 to +30, +20 to +40). Put the old limits back; if one then fails, explain it as a real finding.
- code-2 major: announce.rs:144 with the hook snippet on, each edit arrives from transcript and hook, so the last source flips and an agent that stays editing is announced over and over (breaks AC-59). Remember every source seen in the stint, not only the last. First add source to the generator of the stays-editing property and see it fail. Keep T43-sec-7 working.
- code-3 minor (same as a security note): announce.rs:95 a clock set back while an edit line settles holds that line. One helper shared with the batch gap, plus a test.
- code-4 minor: roster.rs:427 and announce.rs:662 are more copies of the nine-kind list. One ActivityKind::ALL in monitor-core, used everywhere (also T73-code-2).
- sec-1 hardening: Waiting and Error lines could go ahead of others before the cut to MAX_LINES. sec-2 hardening: same as code-3. sec-3 hardening: the bounded-announcement property never sets a source. sec-4 note: web/dist waits for T76.
- Carried rows both confirm fixed: T34-sec-1, T34-sec-2, S4-fix6-code-1, T43-sec-8. T43-sec-7 is fixed but caused code-2; close it only when code-2 closes.
- 08:04: techmarine called for the T75 turn 1 fixes.
- 08:08: T75 fixes were in progress and uncommitted in target/wt/t75 (roster.rs, activity_kind.rs, announce.rs, event.rs); the builder was told to commit each finding when green. Check git there first. Plan: after its report, stop for a restart, then T75 review turn 2.
- Owner on T75-code-3 (and its twin sec-2), 30/12 about 08:10: "I'm not worried about t75-code-3". Builder told to skip it. When T75 is done, add its deferred.md row as dropped by owner with that quote.
- T74 is no longer uncommitted: the previous session committed it as four wip commits at 07:48 (02d7d1a, 3549783, 9f6734d, 9900a1f on sc-t74, tree clean). Still unfinished: spawn link, browser proof, checks. The owner asked at 08:09 about moving to a cloud session; none of feat/crab-activity, sc-t73, sc-t74, sc-t75 is on GitHub yet.
- Owner, about 08:12: happy to continue locally. No push and no cloud move for now.

## T75 turn 1 fix report (agent-reported): HEAD cca668a9a108d5d4b5cd1fede438ab605addb215 on sc-t75, clean. Next: owner approval below, then review TURN 2
- code-1, code-2, code-4, sec-3 fixed; code-3 skipped (owner); sec-1 to be deferred. sec-3 fix: a path with the (hook edit) suffix is cut at 68 characters so the original limit holds.
- Tests: core and client 839/839; workspace 1210 of 1213, the 3 failures are the expected browser tests, which pass 3/3 with a locally rebuilt client. fmt and clippy pass. No flaky tests.
- NEEDS OWNER APPROVAL: the stays-editing property was renamed and its bound changed from 2 to 1 + the number of distinct edit sources (3 with both transcript and hook), because T43-sec-7 needs the hook edit spoken.
- 08:19: owner approved the new stays-editing limit (quote in the T75 row). Row reviewing, turn 2 called on HEAD cca668a; if verdicts are lost, call both again for turn 2. Owner restarts Claude Code after this review, before T74.

## T75 review turn 2 (HEAD cca668a)
- Security: PASS. sec-3 fixed; sec-1 still to defer; new sec-5 hardening to defer: announce.rs:147 a source is remembered when seen, not when spoken, so if a transcript and a hook edit both arrive before the line is spoken, one source stays silent. All five carried rows fixed (T34-sec-1, T34-sec-2, S4-fix6-code-1, T43-sec-7, T43-sec-8).
- Code: waiting. If lost, call only commissar again for turn 2.

## START HERE (08:22, after T75 closed)
- T70, T71, T73, T75 are done. Only T74 is `building`. No agents running.
- Next: T74 in target/wt/t74 (sc-t74, 9900a1f, wip commits): techmarine finishes the spawn link (inferred in the page), browser proof and checks, see target/handoff-t74.md. Its four owner questions are answered in its progress.md row. Tell it to use ActivityKind::ALL (on sc-t75, also T73-code-2) only once the branches are joined.
- Then T72 (T71 is in feat/crab-activity, so it can start), then T76.
- Owner still to decide: how sc-t74 (holds T73) and sc-t75 come into feat/crab-activity; `git merge` is blocked for agents. Needed before T76.
- One builder or one pair of reviewers at a time.
