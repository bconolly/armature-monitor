//! Redaction of text that loses its invisible characters on the way out.
//!
//! Dropping a character can join a secret that was split (good: it now
//! matches) or glue it to a neighbour (bad: the match needs a word start, an
//! exact digit count or a blank). So the text is scanned twice, as it came,
//! where a removed character still separates, and as it will be shown, where
//! each removal point may also count as a word start, a word end or a blank.
//! Everything either scan finds is redacted. A removed line break leaves no way
//! to tell where a key's value ends, so then all that follows a key goes.

use super::scan::{assignment, match_at, medicare_like, removed_at};
use super::{bound_input, cut_to_cap, invisible, redact, MARK, MAX_BYTES, SCAN_MARGIN, TRUNC};

/// Longest digit shape (`dddd dddd dddd dddd`); a removal point further off
/// cannot end one.
const DIGIT_SHAPE_MAX: usize = 19;

/// Whether a character is shown, given it and the one after it.
type Keep = fn(char, Option<char>) -> bool;

fn body(c: char, next: Option<char>) -> bool {
    match c {
        '\t' | '\n' => true,
        '\r' => next == Some('\n'),
        _ => !invisible(c),
    }
}

fn line(c: char, _: Option<char>) -> bool {
    !invisible(c)
}

/// An edit's old or new text: invisible characters go, but tab, newline and
/// CRLF stay so the code keeps its layout. A CR with no LF right after it goes:
/// the page gives it no width, so a secret split by one would look whole.
pub fn redact_body(text: &str) -> String {
    redact_kept(text, body)
}

/// A name, path or announcement: every invisible character goes.
pub fn redact_line(text: &str) -> String {
    redact_kept(text, line)
}

/// The text as it will be shown.
struct View {
    chars: Vec<char>,
    /// `breaks[k]`: something was removed just before `chars[k]`.
    breaks: Vec<bool>,
    /// `from[k]`: where `chars[k]` was in the text.
    from: Vec<usize>,
}

fn view(raw: &[char], keep: Keep) -> View {
    let mut v = View {
        chars: Vec::with_capacity(raw.len()),
        breaks: Vec::with_capacity(raw.len()),
        from: Vec::with_capacity(raw.len()),
    };
    let mut removed = false;
    for (r, &c) in raw.iter().enumerate() {
        if keep(c, raw.get(r + 1).copied()) {
            v.chars.push(c);
            v.breaks.push(std::mem::take(&mut removed));
            v.from.push(r);
        } else {
            removed = true;
        }
    }
    v
}

fn line_breaks(c: &[char]) -> usize {
    c.iter().filter(|c| matches!(c, '\n' | '\r')).count()
}

/// [`redact`] for the characters `keep` accepts.
fn redact_kept(text: &str, keep: Keep) -> String {
    let (head, bounded) = bound_input(text);
    let raw: Vec<char> = head.chars().collect();
    let shown = view(&raw, keep);
    if shown.chars.len() == raw.len() {
        return trim_cr(redact(text));
    }
    let mut found = spans(&shown.chars, &shown.breaks);
    let in_shown = |r| shown.from.partition_point(|&f| f < r);
    let as_came = spans(&raw, &[]);
    found.extend(as_came.iter().map(|&(a, b)| (in_shown(a), in_shown(b))));
    if line_breaks(&shown.chars) < line_breaks(&raw) {
        let key = (0..shown.chars.len()).find_map(|i| assignment(&shown.chars, i));
        found.extend(key.map(|(value, _)| (value, shown.chars.len())));
    }
    let mut out = replace(&shown.chars, found);
    if bounded {
        // The end of what was read may hold part of a secret: leave a margin.
        let mut cut = out.len().saturating_sub(SCAN_MARGIN).min(MAX_BYTES);
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        cut_to_cap(&mut out);
    }
    trim_cr(redact(&out))
}

/// A cut between CR and LF leaves a lone CR before the suffix: drop it.
fn trim_cr(out: String) -> String {
    match out.strip_suffix(TRUNC).and_then(|b| b.strip_suffix('\r')) {
        Some(body) => [body, TRUNC].concat(),
        None => out,
    }
}

/// The ranges of `c` to redact (`breaks` may be empty). A match is tried wherever the scan of
/// [`redact`] would try one, and also at every removal point, even one inside
/// an earlier match, so that match cannot swallow the next secret's start.
fn spans(c: &[char], breaks: &[bool]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let (mut resume, mut marked) = (0, None);
    for i in 0..c.len() {
        let removed = removed_at(breaks, i);
        if i < resume && !removed {
            continue;
        }
        let prev = match i.checked_sub(1) {
            _ if removed => None,
            // After a replaced value the output ends in the marker.
            _ if marked == Some(i) => MARK.chars().next_back(),
            p => p.map(|p| c[p]),
        };
        if !prev.is_some_and(char::is_alphanumeric) {
            // A removal point may also be where a digit run really ended.
            let last = c.len().min(i + DIGIT_SHAPE_MAX + 1);
            for b in (i + 1..last).filter(|&b| removed_at(breaks, b)) {
                if let Some(end) = medicare_like(&c[..b], i) {
                    found.push((i, end));
                }
            }
        }
        if let Some((keep_end, end)) = match_at(c, i, prev, breaks) {
            if end > keep_end {
                found.push((keep_end, end));
                marked = Some(end);
            }
            resume = resume.max(end);
        }
    }
    found
}

