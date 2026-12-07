//! Bounded line diff for the code panel gutter. Pure; no IO.
//!
//! Lines split on `\n` (so a trailing newline yields a final empty line and
//! an empty text is one empty line). Inputs beyond the caps fall back to a
//! whole replace, which keeps the cost bounded and the round trip exact.

use serde::{Deserialize, Serialize};

/// Most lines accepted per side before falling back to a whole replace.
pub const MAX_LINES: usize = 2000;
/// Longest line in bytes accepted before falling back to a whole replace.
pub const MAX_LINE_LEN: usize = 4096;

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

/// Diff `old` against `new`. Never panics; cost is bounded by the caps.
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    if over_cap(&a) || over_cap(&b) {
        return whole_replace(&a, &b);
    }
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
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

fn whole_replace(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut cur = Cursor::default();
    for t in a {
        cur.push(&mut out, DiffKind::Removed, t);
    }
    for t in b {
        cur.push(&mut out, DiffKind::Added, t);
    }
    out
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
            self.old += 1;
            self.old
        });
        let new_no = (kind != DiffKind::Removed).then(|| {
            self.new += 1;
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
        let a: String = (0..MAX_LINES - 1).map(|i| format!("a{i}\n")).collect();
        let b: String = (0..MAX_LINES - 1).map(|i| format!("b{i}\n")).collect();
        let start = std::time::Instant::now();
        let d = diff_lines(&a, &b);
        assert!(start.elapsed().as_secs() < 5);
        assert!(rebuild(&d, DiffKind::Removed) == b);
    }

    const CASES: u32 = 256;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(CASES))]

        #[test]
        fn round_trip(old in "[ab\n]{0,60}", new in "[ab\n]{0,60}") {
            let d = diff_lines(&old, &new);
            prop_assert_eq!(rebuild(&d, DiffKind::Added), old);
            prop_assert_eq!(rebuild(&d, DiffKind::Removed), new);
        }

        #[test]
        fn identical_is_context_only(s in "[ab\n]{0,60}") {
            let d = diff_lines(&s, &s);
            prop_assert!(d.iter().all(|l| l.kind == DiffKind::Context));
        }

        #[test]
        fn never_panics(old in ".*", new in ".*") {
            let _ = diff_lines(&old, &new);
        }

        #[test]
        fn over_cap_falls_back(extra in 1usize..20, other in "[ab\n]{0,30}") {
            let big = "a\n".repeat(MAX_LINES + extra);
            let d = diff_lines(&big, &other);
            prop_assert!(d.iter().all(|l| l.kind != DiffKind::Context));
            prop_assert_eq!(rebuild(&d, DiffKind::Added), big);
            prop_assert_eq!(rebuild(&d, DiffKind::Removed), other);
        }
    }
}
