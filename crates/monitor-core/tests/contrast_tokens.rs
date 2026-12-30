//! Contrast over the colour tokens in web/tokens.css: every text pair is at least
//! 4.5:1 and every boundary (non-text) pair at least 3:1. A translucent token is
//! composited over the colour it sits on before it is measured.

use std::collections::HashMap;

use monitor_core::contrast::contrast_ratio;
use monitor_core::palette::{Rgb, TokenKind, CODE_BG, PROP_TOKENS, STAGE_BG};

const TOKENS: &str = include_str!("../../../web/tokens.css");

/// A colour with alpha, 0..=255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rgba(Rgb, u8);

/// `#rrggbb` or `#rrggbbaa`; anything else is None.
fn parse_hex(v: &str) -> Option<Rgba> {
    let d = v.trim().strip_prefix('#')?;
    if !d.is_ascii() || !(d.len() == 6 || d.len() == 8) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&d[i..i + 2], 16).ok();
    let a = if d.len() == 8 { byte(6)? } else { 255 };
    Some(Rgba(Rgb(byte(0)?, byte(2)?, byte(4)?), a))
}

/// Every `--name: #hex;` declaration; lines that are not colour declarations are
/// skipped. Total over any input.
fn parse_tokens(css: &str) -> HashMap<String, Rgba> {
    let mut out = HashMap::new();
    for decl in css.split([';', '{', '}']) {
        let Some((name, value)) = decl.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if let (true, Some(c)) = (name.starts_with("--"), parse_hex(value)) {
            out.insert(name.to_string(), c);
        }
    }
    out
}

/// `fg` laid over the opaque `base`.
fn over(fg: Rgba, base: Rgb) -> Rgb {
    let a = u32::from(fg.1);
    let mix = |f: u8, b: u8| ((u32::from(f) * a + u32::from(b) * (255 - a) + 127) / 255) as u8;
    Rgb(
        mix((fg.0).0, base.0),
        mix((fg.0).1, base.1),
        mix((fg.0).2, base.2),
    )
}

struct Tokens(HashMap<String, Rgba>);

impl Tokens {
    fn get(&self, name: &str) -> Rgba {
        *self
            .0
            .get(name)
            .unwrap_or_else(|| panic!("no token {name}"))
    }
    /// The token laid over `base` (a token name).
    fn on(&self, name: &str, base: &str) -> Rgb {
        over(self.get(name), self.opaque(base))
    }
    fn opaque(&self, name: &str) -> Rgb {
        let c = self.get(name);
        assert_eq!(c.1, 255, "{name} must be opaque");
        c.0
    }
}

fn ratio(a: Rgb, b: Rgb) -> f64 {
    contrast_ratio(a, b)
}

/// (label, ratio) for every text pair, then every non-text pair.
type Pairs = Vec<(String, f64)>;

fn pairs(t: &Tokens) -> (Pairs, Pairs) {
    let mut text = vec![];
    let mut non = vec![];
    let mut tx = |l: &str, fg: Rgb, bg: Rgb| text.push((l.to_string(), ratio(fg, bg)));
    let code = t.opaque("--code-bg");
    let add = t.on("--add-bg", "--code-bg");
    let del = t.on("--del-bg", "--code-bg");
    for k in ["plain", "keyword", "string", "comment", "number", "punct"] {
        let name = format!("--tok-{k}");
        let fg = t.opaque(&name);
        tx(&format!("{k} on code"), fg, code);
        tx(&format!("{k} on added line"), fg, add);
        tx(&format!("{k} on removed line"), fg, del);
    }
    for (n, bg) in [("code", code), ("added line", add), ("removed line", del)] {
        tx(
            &format!("gutter number on {n}"),
            t.opaque("--gutter-fg"),
            bg,
        );
        tx(&format!("sign on {n}"), t.opaque("--sign-fg"), bg);
    }
    tx(
        "inactive tab on page",
        t.opaque("--tab-fg"),
        t.opaque("--page-bg"),
    );
    tx(
        "selected tab",
        t.opaque("--tab-selected-fg"),
        t.opaque("--tab-selected-bg"),
    );
    tx("page text", t.opaque("--page-fg"), t.opaque("--page-bg"));
    tx(
        "chip default",
        t.opaque("--chip-default"),
        t.opaque("--chip-bg"),
    );
    for p in [
        "architect",
        "developer",
        "code-reviewer",
        "security",
        "judge",
        "designer",
        "reader",
    ] {
        tx(
            &format!("chip {p}"),
            t.opaque(&format!("--p-{p}")),
            t.opaque("--chip-bg"),
        );
    }
    tx(
        "page text on diff added",
        t.opaque("--page-fg"),
        t.on("--diff-add-bg", "--page-bg"),
    );
    tx(
        "page text on diff removed",
        t.opaque("--page-fg"),
        t.on("--diff-del-bg", "--page-bg"),
    );
    let mut nt = |l: &str, a: Rgb, b: Rgb| non.push((l.to_string(), ratio(a, b)));
    nt("add bar on code", t.opaque("--add-bar"), code);
    nt("del bar on code", t.opaque("--del-bar"), code);
    nt(
        "inactive tab border on page",
        t.opaque("--tab-border"),
        t.opaque("--page-bg"),
    );
    nt(
        "selected tab fill on page",
        t.opaque("--tab-selected-bg"),
        t.opaque("--page-bg"),
    );
    nt(
        "chip fill on page",
        t.opaque("--chip-bg"),
        t.opaque("--page-bg"),
    );
    tx(
        "banner text on banner",
        t.opaque("--page-fg"),
        t.opaque("--banner-bg"),
    );
    nt(
        "banner border on page",
        t.opaque("--banner-border"),
        t.opaque("--page-bg"),
    );
    // The ring's top edge paints over the selected tab and the code panel, and an
    // inactive tab's ring overlaps its neighbour, so it is measured on the dark fill too.
    for (l, bg) in [
        ("focus ring on page", "--page-bg"),
        ("focus ring on code", "--code-bg"),
        ("focus ring on selected tab", "--tab-selected-bg"),
        ("focus ring on chip", "--chip-bg"),
    ] {
        nt(l, t.opaque("--focus-ring"), t.opaque(bg));
    }
    // Every prop is outlined in the rim colour against the stage; inside it, ink on paper and
    // the terminal's prompt on its screen. The link to a new crab is a line on the stage.
    for (l, fg) in [
        ("prop rim on stage", "--prop-rim"),
        ("prop paper on stage", "--prop-paper"),
        ("prop accent on stage", "--prop-accent"),
        ("prop alert on stage", "--prop-alert"),
        ("spawn link on stage", "--spawn-link"),
    ] {
        nt(l, t.opaque(fg), STAGE_BG);
    }
    for (l, fg, bg) in [
        ("prop ink on paper", "--prop-ink", "--prop-paper"),
        ("prop ink on accent", "--prop-ink", "--prop-accent"),
        ("prop prompt on screen", "--prop-code", "--prop-screen"),
        ("prop alert on screen", "--prop-alert", "--prop-screen"),
    ] {
        nt(l, t.opaque(fg), t.opaque(bg));
    }
    (text, non)
}

