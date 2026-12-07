//! Filesystem plan store under the canonical `docs/plan/`.
//!
//! Every operation resolves the name against the allow-list, refuses links and
//! multiply-linked files, and writes by temp file and rename. The mutex only
//! serialises this process's writes; an agent's own edit can still land between
//! the re-read and the rename, a residual window of microseconds.
//!
//! A write holds the directory it checked open and looks again before creating
//! the temp file and before the rename. Without directory-relative calls, a
//! same-user process that swaps the directory between that last look and the
//! rename or removal still redirects it.

use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use monitor_core::gate::{BlobHash, Marker};

use crate::adapters::fs_open::{open_dir, open_regular};
use crate::ports::{
    is_allowed_doc_name, AuditLine, AuditLog, Doc, PlanStore, StoreError, DOC_NAMES,
};

/// Largest document read or written.
pub const MAX_DOC_BYTES: u64 = 2 * 1024 * 1024;
const MARKER_NAME: &str = "APPROVED";

/// The directory a write checked, held open so its inode cannot be reused by a
/// replacement while the write is in progress.
struct CheckedDir(File, Metadata);

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

pub struct FsPlanStore {
    /// Canonical `<project>/docs/plan`.
    dir: PathBuf,
    lock: Mutex<()>,
    audit: Arc<dyn AuditLog>,
    seq: AtomicU64,
    #[cfg(test)]
    hook: Mutex<Option<Hook>>,
}

/// Places in a write where a test can change the disk under the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Point {
    /// The current document is read and about to be replaced.
    AfterCompare,
    /// The temp file is written and about to be renamed over its target.
    BeforeRename,
}

#[cfg(test)]
type Hook = Box<dyn FnMut(Point) + Send>;

fn io(e: std::io::Error) -> StoreError {
    StoreError::Io(e.kind())
}

impl FsPlanStore {
    /// Fails with `Unsafe` unless `docs` and `docs/plan` are real directories
    /// and the canonical plan directory lies inside the canonical project.
    pub fn new(project: &Path, audit: Arc<dyn AuditLog>) -> Result<Self, StoreError> {
        let project = fs::canonicalize(project).map_err(io)?;
        let mut dir = project.clone();
        for part in ["docs", "plan"] {
            dir.push(part);
            let m = fs::symlink_metadata(&dir).map_err(io)?;
            if !m.is_dir() {
                return Err(StoreError::Unsafe);
            }
        }
        let dir = fs::canonicalize(&dir).map_err(io)?;
        if !dir.starts_with(&project) {
            return Err(StoreError::Unsafe);
        }
        let store = Self {
            dir,
            lock: Mutex::new(()),
            audit,
            seq: AtomicU64::new(0),
            #[cfg(test)]
            hook: Mutex::default(),
        };
        store.sweep();
        Ok(store)
    }

    /// Removes the temp files a crashed write left behind. Only a plain, singly
    /// linked file with one of this store's temp names goes; a failure leaves it
    /// for the next start. Another monitor writing this project at this moment
    /// would lose its temp file, and that write would fail without changing the
    /// document.
    fn sweep(&self) {
        let (Ok(pin), Ok(entries)) = (self.pin_dir(), fs::read_dir(&self.dir)) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_name().to_str().is_some_and(is_temp_name) {
                continue;
            }
            let path = self.dir.join(entry.file_name());
            let plain = fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.nlink() == 1);
            if plain && self.still_pinned(&pin).is_ok() {
                let _ = fs::remove_file(&path);
            }
        }
    }

    /// The directory must still resolve to itself: a swap for a link after
    /// start is refused.
    fn check_dir(&self) -> Result<(), StoreError> {
        match fs::canonicalize(&self.dir) {
            Ok(p) if p == self.dir => Ok(()),
            Ok(_) => Err(StoreError::Unsafe),
            Err(e) => Err(io(e)),
        }
    }

    fn pin_dir(&self) -> Result<CheckedDir, StoreError> {
        self.check_dir()?;
        let (handle, meta) = open_dir(&self.dir).map_err(io)?.ok_or(StoreError::Unsafe)?;
        Ok(CheckedDir(handle, meta))
    }

    /// The path still names the pinned directory, reached through no link.
    fn still_pinned(&self, pin: &CheckedDir) -> Result<(), StoreError> {
        self.check_dir()?;
        let now = fs::symlink_metadata(&self.dir).map_err(io)?;
        if !now.is_dir() || !same_file(&now, &pin.1) {
            return Err(StoreError::Unsafe);
        }
        Ok(())
    }

    #[cfg(test)]
    fn at(&self, point: Point) {
        if let Some(hook) = self.hook.lock().unwrap().as_mut() {
            hook(point);
        }
    }

    #[cfg(not(test))]
    fn at(&self, _: Point) {}

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reads a regular, singly linked file, judged on the open handle.
    fn read_file(&self, file: &str) -> Result<(Vec<u8>, Metadata), StoreError> {
        self.check_dir()?;
        let opened = open_regular(&self.dir.join(file)).map_err(missing_or_io)?;
        let (f, meta) = opened.ok_or(StoreError::Unsafe)?;
        check_file(&meta)?;
        let mut buf = Vec::new();
        f.take(MAX_DOC_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(io)?;
        if buf.len() as u64 > MAX_DOC_BYTES {
            return Err(StoreError::TooLarge);
        }
        Ok((buf, meta))
    }

    /// The document is a plain file within the cap, judged by `lstat` alone, so
    /// asking costs no read.
    fn exists(&self, name: &str) -> bool {
        self.check_dir().is_ok()
            && fs::symlink_metadata(self.dir.join(name)).is_ok_and(|m| check_file(&m).is_ok())
    }

    /// Temp file in the same directory, `sync_all`, rename, directory sync, all
    /// in the pinned directory. `keep` is the existing file's permission bits.
    fn replace(
        &self,
        pin: &CheckedDir,
        file: &str,
        bytes: &[u8],
        keep: Option<u32>,
    ) -> Result<(), StoreError> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(temp_name(file, std::process::id(), n));
        self.still_pinned(pin)?;
        // An existing file's temp copy stays owner-only until its content is in.
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if keep.is_some() { 0o600 } else { 0o644 })
            .open(&tmp)
            .map_err(io)?;
        let done = self.fill_and_rename(pin, &mut f, &tmp, file, bytes, keep);
        if done.is_err() {
            remove_if_ours(&tmp, &f);
            return done;
        }
        pin.0.sync_all().map_err(io)
    }

    fn fill_and_rename(
        &self,
        pin: &CheckedDir,
        f: &mut File,
        tmp: &Path,
        file: &str,
        bytes: &[u8],
        keep: Option<u32>,
    ) -> Result<(), StoreError> {
        f.write_all(bytes).map_err(io)?;
        // The open mode is masked by the umask, so the kept bits are set on the handle.
        if let Some(mode) = keep {
            f.set_permissions(Permissions::from_mode(mode))
                .map_err(io)?;
        }
        f.sync_all().map_err(io)?;
        self.at(Point::BeforeRename);
        self.still_pinned(pin)?;
        fs::rename(tmp, self.dir.join(file)).map_err(io)
    }
}

