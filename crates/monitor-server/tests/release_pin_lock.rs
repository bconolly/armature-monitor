//! scripts/check-release-pin.sh: lock parsing, the placeholder rule and argument handling.

mod release_pin_support;

use release_pin_support::*;

#[test]
fn a_non_loopback_test_base_is_refused() {
    let rig = Rig::new();
    let lock = rig.lock();
    for base in [
        "http://example.com:80",
        "http://127.0.0.1.evil.test:80",
        "https://127.0.0.1:1",
    ] {
        let o = rig.run(&["--lock", lock.to_str().unwrap()], Some(base), &[]);
        refusal(&o, "test release base must be http://127.0.0.1:<port>");
    }
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
}

#[test]
fn the_placeholder_passes_with_a_notice_and_needs_no_network() {
    let rig = Rig::new();
    rig.write_lock(&lock_text("0.0.0", ZEROS));
    let o = rig.check();
    assert_eq!((o.code, o.err.as_str()), (0, ""));
    assert!(o.out.starts_with("release-pin: PLACEHOLDER"), "{}", o.out);
    assert_eq!(o.out.lines().count(), 1);
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
    rig.assert_clean();
}

#[test]
fn require_real_refuses_the_placeholder() {
    let rig = Rig::new();
    rig.write_lock(&lock_text("0.0.0", ZEROS));
    let lock = rig.lock();
    let o = rig.run(
        &["--require-real", "--lock", lock.to_str().unwrap()],
        None,
        &[],
    );
    refusal(
        &o,
        "release.lock holds a placeholder pin and a real one is required",
    );
    // A real pin still passes under --require-real.
    rig.write_lock(&lock_text("1.2.3", &sha256(&rig.good)));
    let o = rig.run(
        &["--require-real", "--lock", lock.to_str().unwrap()],
        None,
        &[],
    );
    assert_eq!(o.code, 0, "{}", o.err);
}

#[test]
fn half_a_placeholder_is_malformed_not_skipped() {
    let rig = Rig::new();
    for text in [
        lock_text("0.0.0", &sha256(&rig.good)),
        lock_text("1.2.3", ZEROS),
    ] {
        rig.write_lock(&text);
        refusal(&rig.check(), "release.lock is half a placeholder");
    }
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
}

#[test]
fn a_malformed_lock_is_refused_before_any_request() {
    let rig = Rig::new();
    let h = sha256(&rig.good);
    let url =
        format!("url=https://github.com/o/armature-monitor/releases/download/v1.2.3/{ASSET}\n");
    let cases: Vec<(String, &str)> = vec![
        (format!("version=1.2.3\nversion=1.2.3\nsha256={h}\n{url}"), "release.lock repeats a key"),
        (format!("sha256={h}\n{url}"), "release.lock needs version, sha256 and url"),
        (format!("version=1.2.3\nsha256={h}\n"), "release.lock needs version, sha256 and url"),
        (format!("version=1.2.3\nsha256={}\n{url}", h.to_uppercase()), "release.lock has a bad sha256"),
        (format!("version=1.2.3\nsha256={}\n{url}", &h[1..]), "release.lock has a bad sha256"),
        (format!("version=1.2\nsha256={h}\n{url}"), "release.lock has a bad version"),
        (format!("version=1.2.3.4\nsha256={h}\n{url}"), "release.lock has a bad version"),
        (format!("version=1.2.3\nsha256={h}\n{url}extra=1\n"), "release.lock has an unexpected line"),
        (format!("version=1.2.3\nsha256={h}\n url=x\n{url}"), "release.lock has an unexpected line"),
        (
            format!("version=1.2.3\nsha256={h}\nurl=http://github.com/o/armature-monitor/releases/download/v1.2.3/{ASSET}\n"),
            "release.lock url is not the pinned GitHub release",
        ),
        (
            format!("version=1.2.3\nsha256={h}\nurl=https://evil.test/o/armature-monitor/releases/download/v1.2.3/{ASSET}\n"),
            "release.lock url is not the pinned GitHub release",
        ),
        (
            format!("version=1.2.3\nsha256={h}\nurl=https://github.com/o/armature-monitor/releases/download/v9.9.9/{ASSET}\n"),
            "release.lock url is not the pinned GitHub release",
        ),
        (
            format!("version=1.2.3\nsha256={h}\nurl=https://github.com/o/armature-monitor/releases/download/v1.2.3/{ASSET}?x=1\n"),
            "release.lock has a bad url",
        ),
    ];
    for (text, line) in cases {
        rig.write_lock(&text);
        let o = rig.check();
        assert_eq!(
            (o.code, o.out.as_str(), o.err.as_str()),
            (1, "", format!("release-pin: {line}\n").as_str()),
            "{text}"
        );
    }
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
    rig.assert_clean();
}

