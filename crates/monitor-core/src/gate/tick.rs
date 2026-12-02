//! The approval tick: `- [ ] Plan approved` becomes `- [x] Plan approved` inside the
//! `## Planning gate checklist` section, and every other byte is kept. Pure, no IO.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticked {
    pub bytes: Vec<u8>,
    /// False when the line was already ticked and the bytes are returned as given.
    pub changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickError {
    /// No approval line in the checklist section.
    Missing,
    /// Two or more approval lines, ticked or not: the intended one cannot be known.
    Duplicated,
    NotUtf8,
}

const HEADING: &str = "## Planning gate checklist";
const LABEL: &[u8] = b"Plan approved";

struct Found {
    /// Index of the byte between `[` and `]`.
    mark_at: usize,
    ticked: bool,
}

/// Strict `- [ ] Plan approved` (mark space, `x` or `X`), no indent. Anything after the label
/// must not continue a word, so `Plan approvedX` is a different line.
fn approval_state(line: &str) -> Option<bool> {
    let b = line.as_bytes();
    if b.len() < 6 || &b[..3] != b"- [" || b[4] != b']' || b[5] != b' ' {
        return None;
    }
    let ticked = match b[3] {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    let after = b[6..].strip_prefix(LABEL)?;
    let continues_word = after
        .first()
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c >= 0x80);
    (!continues_word).then_some(ticked)
}

fn find_approval(text: &str) -> Result<Found, TickError> {
    let mut in_section = false;
    let mut found: Option<Found> = None;
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches('\n').trim_end_matches('\r');
        if line.starts_with("# ") || line.starts_with("## ") {
            in_section = line.trim_end() == HEADING;
        } else if in_section {
            if let Some(ticked) = approval_state(line) {
                if found.is_some() {
                    return Err(TickError::Duplicated);
                }
                found = Some(Found {
                    mark_at: offset + 3,
                    ticked,
                });
            }
        }
        offset += raw.len();
    }
    found.ok_or(TickError::Missing)
}

/// Total on any bytes. Changes at most one byte (the space in `[ ]` becomes `x`).
pub fn tick_plan_approved(bytes: &[u8]) -> Result<Ticked, TickError> {
    let text = std::str::from_utf8(bytes).map_err(|_| TickError::NotUtf8)?;
    let found = find_approval(text)?;
    let mut out = bytes.to_vec();
    if !found.ticked {
        out[found.mark_at] = b'x';
    }
    Ok(Ticked {
        bytes: out,
        changed: !found.ticked,
    })
}

/// True only when there is exactly one approval line and it is ticked. This is the flag
/// `derive_gate` takes.
pub fn approval_line_ticked(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|t| find_approval(t).ok())
        .is_some_and(|f| f.ticked)
}

