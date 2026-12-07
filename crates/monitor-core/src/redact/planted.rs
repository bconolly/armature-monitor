//! Planted-secret tests: fake secrets are assembled at run time from pieces
//! so no secret-shaped literal is committed.

use super::{pass, redact, MAX_BYTES, SCAN_MARGIN, TRUNC};
use proptest::prelude::*;

const RUN: &str = "QQQQQQQQQQQQQQQQQQQQQQQQ";

fn pem() -> String {
    [
        "-----BEGIN PRIVATE",
        " KEY-----\n",
        &RUN.repeat(2),
        "\n-----END PRIVATE",
        " KEY-----",
    ]
    .concat()
}

fn pem_no_end() -> String {
    [
        "-----BEGIN RSA PRIVATE",
        " KEY-----\n",
        &RUN.repeat(2),
        "\nmore",
    ]
    .concat()
}

fn url() -> String {
    ["https://fake:", &RUN[..12], "@example.invalid/path"].concat()
}

fn yaml() -> String {
    ["token:\n  ", RUN].concat()
}

#[test]
fn pem_block_is_replaced_whole() {
    let out = redact(&format!("before {} after", pem()));
    assert_eq!(out, "before [REDACTED] after");
}

#[test]
fn pem_begin_without_end_redacts_to_end_of_input() {
    let out = redact(&format!("before {}", pem_no_end()));
    assert_eq!(out, "before [REDACTED]");
}

#[test]
fn pem_label_variants_and_non_private_blocks() {
    for label in [
        "ENCRYPTED PRIVATE",
        "OPENSSH PRIVATE",
        "EC PRIVATE",
        "DSA PRIVATE",
    ] {
        let t = format!("-----BEGIN {label} KEY-----\n{RUN}\n-----END {label} KEY-----\nok");
        assert_eq!(redact(&t), "[REDACTED]\nok", "{label}");
    }
    let public = format!("-----BEGIN PUBLIC KEY-----\n{RUN}\n-----END PUBLIC KEY-----");
    assert_eq!(redact(&public), public);
    let cert = format!("-----BEGIN CERTIFICATE-----\n{RUN}\n-----END CERTIFICATE-----");
    assert_eq!(redact(&cert), cert);
}

#[test]
fn pem_header_needs_closing_dashes_and_a_short_label() {
    let label = |n: usize| ["A".repeat(n - 11), "PRIVATE KEY".to_string()].concat();
    let block = |l: &str| format!("-----BEGIN {l}-----\n{RUN}");
    assert_eq!(redact(&block(&label(40))), "[REDACTED]");
    let long = block(&label(41));
    assert_eq!(redact(&long), long);
    let open = format!("-----BEGIN PRIVATE KEY\n{RUN}");
    assert_eq!(redact(&open), open);
}

#[test]
fn pem_glued_to_a_word_is_still_redacted() {
    let out = redact(&format!("x{}", pem()));
    assert!(!out.contains("QQQQ"), "{out}");
}

#[test]
fn url_userinfo_password_is_redacted() {
    let out = redact(&format!("clone {} now", url()));
    assert_eq!(
        out,
        "clone https://fake:[REDACTED]@example.invalid/path now"
    );
    assert_eq!(redact(&out), out);
}

#[test]
fn url_without_password_is_left_alone() {
    for t in [
        "ssh://git@github.com/x/y.git",
        "https://example.com:8080/path?a=b",
        "see https://example.com/a@b and mailto:a@b.c",
        "https://:@host/x",
    ] {
        assert_eq!(redact(t), t);
    }
}

