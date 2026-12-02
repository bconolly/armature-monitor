//! Colour tokens for the code panel. Pure; no IO.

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
pub const CODE_BG: Rgb = Rgb(0x11, 0x11, 0x11);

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
            TokenKind::Keyword => Rgb(0xff, 0x7b, 0x9c),
            TokenKind::String => Rgb(0xa5, 0xd6, 0xa7),
            TokenKind::Comment => Rgb(0x9e, 0x9e, 0x9e),
            TokenKind::Number => Rgb(0xff, 0xcc, 0x80),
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
    fn kinds_have_distinct_colours() {
        let mut v: Vec<_> = TokenKind::ALL.iter().map(|k| k.colour().hex()).collect();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), TokenKind::ALL.len());
    }
}
