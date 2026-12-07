//! Line-based syntax highlighter for the code panel. Pure; no IO.

use crate::palette::TokenKind;

/// A run of text of one kind. Spans of a line concatenate back to the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub kind: TokenKind,
    pub text: String,
}

/// Words coloured as keywords; a union of common Rust, JS and Python ones.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "class", "const", "continue", "def", "else", "enum", "export",
    "fn", "for", "from", "function", "if", "impl", "import", "in", "let", "loop", "match", "mod",
    "mut", "pub", "return", "self", "struct", "trait", "type", "use", "var", "while",
];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte length of the `"` or backtick string opening at `rest`; one with no
/// partner runs to the end of the line.
fn string_len(rest: &str, steps: &mut usize) -> usize {
    let mut chars = rest.char_indices();
    let quote = chars.next().map(|(_, c)| c);
    while let Some((i, c)) = chars.next() {
        *steps += 1;
        if c == '\\' {
            chars.next();
        } else if Some(c) == quote {
            return i + c.len_utf8();
        }
    }
    rest.len()
}

/// Positions of the single quotes no backslash escapes, found in one pass.
fn unescaped_quotes(line: &str, steps: &mut usize) -> Vec<usize> {
    let mut escaped = false;
    let mut found = Vec::new();
    for (i, b) in line.bytes().enumerate() {
        *steps += 1;
        if b == b'\'' && !escaped {
            found.push(i);
        }
        escaped = b == b'\\' && !escaped;
    }
    found
}

/// Byte length of the single-quoted literal opening at `at`, or `None` for a
/// lone quote or a Rust lifetime. `quotes` only moves forward, so a line is
/// never scanned again for each of its quotes.
fn single_quoted_len(
    line: &str,
    at: usize,
    quotes: &mut &[usize],
    steps: &mut usize,
) -> Option<usize> {
    while quotes.first().is_some_and(|&q| q <= at) {
        *steps += 1;
        *quotes = &quotes[1..];
    }
    let end = quotes.first()? + 1;
    // No literal is followed straight by a name: this partner opens the next
    // lifetime, as in `<'a>(x: &'a str)`.
    if line[end..].starts_with(is_ident_char) {
        return None;
    }
    // After `<` or `&` a name with no quote right behind it is a lifetime.
    let head = &line[..at];
    let mut inner = line[at + 1..].chars();
    let named = inner.next().is_some_and(is_ident_start) && inner.next() != Some('\'');
    let borrow = head.ends_with('&') && !head.ends_with("&&");
    // `Array<'foo'>`: closed by a type-literal terminator, so not a lifetime.
    let literal = line[at + 1..end - 1]
        .chars()
        .all(|ch| ch != ' ' && ch != '<')
        && line[end..].trim_start().starts_with(['>', ',', '|', ')']);
    (!(named && (borrow || (head.ends_with('<') && !literal)))).then_some(end - at)
}

/// `#` opens a comment only at the line start or after whitespace, so raw
/// strings (`r#"x"#`) and private fields (`this.#x`) stay code.
fn is_comment_start(head: &str, rest: &str) -> bool {
    rest.starts_with("//")
        || (rest.starts_with('#')
            && !rest.starts_with("#[")
            && !rest.starts_with("#!")
            && head.chars().next_back().is_none_or(char::is_whitespace))
}

/// Kind and byte length of the token starting at `at`, inside the line.
fn next_token(
    line: &str,
    at: usize,
    quotes: &mut &[usize],
    steps: &mut usize,
) -> (TokenKind, usize) {
    let (head, rest) = line.split_at(at);
    let c = rest.chars().next().unwrap_or(' ');
    if is_comment_start(head, rest) {
        return (TokenKind::Comment, rest.len());
    }
    if matches!(c, '"' | '`') {
        return (TokenKind::String, string_len(rest, steps));
    }
    if c == '\'' {
        if let Some(n) = single_quoted_len(line, at, quotes, steps) {
            return (TokenKind::String, n);
        }
    }
    if c.is_ascii_digit() {
        let n = rest
            .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.'))
            .unwrap_or(rest.len());
        return (TokenKind::Number, n);
    }
    if is_ident_start(c) {
        let n = rest
            .find(|ch: char| !is_ident_char(ch))
            .unwrap_or(rest.len());
        let kind = if KEYWORDS.contains(&&rest[..n]) {
            TokenKind::Keyword
        } else {
            TokenKind::Plain
        };
        return (kind, n);
    }
    if c.is_ascii_punctuation() {
        return (TokenKind::Punct, c.len_utf8());
    }
    (TokenKind::Plain, c.len_utf8())
}

