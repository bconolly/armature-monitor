//! Parser for the task table in `plan.md`. Pure, no IO, no regex.
//! The file is hostile input: ids are reduced to a safe charset, every length
//! and the row count are bounded, and the scan is a single linear pass.

use crate::redact::invisible;
use serde::{Deserialize, Serialize};

pub const MAX_PLAN_TASKS: usize = 512;
pub const MAX_ID_CHARS: usize = 64;
pub const MAX_NAME_CHARS: usize = 200;
pub const MAX_SLICE_CHARS: usize = 100;
const MAX_LINE_BYTES: usize = 16 * 1024;
/// Shown when a row has no slice cell, so the task still appears in the lane.
pub const NO_SLICE: &str = "(no slice)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTask {
    pub id: String,
    pub slice: String,
    pub name: String,
}

struct Columns {
    id: usize,
    slice: Option<usize>,
    name: Option<usize>,
}

/// Parse the task table, in file order.
/// Ids are unique (first row wins); a missing or empty Name falls back to the id.
pub fn parse_plan(md: &str) -> Vec<PlanTask> {
    let mut out: Vec<PlanTask> = Vec::new();
    let Some((header, cols)) = find_header(md) else {
        return out;
    };
    let mut seen = std::collections::HashSet::new();
    for line in md.lines().skip(header + 1).map(str::trim) {
        if !line.starts_with('|') {
            break; // the table ended
        }
        if !is_row(line) || out.len() >= MAX_PLAN_TASKS {
            continue;
        }
        if let Some(t) = task_from_cells(&cols, &split_cells(line)) {
            if seen.insert(t.id.clone()) {
                out.push(t);
            }
        }
    }
    out
}

fn is_row(line: &str) -> bool {
    line.starts_with('|') && line.len() <= MAX_LINE_BYTES
}

/// Line number and columns of the task table's header, which is always a table's
/// first row. A table naming both id and slice columns wins over an earlier one
/// that names only ids; without such a table the first id column is used.
fn find_header(md: &str) -> Option<(usize, Columns)> {
    let mut fallback = None;
    let mut in_table = false;
    for (i, line) in md.lines().map(str::trim).enumerate() {
        let opens_table = !in_table && is_row(line);
        in_table = line.starts_with('|');
        if !opens_table {
            continue;
        }
        let Some(cols) = header_columns(&split_cells(line)) else {
            continue;
        };
        if cols.slice.is_some() {
            return Some((i, cols));
        }
        fallback.get_or_insert((i, cols));
    }
    fallback
}

/// Distinct slice names in order of first appearance.
pub fn slice_order(tasks: &[PlanTask]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tasks
        .iter()
        .filter(|t| seen.insert(t.slice.as_str()))
        .map(|t| t.slice.clone())
        .collect()
}

fn split_cells(line: &str) -> Vec<&str> {
    let inner = line.strip_prefix('|').unwrap_or(line);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(str::trim).collect()
}

fn header_columns(cells: &[&str]) -> Option<Columns> {
    let find = |names: &[&str]| {
        cells
            .iter()
            .position(|c| names.contains(&c.to_lowercase().as_str()))
    };
    Some(Columns {
        id: find(&["task id", "id", "task"])?,
        slice: find(&["slice"]),
        name: find(&["name"]),
    })
}

fn is_separator(cells: &[&str]) -> bool {
    cells
        .iter()
        .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}

fn task_from_cells(c: &Columns, cells: &[&str]) -> Option<PlanTask> {
    if is_separator(cells) {
        return None;
    }
    let id: String = cells
        .get(c.id)?
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .take(MAX_ID_CHARS)
        .collect();
    // `.` and `..` are path parts, not ids.
    if matches!(id.as_str(), "" | "." | "..") {
        return None;
    }
    let text = |i: Option<usize>, max: usize| {
        i.and_then(|i| cells.get(i))
            .map(|s| display_text(s, max))
            .unwrap_or_default()
    };
    let slice = text(c.slice, MAX_SLICE_CHARS);
    let name = text(c.name, MAX_NAME_CHARS);
    Some(PlanTask {
        slice: if slice.is_empty() {
            NO_SLICE.into()
        } else {
            slice
        },
        name: if name.is_empty() { id.clone() } else { name },
        id,
    })
}

