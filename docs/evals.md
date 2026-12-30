# Basic evals

Record pass or fail for each slice. Add a row when a learning is approved by the owner.

| Eval | Check | Source |
|---|---|---|
| STRIDE | The plan contains a STRIDE table, and every row has a mitigation, a test or an accepted risk. | Beyond Vibe Coding v1.1, chapter 11 |
| Private details | Before a push, no unpushed commit holds the local hostname or machine memory details in its author, committer, message or diff. | Owner correction kept on 30/12/2026 |

## Reviewer misses

Add a row when a defect is found after both reviewers passed. A second row for the same kind of miss is a proposed rule for the owner, never added without approval.

| Date | Task | What slipped | Caught by | Gate that should have caught it | Times seen |
|---|---|---|---|---|---|
| 03/12/2026 | T32 | No bench or shelf is drawn, so sleeping crabs float although AC-2 asks for them resting on the bench | judge | code-reviewer | 1 |
| 03/12/2026 | T35 | No test that the typing-in animation stops under reduced motion, which AC-29 asks to be checked by test | judge | code-reviewer | 1 |
| 03/12/2026 | T34 | A reviewing crab with no tool use shows no role line, which AC-3 asks for | judge | code-reviewer | 1 |
| 08/12/2026 | T49 | The swap race test depended on timing and failed on CI; neither reviewer ran it repeatedly or under load (fixed in SH-fix2, not yet confirmed on Linux CI) | CI | code-reviewer | 1 |
| 30/12/2026 | T89 | The raised and pointing claws were too small to see and three props looked alike at 390px, although AC-106 asks for one pose per kind and recognisable props | justicar | commissar | 2 |

## Results

| Date | Project | Slice | Eval | Result | Notes |
|---|---|---|---|---|---|
| 03/12/2026 | armature-monitor | S4 | Acceptance criteria | fail | SCORE: 3 of 7 met |
| 03/12/2026 | armature-monitor | S4 | Acceptance criteria | fail | SCORE: 6 of 7 met |
| 03/12/2026 | armature-monitor | S4 | Acceptance criteria | pass | SCORE: 7 of 7 met |
| 08/12/2026 | armature-monitor | SH | Acceptance criteria | pass | SCORE: 20 of 20 met |
| 10/12/2026 | armature-monitor | S5 | Acceptance criteria | pass | SCORE: 14 of 14 met |
| 10/12/2026 | armature-monitor | S6 | Acceptance criteria | fail | SCORE: 3 of 4 met |
| 11/12/2026 | armature-monitor | S6 | Acceptance criteria | pass | SCORE: 4 of 4 met |
| 30/12/2026 | armature-monitor | SC | Acceptance criteria | fail | SCORE: 15 of 16 met |
| 30/12/2026 | armature-monitor | SC | Acceptance criteria | pass | SCORE: 16 of 16 met |
