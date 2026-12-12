//! The README tells owners to keep the hook token in `.armature-monitor.env`.
//! This repo must ignore that file, and the README must tell owners to ignore
//! it in their own project before they create it, so `git add .` cannot
//! commit the token.

use std::path::{Path, PathBuf};
use std::process::Command;

const ENV_FILE: &str = ".armature-monitor.env";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf()
}

fn read(name: &str) -> String {
    std::fs::read_to_string(workspace_root().join(name)).expect("read workspace file")
}

fn git_says_ignored() -> Option<bool> {
    let out = Command::new("git")
        .args(["check-ignore", "-q", ENV_FILE])
        .current_dir(workspace_root())
        .output()
        .ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None, // git missing or not a work tree: fall back to parsing
    }
}

#[test]
fn gitignore_ignores_the_hook_env_file() {
    let ignored = git_says_ignored().unwrap_or_else(|| {
        read(".gitignore")
            .lines()
            .any(|l| matches!(l.trim(), ".armature-monitor.env" | "/.armature-monitor.env"))
    });
    assert!(
        ignored,
        "{ENV_FILE} is not ignored by this repo's .gitignore"
    );
}

#[test]
fn readme_hook_step_orders_ignore_before_creating_the_env_file() {
    let readme = read("README.md");
    let step = readme
        .lines()
        .find(|l| l.starts_with("2. ") && l.contains("ARMATURE_MONITOR_HOOK_TOKEN"))
        .expect("README hook step 2 that sets the token");
    assert!(step.contains(ENV_FILE), "step 2 must name {ENV_FILE}");
    let ignore = step
        .find(".gitignore")
        .expect("step 2 must name .gitignore");
    let create = step
        .find("create")
        .expect("step 2 must say to create the file");
    assert!(
        ignore < create,
        "step 2 must say to ignore the file before creating it"
    );
}
