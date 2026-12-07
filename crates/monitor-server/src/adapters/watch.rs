//! Polls `docs/plan/plan.md` and `progress.md` by size and modified time. No
//! watcher dependency: two stat calls a few times a second cost nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::adapters::fs_open::read_capped;
use crate::ports::{PlanSource, PlanText};

/// Per file; the same cap as the progress reader.
pub const MAX_BYTES: u64 = 256 * 1024;

type Stamp = Option<(u64, Option<SystemTime>)>;

pub struct FsPlanSource {
    plan: PathBuf,
    progress: PathBuf,
    seen: Option<(Stamp, Stamp)>,
}

impl FsPlanSource {
    pub fn new(project: &Path) -> Self {
        let dir = project.join("docs").join("plan");
        Self {
            plan: dir.join("plan.md"),
            progress: dir.join("progress.md"),
            seen: None,
        }
    }
}

fn stamp(path: &Path) -> Stamp {
    let m = fs::symlink_metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

/// The file's text, or `None` for a missing file, a link, anything that is not
/// a regular file, or one over the cap. The file is hostile input.
fn read_text(path: &Path) -> Option<String> {
    let bytes = read_capped(path, MAX_BYTES)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl PlanSource for FsPlanSource {
    fn changed(&mut self) -> bool {
        let now = (stamp(&self.plan), stamp(&self.progress));
        if self.seen.as_ref() == Some(&now) {
            return false;
        }
        self.seen = Some(now);
        true
    }

    fn read(&mut self) -> PlanText {
        PlanText {
            plan: read_text(&self.plan),
            progress: read_text(&self.progress),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::fs_open::testing::{
        a_swap_never_blocks_or_follows, only_a_regular_file_is_read,
    };

    fn project() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("docs/plan")).unwrap();
        t
    }

    fn plan_path(t: &tempfile::TempDir) -> PathBuf {
        t.path().join("docs/plan/plan.md")
    }

    #[test]
    fn reports_a_change_once_then_again_when_a_file_changes() {
        let t = project();
        fs::write(plan_path(&t), "a").unwrap();
        let mut s = FsPlanSource::new(t.path());
        assert!(s.changed(), "the first call always reports");
        assert!(!s.changed());
        fs::write(plan_path(&t), "ab").unwrap();
        assert!(s.changed());
        assert_eq!(s.read().plan.as_deref(), Some("ab"));
        fs::remove_file(plan_path(&t)).unwrap();
        assert!(s.changed());
        assert_eq!(s.read(), PlanText::default());
    }

    #[test]
    fn a_missing_docs_directory_is_not_an_error() {
        let t = tempfile::tempdir().unwrap();
        let mut s = FsPlanSource::new(t.path());
        assert!(s.changed());
        assert_eq!(s.read(), PlanText::default());
    }

    #[test]
    fn an_oversize_file_is_not_read() {
        let t = project();
        fs::write(plan_path(&t), "x".repeat(MAX_BYTES as usize + 1)).unwrap();
        fs::write(
            t.path().join("docs/plan/progress.md"),
            "x".repeat(MAX_BYTES as usize),
        )
        .unwrap();
        let text = FsPlanSource::new(t.path()).read();
        assert_eq!(text.plan, None);
        assert_eq!(text.progress.map(|p| p.len()), Some(MAX_BYTES as usize));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_or_non_regular_file_is_not_read() {
        let t = project();
        fs::write(t.path().join("real.md"), "secret").unwrap();
        std::os::unix::fs::symlink(t.path().join("real.md"), plan_path(&t)).unwrap();
        fs::create_dir(t.path().join("docs/plan/progress.md")).unwrap();
        assert_eq!(FsPlanSource::new(t.path()).read(), PlanText::default());
    }

    #[test]
    fn invalid_utf8_is_replaced_not_fatal() {
        let t = project();
        fs::write(plan_path(&t), [0xff, 0xfe, b'a']).unwrap();
        let got = FsPlanSource::new(t.path()).read().plan.unwrap();
        assert!(got.ends_with('a'));
    }

    #[test]
    fn only_a_regular_plan_file_is_read_even_while_it_is_swapped() {
        for swap in [false, true] {
            let t = project();
            let p = plan_path(&t);
            let root = t.path().to_path_buf();
            let read = move || format!("{:?}", FsPlanSource::new(&root).read().plan);
            if swap {
                a_swap_never_blocks_or_follows(&p, "good", read);
            } else {
                only_a_regular_file_is_read(&p, "good", read);
            }
        }
    }
}
