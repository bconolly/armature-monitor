//! Request guard: exact Host, exact Origin and the browser token.

use subtle::ConstantTimeEq;

/// Header values as received. Bytes, not `str`, because header values need not be UTF-8.
pub struct Presented<'a> {
    pub host: Option<&'a [u8]>,
    pub origin: Option<&'a [u8]>,
    pub token: Option<&'a [u8]>,
}

/// How a route treats a missing Origin header. Browsers always send Origin on
/// WebSocket upgrades and cross-origin requests, but may omit it on same-origin GETs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginRule {
    Exact,
    AbsentOrExact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    Host,
    Origin,
    Token,
}

/// A guard with no token would accept an empty one, so it cannot be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmptyToken;

pub struct Guard {
    /// `127.0.0.1:<port>` and `localhost:<port>`.
    authorities: [String; 2],
    token: Vec<u8>,
}

impl Guard {
    pub fn new(port: u16, token: &str) -> Result<Self, EmptyToken> {
        if token.is_empty() {
            return Err(EmptyToken);
        }
        Ok(Guard {
            authorities: ["127.0.0.1", "localhost"].map(|name| format!("{name}:{port}")),
            token: token.as_bytes().to_vec(),
        })
    }

    /// Exact `127.0.0.1:<port>` or `localhost:<port>`; the DNS rebinding check.
    pub fn host_ok(&self, host: Option<&[u8]>) -> bool {
        host.is_some_and(|h| self.matches_authority(h, b""))
    }

    pub fn check(&self, presented: &Presented<'_>, rule: OriginRule) -> Result<(), Denied> {
        if !self.host_ok(presented.host) {
            return Err(Denied::Host);
        }
        let origin_ok = match presented.origin {
            None => rule == OriginRule::AbsentOrExact,
            Some(o) => self.matches_authority(o, b"http://"),
        };
        if !origin_ok {
            return Err(Denied::Origin);
        }
        // Equal-length tokens are compared without early exit; length is not secret.
        let token_ok = presented
            .token
            .is_some_and(|t| bool::from(t.ct_eq(&self.token)));
        if token_ok {
            Ok(())
        } else {
            Err(Denied::Token)
        }
    }

