//! Pattern matchers over a char slice. Each returns the end index of a match
//! starting at `i`; the caller decides what to keep.

pub(super) fn starts_with_ci(c: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for p in pat.chars() {
        match c.get(k) {
            Some(ch) if ch.to_ascii_lowercase() == p => k += 1,
            _ => return false,
        }
    }
    true
}

pub(super) fn starts_with(c: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for p in pat.chars() {
        match c.get(k) {
            Some(&ch) if ch == p => k += 1,
            _ => return false,
        }
    }
    true
}

pub(super) fn run_len(c: &[char], from: usize, pred: impl Fn(char) -> bool) -> usize {
    c[from.min(c.len())..]
        .iter()
        .take_while(|&&ch| pred(ch))
        .count()
}

/// `sk-`, `ghp_`-family, `github_pat_` and `AKIA`/`ASIA` key shapes.
pub(super) fn token_shape(c: &[char], i: usize) -> Option<usize> {
    type Pred = fn(char) -> bool;
    let key_char: Pred = |ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
    let alnum: Pred = |ch| ch.is_ascii_alphanumeric() || ch == '_';
    let upper_digit: Pred = |ch| ch.is_ascii_uppercase() || ch.is_ascii_digit();
    let shapes: [(&str, usize, Pred); 9] = [
        ("sk-", 16, key_char),
        ("ghp_", 20, alnum),
        ("gho_", 20, alnum),
        ("ghs_", 20, alnum),
        ("ghu_", 20, alnum),
        ("ghr_", 20, alnum),
        ("github_pat_", 20, alnum),
        ("AKIA", 16, upper_digit),
        ("ASIA", 16, upper_digit),
    ];
    for (prefix, min, pred) in shapes {
        if starts_with(c, i, prefix) {
            let start = i + prefix.chars().count();
            let n = run_len(c, start, pred);
            if n >= min {
                return Some(start + n);
            }
        }
    }
    None
}

/// `Bearer <20+ token chars>` (case-insensitive scheme).
pub(super) fn bearer(c: &[char], i: usize) -> Option<usize> {
    if !starts_with_ci(c, i, "bearer") {
        return None;
    }
    let mut j = i + 6;
    let ws = run_len(c, j, |ch| ch == ' ' || ch == '\t');
    if ws == 0 {
        return None;
    }
    j += ws;
    let n = run_len(c, j, |ch| {
        ch.is_ascii_alphanumeric() || "._~+/=-".contains(ch)
    });
    (n >= 20).then_some(j + n)
}

/// Medicare-like: a lone run of 10, 11 or 16 digits (Medicare, IHI), or digit
/// groups `dddd ddddd d` or `dddd dddd dddd dddd` (space or hyphen separated).
pub(super) fn medicare_like(c: &[char], i: usize) -> Option<usize> {
    let is_digit = |ch: char| ch.is_ascii_digit();
    let n = run_len(c, i, is_digit);
    match n {
        10 | 11 | 16 => Some(i + n),
        4 => grouped(c, i, &[4, 5, 1]).or_else(|| grouped(c, i, &[4, 4, 4, 4])),
        _ => None,
    }
}

/// Digit groups of the given sizes separated by single spaces or hyphens,
/// with no digit directly before or after. Returns the end index.
pub(super) fn grouped(c: &[char], i: usize, sizes: &[usize]) -> Option<usize> {
    let mut k = i;
    for (g, &size) in sizes.iter().enumerate() {
        if g > 0 {
            if !matches!(c.get(k), Some(' ') | Some('-')) {
                return None;
            }
            k += 1;
        }
        if run_len(c, k, |ch| ch.is_ascii_digit()) != size {
            return None;
        }
        k += size;
    }
    Some(k)
}

/// Length of a run of value characters up to whitespace or a closing delimiter.
pub(super) fn bare_run(c: &[char], from: usize) -> usize {
    run_len(c, from, |ch| {
        !ch.is_whitespace() && !matches!(ch, ',' | ';' | ')' | '}' | ']' | '"' | '\'')
    })
}
