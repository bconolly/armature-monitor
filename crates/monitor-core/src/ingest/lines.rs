//! Splits a byte stream into complete lines under a hard size cap.

/// Longest line kept, in bytes, excluding the `\n`. Real transcripts reach
/// about 240 KB per line (large tool results), so 512 KiB keeps every observed
/// line, and so every edit, while one line can never hold more than half a MiB
/// of memory. A longer line is skipped to its next `\n` and counted.
pub const MAX_LINE_BYTES: usize = 512 * 1024;

/// Accumulates bytes in any chunking and yields each complete line once.
#[derive(Debug)]
pub struct LineBuffer {
    buf: Vec<u8>,
    cap: usize,
    discarding: bool,
    skipped: u64,
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::with_cap(MAX_LINE_BYTES)
    }
}

impl LineBuffer {
    pub fn with_cap(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            discarding: false,
            skipped: 0,
        }
    }

    /// Complete lines (without the `\n`) found after adding `bytes`. A partial
    /// last line stays buffered until its `\n` arrives.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let Some(i) = rest.iter().position(|b| *b == b'\n') else {
                self.push(rest);
                break;
            };
            self.push(&rest[..i]);
            if self.discarding {
                self.discarding = false;
            } else {
                out.push(std::mem::take(&mut self.buf));
            }
            rest = &rest[i + 1..];
        }
        out
    }

    /// Adds a piece of the current line, or starts skipping it when it would
    /// pass the cap. The skip ends at the next `\n`.
    fn push(&mut self, seg: &[u8]) {
        if self.discarding {
            return;
        }
        if self.buf.len() + seg.len() > self.cap {
            self.buf = Vec::new();
            self.discarding = true;
            self.skipped += 1;
        } else {
            self.buf.extend_from_slice(seg);
        }
    }

    /// Bytes held for the unfinished line; never above the cap.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// Lines dropped for exceeding the cap.
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn feed_all(b: &mut LineBuffer, chunks: &[&[u8]]) -> Vec<Vec<u8>> {
        chunks.iter().flat_map(|c| b.feed(c)).collect()
    }

    #[test]
    fn splits_lines_and_holds_the_partial_tail() {
        let mut b = LineBuffer::default();
        assert_eq!(b.feed(b"a\nbb\ncc"), vec![b"a".to_vec(), b"bb".to_vec()]);
        assert_eq!(b.buffered(), 2);
        assert_eq!(b.feed(b"c\n"), vec![b"ccc".to_vec()]);
        assert_eq!(b.buffered(), 0);
    }

    #[test]
    fn line_split_across_chunks_arrives_whole() {
        let mut b = LineBuffer::default();
        let out = feed_all(&mut b, &[b"{\"a\"", b":1}", b"\n"]);
        assert_eq!(out, vec![b"{\"a\":1}".to_vec()]);
    }

    #[test]
    fn over_long_line_is_skipped_and_the_next_line_survives() {
        let mut b = LineBuffer::with_cap(4);
        let out = feed_all(&mut b, &[b"abcdefgh", b"ij\nok\n"]);
        assert_eq!(out, vec![b"ok".to_vec()]);
        assert_eq!(b.skipped(), 1);
        assert_eq!(b.buffered(), 0);
    }

    #[test]
    fn a_line_of_exactly_the_cap_is_kept() {
        let mut b = LineBuffer::with_cap(4);
        assert_eq!(b.feed(b"abcd\n"), vec![b"abcd".to_vec()]);
        assert_eq!(b.skipped(), 0);
    }

    #[test]
    fn default_cap_is_half_a_mebibyte() {
        assert_eq!(MAX_LINE_BYTES, 524_288);
    }

    proptest! {
        #[test]
        fn chunking_does_not_change_the_lines(
            data in prop::collection::vec(prop_oneof![Just(b'\n'), any::<u8>()], 0..400),
            cuts in prop::collection::vec(0usize..400, 0..12),
            cap in 1usize..40,
        ) {
            let mut whole = LineBuffer::with_cap(cap);
            let expected = whole.feed(&data);
            let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(data.len())).collect();
            cuts.sort_unstable();
            let mut split = LineBuffer::with_cap(cap);
            let mut got = Vec::new();
            let mut at = 0;
            for c in cuts.into_iter().chain([data.len()]) {
                got.extend(split.feed(&data[at..c]));
                at = c;
            }
            prop_assert_eq!(got, expected);
            prop_assert_eq!(split.skipped(), whole.skipped());
            prop_assert_eq!(split.buffered(), whole.buffered());
        }

        #[test]
        fn buffer_and_lines_never_exceed_the_cap(
            chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..30),
            cap in 1usize..32,
        ) {
            let mut b = LineBuffer::with_cap(cap);
            for c in &chunks {
                for line in b.feed(c) {
                    prop_assert!(line.len() <= cap);
                }
                prop_assert!(b.buffered() <= cap);
            }
        }
    }
}