fn tokens() -> Tokens {
    Tokens(parse_tokens(TOKENS))
}

#[test]
fn every_text_pair_is_at_least_4_5_to_1() {
    let (text, _) = pairs(&tokens());
    let low: Vec<_> = text.iter().filter(|(_, r)| *r < 4.5).collect();
    assert!(low.is_empty(), "below 4.5:1: {low:?}");
}

#[test]
fn every_non_text_pair_is_at_least_3_to_1() {
    let (_, non) = pairs(&tokens());
    let low: Vec<_> = non.iter().filter(|(_, r)| *r < 3.0).collect();
    assert!(low.is_empty(), "below 3:1: {low:?}");
}

#[test]
fn the_pairs_include_the_tinted_lines_and_the_inactive_tab() {
    let (text, _) = pairs(&tokens());
    for want in [
        "keyword on added line",
        "plain on removed line",
        "inactive tab on page",
        "chip developer",
    ] {
        assert!(text.iter().any(|(l, _)| l == want), "missing {want}");
    }
}

#[test]
fn token_file_agrees_with_the_palette() {
    let t = tokens();
    assert_eq!(t.opaque("--code-bg"), CODE_BG);
    for (name, colour) in PROP_TOKENS {
        assert_eq!(t.opaque(&format!("--{name}")), colour, "{name}");
    }
    for k in TokenKind::ALL {
        let name = format!("--tok-{}", format!("{k:?}").to_ascii_lowercase());
        assert_eq!(t.opaque(&name), k.colour(), "{name}");
    }
}

#[test]
fn parsing_reads_rgb_and_rgba_and_rejects_the_rest() {
    assert_eq!(parse_hex("#58c9a8"), Some(Rgba(Rgb(0x58, 0xc9, 0xa8), 255)));
    assert_eq!(
        parse_hex(" #58c9a818 "),
        Some(Rgba(Rgb(0x58, 0xc9, 0xa8), 0x18))
    );
    for bad in [
        "",
        "#",
        "#fff",
        "#12345g",
        "58c9a8",
        "#é1234567",
        "rgb(1,2,3)",
    ] {
        assert_eq!(parse_hex(bad), None, "{bad}");
    }
}

#[test]
fn compositing_is_exact_at_the_ends() {
    let (a, b) = (Rgb(10, 20, 30), Rgb(200, 100, 50));
    assert_eq!(over(Rgba(a, 255), b), a);
    assert_eq!(over(Rgba(a, 0), b), b);
}

mod properties {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// The parser never panics, whatever the bytes (as text) say.
        #[test]
        fn parser_never_panics(s in "\\PC{0,200}") {
            let _ = parse_tokens(&s);
        }

        #[test]
        fn parser_never_panics_on_css_shaped_input(s in "[-a-z#0-9:;{} \n]{0,200}") {
            let _ = parse_tokens(&s);
        }

        /// A printed colour reads back as itself.
        #[test]
        fn hex_round_trips(r: u8, g: u8, b: u8, a: u8) {
            let s = format!("--x: #{r:02x}{g:02x}{b:02x}{a:02x};");
            let got = parse_tokens(&s);
            prop_assert_eq!(got.get("--x"), Some(&Rgba(Rgb(r, g, b), a)));
        }
    }
}
