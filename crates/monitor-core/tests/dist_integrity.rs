//! The committed browser client must match its recorded hashes, and the check
//! must fail clearly when it does not. Drives scripts/dist-hash.sh.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const CI: &str = include_str!("../../../.github/workflows/ci.yml");
const BUILD: &str = include_str!("../../../scripts/build.sh");

fn script(mode: &str, dist: &Path, record: &Path) -> Output {
    Command::new("bash")
        .arg(format!("{ROOT}/scripts/dist-hash.sh"))
        .arg(mode)
        .env("DIST_DIR", dist)
        .env("DIST_RECORD", record)
        .output()
        .expect("run dist-hash.sh")
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(dir.join("dist/a.js"), b"alpha").unwrap();
    fs::write(dir.join("dist/b.wasm"), b"beta").unwrap();
    dir
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn write_then_check_passes() {
    let d = scratch("dist_ok");
    let rec = d.join("rec");
    assert!(script("write", &d.join("dist"), &rec).status.success());
    assert!(script("check", &d.join("dist"), &rec).status.success());
}

#[test]
fn record_holds_only_hashes_and_names() {
    let d = scratch("dist_shape");
    let rec = d.join("rec");
    script("write", &d.join("dist"), &rec);
    let text = fs::read_to_string(&rec).unwrap();
    assert_eq!(text.lines().count(), 2);
    for line in text.lines() {
        let (h, name) = line.split_once("  ").expect("hash, two spaces, name");
        assert!(h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(name == "a.js" || name == "b.wasm");
    }
}

#[test]
fn changed_file_fails_and_names_both_sides() {
    let d = scratch("dist_changed");
    let rec = d.join("rec");
    script("write", &d.join("dist"), &rec);
    fs::write(d.join("dist/b.wasm"), b"tampered").unwrap();
    let o = script("check", &d.join("dist"), &rec);
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(
        e.contains("does not match") && e.contains("scripts/build.sh"),
        "{e}"
    );
}

#[test]
fn extra_and_missing_files_fail() {
    let d = scratch("dist_set");
    let rec = d.join("rec");
    script("write", &d.join("dist"), &rec);
    fs::write(d.join("dist/c.js"), b"extra").unwrap();
    assert!(!script("check", &d.join("dist"), &rec).status.success());
    fs::remove_file(d.join("dist/c.js")).unwrap();
    fs::remove_file(d.join("dist/a.js")).unwrap();
    assert!(!script("check", &d.join("dist"), &rec).status.success());
}

#[test]
fn missing_record_or_dist_fails() {
    let d = scratch("dist_missing");
    let o = script("check", &d.join("dist"), &d.join("nope"));
    assert!(!o.status.success() && stderr(&o).contains("missing"));
    script("write", &d.join("dist"), &d.join("rec"));
    assert!(!script("check", &d.join("absent"), &d.join("rec"))
        .status
        .success());
}

#[test]
fn committed_client_matches_its_record() {
    let o = script(
        "check",
        Path::new(&format!("{ROOT}/web/dist")),
        Path::new(&format!("{ROOT}/web/dist.sha256")),
    );
    assert!(o.status.success(), "{}", stderr(&o));
}

#[test]
fn committed_client_embeds_no_home_directory() {
    for f in ["monitor_client_bg.wasm", "monitor_client.js"] {
        let bytes = fs::read(format!("{ROOT}/web/dist/{f}")).unwrap();
        for needle in [&b"/Users/"[..], b"/home/", b"C:\\Users"] {
            assert!(
                !bytes.windows(needle.len()).any(|w| w == needle),
                "{f} embeds {}",
                String::from_utf8_lossy(needle)
            );
        }
    }
}

#[test]
fn build_remaps_cargo_home_and_rewrites_the_record() {
    assert!(BUILD.contains("--remap-path-prefix"));
    assert!(BUILD.contains("=/cargo"));
    assert!(BUILD.contains("scripts/dist-hash.sh write"));
}

#[test]
fn ci_checks_the_record_without_rebuilding() {
    assert!(CI
        .lines()
        .any(|l| l.trim() == "- run: bash scripts/dist-hash.sh check"));
    assert!(
        !CI.contains("scripts/build.sh"),
        "CI must not rebuild web/dist"
    );
}
