//! Per-run browser token and single-use launch code.

use std::fmt;
use std::sync::Mutex;

use subtle::ConstantTimeEq;

const SECRET_BYTES: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub struct EntropyError;

/// Source of random bytes; the real one is the OS RNG, tests use a fixed one.
pub trait Entropy {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError>;
}

pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        getrandom::fill(buf).map_err(|_| EntropyError)
    }
}

/// Holds the browser token and the launch code that hands it out once.
/// `Debug` is written by hand so neither secret can reach a log.
pub struct Launch {
    token: String,
    code: Mutex<Option<String>>,
}

impl fmt::Debug for Launch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Launch { .. }")
    }
}

impl Launch {
    pub fn new(entropy: &mut dyn Entropy) -> Result<Self, EntropyError> {
        Ok(Launch {
            token: random_hex(entropy)?,
            code: Mutex::new(Some(random_hex(entropy)?)),
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The URL to print for the owner; `None` once the code has been used.
    pub fn launch_url(&self, port: u16) -> Option<String> {
        let code = self.lock();
        code.as_ref()
            .map(|c| format!("http://127.0.0.1:{port}/?launch={c}"))
    }

    /// Returns the token if `presented` is the launch code, and burns the code.
    /// A wrong guess does not burn it. The check and the burn share one lock,
    /// so concurrent callers cannot both succeed.
    pub fn redeem(&self, presented: &[u8]) -> Option<&str> {
        let mut code = self.lock();
        let matches = code
            .as_ref()
            .is_some_and(|c| bool::from(c.as_bytes().ct_eq(presented)));
        if matches {
            *code = None;
            Some(&self.token)
        } else {
            None
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        // A poisoned lock still holds a valid Option, so keep serving.
        self.code.lock().unwrap_or_else(|e| e.into_inner())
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
    use proptest::prelude::*;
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
        fn redeem_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = launch().redeem(&bytes);
        }
    }
}
