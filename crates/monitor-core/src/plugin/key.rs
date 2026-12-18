//! Instance key: which monitor serves which project. An identifier that tells
//! two projects apart, not a security control.

use super::control::InstanceKey;

/// Characters of the key used in file names (socket, lock, log).
pub const SHORT_LEN: usize = 24;

/// SHA-1 of the project path bytes as 40 lowercase hex. Total and deterministic;
/// the caller canonicalises the path first.
pub fn instance_key(project_path: &str) -> InstanceKey {
    use sha1::{Digest, Sha1};
    let digest = Sha1::digest(project_path.as_bytes());
    let mut hex = String::with_capacity(40);
    for b in digest.iter() {
        hex.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    // Forty lowercase hex digits always parse; the fallback is unreachable.
    InstanceKey::parse(&hex).unwrap_or_else(|| unreachable!("sha1 hex is 40 lowercase digits"))
}

/// The first 24 hex characters, safe as a file stem.
pub fn short_key(key: &InstanceKey) -> &str {
    &key.as_str()[..SHORT_LEN]
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_vector_is_sha1_of_the_path_bytes() {
        // printf '/a/b' | shasum
        assert_eq!(
            instance_key("abc").as_str(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn short_form_is_the_first_24_hex() {
        let k = instance_key("abc");
        assert_eq!(short_key(&k), "a9993e364706816aba3e2571");
    }

    #[test]
    fn empty_and_odd_paths_do_not_panic() {
        for p in ["", "\0", "é/日本", &"x".repeat(100_000)] {
            assert_eq!(instance_key(p).as_str().len(), 40);
        }
    }

    proptest! {
        #[test]
        fn key_is_40_lowercase_hex_and_deterministic(p in ".*") {
            let a = instance_key(&p);
            prop_assert_eq!(a.as_str().len(), 40);
            prop_assert!(a.as_str().bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
            prop_assert_eq!(&a, &instance_key(&p));
        }

        #[test]
        fn short_is_24_lowercase_hex_prefix(p in ".*") {
            let k = instance_key(&p);
            let s = short_key(&k);
            prop_assert_eq!(s.len(), SHORT_LEN);
            prop_assert!(k.as_str().starts_with(s));
            prop_assert!(s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }

        #[test]
        fn different_paths_give_different_keys(a in ".{0,40}", b in ".{0,40}") {
            prop_assume!(a != b);
            prop_assert_ne!(instance_key(&a), instance_key(&b));
        }

        #[test]
        fn full_key_round_trips_through_the_control_parser(p in ".*") {
            let k = instance_key(&p);
            prop_assert_eq!(InstanceKey::parse(k.as_str()), Some(k));
        }
    }
}
