//! Approval nonce lifecycle. One outstanding nonce; the caller supplies ids (from the entropy
//! port) and the time, so this stays pure.

use super::hash::BlobHash;

/// 10 minutes.
pub const NONCE_TTL_MS: u64 = 600_000;

/// Both clocks at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPair {
    pub mono_ms: u64,
    pub wall_ms: u64,
}

/// How old a nonce is: the longer of the two elapsed times. The monotonic clock stops while the
/// machine sleeps and the wall clock can be set back, so neither is enough alone. A clock that
/// reads earlier than at issue counts as no time passed.
pub fn nonce_age_ms(issued: ClockPair, now: ClockPair) -> u64 {
    let mono = now.mono_ms.saturating_sub(issued.mono_ms);
    mono.max(now.wall_ms.saturating_sub(issued.wall_ms))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonceStatus {
    Issued {
        source_hash: BlobHash,
        approved_hash: BlobHash,
        expires_at: u64,
    },
    Consumed,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redeemed {
    pub source_hash: BlobHash,
    pub approved_hash: BlobHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonceError {
    /// Unknown, already consumed, expired, or replaced by a newer dialog's nonce.
    Invalid,
    /// The request hash is not the approved hash the nonce was bound to. The nonce is consumed.
    HashMismatch,
}

/// Shortest nonce id accepted: 32 hex characters is 128 bits from the entropy port.
pub const MIN_ID_LEN: usize = 32;

/// The id given to `issue` was shorter than [`MIN_ID_LEN`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdTooShort;

#[derive(Default)]
pub struct NonceBook {
    current: Option<(String, NonceStatus)>,
}

// By hand: the id is the one-time secret, so no log line may ever print it.
impl std::fmt::Debug for NonceBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("NonceBook");
        match &self.current {
            Some((_, status)) => d.field("id", &"[redacted]").field("status", status),
            None => d.field("current", &"none"),
        };
        d.finish()
    }
}

impl NonceBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Issue a nonce. The book holds one, so a live predecessor stops being redeemable: its id no
    /// longer matches. An id under [`MIN_ID_LEN`] is refused and the book is left as it was.
    pub fn issue(
        &mut self,
        id: String,
        source: BlobHash,
        approved: BlobHash,
        now: u64,
    ) -> Result<(), IdTooShort> {
        if id.len() < MIN_ID_LEN {
            return Err(IdTooShort);
        }
        self.current = Some((
            id,
            NonceStatus::Issued {
                source_hash: source,
                approved_hash: approved,
                expires_at: now.saturating_add(NONCE_TTL_MS),
            },
        ));
        Ok(())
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

    /// A valid-length id for a short label.
    fn id(label: &str) -> String {
        format!("{label}_{}", "0".repeat(MIN_ID_LEN))
    }

    fn issued(label: &str, now: u64) -> NonceBook {
        let mut b = NonceBook::new();
        b.issue(id(label), h(1), h(2), now).unwrap();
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
        let r = b.redeem(&id("n1"), &h(2), 1).unwrap();
        assert_eq!((r.source_hash, r.approved_hash), (h(1), h(2)));
        assert_eq!(b.redeem(&id("n1"), &h(2), 2), Err(NonceError::Invalid));
        assert_eq!(b.status().unwrap().1, &NonceStatus::Consumed);
    }

    #[test]
    fn wrong_hash_consumes() {
        let mut b = issued("n1", 0);
        assert_eq!(b.redeem(&id("n1"), &h(9), 1), Err(NonceError::HashMismatch));
        assert_eq!(b.redeem(&id("n1"), &h(2), 2), Err(NonceError::Invalid));
    }

    #[test]
    fn unknown_id_changes_nothing() {
        let mut b = issued("n1", 0);
        assert_eq!(b.redeem(&id("zz"), &h(2), 1), Err(NonceError::Invalid));
        assert!(b.redeem(&id("n1"), &h(2), 2).is_ok());
    }

    #[test]
    fn expires_at_ttl() {
        let mut b = issued("n1", 100);
        assert_eq!(
            b.redeem(&id("n1"), &h(2), 100 + NONCE_TTL_MS),
            Err(NonceError::Invalid)
        );
        assert_eq!(b.status().unwrap().1, &NonceStatus::Expired);
        let mut b = issued("n1", 100);
        assert!(b.redeem(&id("n1"), &h(2), 100 + NONCE_TTL_MS - 1).is_ok());
    }

    #[test]
    fn tick_expires() {
        let mut b = issued("n1", 0);
        b.tick(NONCE_TTL_MS - 1);
        assert!(matches!(b.status().unwrap().1, NonceStatus::Issued { .. }));
        b.tick(NONCE_TTL_MS);
        assert_eq!(b.status().unwrap().1, &NonceStatus::Expired);
    }

    fn at(mono_ms: u64, wall_ms: u64) -> ClockPair {
        ClockPair { mono_ms, wall_ms }
    }

    #[test]
    fn age_is_the_longer_of_the_two_elapsed_times() {
        // Asleep: the monotonic clock stood still. Set back: the wall clock ran backwards.
        assert_eq!(nonce_age_ms(at(5, 100), at(5, 900)), 800);
        assert_eq!(nonce_age_ms(at(5, 100), at(45, 0)), 40);
    }

    /// Readings anywhere, and readings within a few lives of each other.
    fn readings() -> impl Strategy<Value = (u64, u64)> {
        prop_oneof![
            (any::<u64>(), any::<u64>()),
            (0..4 * NONCE_TTL_MS, 0..4 * NONCE_TTL_MS),
            (0..NONCE_TTL_MS).prop_map(|a| (a, a + NONCE_TTL_MS)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1024))]

        #[test]
        fn expires_when_either_elapsed_time_reaches_the_life(m in readings(), w in readings()) {
            let (at_issue, now) = (at(m.0, w.0), at(m.1, w.1));
            let past = |from: u64, to: u64| to.checked_sub(from).is_some_and(|d| d >= NONCE_TTL_MS);
            // The book is given ages: issued at zero.
            let mut b = issued("n1", 0);
            let got = b.redeem(&id("n1"), &h(2), nonce_age_ms(at_issue, now));
            prop_assert_eq!(got.is_err(), past(m.0, m.1) || past(w.0, w.1));
        }
    }

    #[test]
    fn newer_dialog_supersedes() {
        let mut b = issued("n1", 0);
        b.issue(id("n2"), h(3), h(4), 5).unwrap();
        assert_eq!(b.redeem(&id("n1"), &h(2), 6), Err(NonceError::Invalid));
        assert!(b.redeem(&id("n2"), &h(4), 6).is_ok());
    }

    #[test]
    fn a_short_id_is_refused_and_leaves_the_book_alone() {
        let mut b = issued("n1", 0);
        for short in ["", "n1", &"a".repeat(MIN_ID_LEN - 1)] {
            assert_eq!(b.issue(short.into(), h(3), h(4), 5), Err(IdTooShort));
        }
        assert!(b.redeem(&id("n1"), &h(2), 6).is_ok());
        assert!(NonceBook::new().issue(id("x"), h(1), h(2), 0).is_ok());
    }

    #[test]
    fn debug_never_prints_the_id() {
        let secret = "0123456789abcdef0123456789abcdef";
        let mut b = NonceBook::new();
        assert!(!format!("{b:?}").contains("redacted"));
        b.issue(secret.into(), h(1), h(2), 0).unwrap();
        let shown = format!("{b:?} {b:#?}");
        assert!(
            !shown.contains(secret) && !shown.contains("0123"),
            "{shown}"
        );
        assert!(shown.contains("[redacted]"));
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
                        let new_id = id(&format!("id{serial}"));
                        book.issue(new_id.clone(), h(n), h(n + 10), now).unwrap();
                        ids.push(new_id);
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
                    }
                }
            }
            prop_assert!(wins.values().all(|n| *n <= 1));
        }
    }
}
