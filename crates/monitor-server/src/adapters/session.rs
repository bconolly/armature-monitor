//! Session discovery under `<claude_home>/projects/<slug>/`, per the T5 spike.
//! One session is followed until the process restarts, so two never mix on one page.
//!
//! Everything read here is a regular file or a real directory: a symlink is
//! skipped, so a link planted in the session directory cannot lead the monitor
//! to another file. Scans are capped, so a crowded directory cannot stall them.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use monitor_core::ingest::{FileKey, MAX_FILES};
use monitor_core::plugin::SessionId;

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

/// The paths a session of this project may be filed under: the resolved one, then the one the
/// owner gave when that differs, as it does for a start through a link.
pub fn project_paths(given: &Path, canonical: &Path) -> Vec<PathBuf> {
    let mut out = vec![canonical.to_path_buf()];
    if let Ok(absolute) = std::path::absolute(given) {
        // Rebuilt from components so a trailing separator cannot change the slug.
        let tidy: PathBuf = absolute.components().collect();
        // `..` after a link cannot be resolved by name, so such a path is not guessed at.
        if tidy != canonical && !tidy.components().any(|c| c == Component::ParentDir) {
            out.push(tidy);
        }
    }
    out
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
fn regular_files(dir: &Path) -> Vec<(String, SystemTime)> {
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

/// The newest transcript filed under `project`, as (mtime, stem, directory).
fn newest_in(claude_home: &Path, project: &Path) -> Option<(SystemTime, String, PathBuf)> {
    let name = slug(project);
    // An empty name would make `projects` itself the session directory.
    if name.is_empty() {
        return None;
    }
    let dir = claude_home.join("projects").join(name);
    if !is_real_dir(&dir) {
        return None;
    }
    let (stem, time) = regular_files(&dir)
        .into_iter()
        .filter_map(|(n, t)| Some((n.strip_suffix(".jsonl")?.to_string(), t)))
        .filter(|(s, _)| stem_ok(s))
        // Newest first; on a tie the greater name wins.
        .max_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)))?;
    Some((time, stem, dir))
}

/// The pinned transcript's (mtime, directory) when it is a regular file filed under `project`.
/// The path is built from the slug and the validated id only, never from a listing or from the
/// hook's `transcript_path`, so it cannot leave the slug directory.
fn pinned_in(claude_home: &Path, project: &Path, pin: &SessionId) -> Option<(SystemTime, PathBuf)> {
    let name = slug(project);
    if name.is_empty() {
        return None;
    }
    let dir = claude_home.join("projects").join(name);
    if !is_real_dir(&dir) {
        return None;
    }
    let meta = fs::symlink_metadata(dir.join(format!("{}.jsonl", pin.as_str()))).ok()?;
    meta.is_file()
        .then(|| (meta.modified().unwrap_or(std::time::UNIX_EPOCH), dir))
}