/// Removes the temp file only while its path still names the file this write
/// created, so a swapped directory loses nothing of its own.
fn remove_if_ours(tmp: &Path, f: &File) {
    let ours = matches!(
        (fs::symlink_metadata(tmp), f.metadata()),
        (Ok(at_path), Ok(held)) if same_file(&at_path, &held)
    );
    if ours {
        let _ = fs::remove_file(tmp);
    }
}

fn temp_name(file: &str, pid: u32, n: u64) -> String {
    format!(".{file}.{pid}.{n}.tmp")
}

/// Exactly the names `temp_name` gives for a file this store writes.
fn is_temp_name(name: &str) -> bool {
    let mut parts = name.rsplitn(4, '.');
    let (Some("tmp"), Some(n), Some(pid), Some(head)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Some(file), Ok(pid), Ok(n)) = (head.strip_prefix('.'), pid.parse(), n.parse()) else {
        return false;
    };
    // Rebuilding the name rejects signs and leading zeros, which `parse` allows.
    (DOC_NAMES.contains(&file) || file == MARKER_NAME)
        && pid != 0
        && temp_name(file, pid, n) == name
}

fn missing_or_io(e: std::io::Error) -> StoreError {
    if e.kind() == std::io::ErrorKind::NotFound {
        StoreError::Missing
    } else {
        io(e)
    }
}

fn check_file(m: &Metadata) -> Result<(), StoreError> {
    if !m.is_file() || m.nlink() != 1 {
        return Err(StoreError::Unsafe);
    }
    if m.len() > MAX_DOC_BYTES {
        return Err(StoreError::TooLarge);
    }
    Ok(())
}

impl PlanStore for FsPlanStore {
    fn present(&self) -> bool {
        self.exists("plan.md")
    }

