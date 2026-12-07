//! Lane view model: plan tasks grouped by slice, joined with progress rows.

use crate::plan::{slice_order, PlanTask};
use crate::{TaskRow, TaskState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaneState {
    NotStarted,
    Building,
    InReview(u8),
    Done,
}

impl LaneState {
    /// Always non-empty so a state is never conveyed by colour alone.
    pub fn text(self) -> String {
        match self {
            Self::NotStarted => "not started".into(),
            Self::Building => "building".into(),
            Self::InReview(turn) => format!("in review, turn {turn}"),
            Self::Done => "done".into(),
        }
    }
}

/// Appended to the state text of a row recording an owner acceptance. It comes
/// from a file any agent can write, so it is a claim, not proof.
const CLAIMED: &str = ", owner acceptance claimed";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneTask {
    /// Plain name first, id second.
    pub name: String,
    pub id: String,
    pub state: LaneState,
    pub state_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneSlice {
    pub name: String,
    pub tasks: Vec<LaneTask>,
}

/// Slices in plan order; each task exactly once, in plan order within its slice.
/// When progress has several rows for an id, the last one wins.
pub fn build_lane(plan: &[PlanTask], progress: &[TaskRow]) -> Vec<LaneSlice> {
    let rows: HashMap<&str, &TaskRow> = progress.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut lane: Vec<LaneSlice> = slice_order(plan)
        .into_iter()
        .map(|name| LaneSlice {
            name,
            tasks: Vec::new(),
        })
        .collect();
    let index: HashMap<String, usize> = lane
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.clone(), i))
        .collect();
    for t in plan {
        let row = rows.get(t.id.as_str());
        let state = row.map_or(LaneState::NotStarted, |r| match r.state {
            TaskState::Building => LaneState::Building,
            TaskState::Built | TaskState::Reviewing | TaskState::Reviewed => {
                LaneState::InReview(r.turn)
            }
            TaskState::Done => LaneState::Done,
        });
        let mut state_text = state.text();
        if row.is_some_and(|r| r.owner_accepted) {
            state_text.push_str(CLAIMED);
        }
        lane[index[&t.slice]].tasks.push(LaneTask {
            name: t.name.clone(),
            id: t.id.clone(),
            state,
            state_text,
        });
    }
    lane
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_progress;
    use crate::plan::parse_plan;
    use proptest::prelude::*;

    const PLAN: &str = "| Task id | Slice | Name |\n|---|---|---|\n\
| T1 | S1 One | Alpha |\n| T2 | S2 Two | Beta |\n| T3 | S1 One | Gamma |\n| T4 | S2 Two | Delta |\n| T5 | S2 Two | Eps |\n";
    const PROGRESS: &str = "| id | state | turn | detail |\n|---|---|---|---|\n\
| T1 | done | 2 | x |\n| T2 | built | 3 | x |\n| T3 | building | 0 | x |\n| T5 | reviewed | 1 | x |\n";

    fn lane() -> Vec<LaneSlice> {
        build_lane(&parse_plan(PLAN), &parse_progress(PROGRESS))
    }

    #[test]
    fn slices_in_plan_order_with_name_first_and_id_second() {
        let l = lane();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "S1 One");
        let s1: Vec<_> = l[0]
            .tasks
            .iter()
            .map(|t| (&t.name[..], &t.id[..]))
            .collect();
        assert_eq!(s1, [("Alpha", "T1"), ("Gamma", "T3")]);
        assert_eq!(l[1].tasks.len(), 3);
    }

    #[test]
    fn state_text_for_each_state() {
        let l = lane();
        assert_eq!(l[0].tasks[0].state_text, "done");
        assert_eq!(l[1].tasks[0].state_text, "in review, turn 3");
        assert_eq!(l[0].tasks[1].state_text, "building");
        assert_eq!(l[1].tasks[1].state_text, "not started");
        assert_eq!(l[1].tasks[2].state_text, "in review, turn 1");
    }

    #[test]
    fn a_row_under_review_is_in_review_with_its_turn_and_never_done() {
        let p = parse_progress("| T1 | reviewing | 2 | code: PASS, sec: PASS |\n");
        let l = build_lane(&parse_plan(PLAN), &p);
        assert_eq!(l[0].tasks[0].state_text, "in review, turn 2");
    }

    #[test]
    fn an_accepted_row_is_labelled_claimed() {
        let p = parse_progress(
            "| T1 | done | 2 | owner accepted sec-1, msg: \"ok\" |\n| T2 | built | 3 | msg: \"ok\" |\n",
        );
        let l = build_lane(&parse_plan(PLAN), &p);
        assert_eq!(l[0].tasks[0].state_text, "done, owner acceptance claimed");
        assert_eq!(l[0].tasks[0].state, LaneState::Done);
        assert_eq!(l[1].tasks[0].state_text, "in review, turn 3");
    }

    #[test]
    fn lane_wire_types_refuse_unknown_fields() {
        let task = r#"{"name":"n","id":"T1","state":"Done","state_text":"done""#;
        assert!(serde_json::from_str::<LaneTask>(&format!("{task}}}")).is_ok());
        assert!(serde_json::from_str::<LaneTask>(&format!("{task},\"x\":1}}")).is_err());
        assert!(serde_json::from_str::<LaneSlice>(r#"{"name":"S","tasks":[]}"#).is_ok());
        assert!(serde_json::from_str::<LaneSlice>(r#"{"name":"S","tasks":[],"x":1}"#).is_err());
    }

    #[test]
    fn last_progress_row_wins() {
        let p = parse_progress("| T1 | building | 1 | a |\n| T1 | done | 1 | b |\n");
        let l = build_lane(&parse_plan(PLAN), &p);
        assert_eq!(l[0].tasks[0].state, LaneState::Done);
    }

    #[test]
    fn progress_rows_not_in_plan_are_ignored() {
        let p = parse_progress("| Z9 | done | 1 | a |\n");
        let l = build_lane(&parse_plan(PLAN), &p);
        assert_eq!(l.iter().map(|s| s.tasks.len()).sum::<usize>(), 5);
    }

    #[test]
    fn real_files_build_a_lane_robustly() {
        let d = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/plan/");
        let plan =
            std::fs::read_to_string(format!("{d}plan.md")).expect("docs/plan/plan.md exists");
        let prog = std::fs::read_to_string(format!("{d}progress.md"))
            .expect("docs/plan/progress.md exists");
        let plan = parse_plan(&plan);
        let l = build_lane(&plan, &parse_progress(&prog));
        assert_eq!(l.iter().map(|s| s.tasks.len()).sum::<usize>(), plan.len());
        assert!(l
            .iter()
            .flat_map(|s| &s.tasks)
            .all(|t| !t.state_text.is_empty()));
    }

    #[test]
    fn real_progress_labels_only_rows_that_say_owner_accepted() {
        let d = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/plan/");
        let plan =
            std::fs::read_to_string(format!("{d}plan.md")).expect("docs/plan/plan.md exists");
        let prog = std::fs::read_to_string(format!("{d}progress.md"))
            .expect("docs/plan/progress.md exists");
        let l = build_lane(&parse_plan(&plan), &parse_progress(&prog));
        for t in l.iter().flat_map(|s| &s.tasks) {
            let start = format!("| {} |", t.id);
            let said = prog
                .lines()
                .rfind(|line| line.starts_with(&start))
                .is_some_and(|line| line.contains("owner accepted") && line.contains("msg: \""));
            assert_eq!(t.state_text.ends_with(CLAIMED), said, "{}", t.id);
        }
        let n = l
            .iter()
            .flat_map(|s| &s.tasks)
            .filter(|t| t.state_text.ends_with(CLAIMED))
            .count();
        println!("labelled on the real progress.md: {n}");
    }

    fn state() -> impl Strategy<Value = TaskState> {
        prop_oneof![
            Just(TaskState::Building),
            Just(TaskState::Built),
            Just(TaskState::Reviewing),
            Just(TaskState::Reviewed),
            Just(TaskState::Done)
        ]
    }

    fn word(s: TaskState) -> &'static str {
        match s {
            TaskState::Building => "building",
            TaskState::Built => "built",
            TaskState::Reviewing => "reviewing",
            TaskState::Reviewed => "reviewed",
            TaskState::Done => "done",
        }
    }

    fn row() -> impl Strategy<Value = TaskRow> {
        ("T[0-9]{1,2}", state(), 0u8..=4, any::<bool>()).prop_map(
            |(id, state, turn, owner_accepted)| TaskRow {
                id,
                state,
                turn,
                owner_accepted,
            },
        )
    }

    proptest! {
        /// Whatever the detail cell claims, a running review is not a finished task.
        #[test]
        fn a_reviewing_row_shows_its_turn_and_never_done(
            turn in 0u8..=4,
            detail in "[ -{}~]{0,40}",
        ) {
            let md = format!("| T1 | reviewing | {turn} | {detail} |");
            let l = build_lane(&parse_plan(PLAN), &parse_progress(&md));
            let t = &l[0].tasks[0];
            prop_assert_eq!(t.state, LaneState::InReview(turn));
            let accepted = detail.contains("owner accepted") && detail.contains("msg: \"");
            let claim = if accepted { ", owner acceptance claimed" } else { "" };
            prop_assert_eq!(&t.state_text, &format!("in review, turn {turn}{claim}"));
        }

        /// The winning row decides: claimed if it carries a quote, never otherwise.
        #[test]
        fn an_accepted_row_is_always_labelled_claimed(
            rows in prop::collection::vec(row(), 0..30),
        ) {
            let l = build_lane(&parse_plan(PLAN), &rows);
            for t in l.iter().flat_map(|s| &s.tasks) {
                let accepted = rows.iter().rev().find(|r| r.id == t.id).is_some_and(|r| r.owner_accepted);
                let claim = if accepted { ", owner acceptance claimed" } else { "" };
                prop_assert_eq!(&t.state_text, &format!("{}{claim}", t.state.text()));
            }
        }

        /// From the file's text: a quote alone or the phrase alone is not labelled.
        #[test]
        fn only_a_row_with_the_phrase_and_a_quote_is_labelled(
            phrase in any::<bool>(),
            quote in any::<bool>(),
            turn in 0u8..=4,
        ) {
            let said = if phrase { "owner accepted sec-1, " } else { "" };
            let msg = if quote { "msg: \"ok\"" } else { "x" };
            let md = format!("| T1 | done | {turn} | {said}{msg} |");
            let l = build_lane(&parse_plan(PLAN), &parse_progress(&md));
            let claim = if phrase && quote { ", owner acceptance claimed" } else { "" };
            prop_assert_eq!(&l[0].tasks[0].state_text, &format!("done{claim}"));
        }

        /// Real tasks, from structured rows: each id appears once and takes the
        /// state of the last progress row that names it.
        #[test]
        fn structured_plan_tasks_appear_once_with_the_last_rows_state(
            slices in prop::collection::vec("[a-c]", 1..12),
            rows in prop::collection::vec((0usize..14, state(), 0u8..=4), 0..30),
        ) {
            let mut plan = String::from("| Task id | Slice | Name |\n|---|---|---|\n");
            for (i, s) in slices.iter().enumerate() { plan.push_str(&format!("| T{i} | {s} | n{i} |\n")); }
            let mut prog = String::new();
            for (i, st, turn) in &rows {
                prog.push_str(&format!("| T{i} | {} | {turn} | x |\n", word(*st)));
            }
            let l = build_lane(&parse_plan(&plan), &parse_progress(&prog));
            let mut ids: Vec<&str> = l.iter().flat_map(|s| s.tasks.iter().map(|t| t.id.as_str())).collect();
            ids.sort_unstable();
            let mut want: Vec<String> = (0..slices.len()).map(|i| format!("T{i}")).collect();
            want.sort_unstable();
            prop_assert_eq!(ids, want.iter().map(String::as_str).collect::<Vec<_>>());
            for t in l.iter().flat_map(|s| &s.tasks) {
                let last = rows.iter().rev().find(|(i, ..)| format!("T{i}") == t.id);
                match last {
                    Some((_, st, turn)) => {
                        let want = match st {
                            TaskState::Building => LaneState::Building,
                            TaskState::Done => LaneState::Done,
                            _ => LaneState::InReview(*turn),
                        };
                        prop_assert_eq!(t.state, want);
                    }
                    None => prop_assert_eq!(t.state, LaneState::NotStarted),
                }
            }
        }

        #[test]
        fn never_panics_and_every_plan_task_appears_once(
            plan in any::<String>(),
            rows in prop::collection::vec(row(), 0..10),
        ) {
            let plan = parse_plan(&plan);
            let l = build_lane(&plan, &rows);
            let mut got: Vec<&str> = l.iter().flat_map(|s| s.tasks.iter().map(|t| t.id.as_str())).collect();
            let mut want: Vec<&str> = plan.iter().map(|t| t.id.as_str()).collect();
            got.sort_unstable();
            want.sort_unstable();
            prop_assert_eq!(got, want);
        }

        #[test]
        fn lane_slice_order_equals_first_appearance_and_state_text_non_empty(
            tags in prop::collection::vec("[a-d]", 0..20),
            rows in prop::collection::vec(row(), 0..10),
        ) {
            let mut md = String::from("| Task id | Slice | Name |\n|---|---|---|\n");
            for (i, s) in tags.iter().enumerate() { md.push_str(&format!("| T{i} | {s} | n |\n")); }
            let l = build_lane(&parse_plan(&md), &rows);
            let mut expected: Vec<&String> = Vec::new();
            for s in &tags { if !expected.contains(&s) { expected.push(s); } }
            prop_assert_eq!(l.iter().map(|s| &s.name).collect::<Vec<_>>(), expected);
            for t in l.iter().flat_map(|s| &s.tasks) { prop_assert!(!t.state_text.is_empty()); }
        }
    }
}