#[test]
fn a_missing_lock_and_bad_arguments_fail() {
    let rig = Rig::new();
    let o = rig.run(&["--lock", "/nonexistent/release.lock"], None, &[]);
    refusal(&o, "release.lock is missing");
    for args in [&["--bogus"][..], &["--lock"][..]] {
        let o = rig.run(args, None, &[]);
        assert_eq!(o.code, 2, "{args:?}");
        assert_eq!(o.out, "");
    }
}

#[test]
fn the_default_lock_is_the_repository_pin_whatever_the_cwd() {
    // No --lock: read plugin/release.lock next to the script, not from the cwd.
    let rig = Rig::new();
    std::fs::write(rig.tmp.path().join("cwd/release.lock"), "garbage\n").unwrap();
    let o = rig.run(&[], None, &[]);
    assert_eq!(o.code, 0, "{}", o.err);
    assert_eq!(o.err, "");
    assert!(o.out.starts_with("release-pin: "), "{}", o.out);
}

fn lock_with_url(rig: &Rig, url: &str) {
    rig.write_lock(&format!(
        "version=1.2.3\nsha256={}\nurl={url}\n",
        sha256(&rig.good)
    ));
}

const NOT_PINNED: &str = "release.lock url is not the pinned GitHub release";

#[test]
fn a_url_for_another_owner_is_refused_when_the_repo_is_given() {
    let rig = Rig::new();
    let lock = rig.lock();
    lock_with_url(
        &rig,
        &format!("https://github.com/fork/armature-monitor/releases/download/v1.2.3/{ASSET}"),
    );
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
    refusal(&o, NOT_PINNED);
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
}

#[test]
fn a_url_with_extra_path_segments_is_refused_with_or_without_the_repo() {
    let rig = Rig::new();
    let lock = rig.lock();
    for url in [
        format!("https://github.com/a/b/armature-monitor/releases/download/v1.2.3/{ASSET}"),
        format!("https://github.com/o/armature-monitor/releases/download/v1.2.3/x/{ASSET}"),
        format!("https://github.com/../armature-monitor/releases/download/v1.2.3/{ASSET}"),
        format!("https://github.com//armature-monitor/releases/download/v1.2.3/{ASSET}"),
    ] {
        lock_with_url(&rig, &url);
        refusal(
            &rig.run(&["--lock", lock.to_str().unwrap()], None, &[]),
            NOT_PINNED,
        );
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
        refusal(&o, NOT_PINNED);
    }
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
}

#[test]
fn a_malformed_repo_is_refused() {
    let rig = Rig::new();
    let lock = rig.lock();
    for repo in [
        "o/other",
        "o",
        "a/b/armature-monitor",
        "/armature-monitor",
        "o/armature-monitor/",
        "o x/armature-monitor",
        "../armature-monitor",
    ] {
        let o = rig.run(
            &["--repo", repo, "--lock", lock.to_str().unwrap()],
            None,
            &[],
        );
        refusal(&o, "--repo must be <owner>/armature-monitor");
    }
    for args in [
        &[
            "--repo",
            "o/armature-monitor",
            "--repo",
            "o/armature-monitor",
        ][..],
        &["--repo", ""][..],
        &["--repo"][..],
    ] {
        let o = rig.run(args, None, &[]);
        assert_eq!((o.code, o.out.as_str()), (2, ""), "{args:?}");
    }
    assert_eq!(rig.fx.hits(), Vec::<String>::new());
}
