//! Per-run browser token and single-use launch code (application layer: the
//! HTTP layer only asks it to redeem).

use std::fmt;
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use subtle::ConstantTimeEq;

use crate::adapters::clock::SystemClock;
use crate::ports::{Clock, Entropy, EntropyError};

const SECRET_BYTES: usize = 32;
/// How long a reissued (managed-mode) launch code stays redeemable.
#[allow(dead_code)] // called by the control socket's `open` verb
const REISSUED_CODE_TTL_MS: u64 = 120_000;

/// A launch URL carrying a live code. It has no `Display` and a redacted
/// `Debug`, so it can only leave through `into_string`, which the browser
/// opener calls.
#[allow(dead_code)] // built by `reissue`, consumed by the control socket
pub struct LaunchUrl(String);

impl LaunchUrl {
    #[allow(dead_code)] // called by the control socket's `open` verb
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Debug for LaunchUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LaunchUrl { .. }")
    }
}

/// Both clock readings are kept because each fails alone: the monotonic clock
/// may stop while the machine sleeps, and the wall clock can be set back.
#[derive(Clone, Copy)]
struct Issued {
    monotonic_ms: u64,
    wall_ms: u64,
}

/// The one launch code that can currently be redeemed.
struct Code {
    value: String,
    used: bool,
    /// Clock readings at issue for a reissued code; `None` for the classic code,
    /// which never expires.
    issued: Option<Issued>,
}

/// Holds the browser token and the launch code that hands it out once.
/// `Debug` is written by hand so neither secret can reach a log.
pub struct Launch {
    token: String,
    /// Replaced wholesale by `reissue`, so there is never more than one live code.
    code: Mutex<Code>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for Launch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Launch { .. }")
    }
}

impl Launch {
    pub fn new(entropy: &mut dyn Entropy) -> Result<Self, EntropyError> {
        Self::with_clock(entropy, Arc::new(SystemClock))
    }