/// `c` with each range, overlapping or touching ones merged, replaced by the
/// marker.
fn replace(c: &[char], mut found: Vec<(usize, usize)>) -> String {
    found.retain(|(a, b)| a < b);
    found.sort_unstable();
    let mut out = String::with_capacity(c.len());
    let (mut done, mut i) = (0, 0);
    while i < found.len() {
        let (start, mut end) = found[i];
        while i < found.len() && found[i].0 <= end {
            end = end.max(found[i].1);
            i += 1;
        }
        out.extend(&c[done..start]);
        out.push_str(MARK);
        done = end;
    }
    out.extend(&c[done..]);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::redact::{MAX_BYTES, TRUNC};
    use proptest::prelude::*;

    /// One fixture per shape the redactor knows, built from pieces at run time.
    /// The secret part is all `Q` or all `7`.
    pub(crate) fn shapes() -> Vec<String> {
        let q = "Q".repeat(40);
        let mut out: Vec<String> = [
            "AGE-SECRET-KEY-",
            "sk-",
            "ghp_",
            "gho_",
            "ghs_",
            "ghu_",
            "ghr_",
            "github_pat_",
            "AKIA",
            "ASIA",
            "sk_live_",
            "sk_test_",
            "rk_live_",
            "rk_test_",
            "whsec_",
            "xoxb-",
            "xapp-",
            "xoxe.xoxp-",
            "hooks.slack.com/services/",
            "Bearer ",
            "bearer\t",
            "Authorization: Basic ",
            "x-api-key: ",
            "password=",
            "token:\n  ",
            "secret: |\n  ",
            "-----BEGIN PRIVATE KEY-----\n",
            "eyJabcd.",
        ]
        .iter()
        .map(|prefix| [prefix, q.as_str()].concat())
        .collect();
        out.push(["https://u:", &q[..12], "@example.invalid/p"].concat());
        for groups in [&[10][..], &[11], &[16], &[4, 5, 1], &[4, 4, 4, 4]] {
            let g: Vec<String> = groups.iter().map(|&n| "7".repeat(n)).collect();
            out.push(g.join(" "));
            out.push(g.join("-"));
        }
        out
    }

    /// Removed from names, paths and bodies alike (a CR only when alone).
    pub(crate) fn hidden() -> impl Strategy<Value = char> {
        prop::sample::select(vec![
            '\u{1}',
            '\u{b}',
            '\u{c}',
            '\r',
            '\u{85}',
            '\u{ad}',
            '\u{34f}',
            '\u{115f}',
            '\u{200b}',
            '\u{2028}',
            '\u{202e}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{ffa0}',
            '\u{e0041}',
        ])
    }

    /// A shape with hidden characters before it, inside it and after it, each
    /// side optionally with an ordinary word beyond them.
    pub(crate) fn noisy() -> impl Strategy<Value = String> {
        let run = || prop::collection::vec(hidden(), 0..3).prop_map(String::from_iter);
        let word = || prop::sample::select(vec!["", "abc", "9", "5"]);
        let cuts = prop::collection::vec((any::<prop::sample::Index>(), hidden()), 0..4);
        (0..shapes().len(), cuts, word(), run(), run(), word()).prop_map(
            |(which, cuts, before, lead, trail, after)| {
                let mut secret: Vec<char> = shapes()[which].chars().collect();
                for (at, c) in cuts {
                    secret.insert(1 + at.index(secret.len() - 1), c);
                }
                let secret = String::from_iter(secret);
                // A word touches the secret only across a removed character.
                let lead = if before.is_empty() || !lead.is_empty() {
                    lead
                } else {
                    "\u{200b}".into()
                };
                let trail = if after.is_empty() || !trail.is_empty() {
                    trail
                } else {
                    "\u{200b}".into()
                };
                format!("pre {before}{lead}{secret}{trail}{after} post")
            },
        )
    }

    /// Unicode general category Cf, bidi controls included, written out apart
    /// from the code under test.
    pub(crate) const CF: &[std::ops::RangeInclusive<char>] = &[
        '\u{ad}'..='\u{ad}',
        '\u{600}'..='\u{605}',
        '\u{61c}'..='\u{61c}',
        '\u{6dd}'..='\u{6dd}',
        '\u{70f}'..='\u{70f}',
        '\u{890}'..='\u{891}',
        '\u{8e2}'..='\u{8e2}',
        '\u{180e}'..='\u{180e}',
        '\u{200b}'..='\u{200f}',
        '\u{202a}'..='\u{202e}',
        '\u{2060}'..='\u{2064}',
        '\u{2066}'..='\u{206f}',
        '\u{feff}'..='\u{feff}',
        '\u{fff9}'..='\u{fffb}',
        '\u{110bd}'..='\u{110bd}',
        '\u{110cd}'..='\u{110cd}',
        '\u{13430}'..='\u{1343f}',
        '\u{1bca0}'..='\u{1bca3}',
        '\u{1d173}'..='\u{1d17a}',
        '\u{e0001}'..='\u{e0001}',
        '\u{e0020}'..='\u{e007f}',
    ];

    pub(crate) fn has_cf(text: &str) -> bool {
        text.chars().any(|c| CF.iter().any(|r| r.contains(&c)))
    }

    /// Text thick with format characters, secret shapes and digit runs.
    pub(crate) fn formatted() -> impl Strategy<Value = String> {
        let part = prop_oneof![
            prop::char::ranges(std::borrow::Cow::Borrowed(CF)).prop_map(String::from),
            any::<char>().prop_map(String::from),
            prop::sample::select(shapes()),
            "[0-9]{1,20}",
            "[a-z /._:=-]{1,40}",
        ];
        prop::collection::vec(part, 0..24).prop_map(|p| p.concat())
    }

    #[test]
    fn every_format_character_is_invisible() {
        for c in CF.iter().cloned().flatten() {
            assert!(invisible(c), "{:x}", u32::from(c));
        }
    }

    pub(crate) fn leaks(out: &str) -> bool {
        out.contains("QQQ") || out.contains("777")
    }

    #[test]
    fn a_removed_character_beside_a_secret_never_glues_it_to_a_word() {
        let g = ["gh", "p_", &"Q".repeat(24)].concat();
        let medicare = "7".repeat(10);
        for h in ['\r', '\u{c}', '\u{200b}', '\u{3164}'] {
            for text in [
                format!("abc{h}{g}"),
                format!("abc{h}{}{h}{}", &g[..9], &g[9..]),
                format!("id{h}{medicare}"),
                format!("{medicare}{h}5"),
                format!("id{h}{}{h}{}{h}5", &medicare[..4], &medicare[4..]),
                // Split, with a blank or a line break that a line also loses.
                format!("b{h}earer\t{}", "Q".repeat(24)),
                format!("s{h}ecret: |\n  {}", "Q".repeat(24)),
                format!("s{h}ecret: |\r  {}", "Q".repeat(24)),
                // The first token's run reaches into the second one's keyword.
                format!("{g}{h}Bear{h}er {}", "Q".repeat(24)),
            ] {
                assert!(
                    !leaks(&redact_body(&text)),
                    "body {text:?} -> {:?}",
                    redact_body(&text)
                );
                assert!(
                    !leaks(&redact_line(&text)),
                    "line {text:?} -> {:?}",
                    redact_line(&text)
                );
            }
        }
    }

    #[test]
    fn a_line_with_a_removed_line_break_loses_everything_after_a_key() {
        let q = "Q".repeat(24);
        let text = format!("a/se\n\tcret: |\n  {q}/b");
        assert_eq!(redact_line(&text), "a/secret: [REDACTED]");
        assert_eq!(redact_line("plain\nname"), "plainname");
    }

    #[test]
    fn lines_split_only_by_cr_still_hide_a_yaml_value() {
        let q = "Q".repeat(12);
        for text in [
            format!("token: |\r  {q}\r  {q}"),
            format!("password:\r  two {q}"),
        ] {
            assert!(!leaks(&redact_body(&text)), "{:?}", redact_body(&text));
            assert!(!leaks(&redact_line(&text)), "{:?}", redact_line(&text));
        }
    }

    #[test]
    fn text_cut_at_the_scan_bound_shows_nothing_from_its_edge() {
        // Hidden characters fill the input, so the secret straddles the bound.
        let g = ["gh", "p_", &"Q".repeat(24)].concat();
        for pad in 20_460..20_485 {
            let text = format!("a{}{g}", "\u{1}".repeat(pad));
            let out = redact_body(&text);
            assert!(!leaks(&out) && out.ends_with(TRUNC), "{pad} {out:?}");
        }
        let big = format!("\u{200b}{}", "word ".repeat(10_000));
        let out = redact_body(&big);
        assert!(out.ends_with(TRUNC) && out.len() <= MAX_BYTES + TRUNC.len());
        assert!(out.len() > MAX_BYTES - 8, "{}", out.len());
    }

    #[test]
    fn exactly_the_secret_is_replaced_and_nothing_more() {
        let g = ["gh", "p_", &"Q".repeat(24)].concat();
        // Found only in the text as it came: the replaced range must line up.
        assert_eq!(
            redact_line(&format!("a\u{200b}bc\u{200b}{g} z")),
            "abc[REDACTED] z"
        );
        // A value that is only a removed character leaves no marker behind.
        assert_eq!(redact_line("password=\u{200b}"), "password=");
        // A removal elsewhere changes neither word starts nor what follows a match.
        let plain = "risk-assessment-of-the-whole-estate";
        assert_eq!(redact_line(&format!("{plain}\u{200b}")), plain);
        let two = format!("{}{g}", "7".repeat(10));
        assert_eq!(redact_line(&format!("{two}\u{200b}")), "[REDACTED]");
        // Without a removed line break, text after a key's value stays.
        assert_eq!(
            redact_line("token=abc /tail\u{200b}"),
            "token=[REDACTED] /tail"
        );
    }

    #[test]
    fn the_margin_cut_falls_back_to_a_character_boundary() {
        let text = format!("\u{1}{}{}", "é".repeat(9_000), "a".repeat(10_000));
        assert_eq!(
            redact_body(&text),
            ["é".repeat(8_191).as_str(), TRUNC].concat()
        );
    }

    #[test]
    fn many_removals_stay_fast() {
        let start = std::time::Instant::now();
        for unit in [
            "ghp_\u{1}",
            "token:\u{1}",
            "-----BEGIN PRIVATE KEY-----\u{1}",
            "7\u{1}",
            "sk-\r",
        ] {
            let _ = redact_body(&unit.repeat(20_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn ordinary_text_only_loses_its_removed_characters(
            parts in prop::collection::vec(prop_oneof![
                prop::sample::select(vec!["fn f() {", "}", " ", "\n", "\r\n", "é 😀", "a(42)"])
                    .prop_map(String::from),
                hidden().prop_filter("a CR is covered apart", |&c| c != '\r').prop_map(String::from),
            ], 0..30),
        ) {
            let text = parts.concat();
            let kept: String = text
                .replace("\r\n", "\u{0}")
                .chars()
                .filter_map(|c| match c {
                    '\u{0}' => Some("\r\n".to_string()),
                    '\n' => Some("\n".to_string()),
                    c => (!invisible(c)).then(|| c.to_string()),
                })
                .collect();
            prop_assert_eq!(redact_body(&text), kept);
        }

        #[test]
        fn every_shape_is_hidden_with_removals_before_inside_and_after(text in noisy()) {
            let body = redact_body(&text);
            let line = redact_line(&text);
            prop_assert!(!leaks(&body), "body {:?}", body);
            prop_assert!(!leaks(&line), "line {:?}", line);
            prop_assert_eq!(redact_body(&body), body);
            prop_assert_eq!(redact_line(&line), line);
        }

        #[test]
        fn a_line_hides_every_shape_split_or_flanked_by_tabs_and_newlines(
            which in 0..shapes().len(),
            cuts in prop::collection::vec(
                (any::<prop::sample::Index>(), prop::sample::select(vec!['\t', '\n'])), 1..4),
            before in prop::sample::select(vec!["", "abc\t", "9\n"]),
            after in prop::sample::select(vec!["", "\tabc", "\n5"]),
        ) {
            let mut secret: Vec<char> = shapes()[which].chars().collect();
            for (at, c) in cuts {
                secret.insert(1 + at.index(secret.len() - 1), c);
            }
            let text = format!("pre {before}{}{after} post", String::from_iter(secret));
            let out = redact_line(&text);
            prop_assert!(!leaks(&out), "{:?}", out);
            prop_assert_eq!(redact_line(&out), out);
        }

        #[test]
        fn visible_redaction_never_panics_and_is_idempotent(
            parts in prop::collection::vec(prop_oneof![
                prop::sample::select(shapes()),
                hidden().prop_map(String::from),
                prop::sample::select(vec![
                    "\n", "\r\n", " ", ":", "\"", "[REDACTED]", TRUNC, "token", "7777", "ghp_", "|",
                ]).prop_map(String::from),
                ".{0,6}",
            ], 0..30),
            pad in prop::option::of(16_300usize..20_600),
        ) {
            let pad = pad.map_or(String::new(), |n| "a ".repeat(n / 2));
            let text = format!("{pad}{}", parts.concat());
            for f in [redact_body, redact_line] {
                let once = f(&text);
                prop_assert!(once.len() <= MAX_BYTES + TRUNC.len());
                prop_assert!(!once.replace("\r\n", "").contains('\r'), "{:?}", once);
                prop_assert_eq!(f(&once), once);
            }
        }
    }
}
