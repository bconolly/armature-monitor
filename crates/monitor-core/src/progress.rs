//! Parser for the `progress.md` task table. Pure, no IO, no regex.

use crate::{TaskRow, TaskState};

/// Parse task rows such as `| T1 | building | 2 | base: <sha> |`.
/// Header, separator, `slice ` rows, unknown states and turns above 4 are skipped.
pub fn parse_progress(md: &str) -> Vec<TaskRow> {
    md.lines().filter_map(parse_row).collect()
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
    if id.is_empty() {
        return None;
    }
    let state = match cells[1] {
        "building" => TaskState::Building,
        "built" => TaskState::Built,
        "reviewed" => TaskState::Reviewed,
        "done" => TaskState::Done,
        _ => return None,
    };
    let turn: u8 = cells[2].parse().ok().filter(|t| *t <= 4)?;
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
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "T1..xy");
    }

    #[test]
    fn empty_input_gives_empty_vec() {
        assert!(parse_progress("").is_empty());
    }
}
