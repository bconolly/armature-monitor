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
