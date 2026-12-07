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

/// Byte length of the string literal opening at `rest`, or `None` when a
/// single quote has no partner (a Rust lifetime, say).
fn string_len(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let (_, quote) = chars.next()?;
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return Some(i + c.len_utf8());
        }
    }
    (quote != '\'').then_some(rest.len())
}

fn is_comment_start(rest: &str) -> bool {
    rest.starts_with("//")
        || (rest.starts_with('#') && !rest.starts_with("#[") && !rest.starts_with("#!"))
}

/// Kind and byte length of the token at the start of non-empty `rest`.
fn next_token(rest: &str) -> (TokenKind, usize) {
    let c = rest.chars().next().unwrap_or(' ');
    if is_comment_start(rest) {
        return (TokenKind::Comment, rest.len());
    }
    if matches!(c, '"' | '\'' | '`') {
        if let Some(n) = string_len(rest) {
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
    let mut spans: Vec<Span> = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let (kind, n) = next_token(rest);
        let (text, tail) = rest.split_at(n);
        match spans.last_mut() {
            Some(last) if last.kind == kind => last.text.push_str(text),
            _ => spans.push(Span {
                kind,
                text: text.to_string(),
            }),
        }
        rest = tail;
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