    pub fn with_clock(
        entropy: &mut dyn Entropy,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, EntropyError> {
        Ok(Launch {
            token: random_hex(entropy)?,
            code: Mutex::new(Code {
                value: random_hex(entropy)?,
                used: false,
                issued: None,
            }),
            clock,
        })
    }

    /// Issues a new single-use code that replaces any other. It dies once 120 s
    /// have passed on either the monotonic or the wall clock. The browser token
    /// is untouched. If entropy fails the current code is left as it was.
    #[allow(dead_code)] // called by the control socket's `open` verb
    pub fn reissue(&self, entropy: &mut dyn Entropy, port: u16) -> Result<LaunchUrl, EntropyError> {
        let value = random_hex(entropy)?;
        let url = LaunchUrl(format!("http://127.0.0.1:{port}/?launch={value}"));
        *self.lock() = Code {
            value,
            used: false,
            issued: Some(Issued {
                monotonic_ms: self.clock.monotonic_ms(),
                wall_ms: self.clock.now_ms(),
            }),
        };
        Ok(url)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The URL to print for the owner at startup; `None` once the code has been
    /// used. Only the classic code can be printed: a reissued code leaves
    /// through `LaunchUrl` alone, so this never returns it.
    pub fn launch_url(&self, port: u16) -> Option<String> {
        let code = self.lock();
        (code.issued.is_none() && !code.used)
            .then(|| format!("http://127.0.0.1:{port}/?launch={}", code.value))
    }

    /// True if `presented` is the launch code and it has already been redeemed.
    pub fn is_spent(&self, presented: &[u8]) -> bool {
        let code = self.lock();
        Self::is_code(&code, presented) && code.used
    }

    /// Returns the token if `presented` is the live launch code, and burns the code.
    /// A wrong guess does not burn it. The check and the burn happen under one
    /// lock, so concurrent callers cannot both succeed.
    pub fn redeem(&self, presented: &[u8]) -> Option<&str> {
        let mut code = self.lock();
        let ok = Self::is_code(&code, presented) && self.is_live(&code);
        if ok {
            code.used = true;
        }
        ok.then_some(self.token.as_str())
    }

    fn is_code(code: &Code, presented: &[u8]) -> bool {
        bool::from(code.value.as_bytes().ct_eq(presented))
    }

    fn is_live(&self, code: &Code) -> bool {
        !code.used
            && code.issued.is_none_or(|at| {
                let elapsed = |now: u64, then: u64| now.saturating_sub(then);
                elapsed(self.clock.monotonic_ms(), at.monotonic_ms) < REISSUED_CODE_TTL_MS
                    && elapsed(self.clock.now_ms(), at.wall_ms) < REISSUED_CODE_TTL_MS
            })
    }

    fn lock(&self) -> MutexGuard<'_, Code> {
        // The guarded state is always consistent, so a poisoned lock is safe to reuse.
        self.code.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn random_hex(entropy: &mut dyn Entropy) -> Result<String, EntropyError> {
    let mut bytes = [0u8; SECRET_BYTES];
    entropy.fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::entropy::OsEntropy;
    use proptest::prelude::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// Counts up, so token and code are distinct and predictable.
    struct Counter(u8);
    impl Entropy for Counter {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            for b in buf {
                *b = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    struct Broken;
    impl Entropy for Broken {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError)
        }
    }

    fn launch() -> Launch {
        Launch::new(&mut Counter(0)).expect("entropy")
    }

    fn code_of(l: &Launch) -> String {
        l.launch_url(1)
            .unwrap()
            .split("?launch=")
            .nth(1)
            .unwrap()
            .to_string()
    }

    #[test]
    fn token_and_code_are_64_lowercase_hex_and_differ() {
        let l = launch();
        let code = code_of(&l);
        for s in [l.token(), code.as_str()] {
            assert_eq!(s.len(), 64);
            assert!(s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        }
        assert_ne!(l.token(), code);
    }

    #[test]
    fn launch_url_carries_port_and_code() {
        let l = launch();
        let url = l.launch_url(4321).unwrap();
        assert_eq!(
            url,
            format!("http://127.0.0.1:4321/?launch={}", code_of(&l))
        );
    }

    #[test]
    fn launch_code_accepted_once() {
        let l = launch();
        let code = code_of(&l);
        assert_eq!(l.redeem(code.as_bytes()), Some(l.token()));
        assert_eq!(l.redeem(code.as_bytes()), None);
        assert_eq!(l.launch_url(1), None);
    }

    #[test]
    fn wrong_code_is_refused_and_does_not_burn_the_code() {
        let l = launch();
        let code = code_of(&l);
        assert_eq!(l.redeem(b"nope"), None);
        assert_eq!(l.redeem(b""), None);
        assert_eq!(l.redeem(l.token().as_bytes()), None);
        assert_eq!(l.redeem(code.as_bytes()), Some(l.token()));
    }

    #[test]
    fn only_the_redeemed_code_counts_as_spent() {
        let l = launch();
        let code = code_of(&l);
        assert!(!l.is_spent(code.as_bytes()));
        l.redeem(code.as_bytes());
        assert!(l.is_spent(code.as_bytes()));
        assert!(!l.is_spent(b"nope"));
        assert!(!l.is_spent(b""));
        assert!(!l.is_spent(l.token().as_bytes()));
    }

    #[test]
    fn entropy_failure_is_an_error_not_a_weak_token() {
        assert!(Launch::new(&mut Broken).is_err());
    }

    #[test]
    fn os_entropy_gives_distinct_secrets() {
        let a = Launch::new(&mut OsEntropy).unwrap();
        let b = Launch::new(&mut OsEntropy).unwrap();
        assert_ne!(a.token(), b.token());
        assert_ne!(code_of(&a), code_of(&b));
    }

    #[test]
    fn debug_output_leaks_neither_token_nor_code() {
        let l = launch();
        let shown = format!("{l:?}");
        assert_eq!(shown, "Launch { .. }");
        assert!(!shown.contains(l.token()));
        assert!(!shown.contains(&code_of(&l)));
    }

    #[test]
    fn concurrent_redeems_succeed_exactly_once() {
        let l = Arc::new(launch());
        let code = code_of(&l);
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let (l, code) = (Arc::clone(&l), code.clone());
                std::thread::spawn(move || l.redeem(code.as_bytes()).is_some())
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
    }

    /// Every call yields a fresh, never-repeating block.
    struct Seq(u64);
    impl Entropy for Seq {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            self.0 += 1;
            buf.fill(0);
            buf[..8].copy_from_slice(&self.0.to_be_bytes());
            Ok(())
        }
    }

    /// Wall and monotonic time move independently, as when a Mac sleeps
    /// (monotonic stops) or the wall clock is set back.
    #[derive(Default)]
    struct FakeClock {
        wall: AtomicU64,
        mono: AtomicU64,
    }
    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.wall.load(Ordering::SeqCst)
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.load(Ordering::SeqCst)
        }
        fn today_local(&self) -> Option<monitor_core::gate::ApprovalDate> {
            None
        }
    }
    impl FakeClock {
        fn advance(&self, ms: u64) {
            self.advance_wall(ms);
            self.advance_mono(ms);
        }
        fn advance_wall(&self, ms: u64) {
            self.wall.fetch_add(ms, Ordering::SeqCst);
        }
        fn advance_mono(&self, ms: u64) {
            self.mono.fetch_add(ms, Ordering::SeqCst);
        }
    }

    fn timed() -> (Launch, Arc<FakeClock>, Seq) {
        let clock = Arc::new(FakeClock::default());
        let mut seq = Seq(0);
        let l = Launch::with_clock(&mut seq, clock.clone()).expect("entropy");
        (l, clock, seq)
    }

    fn reissue_code(l: &Launch, seq: &mut Seq) -> String {
        let url = l.reissue(seq, 1).expect("entropy");
        url.into_string()
            .split("?launch=")
            .nth(1)
            .unwrap()
            .to_string()
    }

    #[test]
    fn superseded_code_never_redeems() {
        let (l, _clock, mut seq) = timed();
        let old = code_of(&l);
        let new = reissue_code(&l, &mut seq);
        assert_ne!(old, new);
        assert_eq!(l.redeem(old.as_bytes()), None);
        assert_eq!(l.redeem(new.as_bytes()), Some(l.token()));
    }

    #[test]
    fn reissued_code_redeems_at_most_once() {
        let (l, _clock, mut seq) = timed();
        let old = code_of(&l);
        let new = reissue_code(&l, &mut seq);
        assert_ne!(old, new);
        assert!(l.redeem(new.as_bytes()).is_some());
        assert_eq!(l.redeem(new.as_bytes()), None);
        assert!(l.is_spent(new.as_bytes()));
    }

    #[test]
    fn reissued_code_expires_after_120_seconds() {
        let (l, clock, mut seq) = timed();
        clock.advance(5_000);
        let new = reissue_code(&l, &mut seq);
        clock.advance(119_999);
        assert!(l.redeem(new.as_bytes()).is_some());
        let (l, clock, mut seq) = timed();
        let new = reissue_code(&l, &mut seq);
        clock.advance(120_000);
        assert_eq!(l.redeem(new.as_bytes()), None);
    }

    #[test]
    fn reissued_code_redeems_just_before_expiry() {
        let (l, clock, mut seq) = timed();
        let old = code_of(&l);
        let new = reissue_code(&l, &mut seq);
        clock.advance(119_999);
        assert_eq!(l.redeem(old.as_bytes()), None);
        assert_eq!(l.redeem(new.as_bytes()), Some(l.token()));
    }

    #[test]
    fn reissue_leaves_the_browser_token_unchanged() {
        let (l, _clock, mut seq) = timed();
        let before = l.token().to_string();
        let first = code_of(&l);
        reissue_code(&l, &mut seq);
        let last = reissue_code(&l, &mut seq);
        assert_ne!(first, last);
        assert_eq!(l.token(), before);
        assert_eq!(l.redeem(last.as_bytes()), Some(before.as_str()));
    }

    #[test]
    fn reissue_after_redeem_gives_a_fresh_working_code() {
        let (l, _clock, mut seq) = timed();
        let first = code_of(&l);
        assert!(l.redeem(first.as_bytes()).is_some());
        let new = reissue_code(&l, &mut seq);
        assert_eq!(l.redeem(first.as_bytes()), None);
        assert!(l.redeem(new.as_bytes()).is_some());
    }

    #[test]
    fn classic_code_never_expires() {
        let (l, clock, _) = timed();
        let code = code_of(&l);
        clock.advance(u64::MAX / 2);
        assert_eq!(l.redeem(code.as_bytes()), Some(l.token()));
    }

    #[test]
    fn failed_reissue_keeps_the_current_code() {
        let (l, _clock, _) = timed();
        let code = code_of(&l);
        assert!(l.reissue(&mut Broken, 1).is_err());
        assert_eq!(l.redeem(code.as_bytes()), Some(l.token()));
    }

    #[test]
    fn launch_url_type_does_not_leak_through_debug() {
        let (l, _clock, mut seq) = timed();
        let url = l.reissue(&mut seq, 1).unwrap();
        let shown = format!("{url:?}");
        assert_eq!(shown, "LaunchUrl { .. }");
    }

    #[test]
    fn code_dies_when_only_the_wall_clock_passes_120_seconds() {
        let (l, clock, mut seq) = timed();
        let ok = reissue_code(&l, &mut seq);
        clock.advance_wall(119_999);
        assert!(l.redeem(ok.as_bytes()).is_some());
        let dead = reissue_code(&l, &mut seq);
        clock.advance_wall(120_000);
        assert_eq!(l.redeem(dead.as_bytes()), None);
    }

    #[test]
    fn code_dies_when_only_the_monotonic_clock_passes_120_seconds() {
        let (l, clock, mut seq) = timed();
        let ok = reissue_code(&l, &mut seq);
        clock.advance_mono(119_999);
        assert!(l.redeem(ok.as_bytes()).is_some());
        let dead = reissue_code(&l, &mut seq);
        clock.advance_mono(120_000);
        assert_eq!(l.redeem(dead.as_bytes()), None);
    }

    #[test]
    fn a_wall_clock_set_back_does_not_extend_or_kill_the_code() {
        let (l, clock, mut seq) = timed();
        clock.advance_wall(1_000_000);
        let new = reissue_code(&l, &mut seq);
        clock.wall.store(0, Ordering::SeqCst);
        clock.advance_mono(119_999);
        assert!(l.redeem(new.as_bytes()).is_some());
        let dead = reissue_code(&l, &mut seq);
        clock.wall.store(0, Ordering::SeqCst);
        clock.advance_mono(120_000);
        assert_eq!(l.redeem(dead.as_bytes()), None);
    }

    #[test]
    fn a_reissued_code_is_never_offered_as_a_printable_url() {
        let (l, _clock, mut seq) = timed();
        reissue_code(&l, &mut seq);
        assert_eq!(l.launch_url(1), None);
    }

    #[test]
    fn reissue_racing_a_redeem_of_the_old_code_never_lets_both_work() {
        for _ in 0..200 {
            let (l, _clock, mut seq) = timed();
            let l = Arc::new(l);
            let old = code_of(&l);
            let redeemer = {
                let (l, old) = (Arc::clone(&l), old.clone());
                std::thread::spawn(move || l.redeem(old.as_bytes()).is_some())
            };
            let new = l
                .reissue(&mut seq, 1)
                .unwrap()
                .into_string()
                .split("?launch=")
                .nth(1)
                .unwrap()
                .to_string();
            redeemer.join().unwrap();
            // Whatever the interleaving, the old code is dead and the new one works once.
            assert_eq!(l.redeem(old.as_bytes()), None);
            assert!(l.redeem(new.as_bytes()).is_some());
            assert_eq!(l.redeem(new.as_bytes()), None);
        }
    }

    #[derive(Debug, Clone)]
    enum Op {
        Reissue,
        RedeemCurrent,
        RedeemOld(usize),
        Advance(u64),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            Just(Op::Reissue),
            Just(Op::RedeemCurrent),
            (0usize..32).prop_map(Op::RedeemOld),
            prop_oneof![0u64..1_000, 100_000u64..130_000].prop_map(Op::Advance),
        ]
    }

