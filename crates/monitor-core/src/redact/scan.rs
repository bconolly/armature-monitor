//! Pattern matchers over a char slice. Each returns the end index of a match
//! starting at `i`; the caller decides what to keep.

use super::{tokens, IDENT_SCAN_CAP, MARK};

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
    let shapes: [(&str, usize, Pred); 10] = [
        ("AGE-SECRET-KEY-", 40, upper_digit),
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

/// Whether something was removed just before position `j`.
pub(super) fn removed_at(breaks: &[bool], j: usize) -> bool {
    breaks.get(j) == Some(&true)
}

/// `Bearer <20+ token chars>` (case-insensitive scheme). The blank may be one
/// of the characters that were removed.
pub(super) fn bearer(c: &[char], i: usize, breaks: &[bool]) -> Option<usize> {
    if !starts_with_ci(c, i, "bearer") {
        return None;
    }
    let mut j = i + 6;
    let ws = run_len(c, j, is_inline_space);
    if ws == 0 && !removed_at(breaks, j) {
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

/// Returns `(keep_end, end)`: `c[i..keep_end]` is kept verbatim and
/// `c[keep_end..end]` is replaced. `end > i` always. `end == keep_end` means
/// the value was already our marker: the whole match is kept as is.
///
/// `breaks[k]` says something was removed just before `c[k]`; it may be empty.
pub(super) fn match_at(
    c: &[char],
    i: usize,
    prev: Option<char>,
    breaks: &[bool],
) -> Option<(usize, usize)> {
    // Block and URL shapes have no word boundary: gluing a letter in front of
    // `-----BEGIN` or `://` must not hide the secret.
    if let Some(end) = pem_block(c, i) {
        return Some((i, end));
    }
    if let Some(m) = url_userinfo(c, i) {
        return Some(m);
    }
    // Token shapes with a long distinctive prefix need no boundary either.
    if let Some(m) = tokens::basic_auth(c, i, breaks).or_else(|| tokens::curl_user(c, i, prev)) {
        return Some(m);
    }
    if let Some(end) = tokens::jwt(c, i)
        .or_else(|| tokens::stripe(c, i))
        .or_else(|| tokens::slack(c, i))
    {
        return Some((i, end));
    }
    let boundary = !prev.is_some_and(char::is_alphanumeric);
    if boundary {
        if let Some(end) = token_shape(c, i)
            .or_else(|| bearer(c, i, breaks))
            .or_else(|| medicare_like(c, i))
        {
            return Some((i, end));
        }
    }
    assignment(c, i)
}

const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_END: &str = "-----END ";
const PEM_DASHES: &str = "-----";
/// A PEM label (`RSA PRIVATE KEY`) is short; a longer run is not a header.
const PEM_LABEL_CAP: usize = 40;

/// If `c[at..]` is `prefix`, a label naming a private key, then `-----`,
/// returns the index after the dashes.
fn pem_line(c: &[char], at: usize, prefix: &str) -> Option<usize> {
    if !starts_with(c, at, prefix) {
        return None;
    }
    let start = at + prefix.len();
    let n = run_len(c, start, |ch| ch.is_ascii_uppercase() || ch == ' ');
    let end = start + n;
    if n > PEM_LABEL_CAP || !starts_with(c, end, PEM_DASHES) {
        return None;
    }
    let label: String = c[start..end].iter().collect();
    label
        .contains("PRIVATE KEY")
        .then_some(end + PEM_DASHES.len())
}

/// A PEM private key block, from its BEGIN line through the END line, or to
/// the end of the input when no END line follows (a block cut by the cap).
fn pem_block(c: &[char], i: usize) -> Option<usize> {
    let body = pem_line(c, i, PEM_BEGIN)?;
    let end = (body..c.len()).find_map(|k| pem_line(c, k, PEM_END));
    Some(end.unwrap_or(c.len()))
}

/// `://user:password@host`: keeps the scheme and user, redacts the password.
/// The password runs to the last `@` before a path, query, quote or space, so
/// an unescaped `@` inside it cannot leave a tail behind.
fn url_userinfo(c: &[char], i: usize) -> Option<(usize, usize)> {
    if !starts_with(c, i, "://") {
        return None;
    }
    let start = i + 3;
    let n = run_len(c, start, |ch| {
        !ch.is_whitespace() && !matches!(ch, '/' | '?' | '#' | '"' | '\'' | '<' | '>' | '\\')
    });
    let run = &c[start..start + n];
    let (colon, at) = match run.iter().rposition(|&ch| ch == '@') {
        Some(at) => {
            let colon = run[..at].iter().position(|&ch| ch == ':')?;
            // The run stopped on a path delimiter, so a raw `@` further on may
            // still belong to the password (`p@ss/word@host`).
            let stopped = matches!(c.get(start + n), Some('/' | '?' | '#' | '\\'));
            if !stopped {
                (colon, at)
            } else if let Some(end) = cut_window_end(c, start) {
                (colon, end)
            } else {
                (colon, last_at(c, start).filter(|&w| w > at).unwrap_or(at))
            }
        }
        None => wide_userinfo(c, start, n)?,
    };
    let (keep_end, end) = (start + colon + 1, start + at);
    if end == keep_end {
        return None;
    }
    if starts_with(c, keep_end, MARK) && end == keep_end + MARK.len() {
        return Some((end, end));
    }
    Some((keep_end, end))
}

/// How far past the delimiters a password is looked for.
const URL_WIDE_CAP: usize = 256;

fn is_token_end(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>')
}

/// Length of the token from `start` to whitespace, a quote or an angle
/// bracket, looking at most `URL_WIDE_CAP` chars.
fn token_window(c: &[char], start: usize) -> usize {
    run_len(&c[..(start + URL_WIDE_CAP).min(c.len())], start, |ch| {
        !is_token_end(ch)
    })
}

/// Offset from `start` of the last `@` in the token window.
fn last_at(c: &[char], start: usize) -> Option<usize> {
    let wide = token_window(c, start);
    c[start..start + wide].iter().rposition(|&ch| ch == '@')
}

/// When the token window was cut short by the cap (the token goes on), the
/// offset from `start` of the real end of the token: a password may run to
/// it, so it is all redacted. The match consumes it, so the scan stays linear.
fn cut_window_end(c: &[char], start: usize) -> Option<usize> {
    let wide = token_window(c, start);
    let cut = wide == URL_WIDE_CAP && c.get(start + wide).is_some_and(|&ch| !is_token_end(ch));
    cut.then(|| run_len(c, start, |ch| !is_token_end(ch)))
}

/// A raw `/`, `?`, `#` or `\` in a password ends the run early. When the run
/// holds a `:`, look on, to whitespace, a quote or an angle bracket, for the
/// last `@`. Returns `(colon, at)` as offsets from `start`.
fn wide_userinfo(c: &[char], start: usize, run: usize) -> Option<(usize, usize)> {
    let colon = c[start..start + run].iter().position(|&ch| ch == ':')?;
    if let Some(end) = cut_window_end(c, start) {
        return Some((colon, end));
    }
    if let Some(at) = last_at(c, start) {
        return (at > colon).then_some((colon, at));
    }
    // Neither an `@` nor a cut window: `host:8080/path`, a port, not userinfo.
    None
}

/// Links of a chained binding (`token = a = b = c`) followed past the first.
const CHAIN_CAP: usize = 8;

/// A binding, with the later links of a chain (`token = a = b`) taken too: a
/// secret copied into several names is as secret in each. Only a lone `=`
/// followed by a value chains, so `==`, `=>`, `=~` and a dangling `=` stay.
pub(super) fn assignment(c: &[char], i: usize) -> Option<(usize, usize)> {
    let (start, mut end) = binding(c, i)?;
    for _ in 0..CHAIN_CAP {
        // A value that swallowed its own trailing `=` (`a= b`) has the link.
        let eq = if end > 0 && c[end - 1] == '=' && c.get(end) != Some(&'=') {
            end - 1
        } else {
            end + run_len(c, end, is_inline_space)
        };
        if c.get(eq) != Some(&'=') || matches!(c.get(eq + 1), Some('=' | '>' | '~')) {
            break;
        }
        let v = eq + 1 + run_len(c, eq + 1, is_inline_space);
        match value_end(c, v, false) {
            Some((_, next)) if next > v => end = next,
            _ => break,
        }
    }
    Some((start, end))
}

/// `password|passwd|secret|token|api_key|apikey` (also as part of a longer
/// identifier, e.g. `DB_PASSWORD`) followed by `=` or `:`. Keeps the key and
/// separator, redacts the value, which may sit on the next indented line.
fn binding(c: &[char], i: usize) -> Option<(usize, usize)> {
    const KEYS: [&str; 12] = [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "access_key",
        "credential",
        "privatekey",
        // Matches inside `x-api-key` too.
        "api-key",
    ];
    let key = KEYS.iter().find(|k| starts_with_ci(c, i, k))?;
    let mut j = i + key.len();
    let lim = (j + IDENT_SCAN_CAP).min(c.len());
    while j < lim && (c[j].is_alphanumeric() || c[j] == '_' || c[j] == '-') {
        j += 1;
    }
    let name_end = j;
    if c.get(j) == Some(&'\\') && matches!(c.get(j + 1), Some('"')) {
        j += 2; // closing quote of a key inside an escaped JSON string
    } else if c.get(j) == Some(&'`') {
        j += run_len(c, j, |ch| ch == '`'); // closing run of a markdown span
    } else if matches!(c.get(j), Some('"' | '\'')) {
        j += 1; // closing quote of a JSON-style key
    }
    j = skip_subscript(c, name_end, j);
    j += run_len(c, j, is_inline_space);
    j = skip_operator(c, j);
    let colon = match c.get(j) {
        Some(&ch @ (':' | '=')) => ch == ':',
        _ => return None,
    };
    j += 1;
    let annotated = colon && !matches!(c.get(j), Some(':' | '=' | '>'));
    if matches!(c.get(j), Some('=') | Some('>')) {
        j += 1; // `==`, `:=`, `=>`
    }
    j += run_len(c, j, is_inline_space);
    if matches!(c.get(j)?, '\n' | '\r') {
        return next_line_value(c, j, key_indent(c, i));
    }
    let ki = key_indent(c, i);
    if let Some(end) = annotated.then(|| typed_value(c, j, ki)).flatten() {
        return Some((j, end));
    }
    let Some(v) = skip_tags(c, j) else {
        return Some(take_line(c, j, ki));
    };
    if matches!(c.get(v), Some('|' | '>')) {
        if let Some((_, end)) = block_scalar(c, v, ki) {
            return Some((j, end));
        }
    }
    // A `#` after blanks starts a comment, so the value is on the next line.
    let comment = c.get(v) == Some(&'#') && v > 0 && c[v - 1].is_whitespace();
    if v != j || comment {
        // A tag or anchor goes with its value: both are redacted.
        let inner = if matches!(c.get(v), Some('\n' | '\r')) {
            next_line_value(c, v, ki)
        } else if comment {
            let eol = v + run_len(c, v, |ch| ch != '\n' && ch != '\r');
            next_line_value(c, eol, ki)
        } else {
            value_end(c, v, false).map(|m| continue_value(c, v, m, ki))
        };
        if let Some((_, end)) = inner {
            return Some((j, end));
        }
    }
    let m = value_end(c, j, false)?;
    Some(continue_value(c, j, m, ki))
}

/// Steps over the `]` of a quoted subscript (`cfg["token"]`): the key's
/// closing quote lies between `name_end` and `j`. Without a quote the key is a
/// variable used as an index (`sessions[token]`), and `j` is returned as is.
pub(super) fn skip_subscript(c: &[char], name_end: usize, j: usize) -> usize {
    let k = j + run_len(c, j, is_inline_space);
    if j > name_end && c.get(k) == Some(&']') {
        k + 1
    } else {
        j
    }
}

/// Length of the compound assignment operator at `j` (`+=`, `-=`, `<<=`...).
pub(super) fn compound_op(c: &[char], j: usize) -> Option<usize> {
    const COMPOUND: [&str; 8] = ["+=", "??=", "||=", "&&=", ".=", "-=", "<<=", ">>="];
    COMPOUND
        .iter()
        .find(|op| starts_with(c, j, op))
        .map(|op| op.len())
}

/// Steps to the `=` of a compound assignment, or to the separator after the
/// mark of TypeScript's `key?:` and `key!:` and of make's `key ?=`. Anything
/// else is returned as is.
fn skip_operator(c: &[char], j: usize) -> usize {
    if let Some(len) = compound_op(c, j) {
        return j + len - 1;
    }
    let Some(&mark @ ('?' | '!')) = c.get(j) else {
        return j;
    };
    let k = j + 1 + run_len(c, j + 1, is_inline_space);
    match c.get(k) {
        Some(':') => k,
        Some('=') if mark == '?' => k,
        _ => j,
    }
}

/// A type annotation, and the calls around its value, are looked through this
/// far.
const TYPE_CAP: usize = 128;

/// The `=` that ends a type annotation starting at `j`. A comma, semicolon or
/// closing bracket outside the type's own brackets ends the binding first.
pub(super) fn type_end(c: &[char], j: usize) -> Option<usize> {
    // Not a quote (that is the value itself), and not our marker, or a chain
    // of `=` would lose one link on every pass.
    let first = *c.get(j)?;
    if !(first.is_alphabetic() || "&([*_".contains(first)) || starts_with(c, j, MARK) {
        return None;
    }
    let mut depth = 0usize;
    for k in j..(j + TYPE_CAP).min(c.len()) {
        match c[k] {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.checked_sub(1)?,
            '=' if depth == 0 => {
                return (!matches!(c.get(k + 1), Some('=' | '>'))).then_some(k);
            }
            '=' => {}
            ',' | ';' if depth > 0 => {}
            // Swift's `String!`, not the `!=` operator.
            '!' if c.get(k + 1) != Some(&'=') => {}
            ch if ch.is_alphanumeric() || "_&':.?|* \t".contains(ch) => {}
            _ => return None,
        }
    }
    None
}

/// Skips what may wrap a typed value (`&`, `*`, `Some(`, `String::from(`).
fn skip_wrappers(c: &[char], from: usize) -> usize {
    let window = &c[..(from + TYPE_CAP).min(c.len())];
    let mut j = from + run_len(window, from, |ch| ch == '&' || ch == '*');
    loop {
        let name = run_len(window, j, |ch| {
            ch.is_ascii_alphanumeric() || "_:.".contains(ch)
        });
        if window.get(j + name) != Some(&'(') {
            return j;
        }
        j += name + 1;
    }
}

/// The end of a typed binding's value (`KEY: &str = "x"`), where `j` starts
/// the type. The type goes with the value: in text that is not code, what
/// looks like a type may be the secret.
fn typed_value(c: &[char], j: usize, key_indent: usize) -> Option<usize> {
    let mut v = type_end(c, j)? + 1;
    v += run_len(c, v, is_inline_space);
    if matches!(c.get(v)?, '\n' | '\r') {
        return next_line_value(c, v, key_indent).map(|(_, end)| end);
    }
    let v = skip_wrappers(c, v);
    value_end(c, v, false).map(|m| continue_value(c, v, m, key_indent).1)
}

/// Tags and anchors longer than this in all are not walked.
const TAG_SCAN_CAP: usize = 256;

/// Skips YAML tags (`!!str`) and anchors (`&a`), and the blanks after them;
/// returns the index of what follows, or `None` when they run past
/// `TAG_SCAN_CAP`. A key inside a tag word is matched again from there, so the
/// walk is bounded to keep repeated tag words linear.
fn skip_tags(c: &[char], from: usize) -> Option<usize> {
    let window = &c[..(from + TAG_SCAN_CAP).min(c.len())];
    let mut j = from;
    while matches!(window.get(j), Some('!' | '&')) {
        j += run_len(window, j, |ch| !ch.is_whitespace());
        j += run_len(window, j, is_inline_space);
    }
    #[cfg(test)]
    tests::TAG_STEPS.with(|s| s.set(s.get() + (j - from)));
    (j < window.len() || window.len() == c.len()).then_some(j)
}

/// Fail closed on a value that cannot be read: the rest of its line, any PEM
/// block starting there and the deeper lines after it. The match consumes
/// them, so the scan stays linear.
fn take_line(c: &[char], j: usize, key_indent: usize) -> (usize, usize) {
    let eol = j + run_len(c, j, |ch| ch != '\n' && ch != '\r');
    continue_value(c, j, (j, extend_over_pem(c, j, eol)), key_indent)
}

/// A value that starts on the key line may go on over deeper lines: a plain
/// scalar that reaches the end of its line, or a quote left open. Those lines
/// are folded into the match, which then starts at the value, `j`.
fn continue_value(c: &[char], j: usize, m: (usize, usize), key_indent: usize) -> (usize, usize) {
    let (keep, end) = m;
    // Trailing blanks and a ` #comment` do not end the value's line.
    let mut eol = end + run_len(c, end, is_blank_char);
    if eol > end && c.get(eol) == Some(&'#') {
        eol += run_len(c, eol, |ch| ch != '\n' && ch != '\r');
    }
    // A quote known to be closed ends the value; in doubt, fold on.
    let closed = literal_end(c, j).is_some_and(|(_, closed)| closed);
    let Some(next) = next_line_start(c, eol).filter(|_| !closed) else {
        return m;
    };
    let run_end = indented_run_end(c, next, key_indent + 1, eol);
    if run_end > eol {
        (j, extend_over_pem(c, j, run_end))
    } else {
        (keep, end)
    }
}

/// Indent of the line holding the key at `i`, with lines split as
/// `next_line_start` does. A line start not found within a short look-back
/// counts as 0, which redacts more.
fn key_indent(c: &[char], i: usize) -> usize {
    let from = i.saturating_sub(IDENT_SCAN_CAP * 4);
    let start = c[from..i]
        .iter()
        .rposition(|&ch| ch == '\n' || ch == '\r')
        .map_or(if from == 0 { 0 } else { i }, |p| from + p + 1);
    run_len(c, start, is_blank_char).min(i - start)
}

/// Whitespace that does not end the line. Wider than `is_blank_char` so a
/// non-breaking or ideographic space after a separator cannot hide a value.
pub(super) fn is_inline_space(ch: char) -> bool {
    ch.is_whitespace() && ch != '\n' && ch != '\r'
}

fn is_blank_char(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

/// Index of the first char of the line after the one that ends at `eol`
/// (`\n`, `\r\n` or a lone `\r`), or `None` at the end of the input.
fn next_line_start(c: &[char], eol: usize) -> Option<usize> {
    match c.get(eol)? {
        '\n' => Some(eol + 1),
        // A lone CR is a line break too; not seeing it would leave the value.
        '\r' => Some(eol + 1 + usize::from(c.get(eol + 1) == Some(&'\n'))),
        _ => None,
    }
}

/// End of the last non-blank line, from `line` on, up to the first non-blank
/// line indented less than `base`. Blank lines do not end the run. `end` is
/// returned when no line qualifies. One pass over the lines, so the work is
/// linear in the text it covers.
fn indented_run_end(c: &[char], mut line: usize, base: usize, mut end: usize) -> usize {
    loop {
        let indent = run_len(c, line, is_blank_char);
        let body = line + indent;
        let eol = body + run_len(c, body, |ch| ch != '\n' && ch != '\r');
        if eol > body {
            if indent < base {
                return end;
            }
            end = eol;
        }
        match next_line_start(c, eol) {
            Some(next) => line = next,
            None => return end,
        }
    }
}

/// Indent of the first non-blank line from `line` on, if it is indented.
fn first_content_indent(c: &[char], mut line: usize) -> Option<usize> {
    loop {
        let indent = run_len(c, line, is_blank_char);
        let body = line + indent;
        let eol = body + run_len(c, body, |ch| ch != '\n' && ch != '\r');
        if eol > body {
            return (indent > 0).then_some(indent);
        }
        line = next_line_start(c, eol)?;
    }
}

/// A PEM block that starts inside `c[from..end]` and runs past `end` moves
/// `end` to its close, so a block whose END line is indented less than the
/// text around it is still taken whole.
fn extend_over_pem(c: &[char], from: usize, mut end: usize) -> usize {
    let mut k = from;
    while k < end {
        match pem_block(c, k) {
            Some(e) if e >= end => {
                end = e;
                break;
            }
            Some(e) => k = e,
            None => k += 1,
        }
    }
    end
}

/// YAML block scalar (`|`, `>`, with an optional chomping sign and indent
/// digit, then an optional comment) at `j`: every line indented deeper than
/// the key. The indent digit is ignored, so it can never narrow the run.
fn block_scalar(c: &[char], j: usize, key_indent: usize) -> Option<(usize, usize)> {
    let mut k = j + 1;
    for _ in 0..2 {
        if matches!(c.get(k), Some('+' | '-' | '0'..='9')) {
            k += 1;
        }
    }
    k += run_len(c, k, is_blank_char);
    if c.get(k) == Some(&'#') {
        k += run_len(c, k, |ch| ch != '\n' && ch != '\r');
    }
    let first_line = next_line_start(c, k).filter(|_| matches!(c.get(k), Some('\n' | '\r')))?;
    let base = first_content_indent(c, first_line)?.min(key_indent + 1);
    let end = indented_run_end(c, first_line, base, j);
    (end > j).then(|| (j, extend_over_pem(c, j, end)))
}

/// YAML puts a long value on the line after its key, indented under it. An
/// unindented next line is a sibling key or a list item, not a value.
fn next_line_value(c: &[char], nl: usize, key_indent: usize) -> Option<(usize, usize)> {
    let k = next_line_start(c, nl)?;
    let indent = run_len(c, k, |ch| ch == ' ' || ch == '\t');
    if indent == 0 {
        return None;
    }
    let start = k + indent;
    let (keep, end) = value_end(c, start, true)?;
    // Later lines deeper than the key belong to the same value. Even when the
    // first line is already our marker, so a hand-written leftover is covered.
    let rest = end + run_len(c, end, |ch| ch != '\n' && ch != '\r');
    let Some(next) = next_line_start(c, rest) else {
        return Some((keep, end));
    };
    let run_end = indented_run_end(c, next, indent.min(key_indent + 1), end);
    if run_end > end {
        return Some((start, extend_over_pem(c, start, run_end)));
    }
    Some((keep, end))
}

/// A PEM block that is a value, bare or inside one pair of quotes (`"`, `'`
/// or an escaped `\"`). Returns the end, past the closing quote if present.
/// The assignment matcher would otherwise take only the first word of it.
fn quoted_pem(c: &[char], j: usize) -> Option<usize> {
    let (open, close): (usize, &[char]) = match (c.get(j)?, c.get(j + 1)) {
        ('\\', Some('"')) => (2, &['\\', '"']),
        ('"', _) => (1, &['"']),
        ('\'', _) => (1, &['\'']),
        _ => (0, &[]),
    };
    let end = pem_block(c, j + open)?;
    let closed = open > 0 && c[end..].starts_with(close);
    Some(if closed { end + close.len() } else { end })
}

/// End of a quoted value that opens at `j` (`"`, `'` or an escaped `\"`), and
/// whether its closing quote was found. A value is cut at a newline, so an
/// open quote is reported as not closed.
pub(super) fn quoted_end(c: &[char], j: usize) -> Option<(usize, bool)> {
    let first = *c.get(j)?;
    if first == '\\' && c.get(j + 1) == Some(&'"') {
        // Escaped JSON string value: \"x\". The terminator is `\"` with
        // exactly one backslash; a longer run (`\\\"`) is an escaped quote
        // inside the value. Runs of backslashes are skipped whole.
        let mut k = j + 2;
        loop {
            match c.get(k) {
                None | Some('\n') => return Some((k, false)),
                Some('\\') => {
                    let n = run_len(c, k, |ch| ch == '\\');
                    if n == 1 && c.get(k + 1) == Some(&'"') {
                        return Some((k + 2, true));
                    }
                    k += n;
                    // An odd run ends in a backslash that carries the next
                    // char, a line break too.
                    if n % 2 == 1 {
                        k += break_len(c, k);
                    }
                }
                Some(_) => k += 1,
            }
        }
    }
    if first != '"' && first != '\'' {
        return None;
    }
    let mut k = j + 1;
    loop {
        match c.get(k) {
            None | Some('\n') => return Some((k.min(c.len()), false)),
            Some('\\') => k += backslash_len(c, k),
            // YAML escapes a single quote inside single quotes by doubling it.
            Some('\'') if first == '\'' && c.get(k + 1) == Some(&'\'') => k += 2,
            Some(&ch) if ch == first => return Some((k + 1, true)),
            Some(_) => k += 1,
        }
    }
}

/// Length of the line break at `k` (LF, CRLF or CR), or 0.
fn break_len(c: &[char], k: usize) -> usize {
    match (c.get(k), c.get(k + 1)) {
        (Some('\r'), Some('\n')) => 2,
        (Some('\r' | '\n'), _) => 1,
        _ => 0,
    }
}

/// Chars a backslash at `k` carries: itself and the next one, or with it a
/// whole CR LF, so a value runs across that break whichever way it is spelt.
fn backslash_len(c: &[char], k: usize) -> usize {
    if c.get(k + 1) == Some(&'\r') && c.get(k + 2) == Some(&'\n') {
        3
    } else {
        2
    }
}

/// A backtick literal (a JS template string, a markdown code span) that
/// opens at `j`, cut at the end of its line. A markdown span closes on a run
/// of backticks as long as the one that opened it. Kept apart from
/// [`quoted_end`], which curl arguments also use and where a backtick is a
/// command substitution.
fn backtick_end(c: &[char], j: usize) -> Option<(usize, bool)> {
    let open = run_len(c, j, |ch| ch == '`');
    if open == 0 {
        return None;
    }
    let mut k = j + open;
    loop {
        match c.get(k) {
            None | Some('\n' | '\r') => return Some((k.min(c.len()), false)),
            // A backslash carries the next char, even a line break: in doubt
            // the value runs on, which hides more.
            Some('\\') => k += backslash_len(c, k),
            Some('`') => {
                let run = run_len(c, k, |ch| ch == '`');
                if run == open {
                    return Some((k + run, true));
                }
                k += run;
            }
            Some(_) => k += 1,
        }
    }
}

/// A quoted or backtick literal at `j`, and whether its end was found.
fn literal_end(c: &[char], j: usize) -> Option<(usize, bool)> {
    quoted_end(c, j).or_else(|| backtick_end(c, j))
}

/// End of a prefixed string literal at `j` (`r"x"`, `b'x'`, `br#"x"#`, `f"x"`),
/// cut at the end of its line like any quoted value.
fn prefixed_end(c: &[char], j: usize) -> Option<usize> {
    let prefix = run_len(&c[..(j + 2).min(c.len())], j, |ch| "rbfuRBFU".contains(ch));
    let hashes = run_len(c, j + prefix, |ch| ch == '#');
    let open = j + prefix + hashes;
    if prefix == 0 || !matches!(c.get(open), Some('"' | '\'')) {
        return None;
    }
    if hashes == 0 {
        return quoted_end(c, open).map(|(end, _)| end);
    }
    let closes = |k: usize| {
        c[k] == '"' && run_len(&c[..(k + 1 + hashes).min(c.len())], k + 1, |ch| ch == '#') == hashes
    };
    let end = (open + 1..c.len()).find(|&k| c[k] == '\n' || closes(k));
    Some(end.map_or(c.len(), |k| if c[k] == '\n' { k } else { k + 1 + hashes }))
}

/// The value starting at `j`. `to_eol` takes a bare value to the end of its
/// line (a next-line value may hold spaces); otherwise it ends at whitespace
/// or a closing delimiter.
fn value_end(c: &[char], j: usize, to_eol: bool) -> Option<(usize, usize)> {
    if let Some(end) = quoted_pem(c, j) {
        return Some((j, end));
    }
    c.get(j)?;
    let literal = literal_end(c, j)
        .map(|(end, _)| end)
        .or_else(|| prefixed_end(c, j));
    let quoted_end = if let Some(end) = literal {
        end
    } else {
        // Skip our own marker whole (its `]` would otherwise end the value),
        // so redacting twice gives the same text.
        let mark_len = if starts_with(c, j, MARK) {
            MARK.len()
        } else {
            0
        };
        let rest = j + mark_len;
        let end = rest
            + if to_eol {
                run_len(c, rest, |ch| ch != '\n' && ch != '\r')
            } else {
                bare_run(c, rest)
            };
        if mark_len > 0 && end == rest {
            return Some((end, end));
        }
        return (end > j).then_some((j, end));
    };
    // Text glued to a closing quote is part of the value, so a second pass
    // over the marker sees nothing new.
    let end = quoted_end + bare_run(c, quoted_end);
    (end > j).then_some((j, end))
}

#[cfg(test)]
pub(super) mod tests {
    use crate::redact::redact;
    use proptest::prelude::*;
    use std::cell::Cell;

    thread_local! {
        /// Characters the tag-word scan has walked on this thread.
        pub(crate) static TAG_STEPS: Cell<usize> = const { Cell::new(0) };
    }

    /// Tag-word steps one `redact` of `text` takes.
    fn tag_steps(text: &str) -> usize {
        TAG_STEPS.with(|s| s.set(0));
        let _ = redact(text);
        TAG_STEPS.with(Cell::get)
    }

    /// At most this many tag steps per input char over every pass.
    const STEPS_PER_CHAR: usize = 64;

    #[test]
    fn unicode_space_after_a_yaml_tag_does_not_leave_the_value() {
        let q = "Q".repeat(20);
        for sp in ["\u{a0}", "\u{3000}", "\u{2003}", "\u{85}", " \u{a0}"] {
            for s in [
                format!("token: !!str{sp}{q}"),
                format!("secret: &a{sp}!!str{sp}\"{q}\""),
                format!("password = !x{sp}{q}"),
            ] {
                let out = redact(&s);
                assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
                assert_eq!(redact(&out), out);
            }
        }
    }

    #[test]
    fn repeated_tag_words_are_walked_a_linear_number_of_times() {
        for unit in ["!token: ", "&token: ", "token:!", "token: !a "] {
            let s = unit.repeat(20_000 / unit.len());
            let steps = tag_steps(&s);
            assert!(steps <= STEPS_PER_CHAR * s.len(), "{unit:?}: {steps}");
        }
    }

    #[test]
    fn a_value_behind_more_tags_than_are_walked_is_still_redacted() {
        let q = "Q".repeat(20);
        let tags = "!t ".repeat(200);
        let long = format!("!<{}>", "t".repeat(400));
        let pem = [
            "-----BEGIN PRIVATE",
            " KEY-----\n",
            &q,
            "\n-----END PRIVATE",
            " KEY-----",
        ]
        .concat();
        for s in [
            format!("token: {tags}{q}"),
            format!("token: {long} \"two {q}\""),
            format!("token: {tags}|\n  {q}"),
            format!("token: {long}\n  {q}"),
            format!("token: {long} # c\n  {q}"),
            format!("token: {tags}{pem}"),
        ] {
            let out = redact(&format!("{s}\nnext: 1"));
            assert!(!out.contains("QQQ"), "{out:?}");
            assert!(out.ends_with("\nnext: 1"), "{out:?}");
            assert_eq!(redact(&out), out);
        }
    }

    /// Typed bindings and prefixed literals, with `Q` for the secret.
    fn bindings() -> Vec<String> {
        let q = "Q".repeat(12);
        let key = ["API_", "KEY"].concat();
        vec![
            format!("const {key}: &str = \"{q}\";"),
            format!("static {key}: &'static str = \"two {q}\";"),
            format!("let token: String = \"{q}\".into();"),
            format!("let password: String = String::from(\"two {q}\");"),
            format!("let secret: Option<&str> = Some(\"{q}\");"),
            format!("const {key}: [u8; 32] = *b\"two {q}\";"),
            format!("let token: HashMap<u8, String> = \"{q}\";"),
            format!("const apiKey: string | null = '{q}'"),
            format!("password: str = f\"two {q}\""),
            format!("const {key}: &str =\n    \"{q}\";"),
            format!("const {key}: &str = \\\"two {q}\\\";"),
            format!("const {key}: &str = r#\"a \"{q}\" b\"#;"),
            format!("password = r\"two {q}\""),
            format!("secret = br##\"two \"# {q}\"##"),
            format!("token: b'two {q}'"),
            format!("password:\n  rb\"two {q}\""),
            format!("password = \"two {q}\""),
            format!("{{\"password\": \"two {q}\"}}"),
        ]
    }

    #[test]
    fn typed_bindings_and_spaced_literals_are_redacted() {
        for s in bindings() {
            let out = redact(&format!("{s}\nnext = 1"));
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert!(out.ends_with("\nnext = 1"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }

    #[test]
    fn a_typed_binding_loses_its_type_with_its_value() {
        // In text that is not code the "type" may itself be the secret.
        let key = ["API_", "KEY"].concat();
        let out = redact(&format!("const {key}: &str = \"x y\";"));
        assert_eq!(out, format!("const {key}: [REDACTED];"));
        assert_eq!(redact("password: abc = def"), "password: [REDACTED]");
    }

    #[test]
    fn an_equals_that_does_not_bind_the_key_is_left_alone() {
        for (s, want) in [
            ("token: abc, x = 1", "token: [REDACTED], x = 1"),
            (
                "f(token: Token) { y = 2 }",
                "f(token: [REDACTED]) { y = 2 }",
            ),
            ("token: a == b", "token: [REDACTED] == b"),
            ("token: a >= b", "token: [REDACTED] >= b"),
            ("token: 'a = b', c", "token: [REDACTED], c"),
            ("token: Kind =", "token: [REDACTED] ="),
        ] {
            assert_eq!(redact(s), want);
        }
    }

    #[test]
    fn chained_bindings_settle() {
        let s = format!("token: A{}", " = B".repeat(9));
        let out = redact(&s);
        assert_eq!(redact(&out), out);
    }

    #[test]
    fn optional_and_definite_keys_are_redacted() {
        let q = "Q".repeat(12);
        let key = ["api", "Key"].concat();
        for s in [
            format!("{key}?: \"{q}\""),
            format!("{key}!: \"{q}\""),
            format!("{key} ?: '{q}'"),
            format!("{key}? : \"{q}\""),
            format!("{{ \"{key}\"?: \"two {q}\" }}"),
            format!("{key}?: string = \"{q}\";"),
            format!("private {key}!: string = \"two {q}\";"),
            format!("{key}?: string | null = '{q}'"),
            format!("var token: String! = \"{q}\""),
            format!("val token: String? = \"{q}\""),
            format!("let token?: Option<String> = Some(\"{q}\")"),
            format!("{key}?:\n  \"{q}\""),
            format!("API_TOKEN ?= {q}"),
        ] {
            let out = redact(&format!("{s}\nnext = 1"));
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert!(out.ends_with("\nnext = 1"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }

    #[test]
    fn operators_after_a_key_are_not_assignments() {
        for s in [
            "token != \"none\"",
            "token !== other",
            "token?.length",
            "token ?? fallback",
            "token!.trim()",
            "if token? { ok() }",
        ] {
            assert_eq!(redact(s), s);
        }
        assert_eq!(redact("token: a != b"), "token: [REDACTED] != b");
    }

    proptest! {
        #[test]
        fn a_marked_key_is_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            key in prop::sample::select(vec!["apiKey", "token", "password", "\"secret\""]),
            mark in "[ \t]{0,2}[?!][ \t\u{a0}]{0,2}",
            ty in prop::sample::select(vec!["", " string =", " String! =", " Option<&str> ="]),
            quote in prop::sample::select(vec!["\"", "'"]),
            post in "[^Q]{0,60}",
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let q = "Q".repeat(12);
            let out = redact(&format!("{pre}\n{key}{mark}:{ty} {quote}{q}{quote}\n{post}"));
            prop_assert!(!out.contains("QQQ"), "{}", out);
            prop_assert_eq!(redact(&out), out);
        }
    }

    const COMPOUND: [&str; 5] = ["+=", "??=", "||=", "&&=", ".="];

    #[test]
    fn a_quoted_key_in_brackets_is_assigned() {
        let q = "Q".repeat(12);
        let key = ["api", "Key"].concat();
        for s in [
            format!("config[\"{key}\"] = \"{q}\""),
            format!("headers['x-api-key'] = \"two {q}\""),
            format!("env[ \"API_TOKEN\" ]=\"{q}\""),
            format!("{{ [\"{key}\"]: \"{q}\" }}"),
            format!("{{ ['{key}']?: string = '{q}' }}"),
            format!("config[\\\"{key}\\\"] = \\\"{q}\\\""),
            format!("config[\"{key}\"] += \"{q}\""),
        ] {
            let out = redact(&format!("{s}\nnext = 1"));
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert!(out.ends_with("\nnext = 1"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }

    #[test]
    fn a_compound_assignment_to_a_key_is_redacted() {
        let q = "Q".repeat(12);
        for op in COMPOUND {
            for s in [
                format!("token {op} \"{q}\""),
                format!("password{op}'two {q}'"),
            ] {
                let out = redact(&s);
                assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
                assert!(out.contains(op), "{s:?} -> {out:?}");
                assert_eq!(redact(&out), out, "{s:?}");
            }
        }
    }

    #[test]
    fn other_operators_and_lookups_are_not_assignments() {
        for op in [
            "<=", ">=", "!=", "!==", "<=>", "??", "||", "&&", "+", ".", "?.", "++", "..",
        ] {
            for s in [
                format!("token {op} \"x\""),
                format!("cfg[\"token\"] {op} \"x\""),
            ] {
                assert_eq!(redact(&s), s);
            }
        }
        for s in [
            "cfg[\"token\"].len()",
            "use(cfg[\"token\"], 1)",
            "sessions[token] = user",
            "list = [\"token\", \"b\"]",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    proptest! {
        #[test]
        fn bracket_and_compound_forms_are_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            key in prop::sample::select(vec!["apiKey", "token", "password", "x-api-key"]),
            wrap in prop::sample::select(vec![("", ""), ("c[\"", "\"]"), ("h['", "' ]"), ("[\"", "\"]")]),
            op in prop::sample::select(vec!["=", ":", "+=", "??=", "||=", "&&=", ".="]),
            space in "[ \t]{0,2}",
            post in "[^Q]{0,60}",
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let (open, close) = wrap;
            let q = "Q".repeat(12);
            let s = format!("{open}{key}{close}{space}{op}{space}\"{q}\"");
            let out = redact(&format!("{pre}\n{s}\n{post}"));
            prop_assert!(!out.contains("QQQ"), "{}", out);
            prop_assert_eq!(redact(&out), out);
        }
    }

    #[test]
    fn adversarial_binding_input_is_fast() {
        let start = std::time::Instant::now();
        let hashes = format!("token=r{}{}", "#".repeat(10_000), "\"#".repeat(5_000));
        let _ = redact(&hashes);
        for unit in [
            "token\"]",
            "token ??",
            "token\"] += ",
            "token: A",
            "token: A = ",
            "token:a(",
            "token: A = f(",
            "token=br#\"",
        ] {
            let _ = redact(&unit.repeat(20_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn a_binding_in_arbitrary_text_is_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            post in "[^Q]{0,60}",
            which in 0..bindings().len(),
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let s = bindings()[which].clone();
            // The key line's indent bounds a wrapped value, so start the line.
            let out = redact(&format!("{pre}\n{s}\n{post}"));
            prop_assert!(!out.contains("QQQ"), "{}", out);
            prop_assert_eq!(redact(&out), out);
        }

        #[test]
        fn binding_fragments_never_panic_and_stay_idempotent(
            parts in prop::collection::vec(prop_oneof![
                prop::sample::select(vec![
                    "token", ":", "=", " ", "&", "?", "!", "+", ".", "|", "[\"", "\"]", "]", "'", "\"", "\\", "<", ">", "(", ")", "[", "]",
                    ";", ",", "#", "r", "b", "String::from(", "\n  ", "[REDACTED]",
                ]).prop_map(String::from),
                ".{0,6}",
            ], 0..60)
        ) {
            let once = redact(&parts.concat());
            prop_assert!(once.len() <= crate::redact::MAX_BYTES + crate::redact::TRUNC.len());
            prop_assert_eq!(redact(&once), once);
        }
    }

    #[test]
    fn a_chained_binding_hides_every_link() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for s in [
            format!("token = {q} = {z}"),
            format!("token = '{q}' = '{z}'"),
            format!("token = {q} = {q} = {z}"),
            format!("password: a = {q} = {z}"),
        ] {
            let out = redact(&s);
            assert!(
                !out.contains("QQQ") && !out.contains("ZZZ"),
                "{s:?} -> {out:?}"
            );
            assert_eq!(redact(&out), out, "{s:?}");
        }
        // Only a single `=` chains: comparisons and a dangling `=` stay as before.
        assert_eq!(redact("token = a == b"), "token = [REDACTED] == b");
        assert_eq!(redact("token = a =~ b"), "token = [REDACTED] =~ b");
        assert_eq!(redact("token = a => b"), "token = [REDACTED] => b");
        assert_eq!(redact("token = Kind ="), "token = [REDACTED] =");
        let nine = vec!["Q".repeat(12); 9].join(" = ");
        assert!(!redact(&format!("token = {nine}")).contains("QQQ"));
        assert_eq!(
            redact("token = a =\nnext = 1"),
            "token = [REDACTED] =\nnext = 1"
        );
    }

    #[test]
    fn a_chain_link_whose_equals_touches_the_value_is_hidden() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for s in [
            format!("token=\"{z}\"=\"{q}\""),
            format!("token = \"{z}\"= \"{q}\""),
            format!("token = {z}= {q}"),
            format!("token = '{z}'='{q}'"),
            format!("export TOKEN='{z}'=\"{q}\""),
            format!("token = {z} ={q}"),
        ] {
            let out = redact(&s);
            assert!(
                !out.contains("QQQ") && !out.contains("ZZZ"),
                "{s:?} -> {out:?}"
            );
            assert_eq!(redact(&out), out, "{s:?}");
        }
        assert_eq!(redact("token = a == b"), "token = [REDACTED] == b");
        assert_eq!(redact("token = a=~ b"), "token = [REDACTED] b");
        assert_eq!(redact("token = a=> b"), "token = [REDACTED] b");
    }

    #[test]
    fn an_escaped_backtick_stays_inside_a_backtick_value() {
        let out = redact("token = `a\\`QQQQQQQQQQQQ ZZZZZZZZZZZZ`");
        assert!(!out.contains("ZZZ") && !out.contains("QQQ"), "{out:?}");
    }

    #[test]
    fn backtick_shapes_around_the_value_are_hidden() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for s in [
            format!("``token = {q} ` {z}``"),
            format!("`token`: `{q}`"),
            format!("token = ``a ``` {q}`` rest"),
            format!("`token`: ``{q} ` {z}``"),
            format!("token = `{q}\\\n{z}`"),
        ] {
            let out = redact(&s);
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
        // A backslash before a line break carries the value over it, and the
        // break after the value is kept as it was.
        for (s, br) in [
            (format!("token = `{q}\\\n{z}`\nnext = 1"), "\n"),
            (format!("token = `a\\\n{q}`\nnext = 1"), "\n"),
            (format!("token = `{q}\\\r\n{z}`\r\nnext = 1"), "\r\n"),
            (format!("token = `a\\\r\n{q}`\r\nnext = 1"), "\r\n"),
            (format!("token = `{q}\\\r{z}`\rnext = 1"), "\r"),
        ] {
            let out = redact(&s);
            assert!(
                !out.contains("ZZZ") && !out.contains("QQQ"),
                "{s:?} -> {out:?}"
            );
            assert!(out.ends_with(&format!("{br}next = 1")), "{s:?} -> {out:?}");
        }
    }

    #[test]
    fn a_backslash_before_crlf_carries_a_quoted_value_over_it() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for quote in ['"', '\''] {
            let s = format!("token = {quote}{q}\\\r\n{z}{quote}\r\nnext = 1");
            let out = redact(&s);
            assert!(
                !out.contains("ZZZ") && !out.contains("QQQ"),
                "{s:?} -> {out:?}"
            );
            assert!(out.ends_with("\r\nnext = 1"), "{s:?} -> {out:?}");
        }
    }

    #[test]
    fn a_backslash_before_a_raw_break_carries_an_escaped_json_value() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for br in ["\n", "\r\n", "\r"] {
            let s = format!("\\\"token\\\": \\\"{q}\\{br}{z}\\\"{br}next = 1");
            let out = redact(&s);
            assert!(
                !out.contains("ZZZ") && !out.contains("QQQ"),
                "{s:?} -> {out:?}"
            );
            assert!(out.ends_with(&format!("{br}next = 1")), "{s:?} -> {out:?}");
        }
    }

    #[test]
    fn a_key_in_a_double_backtick_span_is_read() {
        let q = "Q".repeat(12);
        for s in [
            format!("``token`` = {q}"),
            format!("``token``: {q}"),
            format!("```token``` = '{q}'"),
        ] {
            let out = redact(&s);
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }

    #[test]
    fn chain_and_backtick_shapes_are_fast_at_100k() {
        let start = std::time::Instant::now();
        for unit in ["token = a = ", "token=a=", "token = `a ", "token = ``a ` "] {
            let _ = redact(&unit.repeat(100_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn minus_and_shift_assignments_to_a_key_are_redacted() {
        let q = "Q".repeat(12);
        for op in ["<<=", ">>="] {
            for s in [
                format!("token {op} \"{q}\""),
                format!("cfg[\"token\"] {op} '{q}'"),
                format!("password{op}{q}"),
            ] {
                let out = redact(&s);
                assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
                assert!(out.contains(op), "{s:?} -> {out:?}");
                assert_eq!(redact(&out), out, "{s:?}");
            }
        }
        for s in [
            "token <= \"x\"",
            "token >= \"x\"",
            "token -> \"x\"",
            "token << \"x\"",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn a_backtick_value_is_taken_whole() {
        let (q, z) = ("Q".repeat(12), "Z".repeat(12));
        for s in [
            format!("token = `{q} {z}`"),
            format!("token: `{q} {z}` rest"),
            format!("const apiKey = `{q} two {z}`;"),
        ] {
            let out = redact(&s);
            assert!(
                !out.contains("QQQ") && !out.contains("ZZZ"),
                "{s:?} -> {out:?}"
            );
            assert_eq!(redact(&out), out, "{s:?}");
        }
        assert_eq!(redact("token: `x` rest"), "token: [REDACTED] rest");
    }

    #[test]
    fn new_binding_shapes_are_fast() {
        let start = std::time::Instant::now();
        for unit in [
            "token = a = ",
            "token = a = b",
            "token -= `",
            "token <<= `a ",
            "token = `",
        ] {
            let _ = redact(&unit.repeat(20_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn tag_word_steps_are_linear_in_input_length(
            units in prop::collection::vec(prop::sample::select(vec![
                "!", "&", "token:", "secret=", "!token: ", " ", "\u{a0}", "\n", "x", "|", "#",
            ]), 1..12),
            times in 1usize..2_000,
        ) {
            let s: String = units.concat().repeat(times).chars().take(20_000).collect();
            let steps = tag_steps(&s);
            prop_assert!(steps <= STEPS_PER_CHAR * s.len(), "{} {}", steps, s.len());
        }

        #[test]
        fn a_tagged_secret_is_hidden_whatever_space_follows_the_tags(
            tags in prop::collection::vec(("[!&][a-z!]{0,8}", "[ \t\u{a0}\u{2003}\u{3000}]{1,3}"), 1..60),
            pre in "[^Q]{0,40}",
        ) {
            let tags: String = tags.into_iter().map(|(t, sp)| t + &sp).collect();
            let s = format!("{pre}\ntoken: {tags}{}", "Q".repeat(20));
            let out = redact(&s);
            prop_assert!(!out.contains("QQQ"), "{:?}", out);
            prop_assert_eq!(redact(&out), out);
        }

        #[test]
        fn a_planted_secret_in_a_new_shape_is_hidden_and_output_stays_capped(
            pre in "[^Q]{0,40}",
            op in prop::sample::select(vec!["=", ":", "-=", "<<=", ">>=", "+="]),
            open in prop::sample::select(vec!["", "\"", "'", "`"]),
            links in 1usize..6,
            sep in prop::sample::select(vec![" = ", "=", "= ", " ="]),
        ) {
            let q = "Q".repeat(12);
            let close = open;
            let chain = (0..links)
                .map(|_| format!("{open}{q}{close}"))
                .collect::<Vec<_>>()
                .join(sep);
            let s = format!("{pre}\ntoken {op} {chain}");
            let out = redact(&s);
            prop_assert!(!out.contains("QQQ"), "{:?} -> {:?}", s, out);
            prop_assert!(out.len() <= s.len() + 10 * (links + 1), "{:?}", out);
            prop_assert_eq!(redact(&out), out);
        }
    }
}
