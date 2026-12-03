//! Token shapes with a fixed prefix or header: JWT, Stripe, Slack and the
//! `Authorization: Basic` header. None needs a word boundary: a letter glued
//! in front must not hide a secret. Each scan that fails reads a bounded
//! stretch and each that succeeds is consumed, so the work stays linear.

use super::scan::{removed_at, run_len, starts_with, starts_with_ci};

fn is_alnum(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
}

fn is_b64url(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

/// A JWT segment longer than this is taken whole without looking for dots, so
/// a failed scan never reads more than this many chars.
const JWT_SEG_CAP: usize = 1024;
/// A compact JWE has five segments, a JWS three.
const JWT_MAX_SEGMENTS: usize = 5;

/// `eyJ` header, `.`, a payload run, then any further dotted segments. A
/// missing signature is fine; the header and payload already carry the claims.
pub(super) fn jwt(c: &[char], i: usize) -> Option<usize> {
    if !starts_with(c, i, "eyJ") {
        return None;
    }
    let mut k = i + 3;
    let n = run_len(c, k, is_b64url);
    let over = n > JWT_SEG_CAP;
    if !over && n < 4 {
        return None;
    }
    k += n;
    if c.get(k) != Some(&'.') {
        return over.then_some(k);
    }
    k += 1;
    let n = run_len(c, k, is_b64url);
    if !over && n < 4 {
        return None;
    }
    k += n;
    let mut segs = 2;
    while segs < JWT_MAX_SEGMENTS
        && c.get(k) == Some(&'.')
        && c.get(k + 1).copied().is_some_and(is_b64url)
    {
        k += 1 + run_len(c, k + 1, is_b64url);
        segs += 1;
    }
    Some(k)
}

/// Stripe `sk_`/`rk_` live and test keys and `whsec_` webhook secrets.
pub(super) fn stripe(c: &[char], i: usize) -> Option<usize> {
    const SHAPES: [(&str, usize); 5] = [
        ("sk_live_", 10),
        ("sk_test_", 10),
        ("rk_live_", 10),
        ("rk_test_", 10),
        ("whsec_", 16),
    ];
    SHAPES.iter().find_map(|&(prefix, min)| {
        if !starts_with(c, i, prefix) {
            return None;
        }
        let start = i + prefix.len();
        let n = run_len(c, start, is_alnum);
        (n >= min).then_some(start + n)
    })
}

/// Slack `xox?-` and `xoxe.xox?-` tokens, `xapp-` app tokens and incoming
/// webhook URLs.
pub(super) fn slack(c: &[char], i: usize) -> Option<usize> {
    let hook = "hooks.slack.com/services/";
    let (start, min, pred): (usize, usize, fn(char) -> bool) = if starts_with(c, i, hook) {
        (i + hook.len(), 12, |ch| {
            ch.is_ascii_alphanumeric() || ch == '/'
        })
    } else if starts_with(c, i, "xapp-")
        || (starts_with(c, i, "xox")
            && c.get(i + 3).is_some_and(char::is_ascii_lowercase)
            && matches!(c.get(i + 4), Some('-' | '.')))
    {
        (i + 5, 10, is_b64url)
    } else {
        return None;
    };
    let n = run_len(c, start, pred);
    (n >= min).then_some(start + n)
}

/// An opening or closing quote, plain or backslash-escaped, at `j`.
fn skip_quote(c: &[char], j: usize) -> usize {
    match (c.get(j), c.get(j + 1)) {
        (Some('\\'), Some('"')) => j + 2,
        (Some('"' | '\''), _) => j + 1,
        _ => j,
    }
}

fn is_blank(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

/// `Authorization: Basic <credentials>` (also `Proxy-Authorization`, quoted
/// forms and `=`): keeps the header and scheme, redacts the credentials. Bare
/// `Basic xyz` without the header is ordinary English, so it is left alone.
/// The blank after the scheme may be one of the characters that were removed.
pub(super) fn basic_auth(c: &[char], i: usize, breaks: &[bool]) -> Option<(usize, usize)> {
    if !starts_with_ci(c, i, "authorization") {
        return None;
    }
    let mut j = skip_quote(c, i + 13);
    j += run_len(c, j, is_blank);
    if !matches!(c.get(j), Some(':' | '=')) {
        return None;
    }
    j += 1;
    j += run_len(c, j, is_blank);
    j = skip_quote(c, j);
    j += run_len(c, j, is_blank);
    if !starts_with_ci(c, j, "basic") {
        return None;
    }
    j += 5;
    let ws = run_len(c, j, is_blank);
    if ws == 0 && !removed_at(breaks, j) {
        return None;
    }
    j += ws;
    let n = run_len(c, j, |ch| is_b64url(ch) || matches!(ch, '+' | '/' | '='));
    (n >= 4).then_some((j, j + n))
}

#[cfg(test)]
mod tests {
    use crate::redact::{redact, MAX_BYTES, TRUNC};
    use proptest::prelude::*;

    /// Fake secret body, assembled so no secret-shaped literal is committed.
    const RUN: &str = "QQQQQQQQQQQQQQQQQQQQQQQQ";

    /// One fixture per shape, each built from pieces at run time.
    fn shapes() -> Vec<String> {
        vec![
            [
                "ey",
                "JhbGciOiJIUzI1NiJ9",
                ".",
                "ey",
                "JzdWIiOiJ",
                RUN,
                ".",
                RUN,
            ]
            .concat(),
            ["ey", "Jabcd", ".", RUN, ".", RUN, ".", RUN, ".", RUN].concat(),
            ["ey", "Jabcd.", RUN, "."].concat(),
            ["sk", "_live_", RUN].concat(),
            ["sk", "_test_", RUN].concat(),
            ["rk", "_live_", RUN].concat(),
            ["whsec", "_", RUN].concat(),
            ["xo", "xb-", "123456789012-", RUN].concat(),
            ["xo", "xp-1-", RUN].concat(),
            ["xa", "pp-1-", RUN].concat(),
            ["xo", "xe.xo", "xp-1-", RUN].concat(),
            ["hooks.slack", ".com/services/", "T0000", "/B0000/", RUN].concat(),
            ["Authorization: Ba", "sic ", RUN].concat(),
            ["authorization:Ba", "sic\t", RUN].concat(),
            ["\"Authorization\": \"Ba", "sic ", RUN, "\""].concat(),
            ["\\\"Authorization\\\": \\\"Ba", "sic ", RUN, "\\\""].concat(),
            ["Proxy-Authorization = 'Ba", "sic ", RUN, "'"].concat(),
            ["x-api-", "key: ", RUN].concat(),
            ["\"X-Api-Key\": \"", RUN, "\""].concat(),
            ["-H 'x-api-", "key:", RUN, "'"].concat(),
            ["X-API-KEY=", RUN].concat(),
        ]
    }

    #[test]
    fn each_shape_is_redacted_in_place() {
        for s in shapes() {
            let out = redact(&format!("before {s} after"));
            assert!(!out.contains("QQQQ"), "{s} -> {out}");
            assert!(out.contains("[REDACTED]"), "{s} -> {out}");
            assert!(out.starts_with("before "), "{out}");
            assert_eq!(redact(&out), out, "{s}");
        }
    }

    #[test]
    fn basic_keeps_the_header_and_scheme() {
        let s = ["Authorization: Ba", "sic ", RUN].concat();
        assert_eq!(redact(&s), "Authorization: Basic [REDACTED]");
        let s = ["x-api-", "key: ", RUN].concat();
        assert_eq!(redact(&s), "x-api-key: [REDACTED]");
    }

    #[test]
    fn a_glued_prefix_does_not_hide_a_token() {
        for s in [
            ["a", "sk", "_live_", RUN].concat(),
            ["9", "xo", "xb-1-", RUN].concat(),
            ["z", "ey", "Jabcd.", RUN, ".", RUN].concat(),
        ] {
            assert!(!redact(&s).contains("QQQQ"), "{s}");
        }
    }

    #[test]
    fn near_misses_are_left_alone() {
        for s in [
            "Basic information about the thing".to_string(),
            "Authorization: Basic".to_string(),
            "Authorization: Digest abcdefghijklmnop".to_string(),
            "the key sk_live_ is a prefix".to_string(),
            ["ey", "J and ", "ey", "Jab.cd"].concat(),
            "xoxo-ish; xoxb- nope".to_string(),
            "task_live_count and task_live_x".to_string(),
            "hooks.slack.com/services/".to_string(),
        ] {
            assert_eq!(redact(&s), s);
        }
    }

    #[test]
    fn a_jwt_run_past_the_cap_is_redacted_whole() {
        let long = ["ey", "J", &"a".repeat(3000), ".", RUN, ".", RUN].concat();
        let out = redact(&format!("x {long} y"));
        assert_eq!(out, "x [REDACTED] y");
        let no_dot = ["ey", "J", &"a".repeat(3000)].concat();
        assert_eq!(redact(&no_dot), "[REDACTED]");
    }

    #[test]
    fn adversarial_input_is_fast() {
        let start = std::time::Instant::now();
        let ey = ["ey", "J"].concat();
        let cases = [
            format!("{}-", ey).repeat(5000),
            format!("{ey}_").repeat(5000),
            format!("{} ", ey.repeat(300)).repeat(60),
            "Authorization:".repeat(1400),
            format!("Authorization:{}", " ".repeat(20_000)),
            ["xo", "xb-"].concat().repeat(6000),
            ["sk", "_live_"].concat().repeat(2500),
            ["hooks.slack", ".com/services/"].concat().repeat(900),
        ];
        for s in cases {
            let out = redact(&s);
            assert!(out.len() <= MAX_BYTES + TRUNC.len());
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn each_shape_in_arbitrary_text_is_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            post in "[^Q]{0,60}",
            which in 0usize..21,
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let secret = shapes()[which].clone();
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let out = redact(&format!("{pre}{secret}{post}"));
            prop_assert!(!out.contains("QQQQ"), "{}", out);
            prop_assert_eq!(redact(&out), out);
        }

        #[test]
        fn token_fragments_never_panic_and_stay_idempotent(
            parts in prop::collection::vec(prop_oneof![
                Just(["ey", "J"].concat()), Just(".".to_string()), Just("-".to_string()),
                Just(["xo", "xb-"].concat()), Just(["xa", "pp-"].concat()),
                Just(["sk", "_live_"].concat()), Just(["whsec", "_"].concat()),
                Just("Authorization".to_string()), Just(["Ba", "sic "].concat()),
                Just(": ".to_string()), Just("\"".to_string()), Just("\\\"".to_string()),
                Just("x-api-key".to_string()), Just(RUN.to_string()),
                Just("[REDACTED]".to_string()), Just(TRUNC.to_string()), Just("\n".to_string()),
                ".{0,6}",
            ], 0..50)
        ) {
            let once = redact(&parts.concat());
            prop_assert!(once.len() <= MAX_BYTES + TRUNC.len());
            prop_assert_eq!(redact(&once), once);
        }
    }
}
