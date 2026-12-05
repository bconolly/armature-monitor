//! Session discovery under `<claude_home>/projects/<slug>/`, per the T5 spike.
//!
//! Everything read here is a regular file or a real directory: a symlink is
//! skipped, so a link planted in the session directory cannot lead the monitor
//! to another file. Scans are capped, so a crowded directory cannot stall them.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use monitor_core::ingest::{FileKey, MAX_FILES};

use crate::adapters::fs_open::read_capped;
use crate::adapters::tail::{FileTail, Follower};
use crate::ports::{SessionFiles, SessionLocator, SubagentFiles};

/// Directory entries looked at per scan; a larger directory is read in part.
const MAX_ENTRIES: usize = 4096;
/// Subagent files followed; one key is kept for the main transcript.
pub const MAX_SUBAGENTS: usize = MAX_FILES - 1;
/// A meta file larger than this is not read.
const MAX_META_BYTES: u64 = 16 * 1024;
const MAX_STEM: usize = 64;

/// How Claude Code names a project directory: every character outside
/// `[A-Za-z0-9]` becomes `-`, one for one. Total: any path gives a string.
pub fn slug(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn stem_ok(s: &str) -> bool {
    (1..=MAX_STEM).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Regular files directly in `dir`, as (name, mtime), at most [`MAX_ENTRIES`] looked at.
fn regular_files(dir: &Path) -> Vec<(String, std::time::SystemTime)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = fs::symlink_metadata(e.path()).ok()?;
            let name = e.file_name().into_string().ok()?;
            m.is_file()
                .then(|| (name, m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect()
}

pub struct FsLocator;

impl SessionLocator for FsLocator {
    fn newest(&self, project: &Path, claude_home: &Path) -> Option<SessionFiles> {
        let dir = claude_home.join("projects").join(slug(project));
        if !is_real_dir(&dir) {
            return None;
        }
        let (stem, _) = regular_files(&dir)
            .into_iter()
            .filter_map(|(n, t)| Some((n.strip_suffix(".jsonl")?.to_string(), t)))
            .filter(|(s, _)| stem_ok(s))
            // Newest first; on a tie the greater name wins.
            .max_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)))?;
        let sub = dir.join(&stem).join("subagents");
        let mut subagents: Vec<SubagentFiles> =
            if is_real_dir(&dir.join(&stem)) && is_real_dir(&sub) {
                regular_files(&sub)
                    .into_iter()
                    .filter_map(|(n, _)| {
                        let id = n.strip_prefix("agent-")?.strip_suffix(".jsonl")?;
                        stem_ok(id).then(|| SubagentFiles {
                            agent_id: id.to_string(),
                            transcript: sub.join(&n),
                            meta: sub.join(format!("agent-{id}.meta.json")),
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
        subagents.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        subagents.truncate(MAX_SUBAGENTS);
        Some(SessionFiles {
            main: dir.join(format!("{stem}.jsonl")),
            subagents,
        })
    }
}

const MAX_ROLE: usize = 64;

/// Keeps only `[A-Za-z0-9._-]`, at most [`MAX_ROLE`] characters; `None` when
/// nothing is left. Spaces, markup and bidi controls are dropped.
fn role_name(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(MAX_ROLE)
        .collect();
    (!kept.is_empty()).then_some(kept)
}

/// The `agentType` of a meta file, reduced to a role name. Nothing else is
/// read, so the description and the spawn prompt never leave the file.
pub fn read_agent_type(meta: &Path) -> Option<String> {
    let buf = read_capped(meta, MAX_META_BYTES)?;
    let v: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    role_name(v.get("agentType")?.as_str()?)
}

/// Adds each session file to the follower once, and names subagents from their
/// meta files as those appear.
#[derive(Default)]
pub struct Discovery {
    added: HashSet<PathBuf>,
    named: HashSet<String>,
    next_key: FileKey,
}

impl Discovery {
    pub fn sync(&mut self, files: &SessionFiles, follower: &mut Follower) {
        self.add(&files.main, follower);
        for s in &files.subagents {
            self.add(&s.transcript, follower);
            if !self.named.contains(&s.agent_id) {
                if let Some(t) = read_agent_type(&s.meta) {
                    if follower
                        .ingest_mut()
                        .extractor_mut()
                        .name_agent(&s.agent_id, &t)
                    {
                        self.named.insert(s.agent_id.clone());
                    }
                }
            }
        }
    }

    fn add(&mut self, path: &Path, follower: &mut Follower) {
        if self.added.contains(path) {
            return;
        }
        let key = self.next_key;
        if follower.add(key, Box::new(FileTail::new(path.to_path_buf()))) {
            self.next_key += 1;
            self.added.insert(path.to_path_buf());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::fs_open::testing::{
        a_swap_never_blocks_or_follows, only_a_regular_file_is_read,
    };
    use proptest::prelude::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn write(p: &Path, body: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn touch(p: &Path, secs: u64) {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    /// A claude home holding one project directory for `/work/app`.
    fn home() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("projects").join(slug(Path::new("/work/app")));
        fs::create_dir_all(&dir).unwrap();
        (t, dir)
    }

    fn newest(t: &tempfile::TempDir) -> Option<SessionFiles> {
        FsLocator.newest(Path::new("/work/app"), t.path())
    }

    #[test]
    fn slug_follows_the_observed_rule() {
        assert_eq!(
            slug(Path::new("/Users/jo.bloggs/My Docs/app")),
            "-Users-jo-bloggs-My-Docs-app"
        );
        assert_eq!(slug(Path::new("")), "");
        assert_eq!(slug(Path::new("/é")), "--");
    }

    proptest! {
        #[test]
        fn slug_is_total_and_keeps_one_char_per_char(s in any::<String>()) {
            let out = slug(Path::new(&s));
            prop_assert_eq!(out.chars().count(), s.chars().count());
            prop_assert!(out.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        }
    }

    #[cfg(unix)]
    #[test]
    fn slug_never_panics_on_a_path_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let p = Path::new(std::ffi::OsStr::from_bytes(b"/a\xff\xfeb"));
        assert_eq!(slug(p), "-a--b");
    }

    #[test]
    fn a_missing_project_directory_is_none() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(newest(&t), None);
    }

    #[test]
    fn the_newest_transcript_wins_and_a_tie_goes_to_the_greater_name() {
        let (t, d) = home();
        write(&d.join("aaa.jsonl"), "");
        write(&d.join("bbb.jsonl"), "");
        write(&d.join("ccc.jsonl"), "");
        touch(&d.join("aaa.jsonl"), 500);
        touch(&d.join("bbb.jsonl"), 100);
        touch(&d.join("ccc.jsonl"), 500);
        assert_eq!(newest(&t).unwrap().main, d.join("ccc.jsonl"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_odd_names_are_not_sessions() {
        let (t, d) = home();
        write(&d.join("real.jsonl"), "");
        touch(&d.join("real.jsonl"), 1);
        write(&t.path().join("elsewhere.jsonl"), "");
        std::os::unix::fs::symlink(t.path().join("elsewhere.jsonl"), d.join("link.jsonl")).unwrap();
        write(&d.join("bad name.jsonl"), "");
        write(&d.join("notes.txt"), "");
        assert_eq!(newest(&t).unwrap().main, d.join("real.jsonl"));
    }

    #[test]
    fn subagent_files_are_listed_with_their_meta_path() {
        let (t, d) = home();
        write(&d.join("s1.jsonl"), "");
        let sub = d.join("s1").join("subagents");
        write(&sub.join("agent-a1.jsonl"), "");
        write(&sub.join("agent-a1.meta.json"), "{}");
        write(&sub.join("agent-bad id.jsonl"), "");
        write(&sub.join("other.jsonl"), "");
        let got = newest(&t).unwrap().subagents;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].agent_id, "a1");
        assert_eq!(got[0].meta, sub.join("agent-a1.meta.json"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_subagents_directory_is_not_followed() {
        let (t, d) = home();
        write(&d.join("s1.jsonl"), "");
        write(&t.path().join("out/agent-a1.jsonl"), "");
        fs::create_dir_all(d.join("s1")).unwrap();
        std::os::unix::fs::symlink(t.path().join("out"), d.join("s1").join("subagents")).unwrap();
        assert!(newest(&t).unwrap().subagents.is_empty());
    }

    /// The trust line: the owner's own configuration is followed, the session
    /// directory below it is not.
    #[cfg(unix)]
    #[test]
    fn a_linked_projects_directory_is_followed_and_a_linked_slug_directory_is_not() {
        let (real, d) = home();
        write(&d.join("s1.jsonl"), "");
        let t = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(real.path().join("projects"), t.path().join("projects"))
            .unwrap();
        assert!(newest(&t).is_some());
        let other = tempfile::tempdir().unwrap();
        fs::create_dir_all(other.path().join("projects")).unwrap();
        let name = d.file_name().unwrap();
        std::os::unix::fs::symlink(&d, other.path().join("projects").join(name)).unwrap();
        assert_eq!(newest(&other), None);
    }

    #[test]
    fn the_subagent_list_is_capped() {
        let (t, d) = home();
        write(&d.join("s1.jsonl"), "");
        for i in 0..MAX_SUBAGENTS + 20 {
            write(
                &d.join("s1/subagents").join(format!("agent-a{i}.jsonl")),
                "",
            );
        }
        assert_eq!(newest(&t).unwrap().subagents.len(), MAX_SUBAGENTS);
    }

    #[test]
    fn a_hostile_agent_type_is_reduced_to_a_role_name() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("m.json");
        let read = |v: &str| {
            let body = serde_json::json!({ "agentType": v }).to_string();
            write(&p, &body);
            read_agent_type(&p)
        };
        assert_eq!(read("dev\u{202e}eloper ").as_deref(), Some("developer"));
        assert_eq!(read("dev\u{202e}eloper <b>").as_deref(), Some("developerb"));
        assert_eq!(read("code-reviewer").as_deref(), Some("code-reviewer"));
        assert_eq!(read("\u{202e} <>").as_deref(), None);
        assert_eq!(read(&"a".repeat(500)).map(|s| s.len()), Some(MAX_ROLE));
    }

    #[test]
    fn only_agent_type_is_read_from_a_meta_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("m.json");
        write(
            &p,
            r#"{"agentType":"developer","description":"secret words","prompt":"p"}"#,
        );
        assert_eq!(read_agent_type(&p).as_deref(), Some("developer"));
        write(&p, r#"{"agentType":7}"#);
        assert_eq!(read_agent_type(&p), None);
        write(&p, "not json");
        assert_eq!(read_agent_type(&p), None);
        write(
            &p,
            &format!(
                r#"{{"agentType":"developer","pad":"{}"}}"#,
                "x".repeat(20_000)
            ),
        );
        assert_eq!(read_agent_type(&p), None, "oversize meta is not read");
    }

    #[test]
    fn sync_adds_each_file_once_and_names_the_subagent_when_its_meta_appears() {
        let (t, d) = home();
        write(&d.join("s1.jsonl"), "");
        let sub = d.join("s1/subagents");
        let line = r#"{"type":"assistant","timestamp":"2026-01-01T10:00:00.000Z","agentId":"a1","message":{"content":[{"type":"text","text":"hi"}]}}"#;
        write(&sub.join("agent-a1.jsonl"), &format!("{line}\n"));
        let mut disc = Discovery::default();
        let mut f = Follower::new();
        let files = newest(&t).unwrap();
        disc.sync(&files, &mut f);
        disc.sync(&files, &mut f);
        assert_eq!(f.len(), 2);
        write(
            &sub.join("agent-a1.meta.json"),
            r#"{"agentType":"developer"}"#,
        );
        disc.sync(&files, &mut f);
        let events = format!("{:?}", f.poll().events);
        assert!(events.contains("developer"), "{events}");
    }

    #[test]
    fn only_a_regular_meta_file_is_read_even_while_it_is_swapped() {
        let body = r#"{"agentType":"good"}"#;
        for swap in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("m.json");
            let at = p.clone();
            let read = move || read_agent_type(&at).unwrap_or_default();
            if swap {
                a_swap_never_blocks_or_follows(&p, body, read);
            } else {
                only_a_regular_file_is_read(&p, body, read);
            }
        }
    }
}
