//! Transcript tailing: a file read forward from an offset, and the follower
//! that feeds every followed file through one ingest.
//!
//! Reads are capped at 1 MiB per poll, and a file longer than the replay cap is
//! entered at its last 8 MiB, cut forward to a line boundary.

use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use monitor_core::ingest::{FileKey, Ingest, MAX_FILES};
use monitor_core::{Event, TaskRow};

use crate::adapters::fs_open::open_regular;
use crate::app::state::StateHandle;
use crate::ports::{Chunk, TranscriptSource, MAX_POLL_BYTES};

/// Most of a file's history read when the server starts.
pub const REPLAY_CAP_BYTES: u64 = 8 * 1024 * 1024;

pub struct FileTail {
    path: PathBuf,
    replay_cap: u64,
    offset: u64,
    started: bool,
    /// Still inside the line the replay cut; bytes up to its `\n` are dropped.
    align: bool,
    id: u64,
}

impl FileTail {
    pub fn new(path: PathBuf) -> Self {
        Self::with_replay_cap(path, REPLAY_CAP_BYTES)
    }

    pub fn with_replay_cap(path: PathBuf, replay_cap: u64) -> Self {
        Self {
            path,
            replay_cap,
            offset: 0,
            started: false,
            align: false,
            id: 0,
        }
    }

    /// A regular file only: a symlink, directory or missing path reads as nothing.
    fn open(&self) -> io::Result<Option<(File, Metadata)>> {
        match open_regular(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            other => other,
        }
    }
}

#[cfg(unix)]
fn file_id(m: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(m)
}

#[cfg(not(unix))]
fn file_id(_: &fs::Metadata) -> u64 {
    0
}

impl TranscriptSource for FileTail {
    fn poll(&mut self) -> io::Result<Chunk> {
        let Some((mut file, meta)) = self.open()? else {
            return Ok(Chunk::default());
        };
        let (len, id) = (meta.len(), file_id(&meta));
        let rotated = self.started && (len < self.offset || id != self.id);
        if !self.started || rotated {
            let cut = len.saturating_sub(self.replay_cap);
            self.align = cut > 0;
            // Entering one byte early makes a cut that lands on a line start drop only the
            // `\n` before it, not the line.
            self.offset = cut.saturating_sub(1);
            self.started = true;
            self.id = id;
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let want = (len.saturating_sub(self.offset)).min(MAX_POLL_BYTES as u64);
        let mut bytes = Vec::new();
        file.take(want).read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        if self.align {
            match bytes.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    bytes.drain(..=i);
                    self.align = false;
                }
                None => bytes.clear(),
            }
        }
        Ok(Chunk { bytes, rotated })
    }
}

/// Polls every followed file in turn and feeds each one's bytes to the shared ingest.
#[derive(Default)]
pub struct Follower {
    sources: Vec<(FileKey, Box<dyn TranscriptSource>)>,
    ingest: Ingest,
}

pub struct Polled {
    pub events: Vec<Event>,
    /// Some file returned a full chunk, so there is probably more to read now.
    pub more: bool,
}

impl Follower {
    pub fn new() -> Self {
        Self::default()
    }