    proptest! {
        #[test]
        fn at_most_one_live_code_over_any_sequence(ops in prop::collection::vec(op(), 0..60)) {
            let (l, clock, mut seq) = timed();
            let mut codes = vec![code_of(&l)];
            // Model: expiry of the current code (None = classic, no expiry) and spent flag.
            let mut expires: Option<u64> = None;
            let mut spent = false;
            for o in ops {
                match o {
                    Op::Reissue => {
                        codes.push(reissue_code(&l, &mut seq));
                        expires = Some(clock.monotonic_ms() + 120_000);
                        spent = false;
                    }
                    Op::Advance(ms) => clock.advance(ms),
                    Op::RedeemCurrent | Op::RedeemOld(_) => {
                        let (idx, current) = match o {
                            Op::RedeemOld(i) => {
                                let i = i % codes.len();
                                (i, i == codes.len() - 1)
                            }
                            _ => (codes.len() - 1, true),
                        };
                        let live = current && !spent && expires.is_none_or(|e| clock.monotonic_ms() < e);
                        let got = l.redeem(codes[idx].as_bytes());
                        prop_assert_eq!(got.is_some(), live);
                        if live {
                            prop_assert_eq!(got, Some(l.token()));
                            spent = true;
                        }
                    }
                }
                // The printable URL exists only for the unspent classic code.
                prop_assert_eq!(l.launch_url(1).is_some(), expires.is_none() && !spent);
            }
        }
    }