#[test]
fn url_password_with_a_path_delimiter_is_redacted() {
    for sep in ["/", "?", "#", "\\"] {
        let t = format!("go https://user:pa{sep}{RUN}@host.invalid/x now");
        let out = redact(&t);
        assert_eq!(
            out, "go https://user:[REDACTED]@host.invalid/x now",
            "{sep}"
        );
        assert_eq!(redact(&out), out);
    }
    // A port is not a password, but an `@` later in the token reads as userinfo:
    // accepted over-redaction.
    assert_eq!(
        redact("https://example.com:8080/a@b"),
        "https://example.com:[REDACTED]@b"
    );
    assert_eq!(
        redact("https://example.com:8080/a?b=c@d"),
        "https://example.com:[REDACTED]@d"
    );
    assert_eq!(
        redact("a https://john.smith:123/x@host.invalid b"),
        "a https://john.smith:[REDACTED]@host.invalid b"
    );
    for t in [
        "https://example.com:8080/path",
        "https://example.com:8080/a?b=c",
        "http://localhost:3000/ and a@b.c",
    ] {
        assert_eq!(redact(t), t);
    }
    // The extended scan stops at whitespace, quotes and angle brackets.
    let t = "https://user:pa/x and then@host";
    assert_eq!(redact(t), t);
}

#[test]
fn url_password_that_is_digits_or_a_short_path_is_not_taken_for_a_port() {
    let out = redact("a https://user:123456@host.invalid/x b");
    assert_eq!(out, "a https://user:[REDACTED]@host.invalid/x b");
    let out = redact("a https://user:123/x@host.invalid b");
    assert_eq!(out, "a https://user:[REDACTED]@host.invalid b");
    let out = redact("a https://user:/x@host.invalid b");
    assert_eq!(out, "a https://user:[REDACTED]@host.invalid b");
    assert_eq!(redact("https://user:@host"), "https://user:@host");
}

#[test]
fn url_password_longer_than_the_scan_window_is_redacted_to_its_end() {
    let long = "Q".repeat(400);
    let t = format!("https://user:ab/{long}@host.invalid/x");
    let out = redact(&t);
    assert!(!out.contains("QQQQ"), "{out}");
    assert_eq!(redact(&out), out);
    // A delimiter inside the window ends it: no credential, nothing to hide.
    let t = format!("https://user:ab/c d {long}");
    assert_eq!(redact(&t), t);
}

#[test]
fn yaml_block_scalar_ignores_the_indent_digit_and_takes_a_comment() {
    // The digit never narrows the run: a line less indented than the first
    // content line, but deeper than the key, is still part of the value.
    let t = format!("token: |2\n    {RUN}\n  second\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: | # note\n  {RUN}\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: >- #x\r\n  {RUN}\r\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\r\nnext: 1");
}

#[test]
fn yaml_continuation_is_measured_from_the_key_not_the_first_value_line() {
    let t = format!("token: |\n      {RUN}\n  shallower\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token:\n      {RUN}\n  shallower\nnext: 1");
    assert_eq!(redact(&t), "token:\n      [REDACTED]\nnext: 1");
    // A nested key: its sibling at the same indent is not part of the value.
    let t = format!("a:\n  token: |\n    {RUN}\n    more\n  sib: 1");
    assert_eq!(redact(&t), "a:\n  token: [REDACTED]\n  sib: 1");
    let t = format!("a:\n  token:\n    {RUN}\n  sib: 1");
    assert_eq!(redact(&t), "a:\n  token:\n    [REDACTED]\n  sib: 1");
    let once = redact(&t);
    assert_eq!(redact(&once), once);
}

#[test]
fn yaml_value_not_deeper_than_the_key_is_still_redacted() {
    // Fail closed: the key's indent only lengthens the run, it never rejects.
    assert_eq!(
        redact("  token:\n  abc\nnext: 1"),
        "  token:\n  [REDACTED]\nnext: 1"
    );
    assert_eq!(
        redact("    token:\n  abc\n  more\nnext: 1"),
        "    token:\n  [REDACTED]\nnext: 1"
    );
    assert_eq!(
        redact("  token: |\n  abc\nnext: 1"),
        "  token: [REDACTED]\nnext: 1"
    );
}