    /// False when the follower already holds [`MAX_FILES`] sources: each one can
    /// buffer a whole line, so the count bounds worst-case memory.
    pub fn add(&mut self, key: FileKey, source: Box<dyn TranscriptSource>) -> bool {
        if self.sources.len() >= MAX_FILES {
            return false;
        }
        self.sources.push((key, source));
        true
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn ingest_mut(&mut self) -> &mut Ingest {
        &mut self.ingest
    }

    /// A file that fails to read is skipped this round; the others go on.
    pub fn poll(&mut self) -> Polled {
        let mut out = Polled {
            events: Vec::new(),
            more: false,
        };
        for (key, source) in &mut self.sources {
            let Ok(chunk) = source.poll() else { continue };
            if chunk.rotated {
                self.ingest.reset_file(*key);
            }
            out.more |= chunk.bytes.len() >= MAX_POLL_BYTES;
            out.events.extend(self.ingest.feed_file(*key, &chunk.bytes));
        }
        out
    }
}

/// Follows the files until the state actor stops, sleeping `idle` when caught up.
/// Calls `hook` before every poll so the caller can add newly
/// found files and report a changed task table.
pub async fn run_with<H>(mut follower: Follower, state: StateHandle, idle: Duration, mut hook: H)
where
    H: FnMut(&mut Follower) -> Option<Vec<TaskRow>> + Send + 'static,
{
    loop {
        // File reads block, so they stay off the async workers.
        let Ok((back, hook_back, tasks, polled)) = tokio::task::spawn_blocking(move || {
            let tasks = hook(&mut follower);
            let polled = follower.poll();
            (follower, hook, tasks, polled)
        })
        .await
        else {
            return;
        };
        follower = back;
        hook = hook_back;
        if let Some(rows) = tasks {
            state.tasks(rows).await;
        }
        if !polled.events.is_empty() {
            state.observed(polled.events).await;
        }
        if !polled.more {
            tokio::time::sleep(idle).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::fs_open::testing::{
        a_swap_never_blocks_or_follows, only_a_regular_file_is_read,
    };
    use crate::ports::fake::MemSource;
    use monitor_core::Event;
    use proptest::prelude::*;
    use std::io::Write;

    fn append(path: &std::path::Path, bytes: &[u8]) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    fn poll(t: &mut FileTail) -> Chunk {
        t.poll().unwrap()
    }

    #[test]
    fn follower_add_is_capped_at_max_files() {
        let mut f = Follower::new();
        for k in 0..MAX_FILES as u32 {
            assert!(f.add(k, Box::new(MemSource::default())));
        }
        assert!(!f.add(MAX_FILES as u32, Box::new(MemSource::default())));
        assert_eq!(f.len(), MAX_FILES);
    }

    #[test]
    fn a_missing_file_is_an_empty_chunk_until_it_appears() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        let mut t = FileTail::new(p.clone());
        assert_eq!(poll(&mut t), Chunk::default());
        append(&p, b"a\n");
        assert_eq!(poll(&mut t).bytes, b"a\n");
    }

    #[test]
    fn polls_return_only_new_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        append(&p, b"one\n");
        let mut t = FileTail::new(p.clone());
        assert_eq!(poll(&mut t).bytes, b"one\n");
        assert!(poll(&mut t).bytes.is_empty());
        append(&p, b"two\n");
        assert_eq!(poll(&mut t).bytes, b"two\n");
    }

    #[test]
    fn one_poll_reads_at_most_one_mib() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        let line = format!("{}\n", "x".repeat(1023));
        append(&p, line.repeat(2560).as_bytes()); // 2.5 MiB
        let mut t = FileTail::new(p);
        let sizes: Vec<usize> = (0..4).map(|_| poll(&mut t).bytes.len()).collect();
        assert_eq!(sizes, [MAX_POLL_BYTES, MAX_POLL_BYTES, 512 * 1024, 0]);
    }

