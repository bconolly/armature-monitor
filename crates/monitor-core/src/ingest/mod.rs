//! Transcript ingest: bytes to lines to events. Pure, no IO.

pub mod detail;
pub mod extract;
pub mod hook;
pub mod lines;

use crate::Event;
use extract::{Extractor, Stats};
use lines::LineBuffer;
use std::collections::HashMap;

/// Which transcript file a chunk came from. Chosen by the caller (the main
/// file and each subagent file get their own key).
pub type FileKey = u32;

/// Most files followed at once; a chunk for a further new file is ignored.
pub const MAX_FILES: usize = 256;

/// Byte streams in, events out. Every file has its own line buffer, so a
/// partial line in one file never mixes with another; one extractor serves the
/// whole session, so a name learned from one file applies to the others.
/// Splitting a file's stream into any chunks gives the same events as one feed.
#[derive(Debug, Default)]
pub struct Ingest {
    files: HashMap<FileKey, LineBuffer>,
    /// Oversize lines counted by buffers that have since been reset.
    retired_oversize: u64,
    extractor: Extractor,
}

impl Ingest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn extractor_mut(&mut self) -> &mut Extractor {
        &mut self.extractor
    }

    /// Feeds the main transcript file (key 0).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        self.feed_file(0, bytes)
    }

    pub fn feed_file(&mut self, file: FileKey, bytes: &[u8]) -> Vec<Event> {
        if !self.files.contains_key(&file) && self.files.len() >= MAX_FILES {
            return Vec::new();
        }
        let Self {
            files, extractor, ..
        } = self;
        files
            .entry(file)
            .or_default()
            .feed(bytes)
            .iter()
            .flat_map(|l| extractor.line_from(file, l))
            .collect()
    }

    /// The file was truncated or replaced: forget its half-read line.
    pub fn reset_file(&mut self, file: FileKey) {
        if let Some(b) = self.files.remove(&file) {
            self.retired_oversize += b.skipped();
        }
    }

    pub fn files_followed(&self) -> usize {
        self.files.len()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            oversize_lines: self.retired_oversize
                + self.files.values().map(LineBuffer::skipped).sum::<u64>(),
            ..self.extractor.stats().clone()
        }
    }
}