/// 1-based number of the one approval line, so the dialog can name the line it ticks.
pub fn approval_line_number(bytes: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(bytes).ok()?;
    let found = find_approval(text).ok()?;
    Some(
        1 + text.as_bytes()[..found.mark_at]
            .iter()
            .filter(|b| **b == b'\n')
            .count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const LINE: &str = "- [ ] Plan approved";

    fn doc(body: &str) -> Vec<u8> {
        format!("# T\n\n## Planning gate checklist\n\n{body}\n## Next\n").into_bytes()
    }

    #[test]
    fn the_approval_line_is_named_by_its_one_based_number() {
        // Header, blank, heading, blank, then the line.
        assert_eq!(approval_line_number(&doc(LINE)), Some(5));
        assert_eq!(approval_line_number(&doc("- [x] Plan approved")), Some(5));
        let crlf = b"## Planning gate checklist\r\n- [ ] Plan approved\r\n";
        assert_eq!(approval_line_number(crlf), Some(2));
        assert_eq!(approval_line_number(b"nothing"), None);
        assert_eq!(approval_line_number(&[0xff]), None);
        let two = doc(&format!("{LINE}\n{LINE}"));
        assert_eq!(approval_line_number(&two), None);
    }

    #[test]
    fn ticks_the_single_line() {
        let t = tick_plan_approved(&doc(LINE)).unwrap();
        assert!(t.changed);
        assert_eq!(t.bytes, doc("- [x] Plan approved"));
    }

    #[test]
    fn already_ticked_is_unchanged() {
        for mark in ["x", "X"] {
            let src = doc(&format!("- [{mark}] Plan approved"));
            let t = tick_plan_approved(&src).unwrap();
            assert!(!t.changed);
            assert_eq!(t.bytes, src);
        }
    }

    #[test]
    fn crlf_is_kept() {
        let src = b"## Planning gate checklist\r\n- [ ] Plan approved\r\nend\r\n".to_vec();
        let t = tick_plan_approved(&src).unwrap();
        assert_eq!(
            t.bytes,
            b"## Planning gate checklist\r\n- [x] Plan approved\r\nend\r\n"
        );
    }

    #[test]
    fn line_outside_section_is_missing() {
        let src = format!("{LINE}\n## Planning gate checklist\n- [ ] other\n## Next\n{LINE}\n");
        assert_eq!(tick_plan_approved(src.as_bytes()), Err(TickError::Missing));
    }

    #[test]
    fn two_lines_are_duplicated_even_when_one_is_ticked() {
        let src = doc("- [x] Plan approved\n- [ ] Plan approved\n");
        assert_eq!(tick_plan_approved(&src), Err(TickError::Duplicated));
    }

    #[test]
    fn near_misses_are_not_approval_lines() {
        for l in [
            " - [ ] Plan approved",
            "- [ ] Plan approvedX",
            "- [-] Plan approved",
            "- [ ] plan approved",
            "* [ ] Plan approved",
        ] {
            assert_eq!(tick_plan_approved(&doc(l)), Err(TickError::Missing), "{l}");
        }
        assert!(tick_plan_approved(&doc("- [ ] Plan approved: pending")).is_ok());
    }

    #[test]
    fn invalid_utf8_is_refused() {
        assert_eq!(tick_plan_approved(&[0xff, 0xfe]), Err(TickError::NotUtf8));
    }

    #[test]
    fn ticked_flag_needs_exactly_one_ticked_line() {
        assert!(approval_line_ticked(&doc("- [x] Plan approved")));
        assert!(!approval_line_ticked(&doc(LINE)));
        assert!(!approval_line_ticked(&doc(
            "- [x] Plan approved\n- [x] Plan approved"
        )));
        assert!(!approval_line_ticked(b"\xff"));
    }

    /// One generated checklist line: plain text or an approval line in some state.
    #[derive(Clone, Debug)]
    enum Item {
        Plain(&'static str),
        Approval(char),
    }

    fn item() -> impl Strategy<Value = Item> {
        prop_oneof![
            prop::sample::select(vec!["", "- [x] done", "- [ ] todo", "text"])
                .prop_map(Item::Plain),
            prop::sample::select(vec![' ', 'x', 'X']).prop_map(Item::Approval),
        ]
    }

    /// Decoy approval lines sit before the heading and after the next `##` heading.
    #[derive(Debug)]
    struct Built {
        bytes: Vec<u8>,
        approvals: usize,
        /// Byte range of the first in-section approval line.
        first: Option<(usize, usize)>,
    }

    fn build(items: &[Item], crlf: &[bool], decoys: bool) -> Built {
        let mut out = String::new();
        let mut n = 0;
        let mut first = None;
        let push = |out: &mut String, text: &str, i: usize| {
            out.push_str(text);
            out.push_str(if crlf[i % crlf.len()] { "\r\n" } else { "\n" });
        };
        let mut i = 0;
        if decoys {
            push(&mut out, LINE, i);
            i += 1;
        }
        push(&mut out, HEADING, i);
        for it in items {
            i += 1;
            match it {
                Item::Plain(t) => push(&mut out, t, i),
                Item::Approval(c) => {
                    let start = out.len();
                    push(&mut out, &format!("- [{c}] Plan approved"), i);
                    n += 1;
                    first.get_or_insert((start, out.len()));
                }
            }
        }
        if decoys {
            push(&mut out, "## Next", i + 1);
            push(&mut out, LINE, i + 2);
        }
        Built {
            bytes: out.into_bytes(),
            approvals: n,
            first,
        }
    }

    fn doc_strategy() -> impl Strategy<Value = Built> {
        (
            proptest::collection::vec(item(), 0..8),
            proptest::collection::vec(any::<bool>(), 1..4),
            any::<bool>(),
        )
            .prop_map(|(items, crlf, decoys)| build(&items, &crlf, decoys))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn total_on_any_bytes_and_idempotent(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            if let Ok(first) = tick_plan_approved(&bytes) {
                let again = tick_plan_approved(&first.bytes).unwrap();
                prop_assert!(!again.changed);
                prop_assert_eq!(again.bytes, first.bytes);
            }
        }

        #[test]
        fn idempotent_on_generated_docs(b in doc_strategy()) {
            if let Ok(first) = tick_plan_approved(&b.bytes) {
                let again = tick_plan_approved(&first.bytes).unwrap();
                prop_assert_eq!(again, Ticked { bytes: first.bytes, changed: false });
            }
        }

        #[test]
        fn one_byte_changes_inside_the_approval_line(b in doc_strategy()) {
            let Ok(t) = tick_plan_approved(&b.bytes) else { return Ok(()); };
            prop_assert_eq!(t.bytes.len(), b.bytes.len());
            let diffs: Vec<usize> = (0..b.bytes.len()).filter(|&i| b.bytes[i] != t.bytes[i]).collect();
            prop_assert_eq!(diffs.len(), usize::from(t.changed));
            if let Some(&i) = diffs.first() {
                let (s, e) = b.first.unwrap();
                prop_assert!(s <= i && i < e);
                prop_assert_eq!((b.bytes[i - 1], b.bytes[i], b.bytes[i + 1]), (b'[', b' ', b']'));
                prop_assert_eq!(t.bytes[i], b'x');
            }
        }

        #[test]
        fn missing_and_duplicated_match_the_line_count(b in doc_strategy()) {
            let got = tick_plan_approved(&b.bytes);
            match b.approvals {
                0 => prop_assert_eq!(got, Err(TickError::Missing)),
                1 => prop_assert!(got.is_ok()),
                _ => prop_assert_eq!(got, Err(TickError::Duplicated)),
            }
        }
    }
}
