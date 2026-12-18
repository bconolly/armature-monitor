//! scripts/check-release-pin.sh: the download and hash comparison, against a local fixture server.

mod release_pin_support;

use proptest::prelude::*;
use release_pin_support::*;
use std::net::TcpListener;

#[test]
fn a_matching_release_passes_with_one_line() {
    let rig = Rig::new();
    let o = rig.check();
    assert_eq!(o.code, 0, "{}", o.err);
    assert_eq!(o.err, "");
    assert_eq!(o.out.lines().count(), 1);
    assert!(o.out.starts_with("release-pin: OK"), "{}", o.out);
    assert_eq!(
        rig.fx.hits(),
        [format!("/{ASSET}"), format!("/{ASSET}.sha256")]
    );
    rig.assert_clean();
}

#[test]
fn a_changed_asset_is_refused() {
    let rig = Rig::new();
    // The .sha256 file and the pin agree with each other; only the asset differs.
    rig.serve(b"tampered", &format!("{}  {ASSET}\n", sha256(&rig.good)));
    refusal(&rig.check(), "asset SHA-256 does not match release.lock");
    rig.assert_clean();
}

#[test]
fn a_sha256_file_with_another_hash_is_refused() {
    let rig = Rig::new();
    let other = sha256(b"other");
    rig.serve(&rig.good, &format!("{other}  {ASSET}\n"));
    refusal(
        &rig.check(),
        &format!("the .sha256 file does not match release.lock or does not name {ASSET}"),
    );
    rig.assert_clean();
}

#[test]
fn a_sha256_file_naming_another_file_is_refused() {
    let rig = Rig::new();
    rig.serve(
        &rig.good,
        &format!("{}  something-else\n", sha256(&rig.good)),
    );
    refusal(
        &rig.check(),
        &format!("the .sha256 file does not match release.lock or does not name {ASSET}"),
    );
    rig.assert_clean();
}

#[test]
fn a_sha256_file_with_extra_lines_is_refused() {
    let rig = Rig::new();
    let h = sha256(&rig.good);
    rig.serve(&rig.good, &format!("{h}  {ASSET}\n{h}  {ASSET}\n"));
    refusal(&rig.check(), "the .sha256 file is not one line");
    rig.assert_clean();
}

#[test]
fn a_missing_sha256_file_is_refused() {
    let rig = Rig::new();
    rig.fx
        .routes
        .lock()
        .unwrap()
        .remove(&format!("/{ASSET}.sha256"));
    refusal(&rig.check(), "cannot download the .sha256 file");
    rig.assert_clean();
}

#[test]
fn an_oversize_asset_is_refused_by_the_cap() {
    let rig = Rig::new();
    rig.fx.set(&format!("/{ASSET}"), Serve::Oversize);
    let lock = rig.lock();
    let o = rig.run(
        &["--lock", lock.to_str().unwrap()],
        None,
        &[("ARMATURE_MONITOR_TEST_MAX_BYTES", "1024")],
    );
    refusal(&o, "cannot download the pinned asset");
    rig.assert_clean();
}

#[test]
fn an_unreachable_server_is_refused() {
    let rig = Rig::new();
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let lock = rig.lock();
    let o = rig.run(
        &["--lock", lock.to_str().unwrap()],
        Some(&format!("http://127.0.0.1:{port}")),
        &[],
    );
    refusal(&o, "cannot download the pinned asset");
    rig.assert_clean();
}

proptest! {
    // Each case spawns bash and curl, so the count stays small and fixed.
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]
    #[test]
    fn any_flipped_asset_byte_is_refused(pos in 0usize..30, xor in 1u8..=255) {
        let rig = Rig::new();
        let mut body = rig.good.clone();
        let pos = pos % body.len();
        body[pos] ^= xor;
        rig.serve(&body, &format!("{}  {ASSET}\n", sha256(&rig.good)));
        let o = rig.check();
        prop_assert_eq!(o.code, 1);
        prop_assert_eq!(o.out, "");
        prop_assert_eq!(o.err, "release-pin: asset SHA-256 does not match release.lock\n");
    }
}

#[test]
fn the_matching_repo_passes() {
    let rig = Rig::new();
    let lock = rig.lock();
    let o = rig.run(
        &[
            "--repo",
            "o/armature-monitor",
            "--lock",
            lock.to_str().unwrap(),
        ],
        None,
        &[],
    );
    assert_eq!(o.code, 0, "{}", o.err);
    assert!(o.out.starts_with("release-pin: OK"), "{}", o.out);
}

#[test]
fn production_curl_is_https_only_with_tls_and_caps() {
    // No test override: the script must call curl in its production form. A fake curl
    // records its arguments and fails, so nothing leaves the machine.
    let rig = Rig::new();
    let bin = rig.tmp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let argv = rig.tmp.path().join("argv.txt");
    let fake = bin.join("curl");
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$FAKE_ARGV\"\nexit 22\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let lock = rig.lock();
    let o = rig.run_raw(
        &["--lock", lock.to_str().unwrap()],
        &[("PATH", &path), ("FAKE_ARGV", argv.to_str().unwrap())],
    );
    refusal(&o, "cannot download the pinned asset");
    let got = std::fs::read_to_string(&argv).unwrap();
    let got: Vec<&str> = got.lines().collect();
    let url = format!("https://github.com/o/armature-monitor/releases/download/v1.2.3/{ASSET}");
    let want_run = [
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--fail",
    ];
    assert!(
        got.windows(want_run.len()).any(|w| w == want_run),
        "{got:?}"
    );
    for flag in ["--max-filesize", "--max-time"] {
        let i = got
            .iter()
            .position(|a| *a == flag)
            .unwrap_or_else(|| panic!("{flag} missing: {got:?}"));
        assert!(got[i + 1].bytes().all(|b| b.is_ascii_digit()), "{got:?}");
    }
    let dd = got
        .iter()
        .position(|a| *a == "--")
        .expect("no -- before the url");
    assert_eq!(&got[dd + 1..], [url.as_str()]);
}