    proptest! {
        #[test]
        fn launch_code_accepted_at_most_once(
            attempts in prop::collection::vec(
                prop_oneof![Just(None), prop::collection::vec(any::<u8>(), 0..80).prop_map(Some)],
                0..20,
            ),
        ) {
            // None stands for presenting the real code.
            let l = launch();
            let code = code_of(&l);
            let mut accepted = 0;
            let mut first_real = None;
            for (i, a) in attempts.iter().enumerate() {
                let bytes = a.as_deref().unwrap_or(code.as_bytes());
                let got = l.redeem(bytes);
                if got.is_some() {
                    accepted += 1;
                    prop_assert_eq!(bytes, code.as_bytes());
                    first_real.get_or_insert(i);
                }
            }
            prop_assert!(accepted <= 1);
            let expected = attempts.iter().position(|a| a.is_none());
            prop_assert_eq!(first_real, expected);
        }

        #[test]
        fn spent_means_burned_and_equal_to_the_code(
            burn in any::<bool>(),
            guess in prop_oneof![Just(None), prop::collection::vec(any::<u8>(), 0..80).prop_map(Some)],
        ) {
            let l = launch();
            let code = code_of(&l);
            if burn {
                l.redeem(code.as_bytes());
            }
            let bytes = guess.as_deref().unwrap_or(code.as_bytes());
            prop_assert_eq!(l.is_spent(bytes), burn && bytes == code.as_bytes());
        }

        #[test]
        fn redeem_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = launch().redeem(&bytes);
        }
    }
}