    fn matches_authority(&self, value: &[u8], scheme: &[u8]) -> bool {
        value
            .strip_prefix(scheme)
            .is_some_and(|rest| self.authorities.iter().any(|a| a.as_bytes() == rest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn guard() -> Guard {
        Guard::new(4000, TOKEN).expect("token")
    }

    #[test]
    fn an_empty_token_is_refused_at_construction() {
        assert_eq!(Guard::new(4000, "").err(), Some(EmptyToken));
    }

    fn ok_request() -> Presented<'static> {
        Presented {
            host: Some(b"127.0.0.1:4000"),
            origin: Some(b"http://127.0.0.1:4000"),
            token: Some(TOKEN.as_bytes()),
        }
    }

    #[test]
    fn guard_accepts_matching_request() {
        assert_eq!(guard().check(&ok_request(), OriginRule::Exact), Ok(()));
    }

    #[test]
    fn guard_accepts_localhost_spelling() {
        let p = Presented {
            host: Some(b"localhost:4000"),
            origin: Some(b"http://localhost:4000"),
            ..ok_request()
        };
        assert_eq!(guard().check(&p, OriginRule::Exact), Ok(()));
    }

    #[test]
    fn guard_rejects_missing_or_wrong_token() {
        for token in [
            None,
            Some(&b""[..]),
            Some(&b"wrong"[..]),
            Some(&b"0123456789abcdef0123456789abcdee"[..]),
        ] {
            let p = Presented {
                token,
                ..ok_request()
            };
            assert_eq!(guard().check(&p, OriginRule::Exact), Err(Denied::Token));
        }
    }

    #[test]
    fn guard_rejects_token_with_extra_bytes() {
        let longer = format!("{TOKEN}x");
        let p = Presented {
            token: Some(longer.as_bytes()),
            ..ok_request()
        };
        assert_eq!(guard().check(&p, OriginRule::Exact), Err(Denied::Token));
    }

    #[test]
    fn guard_rejects_foreign_origin() {
        for origin in [
            &b"http://evil.example"[..],
            b"http://127.0.0.1:4001",
            b"https://127.0.0.1:4000",
            b"http://127.0.0.1:4000/",
            b"http://127.0.0.1",
            b"null",
            b"",
        ] {
            let p = Presented {
                origin: Some(origin),
                ..ok_request()
            };
            assert_eq!(guard().check(&p, OriginRule::Exact), Err(Denied::Origin));
        }
    }

    #[test]
    fn missing_origin_depends_on_rule() {
        let p = Presented {
            origin: None,
            ..ok_request()
        };
        assert_eq!(guard().check(&p, OriginRule::Exact), Err(Denied::Origin));
        assert_eq!(guard().check(&p, OriginRule::AbsentOrExact), Ok(()));
    }

    #[test]
    fn absent_or_exact_still_rejects_foreign_origin() {
        let p = Presented {
            origin: Some(b"http://evil.example"),
            ..ok_request()
        };
        assert_eq!(
            guard().check(&p, OriginRule::AbsentOrExact),
            Err(Denied::Origin)
        );
    }

    #[test]
    fn guard_rejects_foreign_host() {
        for host in [
            None,
            Some(&b"evil.example:4000"[..]),
            Some(b"127.0.0.1"),
            Some(b"127.0.0.1:4001"),
            Some(b"127.0.0.1:4000 "),
            Some(b"LOCALHOST:4000"),
            Some(b"localhost:4000.evil.example"),
            Some(b""),
        ] {
            let p = Presented {
                host,
                ..ok_request()
            };
            assert_eq!(guard().check(&p, OriginRule::Exact), Err(Denied::Host));
            assert!(!guard().host_ok(host));
        }
    }

    #[test]
    fn host_ok_accepts_both_spellings_only() {
        assert!(guard().host_ok(Some(b"127.0.0.1:4000")));
        assert!(guard().host_ok(Some(b"localhost:4000")));
    }

    // An independent statement of the rule, built from strings rather than the guard's own code.
    fn reference(port: u16, token: &str, rule: OriginRule, p: &Presented<'_>) -> bool {
        let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        let origins = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ];
        let host_ok = p
            .host
            .is_some_and(|h| hosts.iter().any(|x| x.as_bytes() == h));
        let origin_ok = match p.origin {
            None => rule == OriginRule::AbsentOrExact,
            Some(o) => origins.iter().any(|x| x.as_bytes() == o),
        };
        let token_ok = p.token.is_some_and(|t| t == token.as_bytes());
        host_ok && origin_ok && token_ok
    }

    fn header_value(valid: Vec<u8>) -> impl Strategy<Value = Option<Vec<u8>>> {
        let extended = valid.clone();
        let truncated = valid[..valid.len() - 1].to_vec();
        prop_oneof![
            Just(None),
            Just(Some(valid.clone())),
            Just(Some(valid)),
            prop::collection::vec(any::<u8>(), 0..48).prop_map(Some),
            prop::collection::vec(any::<u8>(), 1..4).prop_map(move |tail| {
                let mut v = extended.clone();
                v.extend(tail);
                Some(v)
            }),
            Just(Some(truncated)),
        ]
    }

    proptest! {
        #[test]
        fn guard_matches_reference_predicate(
            port in prop_oneof![Just(4000u16), any::<u16>()],
            host in header_value(b"127.0.0.1:4000".to_vec()),
            localhost in any::<bool>(),
            origin in header_value(b"http://127.0.0.1:4000".to_vec()),
            token in header_value(TOKEN.as_bytes().to_vec()),
            absent_ok in any::<bool>(),
        ) {
            let rule = if absent_ok { OriginRule::AbsentOrExact } else { OriginRule::Exact };
            let swap = |v: Option<Vec<u8>>| v.map(|b| {
                if localhost {
                    String::from_utf8_lossy(&b).replace("127.0.0.1", "localhost").into_bytes()
                } else { b }
            });
            let (host, origin) = (swap(host), swap(origin));
            let g = Guard::new(port, TOKEN).expect("token");
            let p = Presented {
                host: host.as_deref(),
                origin: origin.as_deref(),
                token: token.as_deref(),
            };
            prop_assert_eq!(g.check(&p, rule).is_ok(), reference(port, TOKEN, rule, &p));
        }

        #[test]
        fn guard_never_panics_on_arbitrary_header_bytes(
            host in prop::option::of(prop::collection::vec(any::<u8>(), 0..300)),
            origin in prop::option::of(prop::collection::vec(any::<u8>(), 0..300)),
            token in prop::option::of(prop::collection::vec(any::<u8>(), 0..300)),
            port in any::<u16>(),
        ) {
            let g = Guard::new(port, TOKEN).expect("token");
            let p = Presented { host: host.as_deref(), origin: origin.as_deref(), token: token.as_deref() };
            let _ = g.check(&p, OriginRule::Exact);
            let _ = g.check(&p, OriginRule::AbsentOrExact);
            let _ = g.host_ok(host.as_deref());
        }
    }
}
