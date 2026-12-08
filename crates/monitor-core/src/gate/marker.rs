//! The approval marker `docs/plan/APPROVED`: line 1 `dd/mm/yyyy`, line 2 the plan hash.

use super::hash::BlobHash;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RawDate")]
pub struct ApprovalDate {
    pub day: u8,
    pub month: u8,
    pub year: u16,
}

/// The wire shape, checked by [`ApprovalDate::new`] on the way in.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDate {
    day: u8,
    month: u8,
    year: u16,
}

impl TryFrom<RawDate> for ApprovalDate {
    type Error = &'static str;

    fn try_from(r: RawDate) -> Result<Self, Self::Error> {
        Self::new(r.day, r.month, r.year).ok_or("approval date out of range")
    }
}

impl ApprovalDate {
    pub fn new(day: u8, month: u8, year: u16) -> Option<Self> {
        let valid = (1..=31).contains(&day) && (1..=12).contains(&month) && year <= 9999;
        valid.then_some(Self { day, month, year })
    }

    /// Exactly `dd/mm/yyyy`, ASCII digits only. Calendar validity beyond 1-31 and 1-12 is not
    /// checked: the value is displayed, never computed with.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() != 10 || b[2] != b'/' || b[5] != b'/' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> Option<u16> {
            let d = &b[r];
            d.iter()
                .all(u8::is_ascii_digit)
                .then(|| d.iter().fold(0u16, |n, c| n * 10 + u16::from(c - b'0')))
        };
        Self::new(
            u8::try_from(num(0..2)?).ok()?,
            u8::try_from(num(3..5)?).ok()?,
            num(6..10)?,
        )
    }
}

impl fmt::Display for ApprovalDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}/{:02}/{:04}", self.day, self.month, self.year)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub date: ApprovalDate,
    pub hash: BlobHash,
}

impl Marker {
    /// Exactly `"dd/mm/yyyy\n<hash>\n"`.
    pub fn format(&self) -> String {
        format!("{}\n{}\n", self.date, self.hash.as_str())
    }

    /// Strict: UTF-8, two LF lines (the final newline optional), valid date, 40 lowercase hex.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        let (date, hash) = text.split_once('\n')?;
        Some(Self {
            date: ApprovalDate::parse(date)?,
            hash: BlobHash::parse(hash)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const H: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

    #[test]
    fn parses_what_the_skill_writes() {
        let m = Marker::parse(format!("02/12/2026\n{H}\n").as_bytes()).unwrap();
        assert_eq!(m.date.to_string(), "02/12/2026");
        assert_eq!(m.hash.as_str(), H);
        assert_eq!(
            Marker::parse(format!("02/12/2026\n{H}").as_bytes()),
            Some(m)
        );
    }

    #[test]
    fn rejects_malformed() {
        for bad in [
            String::new(),
            format!("{H}\n"),
            format!("2/12/2026\n{H}\n"),
            format!("32/12/2026\n{H}\n"),
            format!("00/12/2026\n{H}\n"),
            format!("01/13/2026\n{H}\n"),
            format!("01/00/2026\n{H}\n"),
            format!("01/12/26\n{H}\n"),
            format!("01-12/2026\n{H}\n"),
            format!("01/12-2026\n{H}\n"),
            format!("0a/12/2026\n{H}\n"),
            format!("01/1b/2026\n{H}\n"),
            format!("01/12/20x6\n{H}\n"),
            format!("01/12/2026\r\n{H}\r\n"),
            format!("01/12/2026\n{H}\nextra\n"),
            format!("01/12/2026\n{H}\n\n"),
            "01/12/2026\nnothex\n".to_string(),
            format!("01/12/2026\n{}\n", H.to_uppercase()),
        ] {
            assert!(Marker::parse(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(Marker::parse(&[0xff, 0xfe, b'\n', b'\n']).is_none());
    }

    fn marker() -> impl Strategy<Value = Marker> {
        (
            1u8..=31,
            1u8..=12,
            0u16..=9999,
            proptest::collection::vec(any::<u8>(), 0..40),
        )
            .prop_map(|(day, month, year, body)| Marker {
                date: ApprovalDate::new(day, month, year).unwrap(),
                hash: BlobHash::of_blob(&body),
            })
    }

    /// Edge values as often as any value, so both sides of each bound are generated.
    fn part(edges: &'static [u16]) -> impl Strategy<Value = u16> {
        prop_oneof![prop::sample::select(edges), any::<u16>()]
    }

    #[test]
    fn deserialising_refuses_an_out_of_range_date_and_an_unknown_field() {
        for bad in [
            r#"{"day":0,"month":12,"year":2026}"#,
            r#"{"day":32,"month":12,"year":2026}"#,
            r#"{"day":1,"month":13,"year":2026}"#,
            r#"{"day":1,"month":1,"year":10000}"#,
            r#"{"day":1,"month":1,"year":2026,"extra":1}"#,
            r#"{"day":1,"month":1}"#,
        ] {
            assert!(serde_json::from_str::<ApprovalDate>(bad).is_err(), "{bad}");
        }
    }

    // The default config, so `PROPTEST_CASES` can raise the count.
    proptest! {
        #[test]
        fn deserialising_a_date_accepts_exactly_what_new_accepts(
            day in part(&[0, 1, 31, 32, 255, 256]),
            month in part(&[0, 1, 12, 13, 255, 256]),
            year in part(&[0, 2026, 9999, 10000]),
        ) {
            let json = format!(r#"{{"day":{day},"month":{month},"year":{year}}}"#);
            let want = u8::try_from(day)
                .ok()
                .zip(u8::try_from(month).ok())
                .and_then(|(d, m)| ApprovalDate::new(d, m, year));
            let got = serde_json::from_str::<ApprovalDate>(&json).ok();
            prop_assert_eq!(got, want);
            if let Some(d) = got {
                prop_assert_eq!(serde_json::to_string(&d).unwrap(), json);
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn parse_of_format_is_identity(m in marker()) {
            prop_assert_eq!(Marker::parse(m.format().as_bytes()), Some(m));
        }

        #[test]
        fn parse_is_total_and_reformats_canonically(bytes in proptest::collection::vec(any::<u8>(), 0..120)) {
            check_reformat(&bytes)?;
        }

        /// Valid markers, with and without the final newline, then damaged at
        /// one byte, so the accepted and the near-miss inputs both run.
        #[test]
        fn structured_inputs_reformat_or_are_refused(
            m in marker(),
            strip in any::<bool>(),
            at in any::<prop::sample::Index>(),
            byte in any::<u8>(),
            damage in any::<bool>(),
        ) {
            let mut bytes = m.format().into_bytes();
            if strip {
                bytes.pop();
            }
            if !damage {
                prop_assert_eq!(Marker::parse(&bytes), Some(m));
            } else {
                let i = at.index(bytes.len());
                bytes[i] = byte;
            }
            check_reformat(&bytes)?;
        }
    }

    fn check_reformat(bytes: &[u8]) -> Result<(), TestCaseError> {
        if let Some(m) = Marker::parse(bytes) {
            let mut want = bytes.to_vec();
            if !want.ends_with(b"\n") {
                want.push(b'\n');
            }
            prop_assert_eq!(m.format().into_bytes(), want);
        }
        Ok(())
    }
}