fn session_files(dir: &Path, stem: &str) -> SessionFiles {
    let sub = dir.join(stem).join("subagents");
    let mut subagents: Vec<SubagentFiles> = if is_real_dir(&dir.join(stem)) && is_real_dir(&sub) {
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
    SessionFiles {
        main: dir.join(format!("{stem}.jsonl")),
        subagents,
    }
}

pub struct FsLocator;

impl SessionLocator for FsLocator {
    fn newest(&self, projects: &[PathBuf], claude_home: &Path) -> Option<SessionFiles> {
        let (_, stem, dir) = projects
            .iter()
            .filter_map(|p| newest_in(claude_home, p))
            .max()?;
        Some(session_files(&dir, &stem))
    }

    fn pinned(
        &self,
        projects: &[PathBuf],
        claude_home: &Path,
        pin: &SessionId,
    ) -> Option<SessionFiles> {
        projects
            .iter()
            .filter_map(|p| pinned_in(claude_home, p, pin))
            .max()
            .map(|(_, dir)| session_files(&dir, pin.as_str()))
    }

    fn files(&self, main: &Path) -> Option<SessionFiles> {
        let dir = main.parent().filter(|d| is_real_dir(d))?;
        Some(session_files(dir, main.file_stem()?.to_str()?))
    }
}

/// Logged when the followed session is no longer the newest. It names no path.
const NEWER_SESSION_HINT: &str = "armature-monitor: another session of this project is now the \
newest; still following the first one found. To follow the newest, restart armature-monitor.";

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

/// Adds each file of one session to the follower once, and names subagents from their
/// meta files as those appear.
#[derive(Default)]
pub struct Discovery {
    /// The session a managed monitor was started for; `None` follows the newest.
    pin: Option<SessionId>,
    /// Main transcript of the first session seen; no other session is ever added.
    followed: Option<PathBuf>,
    hinted: bool,
    added: HashSet<PathBuf>,
    named: HashSet<String>,
    next_key: FileKey,
}

impl Discovery {
    /// Discovery that follows only the session `pin`, waiting while its file is absent.
    pub fn pinned(pin: SessionId) -> Self {
        Self {
            pin: Some(pin),
            ..Self::default()
        }
    }

    /// Looks for the followed session's files, or for a session to follow. Returns a hint,
    /// once, when another session has become the newest.
    pub fn scan(
        &mut self,
        locator: &impl SessionLocator,
        projects: &[PathBuf],
        claude_home: &Path,
        follower: &mut Follower,
    ) -> Option<&'static str> {
        let newest = match &self.pin {
            Some(pin) => locator.pinned(projects, claude_home, pin),
            None => locator.newest(projects, claude_home),
        };
        let Some(main) = self.followed.clone() else {
            if let Some(files) = newest {
                self.sync(&files, follower);
            }
            return None;
        };
        if let Some(files) = locator.files(&main) {
            self.sync(&files, follower);
        }
        let other = newest.is_some_and(|f| f.main != main);
        (other && !std::mem::replace(&mut self.hinted, true)).then_some(NEWER_SESSION_HINT)
    }

    pub fn sync(&mut self, files: &SessionFiles, follower: &mut Follower) {
        if *self.followed.get_or_insert_with(|| files.main.clone()) != files.main {
            return;
        }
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
        FsLocator.newest(&[PathBuf::from("/work/app")], t.path())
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

    /// Session `n` as a scan would report it, holding the given subagents.
    fn listed(n: u8, subs: &std::collections::BTreeSet<u8>) -> SessionFiles {
        let dir = PathBuf::from(format!("/nowhere/s{n}"));
        SessionFiles {
            main: dir.with_extension("jsonl"),
            subagents: subs
                .iter()
                .map(|i| SubagentFiles {
                    agent_id: format!("a{n}{i}"),
                    transcript: dir.join(format!("agent-a{i}.jsonl")),
                    meta: dir.join(format!("agent-a{i}.meta.json")),
                })
                .collect(),
        }
    }

    proptest! {
        #[test]
        fn files_from_a_second_session_are_never_added(
            scans in prop::collection::vec(
                (0u8..3, prop::collection::btree_set(0u8..6, 0..4)),
                1..12,
            ),
        ) {
            let (mut disc, mut f) = (Discovery::default(), Follower::new());
            for (n, subs) in &scans {
                disc.sync(&listed(*n, subs), &mut f);
            }
            let expected: HashSet<PathBuf> = scans
                .iter()
                .filter(|(n, _)| *n == scans[0].0)
                .flat_map(|(n, subs)| {
                    let files = listed(*n, subs);
                    files.subagents.into_iter().map(|s| s.transcript).chain([files.main])
                })
                .collect();
            prop_assert_eq!(f.len(), expected.len());
            prop_assert_eq!(&disc.added, &expected);
        }
    }

    #[test]
    fn the_followed_session_gains_its_new_subagents_while_a_newer_session_is_ignored() {
        let (t, d) = home();
        write(&d.join("old.jsonl"), "");
        touch(&d.join("old.jsonl"), 1);
        let projects = [PathBuf::from("/work/app")];
        let (mut disc, mut f) = (Discovery::default(), Follower::new());
        let mut scan = |f: &mut Follower| disc.scan(&FsLocator, &projects, t.path(), f);
        assert_eq!(scan(&mut f), None);
        write(&d.join("new.jsonl"), "");
        write(&d.join("new/subagents/agent-b1.jsonl"), "");
        write(&d.join("old/subagents/agent-a1.jsonl"), "");
        assert_eq!(scan(&mut f), Some(NEWER_SESSION_HINT));
        assert_eq!(scan(&mut f), None, "said once");
        assert_eq!(f.len(), 2, "old.jsonl and its subagent only");
    }

    #[test]
    fn a_scan_with_no_session_yet_follows_the_first_one_that_appears() {
        let (t, d) = home();
        let projects = [PathBuf::from("/work/app")];
        let (mut disc, mut f) = (Discovery::default(), Follower::new());
        assert_eq!(disc.scan(&FsLocator, &projects, t.path(), &mut f), None);
        assert_eq!(f.len(), 0);
        write(&d.join("s1.jsonl"), "");
        assert_eq!(disc.scan(&FsLocator, &projects, t.path(), &mut f), None);
        assert_eq!(f.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_session_directory_swapped_for_a_link_is_not_listed_again() {
        let (t, d) = home();
        write(&d.join("s1.jsonl"), "");
        assert!(FsLocator.files(&d.join("s1.jsonl")).is_some());
        let moved = t.path().join("moved");
        fs::rename(&d, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &d).unwrap();
        assert_eq!(FsLocator.files(&d.join("s1.jsonl")), None);
    }

    #[test]
    fn the_newest_session_is_taken_across_both_paths_of_a_project() {
        let (t, d) = home();
        let raw = t.path().join("projects").join(slug(Path::new("/link/app")));
        write(&d.join("canon.jsonl"), "");
        write(&raw.join("raw.jsonl"), "");
        let projects = [PathBuf::from("/work/app"), PathBuf::from("/link/app")];
        let main = || FsLocator.newest(&projects, t.path()).unwrap().main;
        touch(&d.join("canon.jsonl"), 1);
        touch(&raw.join("raw.jsonl"), 2);
        assert_eq!(main(), raw.join("raw.jsonl"));
        touch(&d.join("canon.jsonl"), 3);
        assert_eq!(main(), d.join("canon.jsonl"));
    }

    #[test]
    fn the_given_path_is_tried_only_when_it_names_a_different_directory_plainly() {
        let canon = Path::new("/real/app");
        let paths = |given: &str| project_paths(Path::new(given), canon);
        assert_eq!(paths("/real/app/"), [canon]);
        assert_eq!(paths("/link/./app/"), [canon, Path::new("/link/app")]);
        assert_eq!(paths("/link/x/../app"), [canon]);
        assert_eq!(paths(""), [canon]);
        let relative = paths("some-link");
        assert_eq!(
            relative[1],
            std::env::current_dir().unwrap().join("some-link")
        );
    }

    #[test]
    fn an_empty_slug_never_lists_the_projects_directory_itself() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("projects/stray.jsonl"), "");
        assert_eq!(FsLocator.newest(&[PathBuf::new()], t.path()), None);
    }

    proptest! {
        #[test]
        fn lookup_by_any_given_and_canonical_path_is_total_and_stays_in_its_slug_directory(
            given in any::<String>(),
            canonical in any::<String>(),
        ) {
            let (t, d) = home();
            write(&d.join("s1.jsonl"), "");
            let projects = project_paths(Path::new(&given), Path::new(&canonical));
            prop_assert!((1..=2).contains(&projects.len()));
            if let Some(files) = FsLocator.newest(&projects, t.path()) {
                let dir = files.main.parent().unwrap();
                let root = t.path().join("projects");
                prop_assert_eq!(dir.parent(), Some(root.as_path()));
                prop_assert!(projects.iter().any(|p| dir.file_name()
                    == Some(std::ffi::OsStr::new(&slug(p)))));
            }
            let _ = FsLocator.files(Path::new(&given));
        }
    }

    fn pin(s: &str) -> SessionId {
        SessionId::parse(s).unwrap()
    }

    fn pinned(t: &tempfile::TempDir, id: &str) -> Option<SessionFiles> {
        FsLocator.pinned(&[PathBuf::from("/work/app")], t.path(), &pin(id))
    }

    #[test]
    fn a_pinned_lookup_returns_the_pinned_file_even_when_an_unpinned_one_is_newer() {
        let (t, d) = home();
        write(&d.join("mine.jsonl"), "");
        write(&d.join("other.jsonl"), "");
        write(&d.join("mine/subagents/agent-a1.jsonl"), "");
        touch(&d.join("mine.jsonl"), 1);
        touch(&d.join("other.jsonl"), 900);
        let got = pinned(&t, "mine").unwrap();
        assert_eq!(got.main, d.join("mine.jsonl"));
        assert_eq!(got.subagents.len(), 1);
        assert_eq!(newest(&t).unwrap().main, d.join("other.jsonl"));
    }

    #[test]
    fn a_pinned_lookup_waits_while_the_file_is_absent_and_then_finds_it() {
        let (t, d) = home();
        write(&d.join("older.jsonl"), "");
        assert_eq!(pinned(&t, "fresh"), None);
        write(&d.join("fresh.jsonl"), "");
        assert_eq!(pinned(&t, "fresh").unwrap().main, d.join("fresh.jsonl"));
    }

    #[cfg(unix)]
    #[test]
    fn a_pinned_file_that_is_a_link_or_a_directory_is_not_a_session() {
        let (t, d) = home();
        write(&t.path().join("outside.jsonl"), "");
        std::os::unix::fs::symlink(t.path().join("outside.jsonl"), d.join("lnk.jsonl")).unwrap();
        fs::create_dir_all(d.join("dir.jsonl")).unwrap();
        assert_eq!(pinned(&t, "lnk"), None);
        assert_eq!(pinned(&t, "dir"), None);
    }

    #[test]
    fn a_pinned_scan_follows_only_the_pinned_session_and_never_hints() {
        let (t, d) = home();
        write(&d.join("old.jsonl"), "");
        write(&d.join("old/subagents/agent-o1.jsonl"), "");
        let projects = [PathBuf::from("/work/app")];
        let (mut disc, mut f) = (Discovery::pinned(pin("new")), Follower::new());
        let mut scan = |f: &mut Follower| disc.scan(&FsLocator, &projects, t.path(), f);
        assert_eq!(scan(&mut f), None);
        assert_eq!(
            f.len(),
            0,
            "the older session is not followed while waiting"
        );
        write(&d.join("new.jsonl"), "");
        assert_eq!(scan(&mut f), None);
        assert_eq!(f.len(), 1);
        write(&d.join("newer.jsonl"), "");
        assert_eq!(scan(&mut f), None, "no restart hint under a pin");
        assert_eq!(f.len(), 1);
    }

    proptest! {
        #[test]
        fn pinned_discovery_returns_only_the_pinned_file_in_the_slug_directory(
            id in "[A-Za-z0-9-]{1,64}",
            present in any::<bool>(),
            pinned_secs in 0u64..2000,
            others in prop::collection::vec(("[A-Za-z0-9._ -]{1,70}", 0u64..2000, any::<bool>()), 0..10),
            lookalikes in prop::collection::vec(0usize..5, 0..6),
        ) {
            let (t, d) = home();
            let tails = [".jsonl.bak", ".json", "x.jsonl", ".jsonl ", ".jsonl.tmp"];
            for (name, secs, as_link) in &others {
                let path = d.join(format!("{name}.jsonl"));
                // A case-insensitive volume would make this file the pinned one.
                if name.eq_ignore_ascii_case(&id) { continue; }
                if *as_link {
                    #[cfg(unix)]
                    {
                        let _ = std::os::unix::fs::symlink(t.path().join("outside.jsonl"), &path);
                    }
                } else if fs::write(&path, "").is_ok() {
                    touch(&path, *secs);
                }
            }
            for i in &lookalikes {
                let _ = fs::write(d.join(format!("{id}{}", tails[*i])), "");
            }
            // A pinned id the other files are named after, to tell "prefix" from "equal".
            let _ = fs::write(d.join(format!("x{id}.jsonl")), "");
            if present {
                write(&d.join(format!("{id}.jsonl")), "");
                touch(&d.join(format!("{id}.jsonl")), pinned_secs);
            }
            let got = FsLocator.pinned(&[PathBuf::from("/work/app")], t.path(), &pin(&id));
            match got {
                Some(files) => {
                    prop_assert!(present);
                    prop_assert_eq!(files.main, d.join(format!("{id}.jsonl")));
                    for s in &files.subagents {
                        prop_assert!(s.transcript.starts_with(d.join(&id).join("subagents")));
                    }
                }
                None => prop_assert!(!present, "a present pinned file is found"),
            }
        }

        #[test]
        fn pinned_and_unpinned_lookup_by_any_paths_stay_in_their_slug_directory(
            given in any::<String>(),
            canonical in any::<String>(),
            id in "[A-Za-z0-9-]{1,64}",
        ) {
            let t = tempfile::tempdir().unwrap();
            let projects = project_paths(Path::new(&given), Path::new(&canonical));
            let root = t.path().join("projects");
            let mut planted = false;
            for p in &projects {
                let name = slug(p);
                if name.is_empty() { continue; }
                write(&root.join(&name).join("s1.jsonl"), "");
                write(&root.join(&name).join(format!("{id}.jsonl")), "");
                planted = true;
            }
            let found = [
                FsLocator.newest(&projects, t.path()),
                FsLocator.pinned(&projects, t.path(), &pin(&id)),
            ];
            for (i, got) in found.into_iter().enumerate() {
                prop_assert_eq!(got.is_some(), planted);
                if let Some(files) = got {
                    let dir = files.main.parent().unwrap();
                    prop_assert_eq!(dir.parent(), Some(root.as_path()));
                    prop_assert!(projects.iter().any(|p| dir.file_name()
                        == Some(std::ffi::OsStr::new(&slug(p)))));
                    if i == 1 {
                        prop_assert_eq!(files.main.file_name().unwrap().to_str().unwrap(), format!("{id}.jsonl"));
                    }
                }
            }
        }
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