/// Split one line into kind-tagged spans. Never panics.
pub fn highlight_line(line: &str) -> Vec<Span> {
    tokenise(line, &mut 0)
}

/// [`highlight_line`], adding to `steps` the characters it looks at.
fn tokenise(line: &str, steps: &mut usize) -> Vec<Span> {
    let found = unescaped_quotes(line, steps);
    let mut quotes = found.as_slice();
    let mut spans: Vec<Span> = Vec::new();
    let mut at = 0;
    while at < line.len() {
        let (kind, n) = next_token(line, at, &mut quotes, steps);
        let text = &line[at..at + n];
        *steps += n;
        match spans.last_mut() {
            Some(last) if last.kind == kind => last.text.push_str(text),
            _ => spans.push(Span {
                kind,
                text: text.to_string(),
            }),
        }
        at += n;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use TokenKind::{Comment, Keyword, Number, Plain, Punct};
    type Str = std::string::String;

    fn kinds(line: &str) -> Vec<(TokenKind, Str)> {
        highlight_line(line)
            .into_iter()
            .map(|s| (s.kind, s.text))
            .collect()
    }

    fn t(k: TokenKind, s: &str) -> (TokenKind, Str) {
        (k, s.to_string())
    }

    #[test]
    fn empty_line_has_no_spans() {
        assert!(highlight_line("").is_empty());
    }

    #[test]
    fn keyword_ident_number_punct() {
        assert_eq!(
            kinds("let x = 42;"),
            vec![
                t(Keyword, "let"),
                t(Plain, " x "),
                t(Punct, "="),
                t(Plain, " "),
                t(Number, "42"),
                t(Punct, ";")
            ]
        );
    }

    #[test]
    fn keyword_inside_identifier_is_plain() {
        assert_eq!(kinds("letter"), vec![t(Plain, "letter")]);
    }

    #[test]
    fn string_with_escaped_quote() {
        assert_eq!(
            kinds(r#"a "b\"c" d"#),
            vec![
                t(Plain, "a "),
                t(TokenKind::String, r#""b\"c""#),
                t(Plain, " d")
            ]
        );
    }

    #[test]
    fn unterminated_string_runs_to_end_of_line() {
        assert_eq!(
            kinds(r#"x "abc"#),
            vec![t(Plain, "x "), t(TokenKind::String, r#""abc"#)]
        );
    }

    #[test]
    fn lifetime_tick_is_not_a_string() {
        assert!(kinds("&'a str")
            .iter()
            .all(|(k, _)| *k != TokenKind::String));
    }

    #[test]
    fn a_lifetime_pair_is_not_a_string() {
        for line in [
            "fn f<'a>(x: &'a str) {}",
            "impl<'de> Visitor<'de> for V<'de>",
            "struct S<'a, 'b>(&'a u8, &'b u8);",
            "fn g(x: Foo<'_>) -> Bar<'_> {",
            "where T: 'static + Into<&'static str>",
        ] {
            assert!(
                kinds(line).iter().all(|(k, _)| *k != TokenKind::String),
                "{line}: {:?}",
                kinds(line)
            );
        }
    }

    #[test]
    fn single_quoted_literals_are_still_strings() {
        for (line, want) in [
            ("c == 'x';", "'x'"),
            ("c == '\\'';", "'\\''"),
            ("c == '\\u{1F600}';", "'\\u{1F600}'"),
            ("x = 'two words'", "'two words'"),
            ("import a from './a';", "'./a'"),
            ("fn f<'a>(c: char) { c == 'x' }", "'x'"),
            ("m = {'k': b'v'}", "'k'"),
            ("type A = Array<'foo'>;", "'foo'"),
            ("type B = Promise<'ok' | 'err'>;", "'ok'"),
            ("type C = Map<'key', V>;", "'key'"),
        ] {
            assert!(
                kinds(line).contains(&t(TokenKind::String, want)),
                "{line}: {:?}",
                kinds(line)
            );
        }
    }

    #[test]
    fn a_hash_starts_a_comment_only_at_line_start_or_after_whitespace() {
        for line in [r##"let s = r#"x"#;"##, "return this.#x;", "url = a/b#frag"] {
            assert!(
                kinds(line).iter().all(|(k, _)| *k != Comment),
                "{line}: {:?}",
                kinds(line)
            );
        }
        assert_eq!(kinds("x # y")[1], t(Comment, "# y"));
        assert_eq!(kinds("\t# y")[1], t(Comment, "# y"));
    }

    /// Steps allowed per byte of the line.
    const STEPS_PER_BYTE: usize = 8;

    fn assert_linear(line: &str) {
        let mut steps = 0;
        tokenise(line, &mut steps);
        assert!(
            steps <= STEPS_PER_BYTE * line.len(),
            "{steps} steps for {} bytes",
            line.len()
        );
    }

    #[test]
    fn unpaired_quotes_do_not_rescan_the_line() {
        assert_linear(&"\\'".repeat(4000));
        assert_linear(&format!("'{}", "\\'".repeat(4000)));
        assert_linear(&"'a ".repeat(4000));
        assert_linear(&"<'a>(".repeat(4000));
        assert_linear(&format!("{}'a", " ".repeat(8000)).repeat(2));
    }

    #[test]
    fn line_comment_runs_to_end() {
        assert_eq!(
            kinds("x // let \"y\""),
            vec![t(Plain, "x "), t(Comment, "// let \"y\"")]
        );
    }

    #[test]
    fn hash_comment_but_not_rust_attribute() {
        assert_eq!(kinds("# note"), vec![t(Comment, "# note")]);
        assert!(kinds("#[derive(Debug)]").iter().all(|(k, _)| *k != Comment));
    }

    #[test]
    fn non_ascii_is_preserved() {
        let line = "let é = \"日本\"; // ü";
        let joined: Str = highlight_line(line)
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(joined, line);
    }

    proptest! {
        #[test]
        fn quote_lines_take_linear_steps(
            // Runs of one part, so long stretches of escaped or unpaired
            // quotes come up.
            runs in prop::collection::vec(
                (
                    prop::sample::select(vec!["'", "\\'", "\\", "a", " ", "<", "'a", "\"", "#", "é"]),
                    1usize..300,
                ),
                0..8,
            )
        ) {
            let line: Str = runs.iter().map(|(part, n)| part.repeat(*n)).collect();
            let mut steps = 0;
            let spans = tokenise(&line, &mut steps);
            prop_assert!(steps <= STEPS_PER_BYTE * line.len(), "{} for {}", steps, line.len());
            let joined: Str = spans.iter().map(|s| s.text.as_str()).collect();
            prop_assert_eq!(joined, line);
        }

        #[test]
        fn spans_concatenate_to_the_line(line in "\\PC{0,200}") {
            let joined: Str = highlight_line(&line).iter().map(|s| s.text.as_str()).collect();
            prop_assert_eq!(joined, line);
        }

        #[test]
        fn never_panics_and_spans_are_nonempty_and_merged(line in any::<Str>()) {
            let spans = highlight_line(&line);
            for s in &spans { prop_assert!(!s.text.is_empty()); }
            for w in spans.windows(2) { prop_assert_ne!(w[0].kind, w[1].kind); }
        }

        #[test]
        fn code_like_input_round_trips(line in "[a-z0-9 \"'#/\\\\(){};=.,_-]{0,120}") {
            let joined: Str = highlight_line(&line).iter().map(|s| s.text.as_str()).collect();
            prop_assert_eq!(joined, line);
        }
    }
}
