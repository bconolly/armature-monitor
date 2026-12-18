//! Pure parsers for the Claude Code plugin: the control-socket protocol and
//! the hook stdin JSON. No IO. Both read hostile input and are bounded.

pub mod control;
pub mod hook_input;
pub mod instance;
pub mod key;

/// Longest session id accepted anywhere in the plugin.
pub const MAX_SESSION_ID_BYTES: usize = 64;

/// A Claude Code session id, proven to match `[A-Za-z0-9-]{1,64}`.
/// The charset keeps it safe as a file stem and as a protocol token.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl SessionId {
    pub fn parse(s: &str) -> Option<SessionId> {
        let ok = (1..=MAX_SESSION_ID_BYTES).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        ok.then(|| SessionId(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn accepts_uuid_and_bounds() {
        assert!(SessionId::parse("0b1c2d3e-aaaa-4bbb-8ccc-123456789abc").is_some());
        assert!(SessionId::parse("a").is_some());
        assert!(SessionId::parse(&"a".repeat(64)).is_some());
    }

    #[test]
    fn refuses_empty_long_and_odd_chars() {
        for bad in ["", "a b", "a/b", "..", "a_b", "é", "a\n", "a\0"] {
            assert!(SessionId::parse(bad).is_none(), "{bad:?}");
        }
        assert!(SessionId::parse(&"a".repeat(65)).is_none());
    }

    proptest! {
        #[test]
        fn session_id_valid_iff_pattern(s in ".{0,80}") {
            let expect = (1..=64).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            prop_assert_eq!(SessionId::parse(&s).is_some(), expect);
        }

        #[test]
        fn session_id_accepts_every_pattern_match(s in "[A-Za-z0-9-]{1,64}") {
            let id = SessionId::parse(&s);
            prop_assert_eq!(id.as_ref().map(SessionId::as_str), Some(s.as_str()));
        }
    }
}