    #[test]
    fn a_long_file_starts_at_the_replay_cap_on_a_line_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        append(&p, b"aaaa\nbbbb\ncccc\n");
        let mut t = FileTail::with_replay_cap(p, 7);
        // The last 7 bytes start inside the second line, which is dropped.
        assert_eq!(poll(&mut t).bytes, b"cccc\n");
    }

    #[test]
    fn a_cut_exactly_on_a_line_start_keeps_that_line() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        append(&p, b"aaaa\nbbbb\ncccc\n");
        let mut t = FileTail::with_replay_cap(p, 10);
        assert_eq!(poll(&mut t).bytes, b"bbbb\ncccc\n");
    }

    proptest! {
        #[test]
        fn every_line_starting_at_or_after_the_cut_is_kept_and_nothing_before_it(
            lines in prop::collection::vec("[ab]{0,4}", 0..8),
            tail in "[ab]{0,3}",
            cap in 0u64..48,
        ) {
            let body: String = lines.iter().map(|l| format!("{l}\n")).chain([tail]).collect();
            let body = body.into_bytes();
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("s.jsonl");
            std::fs::write(&p, &body).unwrap();
            let cut = body.len().saturating_sub(cap as usize);
            let first_start = (cut..body.len()).find(|&i| i == 0 || body[i - 1] == b'\n');
            let expected = first_start.map_or(&[][..], |i| &body[i..]);
            let mut t = FileTail::with_replay_cap(p, cap);
            prop_assert_eq!(&poll(&mut t).bytes[..], expected);
            prop_assert!(poll(&mut t).bytes.is_empty());
        }
    }

    #[test]
    fn the_alignment_survives_a_chunk_with_no_newline() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        append(
            &p,
            format!("{}\nok\n", "x".repeat(MAX_POLL_BYTES + 10)).as_bytes(),
        );
        let mut t = FileTail::with_replay_cap(p, MAX_POLL_BYTES as u64 + 13);
        assert!(
            poll(&mut t).bytes.is_empty(),
            "the whole chunk is one cut line"
        );
        assert_eq!(poll(&mut t).bytes, b"ok\n");
    }

    #[test]
    fn truncation_is_reported_and_reads_from_the_new_start() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        append(&p, b"long old content\n");
        let mut t = FileTail::new(p.clone());
        poll(&mut t);
        std::fs::write(&p, b"new\n").unwrap();
        let c = poll(&mut t);
        assert!(c.rotated);
        assert_eq!(c.bytes, b"new\n");
        assert!(!poll(&mut t).rotated);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.jsonl");
        append(&real, b"secret\n");
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(poll(&mut FileTail::new(link)), Chunk::default());
    }

    const USER_LINE: &[u8] =
        b"{\"type\":\"user\",\"agentId\":\"a1\",\"timestamp\":\"2026-01-01T10:00:00Z\"}\n";

    #[test]
    fn the_follower_keeps_one_buffer_per_file_and_resets_on_rotation() {
        let (main, sub) = (MemSource::default(), MemSource::default());
        let mut f = Follower::new();
        f.add(0, Box::new(main.clone()));
        f.add(1, Box::new(sub.clone()));
        let (head, tail) = USER_LINE.split_at(30);
        sub.push(head);
        main.push(USER_LINE);
        assert_eq!(f.poll().events.len(), 1);
        sub.push(tail);
        assert_eq!(f.poll().events.len(), 1);
        sub.push(head);
        f.poll();
        sub.rotate(USER_LINE);
        let events = f.poll().events;
        assert_eq!(events.len(), 1, "the stale half line is gone");
        assert!(matches!(events[0], Event::Activity { .. }));
    }

    #[test]
    fn a_full_chunk_asks_for_another_poll_straight_away() {
        let src = MemSource::default();
        let mut f = Follower::new();
        f.add(0, Box::new(src.clone()));
        src.push(&vec![b'\n'; MAX_POLL_BYTES]);
        assert!(f.poll().more);
        assert!(!f.poll().more);
    }

    #[tokio::test]
    async fn run_feeds_the_state_actor() {
        let src = MemSource::default();
        let mut f = Follower::new();
        f.add(0, Box::new(src.clone()));
        let state = crate::app::state::spawn_state(30_000);
        tokio::spawn(run_with(
            f,
            state.clone(),
            std::time::Duration::from_millis(5),
            |_| None,
        ));
        src.push(USER_LINE);
        for _ in 0..200 {
            if state.subscribe().await.unwrap().seq == 1 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the line never reached the state");
    }

    // The hook finds session files and reads progress.md, so it must not hold a worker.
    #[tokio::test]
    async fn the_hook_runs_off_the_async_runtime() {
        let here = std::thread::current().id();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(run_with(
            Follower::new(),
            crate::app::state::spawn_state(30_000),
            std::time::Duration::from_millis(5),
            move |_| {
                let _ = tx.send(std::thread::current().id());
                None
            },
        ));
        let ran_on = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;
        assert_ne!(ran_on.unwrap().unwrap(), here);
    }

    #[test]
    fn only_a_regular_file_is_tailed_even_while_it_is_swapped() {
        for swap in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("s.jsonl");
            let at = p.clone();
            let read = move || {
                let got = FileTail::new(at.clone()).poll().unwrap_or_default();
                String::from_utf8_lossy(&got.bytes).into_owned()
            };
            if swap {
                a_swap_never_blocks_or_follows(&p, "good\n", read);
            } else {
                only_a_regular_file_is_read(&p, "good\n", read);
            }
        }
    }
}
