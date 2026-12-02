//! Approval nonce lifecycle. One outstanding nonce; the caller supplies ids (from the entropy
//! port) and the clock, so this stays pure.

use super::hash::BlobHash;

/// 10 minutes.
pub const NONCE_TTL_MS: u64 = 600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonceStatus {
    Issued {
        source_hash: BlobHash,
        approved_hash: BlobHash,
        expires_at: u64,
    },
    Consumed,
    Expired,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redeemed {
    pub source_hash: BlobHash,
    pub approved_hash: BlobHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonceError {
    /// Unknown, already consumed, expired or superseded.
    Invalid,
    /// The request hash is not the approved hash the nonce was bound to. The nonce is consumed.
    HashMismatch,
}

#[derive(Debug, Default)]
pub struct NonceBook {
    current: Option<(String, NonceStatus)>,
}

impl NonceBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Issue a nonce; any live predecessor becomes `Superseded`.
    pub fn issue(&mut self, id: String, source: BlobHash, approved: BlobHash, now: u64) {
        self.current = Some((
            id,
            NonceStatus::Issued {
                source_hash: source,
                approved_hash: approved,
                expires_at: now.saturating_add(NONCE_TTL_MS),
            },
        ));
    }

    /// Expire the outstanding nonce when its time has passed.
    pub fn tick(&mut self, now: u64) {
        if let Some((_, status)) = &mut self.current {
            if matches!(status, NonceStatus::Issued { expires_at, .. } if now >= *expires_at) {
                *status = NonceStatus::Expired;
            }
        }
    }

    /// Consume the nonce with this id. A live nonce is consumed whether or not the hash matches,
    /// so a failure needs a fresh dialog. An unknown id changes nothing.
    pub fn redeem(
        &mut self,
        id: &str,
        request_hash: &BlobHash,
        now: u64,
    ) -> Result<Redeemed, NonceError> {
        self.tick(now);
        let Some((cur, status)) = &mut self.current else {
            return Err(NonceError::Invalid);
        };
        if !ct_eq(cur.as_bytes(), id.as_bytes()) {
            return Err(NonceError::Invalid);
        }
        if !matches!(status, NonceStatus::Issued { .. }) {
            return Err(NonceError::Invalid);
        }
        let NonceStatus::Issued {
            source_hash,
            approved_hash,
            ..
        } = std::mem::replace(status, NonceStatus::Consumed)
        else {
            return Err(NonceError::Invalid);
        };
        if approved_hash != *request_hash {
            return Err(NonceError::HashMismatch);
        }
        Ok(Redeemed {
            source_hash,
            approved_hash,
        })
    }

    pub fn status(&self) -> Option<(&str, &NonceStatus)> {
        self.current.as_ref().map(|(i, s)| (i.as_str(), s))
    }
}

/// Constant-time equality, so nonce comparison does not leak a matching prefix.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn h(n: u8) -> BlobHash {
        BlobHash::of_blob(&[n])
    }

    fn issued(id: &str, now: u64) -> NonceBook {
        let mut b = NonceBook::new();
        b.issue(id.into(), h(1), h(2), now);
        b
    }

    #[test]
    fn ct_eq_detects_every_difference() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        // Two differences with the same xor must not cancel.
        assert!(!ct_eq(b"ab", b"ba"));
        assert!(!ct_eq(b"ab", b"abc"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn redeems_once() {
        let mut b = issued("n1", 0);
        let r = b.redeem("n1", &h(2), 1).unwrap();
        assert_eq!((r.source_hash, r.approved_hash), (h(1), h(2)));
        assert_eq!(b.redeem("n1", &h(2), 2), Err(NonceError::Invalid));
        assert_eq!(b.status().unwrap().1, &NonceStatus::Consumed);
    }

    #[test]
    fn wrong_hash_consumes() {
        let mut b = issued("n1", 0);
        assert_eq!(b.redeem("n1", &h(9), 1), Err(NonceError::HashMismatch));
        assert_eq!(b.redeem("n1", &h(2), 2), Err(NonceError::Invalid));
    }

    #[test]
    fn unknown_id_changes_nothing() {
        let mut b = issued("n1", 0);
        assert_eq!(b.redeem("zz", &h(2), 1), Err(NonceError::Invalid));
        assert!(b.redeem("n1", &h(2), 2).is_ok());
    }

    #[test]
    fn expires_at_ttl() {
        let mut b = issued("n1", 100);
        assert_eq!(
            b.redeem("n1", &h(2), 100 + NONCE_TTL_MS),
            Err(NonceError::Invalid)
        );
        assert_eq!(b.status().unwrap().1, &NonceStatus::Expired);
        let mut b = issued("n1", 100);
        assert!(b.redeem("n1", &h(2), 100 + NONCE_TTL_MS - 1).is_ok());
    }

    #[test]
    fn tick_expires() {
        let mut b = issued("n1", 0);
        b.tick(NONCE_TTL_MS - 1);
        assert!(matches!(b.status().unwrap().1, NonceStatus::Issued { .. }));
        b.tick(NONCE_TTL_MS);
        assert_eq!(b.status().unwrap().1, &NonceStatus::Expired);
    }

    #[test]
    fn newer_dialog_supersedes() {
        let mut b = issued("n1", 0);
        b.issue("n2".into(), h(3), h(4), 5);
        assert_eq!(b.redeem("n1", &h(2), 6), Err(NonceError::Invalid));
        assert!(b.redeem("n2", &h(4), 6).is_ok());
    }

    #[derive(Clone, Debug)]
    enum Op {
        Issue(u8),
        Redeem(u8, bool),
        Tick(u64),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0u8..3).prop_map(Op::Issue),
            (0u8..3, any::<bool>()).prop_map(|(i, ok)| Op::Redeem(i, ok)),
            (0u64..400_000).prop_map(Op::Tick),
        ]
    }

    fn legal(from: &NonceStatus, to: &NonceStatus) -> bool {
        match from {
            NonceStatus::Issued { .. } => true,
            terminal => terminal == to,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn transitions_legal_and_each_id_consumed_at_most_once(ops in proptest::collection::vec(op(), 0..40)) {
            let mut book = NonceBook::new();
            let mut now = 0u64;
            let mut serial = 0u32;
            let mut ids: Vec<String> = Vec::new();
            let mut wins: std::collections::HashMap<String, u32> = Default::default();
            for o in ops {
                let before = book.status().map(|(i, s)| (i.to_string(), s.clone()));
                match o {
                    Op::Issue(n) => {
                        serial += 1;
                        let id = format!("id{serial}");
                        book.issue(id.clone(), h(n), h(n + 10), now);
                        ids.push(id);
                    }
                    Op::Redeem(i, good) => {
                        if let Some(id) = ids.get(i as usize % ids.len().max(1)).cloned() {
                            let current = book.status().map(|(i, s)| (i.to_string(), s.clone()));
                            let live_hash = match &current {
                                Some((cid, NonceStatus::Issued { approved_hash, expires_at, .. }))
                                    if *cid == id && now < *expires_at => Some(approved_hash.clone()),
                                _ => None,
                            };
                            let req = if good { live_hash.clone().unwrap_or_else(|| h(200)) } else { h(201) };
                            let r = book.redeem(&id, &req, now);
                            if r.is_ok() {
                                *wins.entry(id).or_default() += 1;
                                prop_assert_eq!(live_hash, Some(req));
                            }
                        }
                    }
                    Op::Tick(dt) => {
                        now += dt;
                        book.tick(now);
                    }
                }
                let after = book.status().map(|(i, s)| (i.to_string(), s.clone()));
                if let (Some((bi, bs)), Some((ai, asx))) = (&before, &after) {
                    if bi == ai {
                        prop_assert!(legal(bs, asx));
                    } else {
                        prop_assert!(bs != &NonceStatus::Superseded);
                    }
                }
            }
            prop_assert!(wins.values().all(|n| *n <= 1));
        }
    }
}
