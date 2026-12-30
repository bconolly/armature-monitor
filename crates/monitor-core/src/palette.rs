//! Colour tokens for the code panel and the crab scene. Pure; no IO.

/// An sRGB colour, 8 bits per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Lower-case `#rrggbb`, ready for a CSS custom property.
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

/// Background of the code panel; every syntax colour is checked against it.
pub const CODE_BG: Rgb = Rgb(0x16, 0x24, 0x31);

/// Background of the crab scene.
pub const STAGE_BG: Rgb = Rgb(0x0f, 0x1a, 0x24);

/// The bench shelf drawn on [`STAGE_BG`].
pub const SHELF: Rgb = Rgb(0x8a, 0x63, 0x38);

/// The dashed line from a crab to the one it spawned.
pub const SPAWN_LINK: Rgb = Rgb(0xff, 0x9c, 0xcf);

/// The colours of the crabs' props and of the link to a new crab, by their token name in
/// `web/tokens.css`. The shader takes them from here.
pub const PROP_TOKENS: [(&str, Rgb); 8] = [
    ("prop-rim", Rgb(0xc3, 0xd1, 0xdc)),
    ("prop-paper", Rgb(0xf4, 0xef, 0xe6)),
    ("prop-ink", Rgb(0x14, 0x20, 0x2b)),
    ("prop-screen", Rgb(0x0b, 0x14, 0x1c)),
    ("prop-code", Rgb(0x58, 0xc9, 0xa8)),
    ("prop-accent", Rgb(0xf0, 0xb4, 0x4f)),
    ("prop-alert", Rgb(0xff, 0x8a, 0x75)),
    ("spawn-link", SPAWN_LINK),
];

/// Syntax classes the highlighter emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Punct,
}

impl TokenKind {
    pub const ALL: [TokenKind; 6] = [
        TokenKind::Plain,
        TokenKind::Keyword,
        TokenKind::String,
        TokenKind::Comment,
        TokenKind::Number,
        TokenKind::Punct,
    ];

    /// Foreground colour on [`CODE_BG`].
    pub fn colour(self) -> Rgb {
        match self {
            TokenKind::Plain => Rgb(0xee, 0xee, 0xee),
            TokenKind::Keyword => Rgb(0xc9, 0xa3, 0xff),
            TokenKind::String => Rgb(0x58, 0xc9, 0xa8),
            TokenKind::Comment => Rgb(0x8a, 0xa0, 0xb2),
            TokenKind::Number => Rgb(0xe6, 0xa7, 0x3c),
            TokenKind::Punct => Rgb(0xbd, 0xbd, 0xbd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrast::contrast_ratio;

    #[test]
    fn hex_is_lowercase_six_digits() {
        assert_eq!(Rgb(0, 0xAB, 0xFF).hex(), "#00abff");
    }

    #[test]
    fn every_syntax_colour_meets_4_5_on_the_code_background() {
        for k in TokenKind::ALL {
            let r = contrast_ratio(k.colour(), CODE_BG);
            assert!(r >= 4.5, "{k:?} is {r:.2}:1");
        }
    }

    #[test]
    fn the_bench_shelf_meets_3_to_1_on_the_stage() {
        let r = contrast_ratio(SHELF, STAGE_BG);
        assert!(r >= 3.0, "shelf is {r:.2}:1");
    }

    #[test]
    fn kinds_have_distinct_colours() {
        let mut v: Vec<_> = TokenKind::ALL.iter().map(|k| k.colour().hex()).collect();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), TokenKind::ALL.len());
    }
}
