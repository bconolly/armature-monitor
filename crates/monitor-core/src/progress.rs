//! Parser for the `progress.md` task table. Pure, no IO, no regex.

use crate::plan::MAX_ID_CHARS;
use crate::{TaskRow, TaskState};

/// Newest rows kept: progress is appended to, so the oldest are dropped.
pub const MAX_PROGRESS_ROWS: usize = 512;

/// Parse task rows such as `| T1 | building | 2 | base: <sha> |`.
/// Header, separator, `slice ` rows, unknown states, turns above 4 and ids of
/// `.` or `..` are skipped. At most [`MAX_PROGRESS_ROWS`] rows are returned.
pub fn parse_progress(md: &str) -> Vec<TaskRow> {
    let mut rows: Vec<TaskRow> = md
        .split('\n')
        .rev()
        .filter_map(parse_row)
        .take(MAX_PROGRESS_ROWS)
        .collect();
    rows.reverse();
    rows
}

/// Mirror progress-check.sh trim(): remove every backtick, `*`, `_`, space, tab and CR; lowercase.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '`' | '*' | '_' | ' ' | '\t' | '\r'))
        .collect::<String>()
        .to_lowercase()
}

/// Deliberately wider than progress-check.sh (`^[ \t]*slice `): any case, any
/// whitespace or the bare word, so no spelling of a slice row is listed as a task.
fn is_slice_row(first: &str) -> bool {
    first
        .split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("slice"))
}

/// Reduced to the safe charset and capped. `.` and `..` are path parts, not ids.
fn row_id(first: &str) -> Option<String> {
    let id: String = first
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(MAX_ID_CHARS)
        .collect();
    match id.as_str() {
        "" => Some("unnamed".to_string()),
        "." | ".." => None,
        _ => Some(id),
    }
}

