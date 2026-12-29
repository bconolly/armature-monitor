//! scripts/replay.sh must never touch a real Claude home. HOME is pointed at a temp dir
//! here, so "the real home" is a throwaway and no test reads the owner's directory.

use std::path::PathBuf;
use std::process::Command;

fn replay(
    home_env: &std::path::Path,
    claude_home: &std::path::Path,
    project: &std::path::Path,
) -> std::process::Output {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/replay.sh");
    Command::new("bash")
        .arg(script)
        .arg(claude_home)
        .arg(project)
        .env("HOME", home_env)
        .env("SETUP_ONLY", "1")
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .unwrap()
}

#[test]
fn replay_refuses_the_real_claude_home_and_leaves_its_files_alone() {
    let t = tempfile::tempdir().unwrap();
    let fake_home = std::fs::canonicalize(t.path()).unwrap();
    let project = fake_home.join("app");
    std::fs::create_dir_all(&project).unwrap();
    let slug: String = project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let claude = fake_home.join(".claude");
    let transcript = claude.join("projects").join(slug).join("s1.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "keep me\n").unwrap();

    for target in [claude.clone(), claude.join("."), fake_home.clone()] {
        let out = replay(&fake_home, &target, &project);
        assert!(!out.status.success(), "accepted {}", target.display());
        assert!(String::from_utf8_lossy(&out.stderr).contains("real Claude home"));
    }
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), "keep me\n");
}