/// Control, bidi and other [`invisible`] characters dropped, so a name cannot
/// reorder or hide text on the page; then capped by characters and trimmed.
fn display_text(s: &str, max: usize) -> String {
    let s: String = s.chars().filter(|c| !invisible(*c)).take(max).collect();
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::visible::tests::{formatted, has_cf};
    use proptest::prelude::*;

    pub const SAMPLE: &str = "# Plan\n\nIntro | not a table\n\n\
| Task id | Slice | AC ids | Name | Files | Size | Properties | Status |\n\
|---|---|---|---|---|---|---|---|\n\
| T1 | S1 Walking skeleton | AC-1 | Review the model | a.rs | 0 | p | planned |\n\
| T2 | S2 Tasks | AC-2 | Parser | b.rs | 1 | p | planned |\n\
| T3 | S1 Walking skeleton | AC-3 | Third | c.rs | 1 | p | planned |\n\n\
| other | table |\n|---|---|\n| X | y |\n";

    #[test]
    fn parses_tasks_in_order_and_stops_at_table_end() {
        let t = parse_plan(SAMPLE);
        let ids: Vec<_> = t.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["T1", "T2", "T3"]);
        assert_eq!(t[0].name, "Review the model");
        assert_eq!(t[1].slice, "S2 Tasks");
    }

    #[test]
    fn slice_order_is_first_appearance() {
        assert_eq!(
            slice_order(&parse_plan(SAMPLE)),
            ["S1 Walking skeleton", "S2 Tasks"]
        );
    }

    #[test]
    fn missing_name_column_falls_back_to_id() {
        let md = "| Task id | Slice | Status |\n|---|---|---|\n| T9 | S1 | planned |\n";
        let t = parse_plan(md);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "T9");
    }

    #[test]
    fn empty_name_cell_falls_back_to_id() {
        let md = "| Task id | Slice | Name |\n|---|---|---|\n| T9 | S1 |   |\n";
        assert_eq!(parse_plan(md)[0].name, "T9");
    }

    #[test]
    fn ids_are_sanitised_and_bounded() {
        let long = "A".repeat(500);
        let md = format!("| id | slice | name |\n|-|-|-|\n| T1/../x y! | S | n |\n| {long} | S | n |\n| !!! | S | n |\n");
        let t = parse_plan(&md);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].id, "T1..xy");
        assert_eq!(t[1].id.len(), MAX_ID_CHARS);
    }

    #[test]
    fn duplicate_ids_keep_first_row() {
        let md = "| id | slice | name |\n|-|-|-|\n| T1 | A | first |\n| T1 | B | second |\n";
        let t = parse_plan(md);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "first");
    }

    #[test]
    fn row_count_is_capped() {
        let mut md = String::from("| id | slice | name |\n|-|-|-|\n");
        for i in 0..(MAX_PLAN_TASKS + 50) {
            md.push_str(&format!("| T{i} | S | n |\n"));
        }
        assert_eq!(parse_plan(&md).len(), MAX_PLAN_TASKS);
    }

    #[test]
    fn no_header_gives_nothing() {
        assert!(parse_plan("").is_empty());
        assert!(parse_plan("| a | b |\n|---|---|\n| 1 | 2 |").is_empty());
    }

    #[test]
    fn real_plan_parses_robustly() {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/plan/plan.md");
        let md = std::fs::read_to_string(p).expect("docs/plan/plan.md exists");
        let t = parse_plan(&md);
        assert!(t.iter().any(|t| t.id == "T54" && t.slice == "SH Hardening"));
        let mut ids = std::collections::HashSet::new();
        for t in &t {
            assert!(ids.insert(&t.id));
            assert!(!t.name.is_empty() && !t.slice.is_empty());
        }
    }

    #[test]
    fn a_header_is_accepted_only_on_a_tables_first_row() {
        let md = "| a | b |\n|---|---|\n| id | slice |\n| T1 | S1 |\n";
        assert!(parse_plan(md).is_empty());
    }

    #[test]
    fn an_earlier_table_with_an_id_column_does_not_shadow_the_task_table() {
        let md = "| id | finding |\n|-|-|\n| X1 | y |\n\n| Task id | Slice |\n|-|-|\n| T1 | S1 |\n";
        let ids: Vec<String> = parse_plan(md).into_iter().map(|t| t.id).collect();
        assert_eq!(ids, ["T1"]);
    }

    #[test]
    fn a_lone_table_without_a_slice_column_is_still_read() {
        let t = parse_plan("| id | name |\n|-|-|\n| T1 | n |\n");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].slice, NO_SLICE);
    }

    #[test]
    fn dot_and_dot_dot_ids_are_rejected() {
        let md = "| id | slice |\n|-|-|\n| . | S |\n| .. | S |\n| ./ | S |\n| T1 | S |\n";
        let ids: Vec<String> = parse_plan(md).into_iter().map(|t| t.id).collect();
        assert_eq!(ids, ["T1"]);
    }

    #[test]
    fn bidi_and_invisible_characters_leave_slice_and_name() {
        let md =
            "| id | slice | name |\n|-|-|-|\n| T1 | S\u{200b}1 | a\u{202e}b\u{2066}c\u{feff} |\n\
                  | T2 | \u{200f} | \u{ad}\u{e0041} |\n";
        let t = parse_plan(md);
        assert_eq!((t[0].slice.as_str(), t[0].name.as_str()), ("S1", "abc"));
        assert_eq!((t[1].slice.as_str(), t[1].name.as_str()), (NO_SLICE, "T2"));
    }

    fn cell() -> impl Strategy<Value = String> {
        "[A-Za-z0-9 ._/!-]{0,12}"
    }

    proptest! {
        #[test]
        fn never_panics_on_any_input(s in any::<String>()) {
            let t = parse_plan(&s);
            prop_assert!(t.len() <= MAX_PLAN_TASKS);
        }

        /// A fixed header puts the fuzz rows under a real task table, with the id
        /// column first, last or in the middle.
        #[test]
        fn rows_under_a_real_header_stay_bounded_and_safe(
            layout in 0usize..3,
            body in "(\\|[^\\n|]{0,8}){0,5}\\|?(\\n(\\|[^\\n|]{0,8}){0,5}\\|?){0,12}",
        ) {
            let header = ["| id | slice | name |", "| slice | name | id |", "| slice | id | name |"][layout];
            let t = parse_plan(&format!("{header}\n|-|-|-|\n{body}"));
            prop_assert!(t.len() <= MAX_PLAN_TASKS);
            let mut seen = std::collections::HashSet::new();
            for t in &t {
                prop_assert!(seen.insert(t.id.clone()));
                prop_assert!(t.id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')));
            }
        }

        /// Whatever column holds the id, a well-formed row is found under it.
        #[test]
        fn the_id_column_is_found_wherever_it_sits(layout in 0usize..3, n in 1usize..8) {
            let header = ["| id | slice | name |", "| slice | name | id |", "| slice | id | name |"][layout];
            let mut md = format!("{header}\n|-|-|-|\n");
            for i in 0..n {
                let cells = [format!("T{i}"), "S".to_string(), format!("n{i}")];
                let order = [[0, 1, 2], [1, 2, 0], [1, 0, 2]][layout];
                md.push_str(&format!("| {} | {} | {} |\n", cells[order[0]], cells[order[1]], cells[order[2]]));
            }
            let ids: Vec<String> = parse_plan(&md).into_iter().map(|t| t.id).collect();
            prop_assert_eq!(ids, (0..n).map(|i| format!("T{i}")).collect::<Vec<_>>());
        }

        #[test]
        fn never_panics_on_table_shaped_input(s in "(\\|[^\\n|]{0,8}){0,6}\\|?(\\n(\\|[^\\n|]{0,8}){0,6}\\|?){0,12}") {
            let _ = parse_plan(&s);
        }

        #[test]
        fn slice_order_equals_first_appearance(rows in prop::collection::vec((cell(), "[a-c]{1,2}", cell()), 0..20)) {
            let mut md = String::from("| Task id | Slice | Name |\n|---|---|---|\n");
            for (i, (_, slice, name)) in rows.iter().enumerate() {
                md.push_str(&format!("| T{i} | {slice} | {name} |\n"));
            }
            let order = slice_order(&parse_plan(&md));
            let mut expected: Vec<String> = Vec::new();
            for (_, slice, _) in &rows {
                if !expected.contains(slice) { expected.push(slice.clone()); }
            }
            prop_assert_eq!(order, expected);
        }

        #[test]
        fn missing_name_column_always_falls_back_to_id(n in 1usize..20, slice in "[a-c]{1,3}") {
            let mut md = String::from("| Task id | Slice |\n|---|---|\n");
            for i in 0..n { md.push_str(&format!("| T{i} | {slice} |\n")); }
            let t = parse_plan(&md);
            prop_assert_eq!(t.len(), n);
            for t in t { prop_assert_eq!(&t.name, &t.id); }
        }

        /// A table with no slice column, whose first row and later rows may name `id`.
        #[test]
        fn an_earlier_table_never_shadows_the_task_table(
            earlier in prop::collection::vec(
                prop::collection::vec(prop::sample::select(vec!["id", "task", "Task id", "name", "x", "---"]), 1..4),
                0..6,
            ),
            mid in prop::collection::vec(prop::sample::select(vec!["id", "slice", "x"]), 1..4),
            n in 1usize..8,
        ) {
            let mut before = String::new();
            for row in &earlier { before.push_str(&format!("| {} |\n", row.join(" | "))); }
            // A header-shaped row below a table's first row is never a header.
            before.push_str(&format!("| other |\n| {} |\n\n", mid.join(" | ")));
            let mut tasks = String::from("| Task id | Slice | Name |\n|---|---|---|\n");
            for i in 0..n { tasks.push_str(&format!("| T{i} | S | n{i} |\n")); }
            prop_assert_eq!(parse_plan(&format!("{before}{tasks}")), parse_plan(&tasks));
            prop_assert_eq!(parse_plan(&tasks).len(), n);
        }

        #[test]
        fn a_dot_or_dot_dot_id_is_rejected(
            a in "[!/ *`]{0,3}",
            b in "[!/ *`]{0,3}",
            c in "[!/ *`]{0,3}",
            two in any::<bool>(),
        ) {
            let second = if two { "." } else { "" };
            let md = format!("| id | slice |\n|-|-|\n| {a}.{b}{second}{c} | s |\n");
            prop_assert!(parse_plan(&md).is_empty());
        }

        #[test]
        fn no_format_character_leaves_a_plan_row(id in formatted(), slice in formatted(), name in formatted()) {
            let cell = |s: String| s.replace(['|', '\n'], "");
            let md = format!("| id | slice | name |\n|-|-|-|\n| T{} | {} | {} |\n", cell(id), cell(slice), cell(name));
            for t in parse_plan(&md) {
                for field in [&t.id, &t.slice, &t.name] {
                    prop_assert!(!has_cf(field), "{:?}", field);
                }
            }
        }

        #[test]
        fn cleaning_a_plan_cell_is_idempotent(
            text in formatted(),
            max in prop::sample::select(vec![0, 1, 8, MAX_SLICE_CHARS, MAX_NAME_CHARS]),
        ) {
            let once = display_text(&text, max);
            prop_assert!(!has_cf(&once), "{:?}", once);
            prop_assert_eq!(display_text(&once, max), once.clone());
        }

        #[test]
        fn ids_stay_in_safe_charset(id in any::<String>()) {
            let md = format!("| id | slice | name |\n|-|-|-|\n| {} | s | n |\n", id.replace(['|', '\n', '\r'], ""));
            for t in parse_plan(&md) {
                prop_assert!(!t.id.is_empty() && t.id.chars().count() <= MAX_ID_CHARS);
                prop_assert!(t.id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')));
            }
        }
    }
}
