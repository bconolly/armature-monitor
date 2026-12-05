//! Watches `docs/plan/progress.md` and reports the task table when it changes.

use std::path::PathBuf;

use monitor_core::{parse_progress, TaskRow};

use crate::adapters::fs_open::read_capped;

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
        let buf = read_capped(&self.path, MAX_BYTES)?;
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
    use crate::adapters::fs_open::testing::{
        a_swap_never_blocks_or_follows, only_a_regular_file_is_read,
    };
    use std::fs;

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

    #[test]
    fn only_a_regular_progress_file_is_read_even_while_it_is_swapped() {
        let body = "| good | building | 1 | x |\n";
        for swap in [false, true] {
            let t = project("");
            let p = t.path().join("docs/plan/progress.md");
            fs::remove_file(&p).unwrap();
            let root = t.path().to_path_buf();
            let read = move || format!("{:?}", ProgressWatch::new(&root).poll());
            if swap {
                a_swap_never_blocks_or_follows(&p, body, read);
            } else {
                only_a_regular_file_is_read(&p, body, read);
            }
        }
    }
}