#[cfg(test)]
pub(crate) fn fake_secret() -> String {
    // Built from pieces so no secret-shaped literal sits in the source.
    ["sk", "_live_", &"X".repeat(24)].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, Event};
    use proptest::prelude::*;

    fn fixture() -> Vec<u8> {
        include_str!("../../../monitor-server/tests/fixtures/session.jsonl")
            .replace("{{PLANTED_SECRET}}", &fake_secret())
            .into_bytes()
    }

    fn edits(events: &[Event]) -> Vec<&Edit> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Edit(x) => Some(x),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn fixture_yields_the_developer_edits_and_no_secret() {
        let mut ing = Ingest::new();
        let events = ing.feed(&fixture());
        let ed = edits(&events);
        let paths: Vec<&str> = ed.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/home/dev/project/src/parser.rs",
                "/home/dev/project/src/lib.rs",
                "/home/dev/project/src/lib.rs",
                "/home/dev/project/src/lib.rs",
                "/home/dev/project/.env"
            ]
        );
        assert!(ed.iter().all(|e| e.agent.as_deref() == Some("developer")));
        let denied = ed[4];
        assert!(denied.old.is_empty() && denied.new.is_empty());
        let json = serde_json::to_string(&events).unwrap();
        assert!(!json.contains(&fake_secret()), "{json}");
        // The command is the Running detail and appears nowhere else (AC-103).
        let details: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Activity { detail, .. } => detail.as_ref().map(|d| d.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(details, ["echo ok"]);
        assert_eq!(json.matches("echo ok").count(), 1, "{json}");
        assert!(!json.contains("Synthetic command"), "bash input forwarded");
        assert!(!json.contains("api-secret"), "tool result forwarded");
        assert_eq!(ing.stats().unknown_type, 1);
    }

    #[test]
    fn fixture_activity_is_attributed_by_line_agent_id() {
        let events = Ingest::new().feed(&fixture());
        let names: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Activity { agent, .. } => Some(agent.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names.iter().filter(|n| **n == "main").count(), 5);
        // The spawn result links the id, so every sidechain line is the developer.
        assert_eq!(names.iter().filter(|n| **n == "developer").count(), 15);
        assert_eq!(names.len(), 20);
    }

    #[test]
    fn a_name_from_meta_applies_to_later_lines() {
        let mut ing = Ingest::new();
        assert!(ing.extractor_mut().name_agent("a1", "architect"));
        let line =
            b"{\"type\":\"user\",\"agentId\":\"a1\",\"timestamp\":\"2026-01-01T10:00:00Z\"}\n";
        match &ing.feed(line)[..] {
            [Event::Activity { agent, .. }] => assert_eq!(agent, "architect"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_partial_line_waits_for_its_newline() {
        let data = fixture();
        let all = Ingest::new().feed(&data);
        let marker = b"Developer finished.";
        let cut = data
            .windows(marker.len())
            .position(|w| w == marker)
            .unwrap();
        let mut ing = Ingest::new();
        let early = ing.feed(&data[..cut]);
        let rest = ing.feed(&data[cut..]);
        assert_eq!(early.len() + 1, all.len());
        assert_eq!(rest.len(), 1);
        assert_eq!([early, rest].concat(), all);
    }

    #[test]
    fn an_over_long_line_is_counted_and_the_next_line_still_parses() {
        let mut ing = Ingest::new();
        let mut data = vec![b'x'; lines::MAX_LINE_BYTES + 1];
        data.push(b'\n');
        data.extend_from_slice(b"{\"type\":\"user\",\"timestamp\":\"2026-01-01T10:00:00Z\"}\n");
        assert_eq!(ing.feed(&data).len(), 1);
        assert_eq!(ing.stats().oversize_lines, 1);
    }

    const USER_LINE: &[u8] =
        b"{\"type\":\"user\",\"agentId\":\"a1\",\"timestamp\":\"2026-01-01T10:00:00Z\"}\n";

    #[test]
    fn each_file_keeps_its_own_partial_line() {
        let mut ing = Ingest::new();
        let (head, tail) = USER_LINE.split_at(20);
        assert!(ing.feed_file(1, head).is_empty());
        // A whole line from another file must not complete or corrupt file 1's tail.
        assert_eq!(ing.feed_file(2, USER_LINE).len(), 1);
        assert_eq!(ing.feed_file(1, tail).len(), 1);
    }

    #[test]
    fn a_name_learned_in_one_file_applies_to_lines_in_another() {
        let mut ing = Ingest::new();
        assert!(ing.extractor_mut().name_agent("a1", "architect"));
        match &ing.feed_file(7, USER_LINE)[..] {
            [Event::Activity { agent, .. }] => assert_eq!(agent, "architect"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_fallback_edit_id_names_its_file() {
        let line = b"{\"type\":\"assistant\",\"timestamp\":\"2026-01-01T10:00:00Z\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Write\",\"input\":{\"file_path\":\"/p/a\",\"content\":\"c\"}}]}}\n";
        let mut ing = Ingest::new();
        let ids: Vec<String> = [1u32, 2]
            .iter()
            .flat_map(|f| ing.feed_file(*f, line))
            .filter_map(|e| match e {
                Event::Edit(x) => Some(x.id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["f1l1", "f2l2"]);
    }

    #[test]
    fn reset_file_drops_a_partial_line_and_keeps_the_count() {
        let mut ing = Ingest::new();
        ing.feed_file(1, &vec![b'x'; lines::MAX_LINE_BYTES + 1]);
        ing.feed_file(1, b"half a line");
        ing.reset_file(1);
        assert_eq!(ing.feed_file(1, USER_LINE).len(), 1);
        assert_eq!(ing.stats().oversize_lines, 1);
    }

    #[test]
    fn the_number_of_followed_files_is_bounded() {
        let mut ing = Ingest::new();
        for f in 0..(MAX_FILES as u32 + 10) {
            ing.feed_file(f, b"partial");
        }
        assert_eq!(ing.files_followed(), MAX_FILES);
        assert!(ing.feed_file(u32::MAX, USER_LINE).is_empty());
    }

    proptest! {
        #[test]
        fn any_chunking_gives_the_same_events(
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..16),
            junk in prop::collection::vec(any::<u8>(), 0..200),
        ) {
            let mut data = fixture();
            data.extend_from_slice(&junk);
            data.push(b'\n');
            let expected_ing = { let mut i = Ingest::new(); let e = i.feed(&data); (e, i.stats()) };
            // An Index scales to the whole input, so cuts reach the tail of the fixture.
            let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.index(data.len() + 1)).collect();
            cuts.sort_unstable();
            let mut ing = Ingest::new();
            let mut got = Vec::new();
            let mut at = 0;
            for c in cuts.into_iter().chain([data.len()]) {
                got.extend(ing.feed(&data[at..c]));
                at = c;
            }
            prop_assert_eq!(got, expected_ing.0);
            prop_assert_eq!(ing.stats(), expected_ing.1);
        }

        #[test]
        fn interleaved_files_give_the_events_of_each_file_alone(
            counts in (1usize..6, 1usize..6),
            cuts in prop::collection::vec((any::<bool>(), 1usize..40), 0..30),
        ) {
            let a = USER_LINE.repeat(counts.0);
            let b = USER_LINE.repeat(counts.1);
            let mut ing = Ingest::new();
            let mut got = 0;
            let (mut ai, mut bi) = (0, 0);
            for (to_a, n) in cuts {
                let (src, at, key) = if to_a { (&a, &mut ai, 1) } else { (&b, &mut bi, 2) };
                let end = (*at + n).min(src.len());
                got += ing.feed_file(key, &src[*at..end]).len();
                *at = end;
            }
            got += ing.feed_file(1, &a[ai..]).len() + ing.feed_file(2, &b[bi..]).len();
            prop_assert_eq!(got, counts.0 + counts.1);
        }

        #[test]
        fn arbitrary_bytes_never_panic(
            chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..300), 0..10),
        ) {
            let mut ing = Ingest::new();
            for c in &chunks {
                let _ = ing.feed(c);
            }
        }
    }
}
