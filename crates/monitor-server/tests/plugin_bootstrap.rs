//! The plugin's bootstrap and hook scripts, run for real against a local fixture
//! server with a throwaway HOME. Each test skips (with a printed reason) off macOS arm64.

mod plugin_support;

use plugin_support::*;
use proptest::prelude::*;
use std::os::unix::fs::PermissionsExt;

macro_rules! need_darwin {
    () => {
        if !supported() {
            return;
        }
    };
}

#[test]
fn a_good_download_installs_0755_and_cached_prints_the_path() {
    need_darwin!();
    let rig = Rig::good();
    assert_eq!(rig.cached().code, 1, "nothing cached yet");
    let r = rig.fetch();
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(r.out, format!("{}\n", rig.bin().display()));
    let mode = std::fs::metadata(rig.bin()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(rig.leftovers(), ["armature-monitor"]);
    let c = rig.cached();
    assert_eq!((c.code, c.out), (0, r.out));
    assert_eq!(rig.fx.requests(), 1);
}

#[test]
fn a_tampered_download_is_refused_and_nothing_is_installed() {
    need_darwin!();
    let rig = Rig::good();
    let mut bad = rig.good.clone();
    bad.extend_from_slice(b"echo pwned\n");
    rig.fx.set(Serve::Body(bad));
    let r = rig.fetch();
    assert_eq!(r.refusal_line(), REFUSED_HASH);
    assert!(!rig.bin().exists());
    assert_eq!(rig.leftovers(), Vec::<String>::new(), "no temp or lock dir");
    assert_eq!(rig.last_refusal().unwrap(), format!("{REFUSED_HASH}\n"));
    assert_eq!(rig.fx.requests(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 24,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]
    #[test]
    fn any_flipped_byte_is_refused(pos in 0..good_binary().len(), xor in 1u8..=255) {
        if supported() {
            let rig = Rig::good();
            let mut body = rig.good.clone();
            body[pos] ^= xor;
            rig.fx.set(Serve::Body(body));
            let r = rig.fetch();
            prop_assert_eq!(r.refusal_line(), REFUSED_HASH);
            prop_assert!(!rig.bin().exists());
            prop_assert_eq!(rig.leftovers(), Vec::<String>::new());
        }
    }
}

#[test]
fn a_changed_cached_binary_is_replaced_before_it_runs() {
    need_darwin!();
    let rig = Rig::good();
    rig.install();
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(rig.bin())
        .unwrap();
    std::io::Write::write_all(&mut f, b"#").unwrap();
    drop(f);
    let c = rig.cached();
    assert_eq!((c.code, c.out.as_str()), (1, ""));
    let s = rig.run("session-end.sh", &[], "{}", &[]);
    assert_eq!((s.code, s.out, s.err), (0, String::new(), String::new()));
    assert_eq!(rig.calls(), "", "the changed binary never ran");
    let r = rig.fetch();
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(std::fs::read(rig.bin()).unwrap(), rig.good);
    assert_eq!(rig.cached().code, 0);
}

const NOT_USABLE: &str =
    "armature-monitor: cache directory is a symlink, not owned by you, or cannot be created";

#[test]
fn a_symlinked_cache_directory_is_refused() {
    need_darwin!();
    for level in ["cache", "version"] {
        let rig = Rig::good();
        let elsewhere = rig.tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::create_dir_all(rig.home.join("Library/Caches")).unwrap();
        if level == "cache" {
            std::os::unix::fs::symlink(&elsewhere, rig.cache()).unwrap();
        } else {
            private_dir(&rig.cache());
            std::os::unix::fs::symlink(&elsewhere, rig.dir()).unwrap();
        }
        for r in [rig.fetch(), rig.cached()] {
            assert_eq!(r.refusal_line(), NOT_USABLE, "{level}");
        }
        assert_eq!(rig.fx.requests(), 0, "{level}");
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "{level}");
        assert!(rig.last_refusal().is_none(), "{level}");
    }
}

#[test]
fn a_group_writable_cache_directory_is_refused() {
    need_darwin!();
    let rig = Rig::good();
    std::fs::create_dir_all(rig.home.join("Library/Caches")).unwrap();
    private_dir(&rig.cache());
    private_dir(&rig.dir());
    std::fs::set_permissions(rig.dir(), std::fs::Permissions::from_mode(0o770)).unwrap();
    assert_eq!(rig.fetch().refusal_line(), NOT_USABLE);
    assert_eq!(rig.fx.requests(), 0);
}

#[test]
fn the_placeholder_pin_is_refused_before_any_request() {
    need_darwin!();
    let rig = Rig::good();
    rig.write_lock(&lock_text(VERSION, &"0".repeat(64)));
    let r = rig.fetch();
    assert_eq!(
        r.refusal_line(),
        "armature-monitor: release.lock holds a placeholder pin; no release is pinned yet"
    );
    assert_eq!(rig.fx.requests(), 0);
    assert!(!rig.cache().exists());
}

#[test]
fn the_test_override_accepts_only_a_loopback_base() {
    need_darwin!();
    let rig = Rig::good();
    for base in [
        "http://example.com:80",
        "http://127.0.0.1.evil.test:80",
        "https://127.0.0.1:9",
        "http://127.0.0.1:",
        "http://127.0.0.1:80/x",
        "8080",
    ] {
        let r = rig.run(
            "bootstrap.sh",
            &["fetch"],
            "",
            &[("ARMATURE_MONITOR_TEST_RELEASE_BASE", base)],
        );
        // Not a loopback port: refused before anything is fetched or cached.
        let want = "armature-monitor: test release base must be http://127.0.0.1:<port>";
        assert_eq!(r.refusal_line(), want, "{base}");
    }
    assert_eq!(rig.fx.requests(), 0);
}
