//! Control-socket protocol: one request line, four verbs, no reply that can
//! carry a secret. Parsed from hostile bytes, bounded and panic-free.

use super::SessionId;

/// Longest request, in bytes, including any trailing newline.
pub const MAX_REQUEST_BYTES: usize = 256;

/// SHA-1 of the canonical project path as 40 lowercase hex. An identifier that
/// tells two projects apart, not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InstanceKey(String);

impl InstanceKey {
    pub fn parse(s: &str) -> Option<InstanceKey> {
        let ok = s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ok.then(|| InstanceKey(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Ping {
        key: InstanceKey,
    },
    Attach {
        key: InstanceKey,
        session: SessionId,
    },
    Detach {
        key: InstanceKey,
        session: SessionId,
    },
    Open {
        key: InstanceKey,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    TooLong,
    NotUtf8,
    Empty,
    UnknownVerb,
    BadArguments,
    BadKey,
    BadSession,
}

/// The request as one line, without the newline that ends it on the wire.
pub fn format(r: &Request) -> String {
    match r {
        Request::Ping { key } => format!("ping {}", key.0),
        Request::Open { key } => format!("open {}", key.0),
        Request::Attach { key, session } => format!("attach {} {}", key.0, session.as_str()),
        Request::Detach { key, session } => format!("detach {} {}", key.0, session.as_str()),
    }
}

/// Parse one request line. A single trailing `\n` is allowed; everything else
/// is strict: single spaces, lowercase verbs, no extra arguments.
pub fn parse(bytes: &[u8]) -> Result<Request, ParseError> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(ParseError::TooLong);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ParseError::NotUtf8)?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.is_empty() {
        return Err(ParseError::Empty);
    }
    let parts: Vec<&str> = line.split(' ').collect();
    let (verb, args) = (parts[0], &parts[1..]);
    let want = match verb {
        "ping" | "open" => 1,
        "attach" | "detach" => 2,
        _ => return Err(ParseError::UnknownVerb),
    };
    if args.len() != want {
        return Err(ParseError::BadArguments);
    }
    let key = InstanceKey::parse(args[0]).ok_or(ParseError::BadKey)?;
    if want == 1 {
        return Ok(if verb == "ping" {
            Request::Ping { key }
        } else {
            Request::Open { key }
        });
    }
    let session = SessionId::parse(args[1]).ok_or(ParseError::BadSession)?;
    Ok(if verb == "attach" {
        Request::Attach { key, session }
    } else {
        Request::Detach { key, session }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef01234567";

    fn key() -> InstanceKey {
        InstanceKey::parse(KEY).expect("valid key")
    }

    fn sid(s: &str) -> SessionId {
        SessionId::parse(s).expect("valid id")
    }

    #[test]
    fn parses_each_verb() {
        let p = |s: &str| parse(s.as_bytes());
        assert_eq!(p(&format!("ping {KEY}")), Ok(Request::Ping { key: key() }));
        assert_eq!(p(&format!("open {KEY}")), Ok(Request::Open { key: key() }));
        assert_eq!(
            p(&format!("attach {KEY} abc-1")),
            Ok(Request::Attach {
                key: key(),
                session: sid("abc-1")
            })
        );
        assert_eq!(
            p(&format!("detach {KEY} abc-1\n")),
            Ok(Request::Detach {
                key: key(),
                session: sid("abc-1")
            })
        );
    }

    #[test]
    fn refuses_unknown_verbs_and_bad_shapes() {
        let p = |s: &str| parse(s.as_bytes());
        assert_eq!(p(&format!("kill {KEY}")), Err(ParseError::UnknownVerb));
        assert_eq!(p(&format!("PING {KEY}")), Err(ParseError::UnknownVerb));
        assert_eq!(p(""), Err(ParseError::Empty));
        assert_eq!(p("\n"), Err(ParseError::Empty));
        assert_eq!(p("ping"), Err(ParseError::BadArguments));
        assert_eq!(
            p(&format!("ping {KEY} extra")),
            Err(ParseError::BadArguments)
        );
        assert_eq!(p(&format!("attach {KEY}")), Err(ParseError::BadArguments));
        assert_eq!(p(&format!("ping  {KEY}")), Err(ParseError::BadArguments));
        assert_eq!(p("ping short"), Err(ParseError::BadKey));
        assert_eq!(
            p(&format!("ping {}", KEY.to_uppercase())),
            Err(ParseError::BadKey)
        );
        assert_eq!(p(&format!("attach {KEY} a/b")), Err(ParseError::BadSession));
        assert_eq!(p(&format!("detach {KEY} ")), Err(ParseError::BadSession));
        assert_eq!(parse(&[0xff, 0xfe]), Err(ParseError::NotUtf8));
        assert_eq!(p(&format!("ping {KEY}\r\n")), Err(ParseError::BadKey));
    }

    #[test]
    fn the_cap_is_256_bytes_inclusive() {
        let at = format!("attach {KEY} {}", "a".repeat(64));
        assert!(parse(at.as_bytes()).is_ok());
        let mut over = vec![b'x'; MAX_REQUEST_BYTES];
        assert_eq!(parse(&over), Err(ParseError::UnknownVerb));
        over.push(b'x');
        assert_eq!(parse(&over), Err(ParseError::TooLong));
    }

    fn arb_key() -> impl Strategy<Value = InstanceKey> {
        "[0-9a-f]{40}".prop_map(|s| InstanceKey::parse(&s).unwrap())
    }

    fn arb_sid() -> impl Strategy<Value = SessionId> {
        "[A-Za-z0-9-]{1,64}".prop_map(|s| SessionId::parse(&s).unwrap())
    }

    fn arb_request() -> impl Strategy<Value = Request> {
        prop_oneof![
            arb_key().prop_map(|key| Request::Ping { key }),
            arb_key().prop_map(|key| Request::Open { key }),
            (arb_key(), arb_sid()).prop_map(|(key, session)| Request::Attach { key, session }),
            (arb_key(), arb_sid()).prop_map(|(key, session)| Request::Detach { key, session }),
        ]
    }

    proptest! {
        #[test]
        fn control_parse_round_trips(r in arb_request()) {
            prop_assert_eq!(parse(format(&r).as_bytes()), Ok(r));
        }

        #[test]
        fn control_parse_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..600)) {
            let out = parse(&bytes);
            if bytes.len() > MAX_REQUEST_BYTES {
                prop_assert_eq!(out, Err(ParseError::TooLong));
            }
        }

        #[test]
        fn control_parse_refuses_anything_over_the_cap(
            extra in 1usize..2000,
            r in arb_request(),
        ) {
            let mut line = format(&r);
            line.push_str(&" ".repeat(MAX_REQUEST_BYTES + extra - line.len().min(MAX_REQUEST_BYTES)));
            prop_assert!(line.len() > MAX_REQUEST_BYTES);
            prop_assert_eq!(parse(line.as_bytes()), Err(ParseError::TooLong));
        }

        #[test]
        fn control_parse_accepts_only_known_verbs(s in "[a-z]{1,8}") {
            prop_assume!(!["ping", "attach", "detach", "open"].contains(&s.as_str()));
            let line = format!("{s} {KEY}");
            prop_assert!(parse(line.as_bytes()).is_err());
        }
    }
}
