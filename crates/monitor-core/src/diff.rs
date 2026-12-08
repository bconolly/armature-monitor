//! Bounded line diff for the code panel gutter. Pure; no IO.
//!
//! Lines split on `\n`. An empty text has no lines, and a trailing newline
//! adds none when both sides end alike (empty or newline-terminated); when
//! only one of two non-empty sides ends with it, the empty last line stays so
//! the change is visible. With one side empty there is no such pair, so the
//! rows of `""` against `"a"` and against `"a\n"` are the same. Inputs beyond the caps fall back to a whole replace,
//! cut to [`MAX_ROWS_OUT`] rows, which keeps the cost bounded.

use serde::{Deserialize, Serialize};

/// Most lines accepted per side before falling back to a whole replace.
pub const MAX_LINES: usize = 2000;
/// Longest line in bytes accepted before falling back to a whole replace.
pub const MAX_LINE_LEN: usize = 4096;
/// Most rows one diff returns: every line of two inputs at the line cap.
pub const MAX_ROWS_OUT: usize = 2 * MAX_LINES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Context,
    Added,
    Removed,
}

/// One gutter row. Line numbers are 1-based: `old_no` is absent for added
/// lines and `new_no` for removed lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
}

/// The rows of a diff, and how many were left out beyond [`MAX_ROWS_OUT`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub lines: Vec<DiffLine>,
    pub omitted: usize,
}

/// Diff `old` against `new`. Never panics; cost is bounded by the caps.
pub fn diff(old: &str, new: &str) -> Diff {
    let (a, b) = sides(old, new);
    if over_cap(&a) || over_cap(&b) {
        return whole_replace(&a, &b);
    }
    Diff {
        lines: line_diff(&a, &b),
        omitted: 0,
    }
}

fn sides<'a>(old: &'a str, new: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let ends_alike = |s: &str| s.is_empty() || s.ends_with('\n');
    let shared = ends_alike(old) && ends_alike(new);
    let split = |s: &'a str| -> Vec<&'a str> {
        if s.is_empty() {
            return Vec::new();
        }
        let body = s.strip_suffix('\n').filter(|_| shared).unwrap_or(s);
        body.split('\n').collect()
    };
    (split(old), split(new))
}

fn line_diff<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<DiffLine> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut cur = Cursor::default();
    for t in &a[..pre] {
        cur.push(&mut out, DiffKind::Context, t);
    }
    lcs_middle(ma, mb, &mut cur, &mut out);
    for t in &a[a.len() - suf..] {
        cur.push(&mut out, DiffKind::Context, t);
    }
    out
}

fn over_cap(lines: &[&str]) -> bool {
    lines.len() > MAX_LINES || lines.iter().any(|l| l.len() > MAX_LINE_LEN)
}

/// All of `a` removed, then all of `b` added. Over the cap each side keeps at
/// least half the rows (or all it has), so neither is cut out of sight.
fn whole_replace(a: &[&str], b: &[&str]) -> Diff {
    let removed = a.len().min(MAX_ROWS_OUT - b.len().min(MAX_ROWS_OUT / 2));
    let added = b.len().min(MAX_ROWS_OUT - removed);
    let mut out = Vec::with_capacity(removed + added);
    let mut cur = Cursor::default();
    for t in &a[..removed] {
        cur.push(&mut out, DiffKind::Removed, t);
    }
    for t in &b[..added] {
        cur.push(&mut out, DiffKind::Added, t);
    }
    Diff {
        lines: out,
        omitted: a.len() - removed + (b.len() - added),
    }
}

/// Running 1-based line counters for each side.
#[derive(Default)]
struct Cursor {
    old: u32,
    new: u32,
}

impl Cursor {
    fn push(&mut self, out: &mut Vec<DiffLine>, kind: DiffKind, text: &str) {
        let old_no = (kind != DiffKind::Added).then(|| {
            self.old = self.old.saturating_add(1);
            self.old
        });
        let new_no = (kind != DiffKind::Removed).then(|| {
            self.new = self.new.saturating_add(1);
            self.new
        });
        out.push(DiffLine {
            kind,
            text: text.to_owned(),
            old_no,
            new_no,
        });
    }
}

