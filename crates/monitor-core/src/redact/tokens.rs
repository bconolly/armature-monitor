//! Token shapes with a fixed prefix or header: JWT, Stripe, Slack, the
//! `Authorization: Basic` header and curl's `-u user:password`. None needs a word boundary: a letter glued
//! in front must not hide a secret. Each scan that fails reads a bounded
//! stretch and each that succeeds is consumed, so the work stays linear.

use super::scan::{
    compound_op, is_inline_space, quoted_end, removed_at, run_len, skip_subscript, starts_with,
    starts_with_ci, type_end,
};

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

/// Slack `xox?-` and `xoxe.xox?-` tokens, `xapp-` app tokens and the bearer
/// URLs of incoming, workflow and trigger webhooks.
pub(super) fn slack(c: &[char], i: usize) -> Option<usize> {
    const HOOKS: [&str; 3] = [
        "hooks.slack.com/services/",
        "hooks.slack.com/workflows/",
        "hooks.slack.com/triggers/",
    ];
    let hook = HOOKS.iter().find(|h| starts_with_ci(c, i, h));
    let (start, min, pred): (usize, usize, fn(char) -> bool) = if let Some(hook) = hook {
        (i + hook.len(), 12, |ch| is_b64url(ch) || ch == '/')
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

/// A literal's prefix, hashes and quote are looked for this far.
const LITERAL_OPEN_CAP: usize = 8;

/// Where the text of a string literal opening at `j` starts: a quote or
/// backtick, after any prefix (`b`, `br#`, `$`, `@`). `j` when none opens.
fn open_literal(c: &[char], j: usize) -> usize {
    let window = &c[..(j + LITERAL_OPEN_CAP).min(c.len())];
    let prefix = run_len(window, j, |ch| "rbfuRBFU$@".contains(ch));
    let quote = j + prefix + run_len(window, j + prefix, |ch| ch == '#');
    if c.get(quote) == Some(&'`') {
        return quote + 1;
    }
    let after = skip_quote(c, quote);
    if after > quote {
        after
    } else {
        j
    }
}

/// `Authorization: Basic <credentials>` (also `Proxy-Authorization`, quoted,
/// subscript and prefixed or backtick literal forms, `=`, `=>` and the comma
/// of a header setter call): keeps the header and
/// scheme, redacts the credentials. Bare `Basic xyz` without the header is
/// ordinary English, so it is left alone.
/// The blank after the scheme may be one of the characters that were removed.
pub(super) fn basic_auth(c: &[char], i: usize, breaks: &[bool]) -> Option<(usize, usize)> {
    if !starts_with_ci(c, i, "authorization") {
        return None;
    }
    let mut j = skip_subscript(c, i + 13, skip_quote(c, i + 13));
    j += run_len(c, j, is_inline_space);
    // TypeScript's `Authorization?: string` and `Authorization!: string`.
    if matches!(c.get(j), Some('?' | '!')) && c.get(j + 1) == Some(&':') {
        j += 1;
    }
    // `+=`, `-=` and the like: the credentials follow the operator.
    if let Some(len) = compound_op(c, j) {
        return credentials(c, j + len - 1, breaks);
    }
    match c.get(j)? {
        ':' | '=' => credentials(c, j, breaks).or_else(|| typed_credentials(c, j, breaks)),
        ',' => credentials(c, j, breaks),
        _ => None,
    }
}

/// `Authorization: string = "Basic ..."`: a type annotation between the header
/// name and the value, where `colon` is the `:`.
fn typed_credentials(c: &[char], colon: usize, breaks: &[bool]) -> Option<(usize, usize)> {
    if c[colon] != ':' {
        return None;
    }
    let t = colon + 1 + run_len(c, colon + 1, is_inline_space);
    credentials(c, type_end(c, t)?, breaks)
}

/// The credentials after the separator at `sep` (`:`, `=`, `=>` or the comma
/// of a setter call).
fn credentials(c: &[char], sep: usize, breaks: &[bool]) -> Option<(usize, usize)> {
    let comma = c[sep] == ',';
    let mut j = sep + 1;
    if c[j - 1] == '=' && c.get(j) == Some(&'>') {
        j += 1;
    }
    // Call arguments may be wrapped onto the next line.
    let gap: fn(char) -> bool = if comma {
        char::is_whitespace
    } else {
        is_inline_space
    };
    j += run_len(c, j, gap);
    let quoted = open_literal(c, j);
    // After a comma only a string literal counts, so prose stays.
    if comma && quoted == j {
        return None;
    }
    j = quoted + run_len(c, quoted, is_inline_space);
    if !starts_with_ci(c, j, "basic") {
        return None;
    }
    j += 5;
    let ws = run_len(c, j, is_inline_space);
    if ws == 0 && !removed_at(breaks, j) {
        return None;
    }
    j += ws;
    let n = run_len(c, j, |ch| is_b64url(ch) || matches!(ch, '+' | '/' | '='));
    (n >= 4).then_some((j, j + n))
}

/// A curl user name is looked through for its colon this far.
const CURL_USER_CAP: usize = 256;

/// Where the argument of a curl user flag at `i` starts: `-u`, a cluster
/// ending in `u` (`-su`), `--user` or `--proxy-user`.
fn curl_arg(c: &[char], i: usize) -> Option<usize> {
    for long in ["--user", "--proxy-user"] {
        if starts_with(c, i, long) {
            let mut j = i + long.len();
            let eq = usize::from(c.get(j) == Some(&'='));
            j += eq;
            let ws = run_len(c, j, is_inline_space);
            return (eq + ws > 0).then_some(j + ws);
        }
    }
    if !starts_with(c, i, "-") {
        return None;
    }
    // `-uname:pw` needs no blank; a cluster does.
    let glued = c.get(i + 1) == Some(&'u');
    let mut j = i + 2;
    if !glued {
        let n = run_len(&c[..(i + 7).min(c.len())], i + 1, |ch| {
            ch.is_ascii_alphabetic()
        });
        j = i + 1 + n;
        if n == 0 || c[j - 1] != 'u' {
            return None;
        }
    }
    let ws = run_len(c, j, is_inline_space);
    (glued || ws > 0).then_some(j + ws)
}

/// The end of an unquoted shell word from `from`, which `stop` or whitespace
/// ends. A backslash-escaped blank is part of the word.
fn word_end(c: &[char], from: usize, stop: impl Fn(char) -> bool) -> usize {
    let mut k = from;
    while let Some(&ch) = c.get(k) {
        if ch == '\\' && c.get(k + 1).copied().is_some_and(is_inline_space) {
            k += 2;
        } else if ch.is_whitespace() || stop(ch) {
            break;
        } else {
            k += 1;
        }
    }
    k
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '"' | '\'')
}

/// curl's `user:password`: keeps the flag and redacts the whole pair, since
/// the user may be the token. A numeric `uid:gid` and a URL are left alone.
pub(super) fn curl_user(c: &[char], i: usize, prev: Option<char>) -> Option<(usize, usize)> {
    if prev.is_some_and(|p| p.is_alphanumeric() || p == '-') {
        return None;
    }
    let arg = curl_arg(c, i)?;
    let user = skip_quote(c, arg);
    let quoted = user > arg;
    let window = &c[..(user + CURL_USER_CAP).min(c.len())];
    let stop = |ch| ch == ':' || is_quote(ch);
    let colon = if quoted {
        user + run_len(window, user, |ch| !stop(ch) && ch != '\n' && ch != '\r')
    } else {
        word_end(window, user, stop)
    };
    let pass = colon + 1;
    // A URL is left before its length is read, so repeats stay linear.
    if c.get(colon) != Some(&':') || starts_with(c, pass, "//") {
        return None;
    }
    let end = if quoted {
        let (end, closed) = quoted_end(c, arg)?;
        end - if closed { user - arg } else { 0 }
    } else if skip_quote(c, pass) > pass {
        let (end, _) = quoted_end(c, pass)?;
        // Text glued to the closing quote is part of the password.
        word_end(c, end, |ch| {
            matches!(ch, ',' | ';' | ')' | '}' | ']') || is_quote(ch)
        })
    } else {
        let run = word_end(c, pass, is_quote) - pass;
        // The backslash of an escaped closing quote is not the password's.
        let escaped = run > 0 && starts_with(c, pass + run - 1, "\\\"");
        pass + run - usize::from(escaped)
    };
    if end <= pass {
        return None;
    }
    let digits = |part: &[char]| part.iter().all(char::is_ascii_digit);
    let ids = colon > user && digits(&c[user..colon]) && digits(&c[pass..end]);
    (!ids).then_some((user, end))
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
    fn a_type_or_compound_operator_before_the_credentials_still_hides_them() {
        let basic = ["Ba", "sic "].concat();
        for head in [
            "authorization: string =",
            "Authorization: String =",
            "const Authorization: &str =",
            "headers.Authorization +=",
            "headers.Authorization -=",
            "headers[\"Authorization\"] <<=",
            "Authorization ??=",
            "Authorization ||=",
            "Authorization .=",
        ] {
            for (open, close) in [("\"", "\""), ("'", "'"), ("`", "`"), ("", "")] {
                let s = format!("{head} {open}{basic}{RUN}{close}");
                let out = redact(&s);
                assert!(!out.contains("QQQQ"), "{s} -> {out}");
                assert!(out.contains("Basic [REDACTED]"), "{s} -> {out}");
                assert_eq!(redact(&out), out, "{s}");
            }
        }
        for s in [
            "Authorization: Bearer abc",
            "Authorization: string = none",
            "Authorization -= \"x\"",
            "Authorization: a = b",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn a_marked_authorization_key_still_hides_the_credentials() {
        let basic = ["Ba", "sic "].concat();
        for head in [
            "Authorization?: string =",
            "authorization!: String =",
            "Authorization ?: string =",
            "Authorization?:",
            "Authorization!:",
        ] {
            let s = format!("{head} \"{basic}{RUN}\"");
            let out = redact(&s);
            assert!(!out.contains("QQQQ"), "{s} -> {out}");
            assert!(out.contains("Basic [REDACTED]"), "{s} -> {out}");
            assert_eq!(redact(&out), out, "{s}");
        }
        for s in [
            "Authorization?",
            "Authorization!: nothing",
            "Authorization? Basic",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn typed_and_compound_authorization_shapes_are_fast() {
        let start = std::time::Instant::now();
        for unit in [
            "Authorization: string = ",
            "Authorization += ",
            "Authorization: A = ",
            "authorization: x",
        ] {
            let _ = redact(&unit.repeat(100_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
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

    /// The newer shapes, each built from pieces at run time.
    fn call_shapes() -> Vec<String> {
        let hook = ["hooks.slack", ".com/"].concat();
        let basic = ["Ba", "sic "].concat();
        let bearer = ["Bear", "er"].concat();
        let auth = "Authorization";
        vec![
            format!("https://{hook}workflows/T0000/A0000/1234/{RUN}"),
            format!("https://{hook}triggers/T0000/1234/{RUN}"),
            format!("{hook}services/T0000/B0000/ab-_{RUN}"),
            format!("headers.set(\"{auth}\", \"{basic}{RUN}\")"),
            format!("setRequestHeader('{auth}','{basic}{RUN}')"),
            format!(".header(\n  \"authorization\",\n  \"{basic}{RUN}\",\n)"),
            format!("set(\\\"{auth}\\\", \\\"{basic}{RUN}\\\")"),
            format!("set(\"{auth}\", \"{bearer} {RUN}\")"),
            format!("{bearer}\u{a0}{RUN}"),
            format!("{bearer}\u{3000}{RUN}"),
            format!("{auth}:\u{a0}{basic}{RUN}"),
            format!("{auth}: Basic\u{2003}{RUN}"),
            format!("curl -u fake:{RUN} https://example.invalid"),
            format!("curl -ufake:{RUN}"),
            format!("curl -su fake:{RUN}"),
            format!("curl --user fake:{RUN}"),
            format!("curl --user=fake:{RUN}"),
            format!("curl --proxy-user fake:{RUN}"),
            format!("curl -u 'fake:two {RUN}' x"),
            format!("curl -u \"fake user:{RUN}\""),
            format!("curl -u fake:\"two {RUN}\""),
            format!("curl -u :{RUN}"),
            format!("{{\"cmd\": \"curl -u fake:{RUN}\"}}"),
            format!("curl -u \\\"fake:two {RUN}\\\""),
            format!("curl -u 1000:{RUN}"),
            format!("curl -u fake:ab;{RUN})"),
        ]
    }

    #[test]
    fn each_call_shape_is_redacted() {
        for s in call_shapes() {
            let out = redact(&format!("before {s} after"));
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert!(out.contains("[REDACTED]"), "{s:?} -> {out:?}");
            assert!(out.starts_with("before "), "{out:?}");
            assert!(out.ends_with(" after"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }

    #[test]
    fn curl_keeps_the_flag_and_hides_the_user_with_the_password() {
        // The user may be the secret (`-u <token>:x-oauth-basic`).
        assert_eq!(
            redact(&format!("curl -u {RUN}:x-oauth-basic y")),
            "curl -u [REDACTED] y"
        );
        assert_eq!(
            redact(&format!("curl -u 'fake:a {RUN}' x")),
            "curl -u '[REDACTED]' x"
        );
    }

    #[test]
    fn text_glued_to_a_quoted_curl_password_goes_with_it() {
        let s = format!("curl -u a{}", r#":"x""#.repeat(8));
        let out = redact(&s);
        assert_eq!(redact(&out), out, "{out}");
    }

    #[test]
    fn call_shape_near_misses_are_left_alone() {
        for s in [
            "docker run -u 1000:1000 image",
            "git push -u origin main:main",
            "sort -u names.txt",
            "git remote add -u http://example.invalid/x",
            "curl -u fake https://example.invalid",
            "curl -u fake: https://example.invalid",
            "a-u b:c and x -under a:b",
            "Authorization, Basic training for staff",
            "headers.get(\"Authorization\", \"none\")",
            "see hooks.slack.com/workflows/ in the docs",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    /// Ways of opening the string that holds `Basic <credentials>`, with its
    /// closing text.
    const OPENERS: [(&str, &str); 8] = [
        ("`", "`"),
        ("b\"", "\""),
        ("f'", "'"),
        ("br#\"", "\"#"),
        ("rb\"", "\""),
        ("$\"", "\""),
        ("@\"", "\""),
        ("\\\"", "\\\""),
    ];

    /// What may stand between the header name and that string.
    const SEPARATORS: [&str; 8] = [
        "Authorization: ",
        "Authorization = ",
        "'Authorization' => ",
        "\"Authorization\"=>",
        "set(\"Authorization\", ",
        "headers[\"Authorization\"] = ",
        "$h['Authorization'] = ",
        "h[ \"Authorization\" ]: ",
    ];

    #[test]
    fn basic_behind_any_literal_and_separator_is_redacted() {
        let basic = ["Ba", "sic "].concat();
        for sep in SEPARATORS {
            for (open, close) in OPENERS {
                let s = format!("{sep}{open}{basic}{RUN}{close};");
                let out = redact(&s);
                assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
                assert_eq!(redact(&out), out, "{s:?}");
            }
        }
        let s = format!("'Authorization' => {basic}{RUN}");
        assert_eq!(redact(&s), "'Authorization' => Basic [REDACTED]");
        for s in [
            "`Authorization` => basically fine",
            "Authorization == \"x\"",
            "headers[\"Authorization\"] != `none`",
            "Authorization: `Bearer ${t}`",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    /// Passwords and user names holding backslash-escaped blanks.
    fn escaped_curl() -> Vec<String> {
        vec![
            format!("curl -u fake:my\\ two\\ {RUN}"),
            format!("curl -u fake:{RUN}\\ {RUN}"),
            format!("curl -u my\\ user:{RUN}"),
            format!("curl -u fake:\"a\"\\ {RUN}"),
            format!("curl -u fake:'a b'c\\ d\\ {RUN}"),
            format!("curl --user fake:a\\\t{RUN}"),
            format!("curl -ufake:a\\\\ {RUN}"),
            format!("{{\"cmd\": \"curl -u fake:my\\\\ {RUN}\"}}"),
        ]
    }

    #[test]
    fn a_backslash_escaped_blank_does_not_end_a_curl_password() {
        for s in escaped_curl() {
            let out = redact(&format!("{s} x"));
            assert!(!out.contains("QQQ"), "{s:?} -> {out:?}");
            assert!(out.contains("[REDACTED]"), "{s:?} -> {out:?}");
            assert!(out.ends_with(" x"), "{out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
        // A backslash before the line break continues the command, not the word.
        assert_eq!(
            redact("curl -u a:b \\\n  next"),
            "curl -u [REDACTED] \\\n  next"
        );
    }

    proptest! {
        #[test]
        fn quoted_basic_and_escaped_curl_survive_arbitrary_text(
            pre in "[^Q]{0,60}",
            post in "[^Q]{0,60}",
            sep in prop::sample::select(SEPARATORS.to_vec()),
            opener in prop::sample::select(OPENERS.to_vec()),
            words in prop::collection::vec("[a-z]{1,6}", 1..6),
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let (open, close) = opener;
            let basic = ["Ba", "sic "].concat();
            let header = format!("{sep}{open}{basic}{RUN}{close}");
            let curl = format!("curl -u fake:{}\\ {RUN}", words.join("\\ "));
            for s in [header, curl] {
                let out = redact(&format!("{pre} {s} {post}"));
                prop_assert!(!out.contains("QQQ"), "{}", out);
                prop_assert_eq!(redact(&out), out);
            }
        }
    }

    #[test]
    fn adversarial_call_input_is_fast() {
        let start = std::time::Instant::now();
        for unit in [
            "-u",
            " -u ",
            " -u '",
            " -u \"a:",
            " -u a://\\ ",
            " -u a\\ ",
            "Authorization => br#",
            "Authorization\"] = `",
            " --user=",
            "Authorization,\n",
            "Authorization, \"",
        ] {
            let _ = redact(&unit.repeat(20_000 / unit.len()));
        }
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn each_call_shape_in_arbitrary_text_is_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            post in "[^Q]{0,60}",
            which in 0..call_shapes().len(),
            pad in prop::option::of(16_300usize..16_420),
        ) {
            let secret = call_shapes()[which].clone();
            let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
            let out = redact(&format!("{pre} {secret} {post}"));
            prop_assert!(!out.contains("QQQ"), "{}", out);
            prop_assert_eq!(redact(&out), out);
        }

        #[test]
        fn call_fragments_never_panic_and_stay_idempotent(
            parts in prop::collection::vec(prop_oneof![
                prop::sample::select(vec![
                    "-u", "-su", "--user", "=", " ", ":", "'", "\"", "\\\"", "\\", ",", "\n",
                    "Authorization", "Basic ", "Bearer", "\u{a0}", "[REDACTED]", "1000",
                    "`", "=>", "]", "b", "#", "\\ ", "//",
                ]).prop_map(String::from),
                ".{0,6}",
            ], 0..50)
        ) {
            let once = redact(&parts.concat());
            prop_assert!(once.len() <= MAX_BYTES + TRUNC.len());
            prop_assert_eq!(redact(&once), once);
        }
    }

    proptest! {
        #[test]
        fn each_shape_in_arbitrary_text_is_redacted_and_idempotent(
            pre in "[^Q]{0,60}",
            post in "[^Q]{0,60}",
            which in 0..shapes().len(),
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