#[test]
fn yaml_lines_split_on_lf_crlf_and_lone_cr() {
    assert_eq!(
        redact("  a:\r\n    token:\r\n      abc\r\n    sib: 1"),
        "  a:\r\n    token:\r\n      [REDACTED]\r\n    sib: 1"
    );
    assert_eq!(redact("key:\r\n  secret"), "key:\r\n  secret");
    assert_eq!(redact("token:\r\n  abc"), "token:\r\n  [REDACTED]");
    // A lone CR (old Mac line end) is a line break too: failing to see it
    // would leave the value visible.
    assert_eq!(
        redact("    x\r  token:\n  abc\n  more\nnext"),
        "    x\r  token:\n  [REDACTED]\nnext"
    );
    assert_eq!(
        redact("password:\r  hunter2\rnext: 1"),
        "password:\r  [REDACTED]\rnext: 1"
    );
    assert_eq!(
        redact("token: |\r  x\r  y\rnext: 1"),
        "token: [REDACTED]\rnext: 1"
    );
}

#[test]
fn url_port_check_does_not_hide_a_long_password() {
    for n in [300, 2100] {
        let q = "Q".repeat(n);
        for head in [
            "https://user:12/",
            "https://user:123/",
            "https://u.example:8080/",
        ] {
            let out = redact(&format!("{head}{q}@host.invalid"));
            assert!(!out.contains("QQQQ"), "{head} {n}");
            assert_eq!(redact(&out), out);
        }
    }
    // Accepted over-redaction: a port URL whose path outruns the window.
    let out = redact(&format!("https://example.com:8080/{}", "a".repeat(400)));
    assert!(out.contains("[REDACTED]") && !out.contains("aaaa"), "{out}");
    // Under the window it is a port and stays.
    let short = format!("https://example.com:8080/{}", "a".repeat(100));
    assert_eq!(redact(&short), short);
}

#[test]
fn url_password_with_an_at_then_a_delimiter_is_redacted_to_the_last_at() {
    for sep in ["/", "?", "#", "\\"] {
        let t = format!("go https://user:p@ss{sep}{RUN}@host.invalid/x now");
        let out = redact(&t);
        assert_eq!(
            out, "go https://user:[REDACTED]@host.invalid/x now",
            "{sep}"
        );
        assert_eq!(redact(&out), out);
    }
    // Accepted over-redaction: an `@` in the path after the host.
    assert_eq!(
        redact("https://u:pw@host.invalid/@me"),
        "https://u:[REDACTED]@me"
    );
    assert_eq!(
        redact("https://u:pw@host.invalid/path"),
        "https://u:[REDACTED]@host.invalid/path"
    );
    let plain = "https://git@github.com/x@y";
    assert_eq!(redact(plain), plain);
}

#[test]
fn yaml_tag_or_anchor_before_the_block_indicator_still_starts_the_scalar() {
    for head in [
        "!!str |",
        "&a |",
        "&a !!str >-",
        "!!str &a |+",
        "!x !y &z |2",
    ] {
        let t = format!("token: {head}\n  {RUN}\nnext: 1");
        assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1", "{head}");
        assert_eq!(
            redact("token: [REDACTED]\nnext: 1"),
            "token: [REDACTED]\nnext: 1"
        );
    }
}