    fn list(&self) -> Vec<&'static str> {
        DOC_NAMES.into_iter().filter(|n| self.exists(n)).collect()
    }

    fn read(&self, name: &str) -> Result<Doc, StoreError> {
        if !is_allowed_doc_name(name) {
            return Err(StoreError::NameNotAllowed);
        }
        let (bytes, _) = self.read_file(name)?;
        let hash = BlobHash::of_blob(&bytes);
        Ok(Doc { bytes, hash })
    }

    fn compare_and_write(
        &self,
        name: &str,
        bytes: &[u8],
        base: &BlobHash,
    ) -> Result<BlobHash, StoreError> {
        if !is_allowed_doc_name(name) {
            return Err(StoreError::NameNotAllowed);
        }
        if bytes.len() as u64 > MAX_DOC_BYTES {
            return Err(StoreError::TooLarge);
        }
        let _g = self.guard();
        // Pinned before the compare, so the write lands where the compare read.
        let pin = self.pin_dir()?;
        let (old, meta) = self.read_file(name)?;
        let current = BlobHash::of_blob(&old);
        if &current != base {
            return Err(StoreError::Conflict { current });
        }
        self.at(Point::AfterCompare);
        self.replace(&pin, name, bytes, Some(meta.mode() & 0o777))?;
        let new = BlobHash::of_blob(bytes);
        self.audit.record(AuditLine(format!(
            "plan-write {name} {}->{}",
            current.short(),
            new.short()
        )));
        Ok(new)
    }

    fn read_marker(&self) -> Result<Option<Vec<u8>>, StoreError> {
        match self.read_file(MARKER_NAME) {
            Ok((b, _)) => Ok(Some(b)),
            Err(StoreError::Missing) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write_marker(&self, marker: &Marker) -> Result<(), StoreError> {
        let _g = self.guard();
        let pin = self.pin_dir()?;
        let keep = match fs::symlink_metadata(self.dir.join(MARKER_NAME)) {
            Ok(m) => {
                check_file(&m)?;
                Some(m.mode() & 0o777)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io(e)),
        };
        self.replace(&pin, MARKER_NAME, marker.format().as_bytes(), keep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::fs_open::testing::{
        a_swap_never_blocks_or_follows, mkfifo, only_a_regular_file_is_read,
    };
    use crate::ports::{is_allowed_doc_name, AuditLine, DOC_NAMES};
    use monitor_core::gate::ApprovalDate;
    use proptest::prelude::*;
    use std::collections::{BTreeSet, HashMap};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[derive(Default)]
    struct Capture(Mutex<Vec<String>>);
    impl AuditLog for Capture {
        fn record(&self, line: AuditLine) {
            self.0.lock().unwrap().push(line.0);
        }
    }

    fn setup() -> (tempfile::TempDir, FsPlanStore, Arc<Capture>) {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("docs/plan")).unwrap();
        let cap = Arc::new(Capture::default());
        let store = FsPlanStore::new(tmp.path(), cap.clone()).unwrap();
        (tmp, store, cap)
    }

    fn put(tmp: &tempfile::TempDir, name: &str, bytes: &[u8]) {
        fs::write(tmp.path().join("docs/plan").join(name), bytes).unwrap();
    }

    fn marker(hash: &BlobHash) -> Marker {
        Marker {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
            hash: hash.clone(),
        }
    }

    fn swaps() -> impl Strategy<Value = Option<(Point, bool)>> {
        let point = prop_oneof![Just(Point::AfterCompare), Just(Point::BeforeRename)];
        proptest::option::of((point, any::<bool>()))
    }

    /// A replacement `docs/plan` that takes the real one's place mid-write.
    struct Decoy {
        plan: PathBuf,
        held: PathBuf,
        other: PathBuf,
        swapped: Arc<AtomicBool>,
    }

    /// At `point`, moves `docs/plan` aside and puts a copy of its documents in
    /// its place, as a real directory or (`link`) as a link to one.
    fn arm_swap(tmp: &tempfile::TempDir, store: &FsPlanStore, point: Point, link: bool) -> Decoy {
        let decoy = Decoy {
            plan: tmp.path().join("docs/plan"),
            held: tmp.path().join("docs/held"),
            other: tmp.path().join("docs/other"),
            swapped: Arc::default(),
        };
        let (plan, held, other, swapped) = (
            decoy.plan.clone(),
            decoy.held.clone(),
            decoy.other.clone(),
            decoy.swapped.clone(),
        );
        fs::create_dir(&other).unwrap();
        for name in DOC_NAMES {
            fs::write(other.join(name), b"decoy").unwrap();
        }
        *store.hook.lock().unwrap() = Some(Box::new(move |at| {
            if at != point || swapped.swap(true, Ordering::Relaxed) {
                return;
            }
            fs::rename(&plan, &held).unwrap();
            if link {
                std::os::unix::fs::symlink(&other, &plan).unwrap();
            } else {
                fs::rename(&other, &plan).unwrap();
            }
        }));
        decoy
    }

    impl Decoy {
        fn assert_untouched_and_restore(self) {
            // Not reached when the write was refused before the swap point.
            if !self.swapped.load(Ordering::Relaxed) {
                fs::remove_dir_all(&self.other).unwrap();
                return;
            }
            let linked = fs::symlink_metadata(&self.plan).unwrap().is_symlink();
            let dir = if linked { &self.other } else { &self.plan };
            let entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
            assert_eq!(entries.len(), DOC_NAMES.len(), "left in the replacement");
            for e in entries {
                assert_eq!(fs::read(e.path()).unwrap(), b"decoy");
            }
            if linked {
                fs::remove_file(&self.plan).unwrap();
                fs::remove_dir_all(&self.other).unwrap();
            } else {
                fs::remove_dir_all(&self.plan).unwrap();
            }
            fs::rename(&self.held, &self.plan).unwrap();
        }
    }

    type Part = (String, bool);

    fn part(
        good: &'static [&'static str],
        bad: &'static [&'static str],
    ) -> impl Strategy<Value = Part> {
        prop_oneof![
            3 => proptest::sample::select(good).prop_map(|s| (s.to_string(), true)),
            1 => proptest::sample::select(bad).prop_map(|s| (s.to_string(), false)),
        ]
    }

    /// A name built from parts, each known to be one the store writes or not.
    fn temp_like() -> impl Strategy<Value = Part> {
        let file = part(
            &[
                "plan.md",
                "intent.md",
                "ux.md",
                "architecture.md",
                "security.md",
                "APPROVED",
            ],
            &[
                "",
                "notes.md",
                "PLAN.md",
                "approved",
                "plan",
                "plan.md.bak",
                "plan.md.1",
                "APPROVED.md",
            ],
        );
        let pid = part(
            &["1", "42", "99999", "4294967295"],
            &[
                "",
                "0",
                "007",
                "+1",
                "-1",
                "1a",
                " 1",
                "\u{ff14}",
                "4294967296",
            ],
        );
        let seq = part(
            &["0", "7", "120", "18446744073709551615"],
            &[
                "",
                "00",
                "01",
                "+0",
                "-1",
                "x",
                "1 ",
                "18446744073709551616",
            ],
        );
        let lead = part(&["."], &["", "..", "~", " .", "x."]);
        // No bad tail may join the parts before it into a store name: a bare
        // "tmp" would turn `plan.md.1` with an empty number into one.
        let tail = part(
            &[".tmp"],
            &["", ".TMP", ".tmp~", ".tmp.bak", ".temp", ".tmp ", "-tmp"],
        );
        (lead, file, pid, seq, tail).prop_map(|(l, f, p, n, t)| {
            let ok = l.1 && f.1 && p.1 && n.1 && t.1;
            (format!("{}{}.{}.{}{}", l.0, f.0, p.0, n.0, t.0), ok)
        })
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        File,
        Link,
        Dir,
        HardLinked,
        Fifo,
    }

    fn kinds() -> impl Strategy<Value = Kind> {
        prop_oneof![
            4 => Just(Kind::File),
            1 => Just(Kind::Link),
            1 => Just(Kind::Dir),
            1 => Just(Kind::HardLinked),
            1 => Just(Kind::Fifo),
        ]
    }

    /// Creates `path` as `kind`; a link's target and a second hard link live
    /// outside `docs/plan`, in `tmp`, under a name made unique by `i`.
    fn make(tmp: &Path, i: usize, path: &Path, kind: Kind) {
        let outside = tmp.join(format!("outside-{i}"));
        match kind {
            Kind::File => fs::write(path, b"mine").unwrap(),
            Kind::Link => {
                fs::write(&outside, b"target").unwrap();
                std::os::unix::fs::symlink(&outside, path).unwrap();
            }
            Kind::Dir => fs::create_dir(path).unwrap(),
            Kind::HardLinked => {
                fs::write(path, b"mine").unwrap();
                fs::hard_link(path, &outside).unwrap();
            }
            Kind::Fifo => mkfifo(path),
        }
    }

    fn names_in(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn restart(tmp: &tempfile::TempDir) {
        FsPlanStore::new(tmp.path(), Arc::new(Capture::default())).unwrap();
    }

    proptest! {
        #[test]
        fn the_sweep_predicate_accepts_only_the_stores_temp_names(
            (name, ok) in temp_like(), junk in "\\PC{0,40}"
        ) {
            prop_assert_eq!(is_temp_name(&name), ok, "{}", name);
            // Arbitrary text only has to be judged without a panic.
            let _ = is_temp_name(&junk);
        }

        #[test]
        fn every_name_the_store_makes_is_swept_and_one_edit_to_it_is_not_a_document(
            i in 0usize..6, pid in 1u32.., n in any::<u64>(), at in any::<prop::sample::Index>()
        ) {
            let file = *DOC_NAMES.get(i).unwrap_or(&"APPROVED");
            let name = temp_name(file, pid, n);
            prop_assert!(is_temp_name(&name));
            let mut longer = name.clone();
            longer.insert(at.index(name.len()), '~');
            prop_assert!(!is_temp_name(&longer));
        }

        #[test]
        fn a_start_removes_only_the_stores_own_plain_temp_files(
            made in proptest::collection::vec((temp_like(), kinds()), 0..8)
        ) {
            // One entry per name whatever its case, as the owner's file system may
            // not tell them apart; "." and ".." are not names a file can have.
            let entries: HashMap<String, (Part, Kind)> = made
                .into_iter()
                .filter(|(p, _)| p.0 != "..")
                .map(|(p, kind)| (p.0.to_lowercase(), (p, kind)))
                .collect();
            let (tmp, _store, _c) = setup();
            let plan = tmp.path().join("docs/plan");
            for name in DOC_NAMES {
                put(&tmp, name, b"doc");
            }
            for (i, ((name, _), kind)) in entries.values().enumerate() {
                make(tmp.path(), i, &plan.join(name), *kind);
            }
            let mut want = names_in(&plan);
            for ((name, ours), kind) in entries.values() {
                if *ours && *kind == Kind::File {
                    want.remove(name);
                }
            }
            let outside = names_in(tmp.path());
            restart(&tmp);
            prop_assert_eq!(names_in(&plan), want);
            prop_assert_eq!(names_in(tmp.path()), outside);
        }
    }

    proptest! {
        // A document nobody may read still exists, so listing it proves that the
        // existence check opens no content.
        #[test]
        fn existence_is_judged_without_reading_any_content(
            docs in proptest::collection::vec(
                (proptest::option::of(kinds()), any::<bool>(), any::<bool>()), 5)
        ) {
            let (tmp, store, _c) = setup();
            let mut want = Vec::new();
            for (i, (name, (kind, unreadable, oversize))) in
                DOC_NAMES.into_iter().zip(docs).enumerate()
            {
                let Some(kind) = kind else { continue };
                let path = tmp.path().join("docs/plan").join(name);
                make(tmp.path(), i, &path, kind);
                if kind == Kind::File {
                    if oversize {
                        File::options().write(true).open(&path).unwrap()
                            .set_len(MAX_DOC_BYTES + 1).unwrap();
                    } else {
                        want.push(name);
                    }
                    if unreadable {
                        chmod(&path, 0o000);
                    }
                }
            }
            prop_assert_eq!(store.present(), want.contains(&"plan.md"));
            prop_assert_eq!(store.list(), want);
        }
    }

    proptest! {
        #[test]
        fn allow_list_accepts_exactly_the_five_names(
            s in prop_oneof![
                3 => prop::sample::select(vec![
                    "plan.md", "intent.md", "ux.md", "architecture.md", "security.md",
                ])
                .prop_map(str::to_owned),
                2 => "(plan|intent|ux|architecture|security)(\\.md|\\.MD|\\.m|\\.mdx|/|)",
                2 => "\\PC{0,24}",
            ],
        ) {
            // A literal oracle, written apart from the constant under test.
            let want = matches!(
                s.as_str(),
                "plan.md" | "intent.md" | "ux.md" | "architecture.md" | "security.md"
            );
            prop_assert_eq!(is_allowed_doc_name(&s), want);
            prop_assert_eq!(DOC_NAMES.contains(&s.as_str()), want);
        }

        #[test]
        fn allow_list_rejects_near_misses(i in 0usize..5, cut in 0usize..3, extra in "[./\\\\A-Z\\x00 ]{1,3}") {
            let n = DOC_NAMES[i];
            let (suffixed, prefixed) = (format!("{n}{extra}"), format!("{extra}{n}"));
            prop_assert!(!is_allowed_doc_name(&suffixed));
            prop_assert!(!is_allowed_doc_name(&prefixed));
            prop_assert!(!is_allowed_doc_name(&n[..n.len() - 1 - cut]));
            prop_assert!(!is_allowed_doc_name(&n.to_uppercase()));
        }

        // Model: name -> bytes, with the plan directory swapped mid-write. The
        // write must land in the directory that was compared, or fail and leave
        // the replacement as it was and every document of the checked directory
        // unchanged (a temp file may stay there until the next start sweeps it).
        #[test]
        fn compare_and_write_holds_with_the_directory_swapped_before_the_rename(
            ops in proptest::collection::vec(
                (0usize..5, proptest::collection::vec(any::<u8>(), 0..16), any::<bool>(), swaps()),
                1..8)
        ) {
            let (tmp, store, _cap) = setup();
            let mut model: HashMap<&str, Vec<u8>> = HashMap::new();
            for n in DOC_NAMES {
                put(&tmp, n, b"seed");
                model.insert(n, b"seed".to_vec());
            }
            for (i, bytes, stale, swap) in ops {
                let name = DOC_NAMES[i];
                let current = BlobHash::of_blob(&model[name]);
                let base = if stale { BlobHash::of_blob(b"never on disk") } else { current.clone() };
                let decoy = swap.map(|(point, link)| arm_swap(&tmp, &store, point, link));
                let r = store.compare_and_write(name, &bytes, &base);
                *store.hook.lock().unwrap() = None;
                if stale {
                    prop_assert_eq!(r, Err(StoreError::Conflict { current }));
                } else if swap.is_some() {
                    prop_assert_eq!(r, Err(StoreError::Unsafe));
                } else {
                    prop_assert_eq!(r, Ok(BlobHash::of_blob(&bytes)));
                    model.insert(name, bytes);
                }
                if let Some(decoy) = decoy {
                    decoy.assert_untouched_and_restore();
                }
                for n in DOC_NAMES {
                    prop_assert_eq!(&fs::read(tmp.path().join("docs/plan").join(n)).unwrap(), &model[n]);
                }
            }
        }

        // Model: name -> bytes. External writes model an agent landing an edit
        // between the owner opening a document and saving it.
        #[test]
        fn compare_and_write_succeeds_iff_base_equals_current(
            ops in proptest::collection::vec(
                (0usize..5, proptest::collection::vec(any::<u8>(), 0..16), 0u8..3, any::<bool>()),
                1..12)
        ) {
            let (tmp, store, _cap) = setup();
            let mut model: HashMap<&str, Vec<u8>> = HashMap::new();
            for n in DOC_NAMES {
                put(&tmp, n, b"seed");
                model.insert(n, b"seed".to_vec());
            }
            for (i, bytes, kind, external) in ops {
                let name = DOC_NAMES[i];
                let opened = BlobHash::of_blob(&model[name]);
                if external {
                    let landed = [bytes.as_slice(), b"!"].concat();
                    put(&tmp, name, &landed);
                    model.insert(name, landed);
                }
                let base = match kind {
                    0 => opened.clone(),
                    1 => BlobHash::of_blob(&model[name]),
                    _ => BlobHash::of_blob(b"never on disk"),
                };
                let current = BlobHash::of_blob(&model[name]);
                let r = store.compare_and_write(name, &bytes, &base);
                if base == current {
                    prop_assert_eq!(r, Ok(BlobHash::of_blob(&bytes)));
                    model.insert(name, bytes);
                } else {
                    prop_assert_eq!(r, Err(StoreError::Conflict { current: current.clone() }));
                }
                let on_disk = fs::read(tmp.path().join("docs/plan").join(name)).unwrap();
                prop_assert_eq!(&on_disk, &model[name]);
                let read = store.read(name).unwrap();
                prop_assert_eq!(read.hash, BlobHash::of_blob(&model[name]));
            }
        }
    }

    #[test]
    fn traversal_name_rejected() {
        let (tmp, store, _c) = setup();
        fs::write(tmp.path().join("docs/secret.md"), b"x").unwrap();
        for bad in [
            "../secret.md",
            "../../etc/passwd",
            "plan.md/",
            "APPROVED",
            "a.md",
            "",
        ] {
            assert_eq!(store.read(bad), Err(StoreError::NameNotAllowed), "{bad}");
            let h = BlobHash::of_blob(b"");
            assert_eq!(
                store.compare_and_write(bad, b"x", &h),
                Err(StoreError::NameNotAllowed)
            );
        }
    }

    #[test]
    fn stale_base_hash_conflicts_and_leaves_file() {
        let (tmp, store, cap) = setup();
        put(&tmp, "plan.md", b"one");
        let stale = BlobHash::of_blob(b"zero");
        let r = store.compare_and_write("plan.md", b"two", &stale);
        assert_eq!(
            r,
            Err(StoreError::Conflict {
                current: BlobHash::of_blob(b"one")
            })
        );
        assert_eq!(
            fs::read(tmp.path().join("docs/plan/plan.md")).unwrap(),
            b"one"
        );
        assert!(cap.0.lock().unwrap().is_empty());
        let leftovers: Vec<_> = fs::read_dir(tmp.path().join("docs/plan"))
            .unwrap()
            .collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn write_returns_new_hash_and_audits_without_content() {
        let (tmp, store, cap) = setup();
        put(&tmp, "plan.md", b"one");
        let new = store
            .compare_and_write("plan.md", b"SECRET-two", &BlobHash::of_blob(b"one"))
            .unwrap();
        assert_eq!(new, BlobHash::of_blob(b"SECRET-two"));
        let lines = cap.0.lock().unwrap();
        assert_eq!(
            *lines,
            vec![format!(
                "plan-write plan.md {}->{}",
                BlobHash::of_blob(b"one").short(),
                new.short()
            )]
        );
        assert!(!lines[0].contains("SECRET") && !lines[0].contains("one "));
    }

    #[test]
    fn audit_line_has_no_content() {
        let (tmp, store, cap) = setup();
        put(&tmp, "ux.md", b"old");
        store
            .compare_and_write("ux.md", b"token=abc123", &BlobHash::of_blob(b"old"))
            .unwrap();
        for l in cap.0.lock().unwrap().iter() {
            assert!(!l.contains("abc123") && !l.contains("token"));
        }
    }

    #[test]
    fn symlinked_doc_rejected() {
        let (tmp, store, _c) = setup();
        let outside = tmp.path().join("outside.md");
        fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, tmp.path().join("docs/plan/plan.md")).unwrap();
        assert_eq!(store.read("plan.md"), Err(StoreError::Unsafe));
        let h = BlobHash::of_blob(b"outside");
        assert_eq!(
            store.compare_and_write("plan.md", b"x", &h),
            Err(StoreError::Unsafe)
        );
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        assert!(!store.present());
        assert!(!store.list().contains(&"plan.md"));
    }

    #[test]
    fn hard_linked_doc_rejected() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", b"one");
        fs::hard_link(
            tmp.path().join("docs/plan/plan.md"),
            tmp.path().join("elsewhere.md"),
        )
        .unwrap();
        assert_eq!(store.read("plan.md"), Err(StoreError::Unsafe));
        let h = BlobHash::of_blob(b"one");
        assert_eq!(
            store.compare_and_write("plan.md", b"x", &h),
            Err(StoreError::Unsafe)
        );
        assert_eq!(fs::read(tmp.path().join("elsewhere.md")).unwrap(), b"one");
    }

    #[test]
    fn directory_that_is_a_link_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("docs")).unwrap();
        std::os::unix::fs::symlink(real.path(), tmp.path().join("docs/plan")).unwrap();
        let r = FsPlanStore::new(tmp.path(), Arc::new(Capture::default()));
        assert!(matches!(r, Err(StoreError::Unsafe)));
    }

    #[test]
    fn directory_swapped_for_a_link_after_start_is_refused() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", b"one");
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("plan.md"), b"elsewhere").unwrap();
        fs::remove_dir_all(tmp.path().join("docs/plan")).unwrap();
        std::os::unix::fs::symlink(real.path(), tmp.path().join("docs/plan")).unwrap();
        assert_eq!(store.read("plan.md"), Err(StoreError::Unsafe));
    }

    #[test]
    fn a_directory_swapped_mid_write_gets_nothing() {
        for (point, link) in [
            (Point::AfterCompare, false),
            (Point::AfterCompare, true),
            (Point::BeforeRename, false),
            (Point::BeforeRename, true),
        ] {
            let (tmp, store, cap) = setup();
            put(&tmp, "plan.md", b"one");
            let decoy = arm_swap(&tmp, &store, point, link);
            let r = store.compare_and_write("plan.md", b"two", &BlobHash::of_blob(b"one"));
            assert_eq!(r, Err(StoreError::Unsafe), "{point:?} link: {link}");
            assert!(cap.0.lock().unwrap().is_empty());
            decoy.assert_untouched_and_restore();
        }
    }

    #[test]
    fn a_marker_is_not_written_into_a_swapped_directory() {
        for link in [false, true] {
            let (tmp, store, _c) = setup();
            for name in DOC_NAMES {
                put(&tmp, name, b"x");
            }
            let decoy = arm_swap(&tmp, &store, Point::BeforeRename, link);
            let r = store.write_marker(&marker(&BlobHash::of_blob(b"x")));
            assert_eq!(r, Err(StoreError::Unsafe), "link: {link}");
            decoy.assert_untouched_and_restore();
            assert_eq!(store.read_marker(), Ok(None));
        }
    }

    #[test]
    fn temp_names_are_told_from_look_alikes() {
        for ours in [".plan.md.1.1.tmp", ".APPROVED.4294967295.0.tmp"] {
            assert!(is_temp_name(ours), "{ours}");
        }
        for other in [
            ".plan.md.1.1-tmp",
            ".plan.md.1.1tmp",
            ".plan.md.1.1..tmp",
            ".plan.md.1.tmp",
            ".plan.md.0.1.tmp",
            ".plan.md.01.1.tmp",
        ] {
            assert!(!is_temp_name(other), "{other}");
        }
    }

    #[test]
    fn a_temp_file_left_by_a_crash_is_removed_at_the_next_start() {
        let (tmp, _store, _c) = setup();
        let plan = tmp.path().join("docs/plan");
        for name in [
            "plan.md",
            ".plan.md.4242.0.tmp",
            ".APPROVED.1.17.tmp",
            ".plan.md.swp",
            ".notes.md.1.0.tmp",
            "plan.md.1.0.tmp",
        ] {
            put(&tmp, name, b"x");
        }
        restart(&tmp);
        let left = [
            ".notes.md.1.0.tmp",
            ".plan.md.swp",
            "plan.md",
            "plan.md.1.0.tmp",
        ];
        assert_eq!(names_in(&plan), left.map(String::from).into());
    }

    #[test]
    fn oversize_document_refused() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", &vec![b'a'; 2 * 1024 * 1024 + 1]);
        assert_eq!(store.read("plan.md"), Err(StoreError::TooLarge));
        let big = vec![b'a'; 2 * 1024 * 1024 + 1];
        let h = BlobHash::of_blob(b"");
        assert_eq!(
            store.compare_and_write("ux.md", &big, &h),
            Err(StoreError::TooLarge)
        );
    }

    #[test]
    fn missing_doc_is_missing_and_not_created() {
        let (tmp, store, _c) = setup();
        assert!(!store.present());
        assert_eq!(store.read("plan.md"), Err(StoreError::Missing));
        let h = BlobHash::of_blob(b"");
        assert_eq!(
            store.compare_and_write("plan.md", b"x", &h),
            Err(StoreError::Missing)
        );
        assert!(!tmp.path().join("docs/plan/plan.md").exists());
    }

    #[test]
    fn list_and_present_follow_the_files() {
        let (tmp, store, _c) = setup();
        put(&tmp, "ux.md", b"u");
        put(&tmp, "plan.md", b"p");
        put(&tmp, "notes.md", b"n");
        assert!(store.present());
        assert_eq!(store.list(), vec!["plan.md", "ux.md"]);
    }

    #[test]
    fn write_preserves_file_mode() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", b"one");
        let p = tmp.path().join("docs/plan/plan.md");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        store
            .compare_and_write("plan.md", b"two", &BlobHash::of_blob(b"one"))
            .unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    fn mode_of(p: &Path) -> u32 {
        fs::symlink_metadata(p).unwrap().mode() & 0o7777
    }

    fn chmod(p: &Path, mode: u32) {
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    }

    proptest! {
        // Owner-read is always set, since a document that cannot be read cannot be compared.
        #[test]
        fn a_write_keeps_the_mode_of_the_document_and_the_marker(
            doc in 0u32..0o1000, mark in 0u32..0o1000
        ) {
            let (doc, mark) = (doc | 0o400, mark | 0o400);
            let (tmp, store, _c) = setup();
            let (plan, approved) = (
                tmp.path().join("docs/plan/plan.md"),
                tmp.path().join("docs/plan/APPROVED"),
            );
            put(&tmp, "plan.md", b"one");
            put(&tmp, "APPROVED", b"old");
            chmod(&plan, doc);
            chmod(&approved, mark);
            store.compare_and_write("plan.md", b"two", &BlobHash::of_blob(b"one")).unwrap();
            store.write_marker(&marker(&BlobHash::of_blob(b"two"))).unwrap();
            prop_assert_eq!(mode_of(&plan), doc);
            prop_assert_eq!(mode_of(&approved), mark);
        }
    }

    #[test]
    fn group_write_survives_and_an_owner_only_marker_stays_owner_only() {
        let (tmp, store, _c) = setup();
        let (plan, approved) = (
            tmp.path().join("docs/plan/plan.md"),
            tmp.path().join("docs/plan/APPROVED"),
        );
        put(&tmp, "plan.md", b"one");
        put(&tmp, "APPROVED", b"old");
        chmod(&plan, 0o664);
        chmod(&approved, 0o400);
        store
            .compare_and_write("plan.md", b"two", &BlobHash::of_blob(b"one"))
            .unwrap();
        store
            .write_marker(&marker(&BlobHash::of_blob(b"two")))
            .unwrap();
        assert_eq!((mode_of(&plan), mode_of(&approved)), (0o664, 0o400));
    }

    #[test]
    fn the_mode_comes_from_the_file_that_was_compared_not_from_the_path() {
        let (tmp, store, _c) = setup();
        let plan = tmp.path().join("docs/plan/plan.md");
        put(&tmp, "plan.md", b"one");
        chmod(&plan, 0o600);
        let (swapped, other) = (plan.clone(), tmp.path().join("other"));
        *store.hook.lock().unwrap() = Some(Box::new(move |_| {
            fs::write(&other, b"one").unwrap();
            chmod(&other, 0o777);
            fs::rename(&other, &swapped).unwrap();
        }));
        store
            .compare_and_write("plan.md", b"two", &BlobHash::of_blob(b"one"))
            .unwrap();
        assert_eq!(mode_of(&plan), 0o600);
    }

    #[test]
    fn an_unreadable_document_is_listed_but_not_read_and_a_swapped_directory_lists_nothing() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", b"one");
        chmod(&tmp.path().join("docs/plan/plan.md"), 0o000);
        assert!(store.present());
        assert_eq!(store.list(), vec!["plan.md"]);
        assert!(matches!(store.read("plan.md"), Err(StoreError::Io(_))));
        let plan = tmp.path().join("docs/plan");
        fs::rename(&plan, tmp.path().join("docs/held")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("docs/held"), &plan).unwrap();
        assert!(!store.present());
        assert!(store.list().is_empty());
    }

    #[test]
    fn marker_round_trip_matches_skill_format() {
        let (tmp, store, _c) = setup();
        assert_eq!(store.read_marker(), Ok(None));
        let h = BlobHash::of_blob(b"plan");
        store.write_marker(&marker(&h)).unwrap();
        let on_disk = fs::read(tmp.path().join("docs/plan/APPROVED")).unwrap();
        assert_eq!(
            on_disk,
            format!("02/12/2026\n{}\n", h.as_str()).into_bytes()
        );
        assert_eq!(store.read_marker(), Ok(Some(on_disk)));
        let leftovers = fs::read_dir(tmp.path().join("docs/plan")).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn symlinked_marker_refused_on_write_and_read() {
        let (tmp, store, _c) = setup();
        let target = tmp.path().join("target");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, tmp.path().join("docs/plan/APPROVED")).unwrap();
        let h = BlobHash::of_blob(b"plan");
        assert_eq!(store.write_marker(&marker(&h)), Err(StoreError::Unsafe));
        assert_eq!(store.read_marker(), Err(StoreError::Unsafe));
        assert_eq!(fs::read(&target).unwrap(), b"keep");
    }

    #[test]
    fn marker_replaces_an_older_one() {
        let (_tmp, store, _c) = setup();
        store
            .write_marker(&marker(&BlobHash::of_blob(b"a")))
            .unwrap();
        let h2 = BlobHash::of_blob(b"b");
        store.write_marker(&marker(&h2)).unwrap();
        let got = Marker::parse(&store.read_marker().unwrap().unwrap()).unwrap();
        assert_eq!(got.hash, h2);
    }

    #[test]
    fn concurrent_writers_with_one_base_admit_exactly_one() {
        let (tmp, store, _c) = setup();
        put(&tmp, "plan.md", b"base");
        let store = Arc::new(store);
        let base = BlobHash::of_blob(b"base");
        let handles: Vec<_> = (0..8u8)
            .map(|i| {
                let (s, b) = (store.clone(), base.clone());
                std::thread::spawn(move || s.compare_and_write("plan.md", &[i], &b).is_ok())
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
    }

    #[test]
    fn only_a_regular_document_is_read_even_while_it_is_swapped() {
        for swap in [false, true] {
            let (tmp, store, _c) = setup();
            let p = tmp.path().join("docs/plan/plan.md");
            let read = move || match store.read("plan.md") {
                Ok(doc) => String::from_utf8_lossy(&doc.bytes).into_owned(),
                Err(e) => format!("{e:?}"),
            };
            if swap {
                a_swap_never_blocks_or_follows(&p, "good", read);
            } else {
                only_a_regular_file_is_read(&p, "good", read);
            }
        }
    }
}
