//! Git blob SHA-1 of plan bytes. A content identifier matching Armature's `git hash-object`,
//! not a security control.

/// 40 lowercase hex characters, always.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobHash(String);

impl BlobHash {
    /// Hash of `"blob <len>\0" + bytes`, computed here and never by shelling out to git.
    pub fn of_blob(bytes: &[u8]) -> Self {
        use sha1::{Digest, Sha1};
        let mut h = Sha1::new();
        h.update(format!("blob {}\0", bytes.len()).as_bytes());
        h.update(bytes);
        let mut hex = String::with_capacity(40);
        for b in h.finalize().iter() {
            hex.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
            hex.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
        }
        Self(hex)
    }

    /// Accepts exactly 40 lowercase hex characters.
    pub fn parse(s: &str) -> Option<Self> {
        let ok = s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ok.then(|| Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// First eight characters, for audit lines and display.
    pub fn short(&self) -> &str {
        &self.0[..8]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn empty_blob_vector() {
        assert_eq!(
            BlobHash::of_blob(b"").as_str(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
    }

    #[test]
    fn known_git_vectors() {
        // `printf 'hello\n' | git hash-object --stdin` and `printf 'test content\n'`.
        assert_eq!(
            BlobHash::of_blob(b"hello\n").as_str(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
        assert_eq!(
            BlobHash::of_blob(b"test content\n").as_str(),
            "d670460b4b4aece5915caf5c68d12f560a9fe3e4"
        );
    }

    #[test]
    fn parse_rejects_wrong_shapes() {
        assert!(BlobHash::parse("").is_none());
        assert!(BlobHash::parse("E69DE29BB2D1D6434B8B29AE775AD8C2E48C5391").is_none());
        assert!(BlobHash::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c539").is_none());
        assert!(BlobHash::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c53911").is_none());
        assert!(BlobHash::parse("g69de29bb2d1d6434b8b29ae775ad8c2e48c5391").is_none());
        assert_eq!(
            BlobHash::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")
                .unwrap()
                .short(),
            "e69de29b"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn is_forty_lowercase_hex_and_reparses(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let h = BlobHash::of_blob(&bytes);
            prop_assert_eq!(h.as_str().len(), 40);
            prop_assert!(h.as_str().bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            prop_assert_eq!(BlobHash::parse(h.as_str()), Some(h));
        }

        #[test]
        fn one_byte_change_changes_hash(mut bytes in proptest::collection::vec(any::<u8>(), 1..100), i in any::<usize>()) {
            let before = BlobHash::of_blob(&bytes);
            let i = i % bytes.len();
            bytes[i] ^= 1;
            prop_assert_ne!(before, BlobHash::of_blob(&bytes));
        }
    }
}
