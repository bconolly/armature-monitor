//! Transcript ingest: bytes to lines to events. Pure, no IO.

pub mod extract;
pub mod lines;

use crate::Event;
use extract::{Extractor, Stats};
use lines::LineBuffer;

/// Byte stream in, events out. Splitting the stream into any chunks gives the
/// same events as one feed.
#[derive(Debug, Default)]
pub struct Ingest {
    lines: LineBuffer,
    extractor: Extractor,
}

impl Ingest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn extractor_mut(&mut self) -> &mut Extractor {
        &mut self.extractor
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let Self { lines, extractor } = self;
        lines
            .feed(bytes)
            .iter()
            .flat_map(|l| extractor.line(l))
            .collect()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            oversize_lines: self.lines.skipped(),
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
        assert!(!json.contains("echo ok"), "bash input forwarded");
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

    proptest! {
        #[test]
        fn any_chunking_gives_the_same_events(
            cuts in prop::collection::vec(0usize..8000, 0..16),
            junk in prop::collection::vec(any::<u8>(), 0..200),
        ) {
            let mut data = fixture();
            data.extend_from_slice(&junk);
            data.push(b'\n');
            let expected_ing = { let mut i = Ingest::new(); let e = i.feed(&data); (e, i.stats()) };
            let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(data.len())).collect();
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
