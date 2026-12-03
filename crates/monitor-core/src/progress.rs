//! Parser for the `progress.md` task table. Pure, no IO, no regex.

use crate::{TaskRow, TaskState};

/// Parse task rows such as `| T1 | building | 2 | base: <sha> |`.
/// Header, separator, `slice ` rows, unknown states and turns above 4 are skipped.
pub fn parse_progress(md: &str) -> Vec<TaskRow> {
    md.lines().filter_map(parse_row).collect()
}

/// Mirror progress-check.sh trim(): remove every backtick, `*`, `_`, space, tab and CR; lowercase.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '`' | '*' | '_' | ' ' | '\t' | '\r'))
        .collect::<String>()
        .to_lowercase()
}

fn parse_row(line: &str) -> Option<TaskRow> {
    let line = line.trim();
    if !line.starts_with('|') {
        return None;
    }
    let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
    if cells.len() < 3 || cells[0].starts_with("slice ") {
        return None;
    }
    let id: String = cells[0]
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let id = if id.is_empty() {
        "unnamed".to_string()
    } else {
        id
    };
    let state = match norm(cells[1]).as_str() {
        "building" => TaskState::Building,
        "built" => TaskState::Built,
        "reviewing" => TaskState::Reviewing,
        "reviewed" => TaskState::Reviewed,
        "done" => TaskState::Done,
        _ => return None,
    };
    let t = norm(cells[2]);
    if t.is_empty() || t.len() > 3 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let turn: u8 = t.parse().ok().filter(|t| *t <= 4)?;
    let owner_accepted = cells[3..].iter().any(|c| c.contains("msg: \""));
    Some(TaskRow {
        id,
        state,
        turn,
        owner_accepted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn parses_task_rows() {
        let md = format!(
            "| T1 | building | 2 | base: {SHA} |\n| T2 | done | 3 | code: PASS |\n| T3 | reviewed | 1 | base: {SHA} |\n| T4 | built | 4 | x |"
        );
        let rows = parse_progress(&md);
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0],
            TaskRow {
                id: "T1".into(),
                state: TaskState::Building,
                turn: 2,
                owner_accepted: false
            }
        );
        assert_eq!(rows[1].state, TaskState::Done);
        assert_eq!(rows[2].state, TaskState::Reviewed);
        assert_eq!(rows[3].state, TaskState::Built);
    }

    #[test]
    fn parses_a_row_under_review_with_its_turn() {
        let md = format!("| T1 | reviewing | 2 | base: {SHA} |\n| T2 | **Reviewing** | 0 | x |");
        let rows = parse_progress(&md);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["T1", "T2"]);
        assert_eq!((rows[0].turn, rows[1].turn), (2, 0));
        assert!(rows.iter().all(|r| r.state != TaskState::Done));
    }

    #[test]
    fn skips_header_separator_and_slice_rows() {
        let md = "| Task | State | Turn | Notes |\n|---|---|---|---|\n| slice 1 | building | 1 | x |\n| T1 | built | 1 | x |\n";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "T1");
    }

    #[test]
    fn ignores_unknown_state_and_turn_above_4() {
        let md = "| T1 | wat | 1 | x |\n| T2 | done | 5 | x |\n| T3 | done | x | x |\n| T4 | done | 4 | x |";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "T4");
    }

    #[test]
    fn detects_owner_quote() {
        let md = "| T1 | done | 1 | msg: \"ok\" |\n| T2 | done | 1 | code: PASS |";
        let rows = parse_progress(md);
        assert!(rows[0].owner_accepted);
        assert!(!rows[1].owner_accepted);
    }

    #[test]
    fn sanitises_id() {
        let md = "| T1/../x y! | done | 1 | n |\n| !!! | done | 1 | n |";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "T1..xy");
        assert_eq!(rows[1].id, "unnamed");
    }

    #[test]
    fn empty_input_gives_empty_vec() {
        assert!(parse_progress("").is_empty());
    }

    #[test]
    fn normalises_state_and_turn_cells() {
        let md = "| A | **done** | 1 | n |\n| B | `built` | 1 | n |\n| C | Reviewed | 1 | n |\n| D | done | `2` | n |\n| E | _Building_ | **3** | n |";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].state, TaskState::Done);
        assert_eq!(rows[1].state, TaskState::Built);
        assert_eq!(rows[2].state, TaskState::Reviewed);
        assert_eq!(rows[3].turn, 2);
        assert_eq!(rows[4].state, TaskState::Building);
        assert_eq!(rows[4].turn, 3);
    }

    #[test]
    fn turn_must_be_plain_digits() {
        let md = "| A | done | +2 | n |\n| B | done | 0002 | n |\n| C | done | 2 | n |";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "C");
    }

    #[test]
    fn handles_crlf_three_cell_and_empty_trailing_cell() {
        let md = "| A | done | 1 | n |\r\n| B | built | 2 |\r\n| C | done | 1 | |\r\n";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| !r.owner_accepted));
    }

    #[test]
    fn strips_marker_chars_inside_cells_like_the_shell_check() {
        let md = "| A | do ne | 0 3 | n |\n| B | `bu_ilt` | 1 | n |";
        let rows = parse_progress(md);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].state, rows[0].turn), (TaskState::Done, 3));
    }

    #[test]
    fn parses_shapes_found_in_the_repo_progress_file() {
        let md = format!(
            "# Progress\n\n| id | state | turn | detail |\n|---|---|---|---|\n\
             | T4 | done | 1 | base: {SHA}, head: {SHA}, code: PASS, sec: CHANGES, owner accepted sec-1, 02/12/2026, 5 deferred, closed: code-1@1d, msg: \"Accept sec-1\" |\n\
             | T5 | done | 1 | base: {SHA}, code: PASS, sec: PASS, closed: none |\n\
             | slice S1 | accepted walking skeleton | 02/12/2026 | msg: \"Approve\" |\n\
             | T2 | building | 0 | base: {SHA} |\n"
        );
        let rows = parse_progress(&md);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["T4", "T5", "T2"]);
        assert_eq!(
            rows.iter().map(|r| r.owner_accepted).collect::<Vec<_>>(),
            [true, false, false]
        );
        assert_eq!(rows[2].turn, 0);
    }

    /// A task row in the repo's file: `| T<n> ...`, or a judge fix row `| S<n>-fix<n> |`.
    /// Header and `slice ` rows are neither.
    fn is_task_line(line: &str) -> bool {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let fix_row = line
            .strip_prefix("| S")
            .and_then(|rest| rest.split_once(" |"))
            .and_then(|(id, _)| id.split_once("-fix"))
            .is_some_and(|(slice, n)| digits(slice) && digits(n));
        fix_row || (line.starts_with("| T") && !line.starts_with("| Task"))
    }

    #[test]
    fn parses_the_current_repo_progress_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/plan/progress.md");
        let md = std::fs::read_to_string(path).expect("docs/plan/progress.md exists");
        let rows = parse_progress(&md);
        let task_lines = md.lines().filter(|l| is_task_line(l)).count();
        assert!(task_lines > 0);
        assert_eq!(rows.len(), task_lines);
        assert!(rows.iter().all(|r| r.turn <= 4));
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn arb_state() -> impl Strategy<Value = TaskState> {
            prop_oneof![
                Just(TaskState::Building),
                Just(TaskState::Built),
                Just(TaskState::Reviewing),
                Just(TaskState::Reviewed),
                Just(TaskState::Done)
            ]
        }

        fn name(s: TaskState) -> &'static str {
            match s {
                TaskState::Building => "building",
                TaskState::Built => "built",
                TaskState::Reviewing => "reviewing",
                TaskState::Reviewed => "reviewed",
                TaskState::Done => "done",
            }
        }

        proptest! {
            #[test]
            fn never_panics_on_any_input(s in any::<String>()) {
                let _ = parse_progress(&s);
            }

            #[test]
            fn never_panics_on_table_like_lines(
                s in r"(\|[ -~\u{80}-\u{2fff}\t\r]{0,12}){0,8}\|?(\r?\n(\|[ -~]{0,12}){0,6})?"
            ) {
                let _ = parse_progress(&s);
            }

            #[test]
            fn ids_use_only_the_safe_charset_and_turns_stay_in_range(s in any::<String>()) {
                for r in parse_progress(&s) {
                    prop_assert!(!r.id.is_empty());
                    prop_assert!(r.id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')));
                    prop_assert!(r.turn <= 4);
                }
            }

            #[test]
            fn turn_above_4_is_rejected(t in 5u32..100_000, st in arb_state()) {
                let md = format!("| T1 | {} | {t} | base: x |", name(st));
                prop_assert!(parse_progress(&md).is_empty());
            }

            #[test]
            fn rendered_rows_round_trip(
                id in "[A-Za-z0-9._-]{1,12}",
                st in arb_state(),
                turn in 0u8..=4,
                accepted in any::<bool>(),
                crlf in any::<bool>(),
            ) {
                prop_assume!(!id.starts_with("slice"));
                let msg = if accepted { ", msg: \"ok\"" } else { "" };
                let eol = if crlf { "\r\n" } else { "\n" };
                let md = format!("| {id} | {} | {turn} | base: {SHA}{msg} |{eol}", name(st));
                prop_assert_eq!(
                    parse_progress(&md),
                    vec![TaskRow { id, state: st, turn, owner_accepted: accepted }]
                );
            }
        }
    }
}