#[test]
fn replay_accepts_a_scratch_home() {
    let t = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(t.path()).unwrap();
    let project = base.join("app");
    std::fs::create_dir_all(&project).unwrap();
    let out = replay(&base.join("fake-home"), &base.join("scratch"), &project);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn slug_of(project: &std::path::Path) -> String {
    project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[test]
fn replay_refuses_a_symlinked_claude_home_and_keeps_its_files() {
    let t = tempfile::tempdir().unwrap();
    let fake_home = std::fs::canonicalize(t.path()).unwrap();
    let project = fake_home.join("app");
    std::fs::create_dir_all(&project).unwrap();
    // Dotfile setups link ~/.claude to a sibling directory.
    let real = fake_home.join("dotfiles-claude");
    let transcript = real
        .join("projects")
        .join(slug_of(&project))
        .join("s1.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "keep me\n").unwrap();
    std::os::unix::fs::symlink(&real, fake_home.join(".claude")).unwrap();

    for target in [fake_home.join(".claude"), real.clone()] {
        let out = replay(&fake_home, &target, &project);
        assert!(!out.status.success(), "accepted {}", target.display());
        assert!(String::from_utf8_lossy(&out.stderr).contains("real Claude home"));
    }
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), "keep me\n");
}

#[test]
fn replay_refuses_the_claude_config_dir_and_keeps_its_files() {
    let t = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(t.path()).unwrap();
    let project = base.join("app");
    std::fs::create_dir_all(&project).unwrap();
    let config = base.join("elsewhere");
    let transcript = config
        .join("projects")
        .join(slug_of(&project))
        .join("s1.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "keep me\n").unwrap();
    let link = base.join("config-link");
    std::os::unix::fs::symlink(&config, &link).unwrap();

    for target in [config.clone(), link.clone()] {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/replay.sh");
        let out = Command::new("bash")
            .arg(script)
            .arg(&target)
            .arg(&project)
            .env("HOME", base.join("nohome"))
            .env("SETUP_ONLY", "1")
            .env("CLAUDE_CONFIG_DIR", &link)
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {}", target.display());
        assert!(String::from_utf8_lossy(&out.stderr).contains("real Claude home"));
    }
    assert_eq!(std::fs::read_to_string(&transcript).unwrap(), "keep me\n");
}

/// The pin the download script must hold.
const SHELL_SHA256: &str = "8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54";

/// A throwaway repository holding the real download script, with stand-ins for the tools it
/// calls so nothing is ever downloaded.
struct ShellRepo {
    dir: tempfile::TempDir,
    /// The script's `TMPDIR`, outside the repository.
    tmp: tempfile::TempDir,
}

impl ShellRepo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/get-test-chrome.sh");
        std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::copy(&script, dir.path().join("scripts/get-test-chrome.sh")).unwrap();
        std::fs::copy(
            script.with_file_name("pinned-download.sh"),
            dir.path().join("scripts/pinned-download.sh"),
        )
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let repo = ShellRepo { dir, tmp };
        // A test that reaches the network is a bug, so curl fails unless a test replaces it.
        repo.tool("curl", "exit 7");
        repo
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn tool(&self, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        let path = std::env::var("PATH").unwrap();
        Command::new("bash")
            .arg(self.path("scripts/get-test-chrome.sh"))
            .args(args)
            .current_dir(self.dir.path())
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .env("TMPDIR", self.tmp.path())
            // The other script's test override, which must not reach this download.
            .env("ARMATURE_MONITOR_TEST_MODE", "1")
            .env("ARMATURE_MONITOR_TEST_RELEASE_BASE", "http://127.0.0.1:1")
            .output()
            .unwrap()
    }

    /// Everything the script left under `target/`.
    fn left_in_target(&self) -> Vec<std::ffi::OsString> {
        let Ok(entries) = std::fs::read_dir(self.path("target")) else {
            return Vec::new();
        };
        entries.map(|e| e.unwrap().file_name()).collect()
    }

    /// The names left in the script's temp folder.
    fn left_in_tmp(&self) -> usize {
        std::fs::read_dir(self.tmp.path()).unwrap().count()
    }

    /// A zip whose hash passes, through stand-in hash tools, and an `unzip` running `unpack`
    /// with the destination folder in `$4`.
    fn accepted_zip(&self, unpack: &str) {
        std::fs::write(self.path("shell.zip"), "stand-in").unwrap();
        for name in ["sha256sum", "shasum"] {
            self.tool(name, &format!("echo '{SHELL_SHA256}  -'"));
        }
        self.tool("unzip", unpack);
    }
}

const UNPACK: &str = "mkdir -p \"$4/chrome-headless-shell-mac-arm64\"
touch \"$4/chrome-headless-shell-mac-arm64/chrome-headless-shell\"
chmod +x \"$4/chrome-headless-shell-mac-arm64/chrome-headless-shell\"";

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_shell_zip_with_the_wrong_hash_is_refused_before_unzip_and_leaves_nothing() {
    let repo = ShellRepo::new();
    std::fs::write(repo.path("shell.zip"), "not the pinned archive").unwrap();
    repo.tool("unzip", "touch unzip-ran");

    let out = repo.run(&["shell.zip"]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("SHA-256"), "{}", stderr(&out));
    assert!(!repo.path("unzip-ran").exists());
    assert!(
        repo.left_in_target().is_empty(),
        "{:?}",
        repo.left_in_target()
    );
}

#[test]
fn the_shell_download_is_https_only_and_a_wrong_one_installs_nothing() {
    let repo = ShellRepo::new();
    repo.tool(
        "curl",
        "echo \"$*\" >curl-args\nwhile [ \"$1\" != --output ]; do shift; done\necho junk >\"$2\"",
    );

    let out = repo.run(&[]);

    assert!(!out.status.success());
    assert!(stderr(&out).contains("SHA-256"), "{}", stderr(&out));
    assert!(
        repo.left_in_target().is_empty(),
        "{:?}",
        repo.left_in_target()
    );
    let args = std::fs::read_to_string(repo.path("curl-args")).unwrap();
    for want in [
        "--proto =https",
        "--proto-redir =https",
        "-- https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/mac-arm64/",
    ] {
        assert!(args.contains(want), "{want}: {args}");
    }
}

#[test]
fn a_shell_archive_that_fails_to_unpack_leaves_nothing() {
    let repo = ShellRepo::new();
    repo.accepted_zip(&format!("{UNPACK}\nexit 1"));

    let out = repo.run(&["shell.zip"]);

    assert!(!out.status.success());
    assert!(
        repo.left_in_target().is_empty(),
        "{:?}",
        repo.left_in_target()
    );
}

#[test]
fn a_checked_shell_archive_is_installed_once() {
    let repo = ShellRepo::new();
    repo.accepted_zip(UNPACK);

    let out = repo.run(&["shell.zip"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let printed = String::from_utf8(repo.run(&["--print-path"]).stdout).unwrap();
    assert!(PathBuf::from(printed.trim_end()).is_file(), "{printed}");
    assert_eq!(
        repo.left_in_target(),
        ["chrome-headless-shell-159.0.8154.112"]
    );
    // Installed already: no download, which the failing stand-in curl would show.
    let again = repo.run(&[]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert!(String::from_utf8_lossy(&again.stdout).contains("already installed"));
}

#[test]
fn a_shell_archive_is_unpacked_outside_the_project_and_renamed_in_from_target() {
    let repo = ShellRepo::new();
    repo.accepted_zip(&format!("echo \"$4\" >unzip-dest\n{UNPACK}"));
    repo.tool("mv", "echo \"$1\" >mv-source\nexec /bin/mv \"$@\"");

    let out = repo.run(&["shell.zip"]);

    assert!(out.status.success(), "{}", stderr(&out));
    let root = std::fs::canonicalize(repo.dir.path()).unwrap();
    let read = |name: &str| std::fs::read_to_string(repo.path(name)).unwrap();
    // Sandboxed commands can write in the project, so nothing is checked or unpacked there.
    let unpacked = PathBuf::from(read("unzip-dest").trim_end());
    assert!(!unpacked.starts_with(&root), "{}", unpacked.display());
    // The final rename starts inside target/, so it cannot cross a filesystem.
    let source = PathBuf::from(read("mv-source").trim_end());
    assert!(
        source.starts_with(root.join("target")),
        "{}",
        source.display()
    );
    assert_eq!(repo.left_in_tmp(), 0);
}

#[test]
fn a_shell_install_that_fails_while_copying_into_target_leaves_nothing() {
    let repo = ShellRepo::new();
    repo.accepted_zip(UNPACK);
    repo.tool(
        "cp",
        "[ \"$1\" = -R ] && { mkdir -p \"$3/partial\"; exit 1; }\nexec /bin/cp \"$@\"",
    );

    let out = repo.run(&["shell.zip"]);

    assert!(!out.status.success());
    assert!(
        repo.left_in_target().is_empty(),
        "{:?}",
        repo.left_in_target()
    );
    assert_eq!(repo.left_in_tmp(), 0);
}

#[test]
fn the_shell_download_fails_closed_without_the_shared_guard() {
    let repo = ShellRepo::new();
    repo.accepted_zip(UNPACK);
    let _ = std::fs::remove_file(repo.path("scripts/pinned-download.sh"));

    let out = repo.run(&["shell.zip"]);

    assert!(!out.status.success(), "installed without the guard");
    assert!(
        stderr(&out).contains("pinned-download.sh"),
        "{}",
        stderr(&out)
    );
    assert!(
        repo.left_in_target().is_empty(),
        "{:?}",
        repo.left_in_target()
    );
}

#[test]
fn the_release_pin_check_fails_closed_without_the_shared_guard() {
    let dir = tempfile::tempdir().unwrap();
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-release-pin.sh");
    let copy = dir.path().join("check-release-pin.sh");
    std::fs::copy(script, &copy).unwrap();
    // A placeholder pin needs no download, so it would pass if the guard were not required.
    let zeros = "0".repeat(64);
    let lock = dir.path().join("release.lock");
    std::fs::write(
        &lock,
        format!("version=0.0.0\nsha256={zeros}\nurl=https://github.com/o/armature-monitor/releases/download/v0.0.0/armature-monitor-aarch64-apple-darwin\n"),
    )
    .unwrap();

    let out = Command::new("bash")
        .arg(&copy)
        .arg("--lock")
        .arg(&lock)
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1), "passed without the guard");
    assert_eq!(
        stderr(&out),
        "release-pin: cannot load pinned-download.sh\n"
    );
}