#[test]
fn yaml_value_on_the_key_line_continues_on_deeper_lines() {
    let t = format!("token: {RUN}\n  {RUN}2\n\n  third\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: \"{RUN}\n  {RUN}2\"\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("a:\n  token: {RUN}\n    more\n  sib: 1");
    assert_eq!(redact(&t), "a:\n  token: [REDACTED]\n  sib: 1");
    assert_eq!(
        redact("token: [REDACTED]\n  leaked\nz"),
        "token: [REDACTED]\nz"
    );
    // A value that ends before its line does is whole. A terminated quote is
    // too on the first pass, but the marker it leaves then reaches the end of
    // the line, so the second pass folds the deeper line in: accepted.
    assert_eq!(redact("token: \"abc\"\n  other: 1"), "token: [REDACTED]");
    assert_eq!(redact("token: abc,\n  x"), "token: [REDACTED],\n  x");
    assert_eq!(redact("token = abc\nnext"), "token = [REDACTED]\nnext");
    let once = redact(&t);
    assert_eq!(redact(&once), once);
}

#[test]
fn yaml_key_line_value_with_trailing_blanks_or_comment_still_continues() {
    for tail in ["   ", "\t", "  # note", " #"] {
        let t = format!("token: {RUN}{tail}\n  {RUN}2\nnext: 1");
        assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1", "{tail:?}");
    }
    let t = format!("token: \"{RUN}\n  {RUN}2\"  \nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
}

#[test]
fn yaml_quote_that_may_be_open_folds_the_next_line_in() {
    // A backslash-escaped closing quote, and a doubled single quote, do not
    // end the value.
    let t = format!("token: \"{RUN}\\\"\n  {RUN}2\" \nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: '{RUN}''{RUN}2'\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: '{RUN}''\n  {RUN}2'\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
}

#[test]
fn a_token_that_fills_the_url_window_exactly_is_not_cut() {
    let exact = format!("https://user:/{} end", "a".repeat(256 - "user:/".len()));
    assert_eq!(redact(&exact), exact);
    let over = format!("https://user:/{} end", "a".repeat(256 - "user:/".len() + 1));
    assert!(redact(&over).contains("[REDACTED]"));
}

#[test]
fn yaml_key_line_value_keeps_its_trailing_blanks_when_nothing_continues() {
    assert_eq!(
        redact("token: abc   \nnext: 1"),
        "token: [REDACTED]   \nnext: 1"
    );
    assert_eq!(
        redact("token: abc # c\nnext: 1"),
        "token: [REDACTED] # c\nnext: 1"
    );
}

#[test]
fn yaml_key_indent_is_found_far_back_and_at_the_start_of_the_input() {
    // Sibling at indent 3 is shallower than the key's value base (5): it is
    // not part of the value, whatever the length of the key line.
    let at_start = "    token:\n      abc\n   x\nnext";
    assert_eq!(redact(at_start), "    token:\n      [REDACTED]\n   x\nnext");
    let far = format!("\n    {} token:\n      abc\n   x\nnext", "a".repeat(100));
    assert_eq!(
        redact(&far),
        format!(
            "\n    {} token:\n      [REDACTED]\n   x\nnext",
            "a".repeat(100)
        )
    );
}

#[test]
fn yaml_tag_or_anchor_before_a_plain_or_quoted_value_is_redacted_with_it() {
    let cases = [
        format!("password: !!str {RUN}"),
        format!("private_key: !!binary {RUN}"),
        format!("token: &tok {RUN}"),
        format!("token: !!str \"{RUN}\""),
        format!("token: &a !!str \"{RUN}\""),
        format!("token: !!str '{RUN}'"),
        format!("token = !!str {RUN}"),
    ];
    for t in cases {
        let key = t.split(['=', ':']).next().unwrap().trim().to_string();
        assert_eq!(
            redact(&t),
            format!(
                "{key}{}[REDACTED]",
                &t[key.len()..t.find(['!', '&']).unwrap()]
            ),
            "{t}"
        );
    }
    let t = format!("token: !!str {RUN}\n  {RUN}2\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    let t = format!("token: !!str\n  {RUN}\nnext: 1");
    assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1");
    assert_eq!(
        redact("token: !!str\nnext: 1"),
        "token: [REDACTED]\nnext: 1"
    );
    assert_eq!(redact("token: &a [REDACTED]"), "token: [REDACTED]");
    let once = redact(&t);
    assert_eq!(redact(&once), once);
}

#[test]
fn tags_and_anchors_in_sibling_shapes_do_not_leak() {
    for t in [
        format!("token:\n  !!str {RUN}"),
        format!("{{\"token\": \"{RUN}\"}}"),
        format!("token: !a !b !c !d !e {RUN}"),
        format!("secret = &x {RUN}\n  {RUN}2"),
        format!("token: &a [REDACTED]\n  {RUN}"),
        format!("password: !!str {RUN}   \n  {RUN}2 # c"),
    ] {
        let out = redact(&t);
        assert!(!out.contains("QQQQ"), "{t:?} -> {out:?}");
        assert_eq!(redact(&out), out);
    }
}

#[test]
fn url_with_an_at_then_a_delimiter_fails_closed_when_the_window_is_cut() {
    for sep in ["/", "?", "#"] {
        for n in [300, 2100] {
            let t = format!("https://user:p@ss{sep}{}@host.invalid/x", "Q".repeat(n));
            let out = redact(&t);
            assert!(!out.contains("QQQQ"), "{sep} {n}");
            assert_eq!(redact(&out), out);
        }
    }
    // A cut window with a later `@` still takes the whole token.
    let t = format!(
        "https://u:p@h/{}@x/{}@y end",
        "Q".repeat(200),
        "Q".repeat(200)
    );
    let out = redact(&t);
    assert!(!out.contains("QQQQ") && out.ends_with(" end"), "{out}");
}

#[test]
fn yaml_value_on_the_next_line_is_redacted() {
    assert_eq!(redact(&yaml()), "token:\n  [REDACTED]");
    assert_eq!(
        redact("secret:\r\n\tabc def\r\nnext: 1"),
        "secret:\r\n\t[REDACTED]\r\nnext: 1"
    );
    assert_eq!(
        redact("api_key: \n  \"a b\"\nz"),
        "api_key: \n  [REDACTED]\nz"
    );
    let once = redact(&yaml());
    assert_eq!(redact(&once), once);
}

#[test]
fn yaml_unindented_next_line_is_not_a_value() {
    for t in ["token:\nfoo: 1", "token:\n- a", "token:\n\nfoo", "token:"] {
        assert_eq!(redact(t), t);
    }
}

#[test]
fn secret_key_then_pem_block_is_redacted_whole() {
    let out = redact(&format!("secret = {}\nafter", pem()));
    assert_eq!(out, "secret = [REDACTED]\nafter");
    let out = redact(&format!("password: \"{}\"\nafter", pem()));
    assert_eq!(out, "password: [REDACTED]\nafter");
    let out = redact(&format!("{{\\\"token\\\":\\\"{}\\\"}}", pem()));
    assert!(!out.contains("QQQQ") && !out.contains("END"), "{out}");
    assert_eq!(redact(&out), out);
}

#[test]
fn next_line_pem_block_is_redacted_whole() {
    let body = pem().replace('\n', "\n  ");
    let out = redact(&format!("token:\n  {body}\nnext: 1"));
    assert_eq!(out, "token:\n  [REDACTED]\nnext: 1");
    assert_eq!(redact(&out), out);
}

#[test]
fn yaml_block_scalar_is_redacted_to_its_last_indented_line() {
    for ind in ["|", ">", ">-", "|+", "|2", "|-", ">+1", "| "] {
        let t = format!("token: {ind}\n  {RUN}\n    deeper\n\n  last\nnext: 1");
        assert_eq!(redact(&t), "token: [REDACTED]\nnext: 1", "{ind}");
        assert_eq!(
            redact("token: [REDACTED]\nnext: 1"),
            "token: [REDACTED]\nnext: 1"
        );
    }
    let crlf = redact(&format!("secret: |\r\n  {RUN}\r\n  b\r\nnext: 1"));
    assert_eq!(crlf, "secret: [REDACTED]\r\nnext: 1");
    let to_end = redact(&format!("password: >\n\t{RUN}\n\tmore"));
    assert_eq!(to_end, "password: [REDACTED]");
    // An empty block scalar has nothing to hide, and a bare `|` is not a value.
    assert_eq!(redact("token: |\nnext: 1"), "token: [REDACTED]\nnext: 1");
    // Not an indicator but a plain value that reaches the end of its line, so
    // the deeper line is its continuation.
    assert_eq!(redact("token: |x\n  more"), "token: [REDACTED]");
}

#[test]
fn yaml_block_scalar_holding_a_pem_block_is_redacted_whole() {
    let t = format!("token: |\n  x\n{}\nnext: 1", pem());
    let out = redact(&t);
    assert!(!out.contains("QQQQ") && !out.contains("END"), "{out}");
    assert_eq!(redact(&out), out);
}

#[test]
fn yaml_plain_multi_line_next_line_value_is_redacted() {
    let t = format!("token:\n  {RUN}\n  second\n\n  third\nnext: 1");
    assert_eq!(redact(&t), "token:\n  [REDACTED]\nnext: 1");
    assert_eq!(
        redact("token:\n  [REDACTED]\n  leaked\nz"),
        "token:\n  [REDACTED]\nz"
    );
    let once = redact(&t);
    assert_eq!(redact(&once), once);
}

#[test]
fn url_straddling_the_output_cap_is_redacted_before_the_cut() {
    // The password starts 6 bytes before the cap; only the scan margin lets
    // the scan see the `@` that proves it is userinfo.
    let t = format!(
        "{}https://fake:{RUN}@example.invalid/path",
        "a".repeat(16_365)
    );
    let out = redact(&t);
    assert!(!out.contains("QQ"), "{}", &out[out.len() - 40..]);
    assert!(out.ends_with(TRUNC));
    assert_eq!(redact(&out), out);
}

#[test]
fn a_replacement_that_exposes_a_new_match_needs_a_second_pass() {
    // The marker lands beside `://` and `@`, which a single pass cannot see.
    // A search over 2.5 million 5-fragment inputs found none that needs a
    // third changing pass, so the passes beyond two are untested headroom.
    let t = "://Bearer abcdefghijklmnopqrstuvwxyz://@";
    let once = pass(t);
    assert_ne!(redact(t), once);
    assert_eq!(redact(&redact(t)), redact(t));
}

#[test]
fn more_secret_keys_and_age_identities_are_redacted() {
    for key in [
        "private_key",
        "PRIVATE_KEY",
        "pwd",
        "credential",
        "access_key",
        "AWS_ACCESS_KEY",
    ] {
        let out = redact(&format!("{key} = {RUN}\nz"));
        assert_eq!(out, format!("{key} = [REDACTED]\nz"), "{key}");
    }
    let age = ["AGE-SECRET", "-KEY-1", &"Q".repeat(58)].concat();
    let out = redact(&format!("id {age} end"));
    assert_eq!(out, "id [REDACTED] end");
    assert_eq!(
        redact("AGE-SECRET-KEY-1 is the prefix"),
        "AGE-SECRET-KEY-1 is the prefix"
    );
}

#[test]
fn input_is_bounded_before_the_scan() {
    let big = format!("{}{}", "a".repeat(MAX_BYTES + SCAN_MARGIN + 10), pem());
    let out = redact(&big);
    assert!(out.ends_with(TRUNC) && !out.contains("QQQQ"));
    assert_eq!(redact(&out), out);
    // Redaction shrinks the text below the cap, yet dropped input is flagged.
    let shrink = format!(
        "{}{}",
        pem().repeat(2000),
        "a".repeat(MAX_BYTES + SCAN_MARGIN)
    );
    let out = redact(&shrink);
    assert!(
        out.ends_with(TRUNC),
        "{}",
        &out[out.len().saturating_sub(40)..]
    );
    assert_eq!(redact(&out), out);
    let huge = "ab".repeat(2_000_000);
    assert!(redact(&huge).len() <= MAX_BYTES + TRUNC.len());
}

#[test]
fn unicode_space_around_the_separator_does_not_hide_the_value() {
    for sp in ["\u{a0}", "\u{3000}", "\u{2003}", " \u{a0} "] {
        for s in [
            format!("password:{sp}{RUN}"),
            format!("password{sp}={sp}\"{RUN}\""),
            format!("{{\"token\":{sp}\"{RUN}\"}}"),
        ] {
            let out = redact(&s);
            assert!(!out.contains("QQQQ"), "{s:?} -> {out:?}");
            assert_eq!(redact(&out), out, "{s:?}");
        }
    }
    // A line break is not inline space: the value is still the next line.
    assert!(!redact(&format!("token:\u{a0}\n  {RUN}")).contains("QQQQ"));
}

#[test]
fn yaml_comment_after_a_tag_or_key_is_not_the_value() {
    for s in [
        format!("token: !!str # c\n  {RUN}"),
        format!("token: &a !!str  # a longer comment\n  {RUN}"),
        format!("token: # c\n  {RUN}"),
        format!("token: !!str # c\r\n  {RUN}\n  {RUN}2"),
    ] {
        let out = redact(&s);
        assert!(!out.contains("QQQQ"), "{s:?} -> {out:?}");
        assert_eq!(redact(&out), out, "{s:?}");
    }
    // Nothing follows the comment: only the comment line is at stake.
    let out = redact("token: !!str # c\nnext: 1");
    assert!(out.ends_with("\nnext: 1"), "{out}");
}

/// Indent of the line the planted key lands on: the leading blanks of the last
/// line of what precedes it, or none when a padding run of text comes first.
fn key_line_indent(pre: &str, pad: Option<usize>) -> usize {
    if pad.is_some() {
        return 0;
    }
    let line = pre.rsplit(['\n', '\r']).next().unwrap_or("");
    line.chars().take_while(|&c| c == ' ' || c == '\t').count()
}

proptest! {
    #[test]
    fn planted_secret_wrapped_in_text_never_survives(
        pre in "[^Q]{0,60}",
        post in "[^Q]{0,60}",
        which in 0usize..19,
        pad in prop::option::of(16_300usize..16_420),
    ) {
        // A continuation must be deeper than the key to belong to its value, so
        // it is indented from the key line's own indent, whatever `pre` holds.
        let ind = " ".repeat(key_line_indent(&pre, pad) + 2);
        let secret = [pem(), pem_no_end(), url(), yaml(), format!("token: {}", pem()),
            format!("token: |\n  a\n  {RUN}\n  b"), format!("token:\n  a\n  {RUN}\n  b"),
            format!("https://user:p@ss/{RUN}@host.invalid/x"),
            format!("https://user:12/{}@host.invalid", RUN.repeat(14)),
            format!("token: !!str |\n  {RUN}"),
            format!("token: {RUN}\n{ind}{RUN}2"),
            format!("password:\r  {RUN}"),
            format!("token: \"{RUN}\n{ind}{RUN}\""),
            format!("token: !!str {RUN}"),
            format!("token: &a {RUN}"),
            format!("token: &a !!str \"{RUN}\""),
            format!("token: !!str {RUN}\n{ind}{RUN}2"),
            format!("https://user:p@ss/{}@host.invalid", RUN.repeat(14)),
            format!("https://user:p@ss?{}@host.invalid/x", "Q".repeat(300))][which].clone();
        let pre = pad.map_or(pre.clone(), |n| format!("{}{pre}", "a".repeat(n)));
        let out = redact(&format!("{pre}{secret}{post}"));
        prop_assert!(!out.contains("QQQQ"), "{}", out);
        prop_assert_eq!(redact(&out), out);
    }

    #[test]
    fn arbitrary_text_with_secret_fragments_never_panics_and_is_idempotent(
        parts in prop::collection::vec(prop_oneof![
            Just("-----BEGIN PRIVATE KEY-----".to_string()),
            Just("-----END PRIVATE KEY-----".to_string()),
            Just("://".to_string()), Just("@".to_string()), Just(":".to_string()),
            Just("token:".to_string()), Just("token: |-\n".to_string()), Just("token: !!str &a |\n".to_string()),
            Just("\r".to_string()), Just("/".to_string()), Just("?".to_string()), Just("#".to_string()), Just("  ".to_string()), Just("\n".to_string()), Just("\r\n  ".to_string()),
            Just("[REDACTED]".to_string()), Just(TRUNC.to_string()),
            ".{0,8}",
        ], 0..50)
    ) {
        let once = redact(&parts.concat());
        prop_assert!(once.len() <= MAX_BYTES + TRUNC.len());
        prop_assert_eq!(redact(&once), once);
    }
}