/// LCS over the differing middle. Both sides are at most `MAX_LINES`, so the
/// table is at most ~4M `u16` cells; lines are compared by interned id so the
/// per-cell cost is constant regardless of line length.
fn lcs_middle<'a>(a: &[&'a str], b: &[&'a str], cur: &mut Cursor, out: &mut Vec<DiffLine>) {
    if a.is_empty() || b.is_empty() {
        for t in a {
            cur.push(out, DiffKind::Removed, t);
        }
        for t in b {
            cur.push(out, DiffKind::Added, t);
        }
        return;
    }
    let mut ids = std::collections::HashMap::<&str, u32>::new();
    let mut intern = |s: &'a str| -> u32 {
        let next = ids.len() as u32;
        *ids.entry(s).or_insert(next)
    };
    let ia: Vec<u32> = a.iter().map(|s| intern(s)).collect();
    let ib: Vec<u32> = b.iter().map(|s| intern(s)).collect();
    let w = b.len() + 1;
    let mut t = vec![0u16; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            t[i * w + j] = if ia[i] == ib[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if ia[i] == ib[j] {
            cur.push(out, DiffKind::Context, a[i]);
            i += 1;
            j += 1;
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            cur.push(out, DiffKind::Removed, a[i]);
            i += 1;
        } else {
            cur.push(out, DiffKind::Added, b[j]);
            j += 1;
        }
    }
    for t in &a[i..] {
        cur.push(out, DiffKind::Removed, t);
    }
    for t in &b[j..] {
        cur.push(out, DiffKind::Added, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
        diff(old, new).lines
    }

    /// The lines each side of a diff is expected to hold, written apart from
    /// `sides`.
    fn logical<'a>(text: &'a str, other: &str) -> Vec<&'a str> {
        let mut lines: Vec<&str> = text.split('\n').collect();
        let other_ends_alike = other.is_empty() || other.ends_with('\n');
        if text.is_empty() || (text.ends_with('\n') && other_ends_alike) {
            lines.pop();
        }
        lines
    }

    fn side(d: &[DiffLine], drop: DiffKind) -> Vec<&str> {
        d.iter()
            .filter(|l| l.kind != drop)
            .map(|l| l.text.as_str())
            .collect()
    }

    /// Applying `d`: the side it describes, with the trailing newline both
    /// texts share put back.
    fn restore(d: &[DiffLine], drop: DiffKind, old: &str, new: &str) -> String {
        let mut text = rebuild(d, drop);
        if old.ends_with('\n') && new.ends_with('\n') {
            text.push('\n');
        }
        text
    }

    fn rebuild(d: &[DiffLine], drop: DiffKind) -> String {
        d.iter()
            .filter(|l| l.kind != drop)
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn kinds(d: &[DiffLine]) -> Vec<DiffKind> {
        d.iter().map(|l| l.kind).collect()
    }

    #[test]
    fn single_line_change_is_removed_then_added_around_context() {
        let d = diff_lines("a\nb\nc", "a\nx\nc");
        use DiffKind::*;
        assert_eq!(kinds(&d), [Context, Removed, Added, Context]);
        assert_eq!((d[1].old_no, d[1].new_no), (Some(2), None));
        assert_eq!((d[2].old_no, d[2].new_no), (None, Some(2)));
        assert_eq!((d[3].old_no, d[3].new_no), (Some(3), Some(3)));
    }

    #[test]
    fn insertion_and_deletion() {
        use DiffKind::*;
        assert_eq!(
            kinds(&diff_lines("a\nc", "a\nb\nc")),
            [Context, Added, Context]
        );
        assert_eq!(
            kinds(&diff_lines("a\nb\nc", "a\nc")),
            [Context, Removed, Context]
        );
    }

    #[test]
    fn empty_old_adds_everything() {
        let d = diff_lines("", "x\ny");
        assert_eq!(rebuild(&d, DiffKind::Removed), "x\ny");
        assert_eq!(rebuild(&d, DiffKind::Added), "");
    }

    #[test]
    fn over_line_cap_is_whole_replace() {
        let old = "a\n".repeat(MAX_LINES + 1);
        let d = diff_lines(&old, "a\na");
        let n_old = old.split('\n').count();
        assert_eq!(
            d.iter().filter(|l| l.kind == DiffKind::Removed).count(),
            n_old
        );
        assert_eq!(d.iter().filter(|l| l.kind == DiffKind::Added).count(), 2);
        assert!(d.iter().all(|l| l.kind != DiffKind::Context));
    }

    #[test]
    fn over_length_cap_is_whole_replace() {
        let long = "x".repeat(MAX_LINE_LEN + 1);
        let d = diff_lines(&long, &long);
        assert_eq!(kinds(&d), [DiffKind::Removed, DiffKind::Added]);
    }

    #[test]
    fn hostile_max_size_input_is_fast() {
        // Every 100th line is shared and sits mid-file, so neither the prefix
        // nor the suffix trim reaches it: only the LCS table can find it.
        let n = MAX_LINES - 1;
        let line = |side: &str, i: usize| {
            if i % 100 == 50 {
                format!("shared{i}\n")
            } else {
                format!("{side}{i}\n")
            }
        };
        let a: String = (0..n).map(|i| line("a", i)).collect();
        let b: String = (0..n).map(|i| line("b", i)).collect();
        let start = std::time::Instant::now();
        let d = diff_lines(&a, &b);
        assert!(start.elapsed().as_secs() < 5);
        let shared = (0..n).filter(|i| i % 100 == 50).count();
        let count = |k| d.iter().filter(|l| l.kind == k).count();
        assert_eq!(count(DiffKind::Context), shared);
        assert_eq!(count(DiffKind::Removed), n - shared);
        assert_eq!(count(DiffKind::Added), n - shared);
        assert_eq!(d.len(), 2 * n - shared);
        assert!(restore(&d, DiffKind::Removed, &a, &b) == b);
    }

    #[test]
    fn an_empty_old_text_has_no_phantom_removed_line() {
        assert_eq!(kinds(&diff_lines("", "x\ny\n")), [DiffKind::Added; 2]);
        assert_eq!(kinds(&diff_lines("x\n", "")), [DiffKind::Removed]);
        assert_eq!(kinds(&diff_lines("", "\n")), [DiffKind::Added]);
        assert!(diff_lines("", "").is_empty());
    }

    #[test]
    fn a_shared_trailing_newline_is_no_context_row_but_a_changed_one_shows() {
        use DiffKind::*;
        assert_eq!(kinds(&diff_lines("a\n", "a\n")), [Context]);
        assert_eq!(kinds(&diff_lines("a", "a\n")), [Context, Added]);
        assert_eq!(kinds(&diff_lines("a\n", "a")), [Context, Removed]);
    }

    #[test]
    fn line_numbers_saturate() {
        let mut cur = Cursor {
            old: u32::MAX,
            new: u32::MAX,
        };
        let mut out = Vec::new();
        cur.push(&mut out, DiffKind::Context, "a");
        assert_eq!(
            (out[0].old_no, out[0].new_no),
            (Some(u32::MAX), Some(u32::MAX))
        );
    }

    const CASES: u32 = 256;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(CASES))]

        #[test]
        fn round_trip(old in "[ab\n]{0,60}", new in "[ab\n]{0,60}") {
            let d = diff_lines(&old, &new);
            // Line numbers count each side's own rows, one by one from 1.
            let olds: Vec<_> = d.iter().filter_map(|l| l.old_no).collect();
            let news: Vec<_> = d.iter().filter_map(|l| l.new_no).collect();
            prop_assert_eq!(olds, (1..=logical(&old, &new).len() as u32).collect::<Vec<_>>());
            prop_assert_eq!(news, (1..=logical(&new, &old).len() as u32).collect::<Vec<_>>());
            for l in &d {
                prop_assert_eq!(l.old_no.is_some(), l.kind != DiffKind::Added);
                prop_assert_eq!(l.new_no.is_some(), l.kind != DiffKind::Removed);
            }
            prop_assert_eq!(side(&d, DiffKind::Added), logical(&old, &new));
            prop_assert_eq!(side(&d, DiffKind::Removed), logical(&new, &old));
            // With text on both sides, applying the diff is exact to the byte.
            if !old.is_empty() && !new.is_empty() {
                prop_assert_eq!(restore(&d, DiffKind::Added, &old, &new), old.clone());
                prop_assert_eq!(restore(&d, DiffKind::Removed, &old, &new), new);
            }
        }

        #[test]
        fn an_empty_old_text_gives_only_added_rows(new in "[ab\n]{0,60}") {
            let d = diff_lines("", &new);
            prop_assert!(d.iter().all(|l| l.kind == DiffKind::Added));
            prop_assert_eq!(side(&d, DiffKind::Removed), logical(&new, ""));
        }

        #[test]
        fn rows_never_exceed_the_cap(
            n in 0usize..9000,
            m in 0usize..9000,
            old_line in "[a\n]{1,3}",
            new_line in "[ab\n]{1,3}",
        ) {
            let (old, new) = (old_line.repeat(n), new_line.repeat(m));
            let got = diff(&old, &new);
            prop_assert!(got.lines.len() <= MAX_ROWS_OUT, "{}", got.lines.len());
            let (a, b) = (logical(&old, &new).len(), logical(&new, &old).len());
            if a.max(b) > MAX_LINES {
                // A whole replace: each line is either shown or counted.
                prop_assert_eq!(got.lines.len() + got.omitted, a + b);
                prop_assert_eq!(got.lines.len(), (a + b).min(MAX_ROWS_OUT));
                prop_assert!(b == 0 || got.lines.iter().any(|l| l.kind == DiffKind::Added));
            } else {
                prop_assert_eq!(got.omitted, 0);
            }
        }

        #[test]
        fn identical_is_context_only(s in "[ab\n]{0,60}") {
            let d = diff_lines(&s, &s);
            prop_assert!(d.iter().all(|l| l.kind == DiffKind::Context));
        }

        #[test]
        fn never_panics(old in "(?s).{0,200}", new in "(?s).{0,200}") {
            let _ = diff_lines(&old, &new);
        }

        #[test]
        fn over_cap_falls_back(extra in 1usize..20, other in "[ab\n]{0,30}") {
            let big = "a\n".repeat(MAX_LINES + extra);
            let d = diff_lines(&big, &other);
            prop_assert!(d.iter().all(|l| l.kind != DiffKind::Context));
            prop_assert_eq!(side(&d, DiffKind::Added), logical(&big, &other));
            prop_assert_eq!(side(&d, DiffKind::Removed), logical(&other, &big));
            if !other.is_empty() {
                prop_assert_eq!(restore(&d, DiffKind::Added, &big, &other), big.clone());
                prop_assert_eq!(restore(&d, DiffKind::Removed, &big, &other), other.clone());
            }
        }
    }
}
