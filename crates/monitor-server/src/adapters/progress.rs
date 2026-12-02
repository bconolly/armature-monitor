//! Watches `docs/plan/progress.md` and reports the task table when it changes.

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use monitor_core::{parse_progress, TaskRow};

const MAX_BYTES: u64 = 256 * 1024;

pub struct ProgressWatch {
    path: PathBuf,
    last: Option<Vec<TaskRow>>,
}

impl ProgressWatch {
    pub fn new(project: &std::path::Path) -> Self {
        Self {
            path: project.join("docs").join("plan").join("progress.md"),
            last: None,
        }
    }

    /// `Some` when the table differs from the last report. A missing, linked
    /// or oversize file reports nothing.
    pub fn poll(&mut self) -> Option<Vec<TaskRow>> {
        let m = fs::symlink_metadata(&self.path).ok()?;
        if !m.is_file() || m.len() > MAX_BYTES {
            return None;
        }
        let mut buf = Vec::new();
        fs::File::open(&self.path)
            .ok()?
            .take(MAX_BYTES)
            .read_to_end(&mut buf)
            .ok()?;
        let rows = parse_progress(&String::from_utf8_lossy(&buf));
        if self.last.as_ref() == Some(&rows) {
            return None;
        }
        self.last = Some(rows.clone());
        Some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(e: Option<Vec<TaskRow>>) -> Vec<String> {
        e.expect("a table").into_iter().map(|r| r.id).collect()
    }

    fn project(body: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("docs/plan")).unwrap();
        fs::write(t.path().join("docs/plan/progress.md"), body).unwrap();
        t
    }

    #[test]
    fn reports_the_table_once_and_again_only_on_change() {
        let t = project("| T1 | building | 1 | base: x |\n");
        let mut w = ProgressWatch::new(t.path());
        assert_eq!(rows(w.poll()), ["T1"]);
        assert!(w.poll().is_none());
        fs::write(
            t.path().join("docs/plan/progress.md"),
            "| T1 | built | 1 | x |\n| T2 | building | 1 | y |\n",
        )
        .unwrap();
        assert_eq!(rows(w.poll()), ["T1", "T2"]);
    }

    #[test]
    fn a_missing_file_reports_nothing() {
        let t = tempfile::tempdir().unwrap();
        assert!(ProgressWatch::new(t.path()).poll().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_or_oversize_file_reports_nothing() {
        let t = project(&"x".repeat(MAX_BYTES as usize + 1));
        assert!(ProgressWatch::new(t.path()).poll().is_none());
        let p = t.path().join("docs/plan/progress.md");
        fs::remove_file(&p).unwrap();
        fs::write(t.path().join("real.md"), "| T1 | building | 1 | x |\n").unwrap();
        std::os::unix::fs::symlink(t.path().join("real.md"), &p).unwrap();
        assert!(ProgressWatch::new(t.path()).poll().is_none());
    }
}