fn parse_row(line: &str) -> Option<TaskRow> {
    // Split as progress-check.sh does (`awk -F'|'` on lines matching `^[ \t]*\|`):
    // no trimming of outer pipes, and only space and tab may lead the row.
    if !line.trim_start_matches([' ', '\t']).starts_with('|') {
        return None;
    }
    let mut fields = line.splitn(5, '|').skip(1);
    let (first, state, turn) = (fields.next()?, fields.next()?, fields.next()?);
    let detail = fields.next().unwrap_or("");
    if is_slice_row(first) {
        return None;
    }
    let id = row_id(first)?;
    let state = match norm(state).as_str() {
        "building" => TaskState::Building,
        "built" => TaskState::Built,
        "reviewing" => TaskState::Reviewing,
        "reviewed" => TaskState::Reviewed,
        "done" => TaskState::Done,
        _ => return None,
    };
    let t = norm(turn);
    if t.is_empty() || t.len() > 3 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let turn: u8 = t.parse().ok().filter(|t| *t <= 4)?;
    // As progress-check.sh judges it: the phrase and a quote. A quote alone often
    // records a decision, not an acceptance.
    let owner_accepted = detail.contains("owner accepted") && detail.contains("msg: \"");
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
    fn a_row_starting_with_two_pipes_has_an_empty_first_cell_as_in_the_shell() {
        // awk sees id "", state "T1": not a task state, so no row.
        assert!(parse_progress("|| T1 | done | 1 | x |").is_empty());
        assert!(parse_progress("\u{a0}| T1 | done | 1 | x |").is_empty());
        assert!(parse_progress("| T1 | \u{a0}done | 1 | x |").is_empty());
    }

    #[test]
    fn ids_and_row_count_are_capped_keeping_the_newest_rows() {
        let mut md = String::new();
        for i in 0..(MAX_PROGRESS_ROWS + 3) {
            md.push_str(&format!("| T{i} | done | 1 | x |\n"));
        }
        let rows = parse_progress(&md);
        assert_eq!(rows.len(), MAX_PROGRESS_ROWS);
        assert_eq!(rows[0].id, "T3");
        let long = format!("| {} | done | 1 | x |", "A".repeat(500));
        assert_eq!(parse_progress(&long)[0].id.len(), MAX_ID_CHARS);
    }

    #[test]
    fn dot_and_dot_dot_ids_are_rejected() {
        assert!(parse_progress("| . | done | 1 | x |\n| .. | done | 1 | x |").is_empty());
        assert!(parse_progress("| ./ | done | 1 | x |\n| `..` | done | 1 | x |").is_empty());
    }

    #[test]
    fn slice_rows_are_skipped_whatever_their_case_or_spacing() {
        let md = "| Slice S1 | done | 1 | x |\n| SLICE\tS2 | done | 1 | x |\n|slice  S3| done | 1 | x |\n| slice-1 | done | 1 | x |";
        let ids: Vec<String> = parse_progress(md).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["slice-1"]);
    }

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
    fn acceptance_needs_both_the_phrase_and_an_owner_quote() {
        let md = "| T1 | done | 1 | owner accepted sec-1, msg: \"ok\" |\n\
                  | T2 | done | 1 | code: PASS |\n\
                  | T3 | done | 1 | code: PASS, sec: PASS, msg: \"Approve\" |\n\
                  | T4 | done | 1 | owner accepted sec-1 |\n\
                  | T5 | done | 1 | Owner Accepted, msg: \"ok\" |\n";
        let flags: Vec<bool> = parse_progress(md)
            .iter()
            .map(|r| r.owner_accepted)
            .collect();
        assert_eq!(flags, [true, false, false, false, false]);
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

    /// A task row in the repo's file: `| T<n> ...`, a judge fix row `| S<n>-fix<n> |`
    /// (or a lettered slice, as in `SH`), a bugfix row `| FIX-<n> |`, or a step 4 failure row
    /// `| BUG-<n>-fix<n> |`. Header and `slice ` rows are none of these.
    fn is_task_line(line: &str) -> bool {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let id = line
            .strip_prefix("| ")
            .and_then(|rest| rest.split_once(" |"))
            .map(|(id, _)| id);
        let slice_fix = id
            .and_then(|id| id.strip_prefix('S'))
            .and_then(|id| id.split_once("-fix"))
            .is_some_and(|(slice, n)| {
                let letter = slice.len() == 1 && slice.bytes().all(|b| b.is_ascii_uppercase());
                (letter || digits(slice)) && digits(n)
            });
        let bugfix = id
            .and_then(|id| id.strip_prefix("FIX-"))
            .is_some_and(digits);
        let step4_fix = id
            .and_then(|id| id.strip_prefix("BUG-"))
            .and_then(|id| id.split_once("-fix"))
            .is_some_and(|(n, m)| digits(n) && digits(m));
        slice_fix || bugfix || step4_fix || (line.starts_with("| T") && !line.starts_with("| Task"))
    }

    #[test]
    fn the_task_line_helper_counts_fix_rows_of_numbered_and_hardening_slices() {
        for id in [
            "SH-fix1",
            "S4-fix1",
            "SC-fix1",
            "FIX-1",
            "FIX-12",
            "BUG-1-fix1",
            "BUG-12-fix3",
        ] {
            assert!(is_task_line(&format!("| {id} | done | 1 | x |")), "{id}");
        }
        for id in [
            "SHx-fix1",
            "SH-fix",
            "S-fix1",
            "FIX-",
            "FIX-x",
            "BUG--fix1",
            "BUGx-1-fix1",
            "BUG-1-fix",
        ] {
            assert!(!is_task_line(&format!("| {id} | done | 1 | x |")), "{id}");
        }
    }

    #[test]
    fn parses_the_current_repo_progress_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/plan/progress.md");
        let md = std::fs::read_to_string(path).expect("docs/plan/progress.md exists");
        let rows = parse_progress(&md);
        let task_lines = md.lines().filter(|l| is_task_line(l)).count();
        assert!(task_lines > 0);
        // The parser keeps the newest rows only, so the count is capped as it is.
        assert_eq!(rows.len(), task_lines.min(MAX_PROGRESS_ROWS));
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

        /// progress-check.sh splits with `awk -F'|'` on lines matching `^[ \t]*\|`.
        fn awk_fields(line: &str) -> Option<Vec<String>> {
            let mut f = vec![String::new()];
            for c in line.chars() {
                if c == '|' {
                    f.push(String::new());
                } else if let Some(last) = f.last_mut() {
                    last.push(c);
                }
            }
            (f.len() > 1 && f[0].chars().all(|c| c == ' ' || c == '\t')).then_some(f)
        }

        /// The shell's reading of one row: id, state word, turn, owner quote.
        fn awk_row(line: &str) -> Option<(String, String, u8, bool)> {
            let f = awk_fields(line)?;
            let trim = |s: &String| {
                s.replace(['`', '*', '_', ' ', '\t', '\r'], "")
                    .to_ascii_lowercase()
            };
            let (first, state, turn) = (f.get(1)?, trim(f.get(2)?), trim(f.get(3)?));
            if first.trim_start_matches([' ', '\t']).starts_with("slice ") {
                return None;
            }
            if !["building", "built", "reviewing", "reviewed", "done"].contains(&state.as_str()) {
                return None;
            }
            if turn.is_empty() || turn.len() > 3 || !turn.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let turn = turn.parse::<u8>().ok().filter(|t| *t <= 4)?;
            let mut id = first.clone();
            id.retain(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
            if id.is_empty() {
                id = "unnamed".into();
            }
            let detail = f.get(4..).map(|d| d.join("|")).unwrap_or_default();
            let accepted = detail.contains("owner accepted") && detail.contains("msg: \"");
            Some((id, state, turn, accepted))
        }

        /// Every way the parser deliberately departs from the hook on one row.
        /// `awk_row` stays a plain mirror; nothing else may differ.
        fn expected_row(line: &str) -> Option<(String, String, u8, bool)> {
            let (mut id, state, turn, accepted) = awk_row(line)?;
            // 1. Wider slice skip: any case, any whitespace, or the bare word.
            let first = awk_fields(line)?.get(1)?.trim_start().to_ascii_lowercase();
            let slice = first
                .strip_prefix("slice")
                .is_some_and(|rest| rest.chars().next().is_none_or(char::is_whitespace));
            // 2. `.` and `..` are path parts, not ids.
            if slice || id == "." || id == ".." {
                return None;
            }
            // 3. Ids are capped; the hook keeps them whole.
            id.truncate(64);
            Some((id, state, turn, accepted))
        }

        /// One row per named difference: the hook reads it, the parser does not
        /// or reads it shortened. The fourth difference, the row cap, is covered
        /// by `ids_are_at_most_64_chars_and_rows_at_most_512`.
        #[test]
        fn each_named_difference_from_the_hook_is_real() {
            for line in [
                "|\rslice S1|done|1",
                "| Slice S1 | done | 1 |",
                "|slice\u{a0}S1|done|1",
                "|slice|done|1",
                "| . | done | 1 |",
                "| .. | done | 1 |",
            ] {
                assert!(awk_row(line).is_some(), "{line:?}");
                assert!(parse_progress(line).is_empty(), "{line:?}");
            }
            let long = format!("| {} | done | 1 |", "A".repeat(70));
            assert_eq!(awk_row(&long).map(|r| r.0.len()), Some(70));
            assert_eq!(parse_progress(&long)[0].id.len(), 64);
        }

        fn arb_cell() -> impl Strategy<Value = String> {
            let word = prop::sample::select(vec![
                "",
                "T1",
                "S1-fix2",
                "done",
                "**Built**",
                "re_viewing",
                "`building`",
                "reviewed",
                "1",
                "4",
                "5",
                "0 2",
                "slice S1",
                "msg: \"ok\"",
                "owner accepted sec-1",
                "owner accepted, msg: \"ok\"",
                "x",
            ]);
            let pad = "[ \t\r\u{a0}\u{3000}`*_]{0,2}";
            prop_oneof![
                4 => (pad, word, pad).prop_map(|(a, w, b)| format!("{a}{w}{b}")),
                1 => "[ -{}~\u{a0}]{0,8}",
            ]
        }

        /// Free-form rows: any number of pipes, cells and leading characters.
        fn arb_loose_row() -> impl Strategy<Value = String> {
            (
                "[ \t\u{a0}x]{0,2}",
                "\\|{0,3}",
                prop::collection::vec(arb_cell(), 0..7),
                "\\|{0,2}\r?",
            )
                .prop_map(|(lead, open, cells, close)| {
                    format!("{lead}{open}{}{close}", cells.join("|"))
                })
        }

        /// Rows the hook mostly reads, with first cells that reach every named difference.
        fn arb_task_like_row() -> impl Strategy<Value = String> {
            let first = prop::sample::select(vec![
                "T1".to_string(),
                String::new(),
                "slice".into(),
                "SLICE".into(),
                "Slice S1".into(),
                "slice S1".into(),
                "\rslice S1".into(),
                "slice\u{a0}S1".into(),
                "slice-1".into(),
                ".".into(),
                "..".into(),
                "./".into(),
                "...".into(),
                "A".repeat(70),
            ]);
            (
                first,
                "[ \t\r]{0,2}",
                prop::sample::select(vec!["done", "**Built**", "reviewing", "wat"]),
                0u8..=5,
                arb_cell(),
            )
                .prop_map(|(first, pad, state, turn, detail)| {
                    format!("|{pad}{first}{pad}|{state}|{turn}|{detail}")
                })
        }

        fn arb_row() -> impl Strategy<Value = String> {
            prop_oneof![arb_loose_row(), arb_task_like_row()]
        }

        proptest! {
            #[test]
            fn row_splitting_agrees_with_the_shell_reference(line in arb_row()) {
                let got = parse_progress(&line).into_iter().next().map(|r| {
                    (r.id, name(r.state).to_string(), r.turn, r.owner_accepted)
                });
                prop_assert_eq!(got, expected_row(&line));
            }

            #[test]
            fn any_digit_string_above_4_is_rejected(
                turn in "0{0,3}([5-9]|[1-9][0-9]{1,30})",
                st in arb_state(),
            ) {
                let md = format!("| T1 | {} | {turn} | base: x |", name(st));
                prop_assert!(parse_progress(&md).is_empty());
            }

            #[test]
            fn ids_are_at_most_64_chars_and_rows_at_most_512(
                id in "[A-Za-z0-9._-]{0,3}[A-Za-z0-9]{1,150}",
                n in 500usize..530,
            ) {
                let md = format!("| {id} | done | 1 | x |\n").repeat(n);
                let rows = parse_progress(&md);
                let kept = if id.eq_ignore_ascii_case("slice") { 0 } else { n.min(MAX_PROGRESS_ROWS) };
                prop_assert_eq!(rows.len(), kept);
                prop_assert!(rows.iter().all(|r| r.id.len() <= MAX_ID_CHARS));
            }

            #[test]
            fn an_id_of_dot_or_dot_dot_is_rejected(
                a in "[!/ *`]{0,3}",
                b in "[!/ *`]{0,3}",
                c in "[!/ *`]{0,3}",
                two in any::<bool>(),
                st in arb_state(),
            ) {
                let second = if two { "." } else { "" };
                let md = format!("| {a}.{b}{second}{c} | {} | 1 | x |", name(st));
                prop_assert!(parse_progress(&md).is_empty());
            }

            #[test]
            fn a_slice_row_is_skipped_in_any_case_and_spacing(
                word in "[sS][lL][iI][cC][eE]",
                gap in "[ \t]{1,3}",
                st in arb_state(),
            ) {
                let md = format!("| {word}{gap}S1 | {} | 1 | x |", name(st));
                prop_assert!(parse_progress(&md).is_empty());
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

            /// The id cell is arbitrary, inside an otherwise valid row, so the id
            /// branches are reached on every case.
            #[test]
            fn an_arbitrary_id_cell_is_reduced_to_the_safe_charset(
                cell in any::<String>(),
                st in arb_state(),
                turn in 0u8..=4,
            ) {
                let cell = cell.replace(['|', '\n'], "");
                let md = format!("| {cell} | {} | {turn} | x |", name(st));
                let rows = parse_progress(&md);
                let want: String = cell
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                    .take(MAX_ID_CHARS)
                    .collect();
                if is_slice_row(&cell) || want == "." || want == ".." {
                    prop_assert!(rows.is_empty());
                } else {
                    let expect = if want.is_empty() { "unnamed" } else { want.as_str() };
                    prop_assert_eq!(rows.len(), 1);
                    prop_assert_eq!(rows[0].id.as_str(), expect);
                    prop_assert_eq!(rows[0].turn, turn);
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
                phrase in any::<bool>(),
                quote in any::<bool>(),
                crlf in any::<bool>(),
            ) {
                prop_assume!(!id.starts_with("slice"));
                let said = if phrase { ", owner accepted sec-1" } else { "" };
                let msg = if quote { ", msg: \"ok\"" } else { "" };
                let eol = if crlf { "\r\n" } else { "\n" };
                let md = format!("| {id} | {} | {turn} | base: {SHA}{said}{msg} |{eol}", name(st));
                // A bare slice word and a dot id are rejected; every other id is kept.
                let rejected = id.eq_ignore_ascii_case("slice") || id == "." || id == "..";
                let expected = (!rejected)
                    .then_some(TaskRow { id, state: st, turn, owner_accepted: phrase && quote });
                prop_assert_eq!(parse_progress(&md), Vec::from_iter(expected));
            }
        }
    }
}
