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
        cases: cases(),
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

const MAX_BYTES: (&str, &str) = ("ARMATURE_MONITOR_TEST_MAX_BYTES", "100000");
const MAX_TIME: (&str, &str) = ("ARMATURE_MONITOR_TEST_MAX_TIME", "2");
const MAX_TIME_1S: (&str, &str) = ("ARMATURE_MONITOR_TEST_MAX_TIME", "1");

fn silent(r: &Ran) {
    assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, "", ""));
}

/// Waits until the fixture was asked and the background download has let go of its lock.
fn wait_download_over(rig: &Rig) {
    wait_for("the request", 10, || rig.fx.requests() >= 1);
    wait_for("the download to end", 20, || {
        rig.leftovers().iter().all(|n| n == "armature-monitor")
    });
}

#[test]
fn an_oversize_or_slow_download_is_abandoned_and_the_session_continues() {
    need_darwin!();
    // The stalled body announces 1 MB, so only the time cap may stop it.
    let cases = [
        (
            Serve::Oversize {
                content_length: true,
            },
            MAX_BYTES,
        ),
        (
            Serve::Oversize {
                content_length: false,
            },
            MAX_BYTES,
        ),
        (Serve::Stall, MAX_TIME),
    ];
    for (mode, cap) in cases {
        let caps = [cap];
        let rig = Rig::good();
        rig.fx.set(mode);
        let direct = rig.run("bootstrap.sh", &["fetch"], "", &caps);
        assert_eq!(direct.refusal_line(), "armature-monitor: download failed");
        assert!(direct.took.as_secs() < 6, "the cap did not stop it");
        let stalled = matches!(cap, MAX_TIME);
        assert!(!stalled || direct.took.as_secs() >= 2, "{:?}", direct.took);
        assert_eq!(rig.leftovers(), Vec::<String>::new());

        let before = rig.fx.requests();
        let s = rig.run("session-start.sh", &[], "{}", &caps);
        silent(&s);
        assert!(s.took.as_millis() < 1000, "{:?}", s.took);
        wait_for("the request", 10, || rig.fx.requests() > before);
        wait_download_over(&rig);
        assert!(!rig.bin().exists());
        assert_eq!(rig.leftovers(), Vec::<String>::new());
        assert_eq!(rig.calls(), "", "no binary, no hook");
    }
}

#[test]
fn session_hooks_stay_silent_and_exit_zero_when_the_binary_is_missing() {
    need_darwin!();
    let rig = Rig::good();
    // Nothing cached: session-end is silent and makes no request.
    silent(&rig.run("session-end.sh", &[], "{}", &[]));
    assert_eq!(rig.fx.requests(), 0);
    // The download fails: a listener that is held open for the whole test and never
    // accepts, so no parallel fixture can take the port. The 1 s cap ends the wait.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", mute.local_addr().unwrap().port());
    let s = rig.run(
        "session-start.sh",
        &[],
        "{}",
        &[("ARMATURE_MONITOR_TEST_RELEASE_BASE", &base), MAX_TIME_1S],
    );
    silent(&s);
    // The background job records its refusal last; wait so nothing outlives the TempDir.
    wait_for("the background refusal", 10, || {
        rig.last_refusal().as_deref() == Some("armature-monitor: download failed\n")
            && rig.leftovers().is_empty()
    });
    drop(mute);
    // A missing release.lock is not an error for a hook either.
    std::fs::remove_file(rig.plugin.join("release.lock")).unwrap();
    silent(&rig.run("session-start.sh", &[], "{}", &[]));
    silent(&rig.run("session-end.sh", &[], "{}", &[]));
}

#[test]
fn session_end_is_fast_silent_and_never_downloads() {
    need_darwin!();
    let rig = Rig::good();
    rig.install();
    let before = rig.fx.requests();
    let r = rig.run("session-end.sh", &[], r#"{"session_id":"s-end"}"#, &[]);
    silent(&r);
    assert!(r.took.as_millis() < 1500, "{:?}", r.took);
    assert_eq!(rig.fx.requests(), before);
    assert_eq!(rig.calls(), "hook session-end\n");
    let stdin = std::fs::read_to_string(rig.home.join("stdin.log")).unwrap();
    assert_eq!(stdin, r#"{"session_id":"s-end"}"#);
}

#[test]
fn session_start_returns_at_once_then_the_hook_runs_with_the_json() {
    need_darwin!();
    let rig = Rig::good();
    rig.fx.set(Serve::Delay(1500, rig.good.clone()));
    let json = r#"{"session_id":"s-start","cwd":"/x y"}"#;
    let r = rig.run("session-start.sh", &[], json, &[]);
    silent(&r);
    assert!(r.took.as_millis() < 1000, "{:?}", r.took);
    assert!(!rig.bin().exists(), "the download is still in flight");
    // The fake binary logs its call before it copies stdin, so wait for both.
    let read_stdin = || std::fs::read_to_string(rig.home.join("stdin.log")).unwrap_or_default();
    wait_for("the hook", 15, || {
        rig.calls() == "hook session-start\n" && read_stdin() == json
    });
    assert_eq!(rig.fx.requests(), 1);
    // Cached from now on: the next start runs the hook before it returns.
    silent(&rig.run("session-start.sh", &[], json, &[]));
    assert_eq!(rig.calls(), "hook session-start\nhook session-start\n");
}

#[test]
fn two_session_starts_during_a_slow_download_make_one_request() {
    need_darwin!();
    let rig = Rig::good();
    rig.fx.set(Serve::Delay(1500, rig.good.clone()));
    silent(&rig.run("session-start.sh", &[], "{}", &[]));
    wait_for("the first request", 10, || rig.fx.requests() >= 1);
    silent(&rig.run("session-start.sh", &[], "{}", &[]));
    wait_for("both hooks", 20, || {
        rig.calls() == "hook session-start\nhook session-start\n"
    });
    assert_eq!(rig.fx.requests(), 1);
}

#[test]
fn open_ignores_its_arguments_and_reports_the_refusal_then_the_binary() {
    need_darwin!();
    let rig = Rig::good();
    let none = "No armature-monitor is running for this project. Start a new session to start one.";
    assert_eq!(rig.run("open.sh", &[], "", &[]).out, format!("{none}\n"));

    let mut bad = rig.good.clone();
    bad.push(b'#');
    rig.fx.set(Serve::Body(bad));
    rig.fetch();
    let r = rig.run("open.sh", &[], "", &[]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (0, format!("{REFUSED_HASH}\n").as_str())
    );

    rig.install();
    let x = rig.tmp.path().join("X");
    let evil = format!("$(touch {})", x.display());
    let r = rig.run("open.sh", &["--evil", "a b", &evil, "; touch X"], "", &[]);
    assert_eq!((r.code, r.out), (0, format!("{OPEN_LINE}\n")));
    assert_eq!(r.err, "");
    assert_eq!(rig.calls(), "open\n", "the binary got only `open`");
    assert!(!x.exists() && !rig.home.join("X").exists());
    assert!(
        rig.last_refusal().is_none(),
        "a good install clears the refusal"
    );
}

#[test]
fn a_hostile_path_is_not_used_by_the_scripts() {
    need_darwin!();
    let rig = Rig::good();
    let evil = rig.tmp.path().join("evil");
    std::fs::create_dir(&evil).unwrap();
    let hit = rig.tmp.path().join("hit");
    for tool in ["curl", "shasum", "id", "stat", "mktemp", "cat"] {
        let p = evil.join(tool);
        std::fs::write(&p, format!("#!/bin/sh\ntouch '{}'\n", hit.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!(".:{}:/usr/bin", evil.display());
    let env = [("PATH", path.as_str())];
    let r = rig.run_in("bootstrap.sh", &["fetch"], "", &env, &evil);
    assert_eq!(r.code, 0, "{}", r.err);
    silent(&rig.run_in("session-start.sh", &[], "{}", &env, &evil));
    silent(&rig.run_in("session-end.sh", &[], "{}", &env, &evil));
    assert_eq!(
        rig.run_in("open.sh", &[], "", &env, &evil).out,
        format!("{OPEN_LINE}\n")
    );
    assert!(!hit.exists(), "a tool from the hostile PATH ran");
}

fn url_for(v: &str) -> String {
    format!("url=https://github.com/o/armature-monitor/releases/download/v{v}/{ASSET}")
}

#[test]
fn malformed_locks_are_refused_with_one_line_and_no_request() {
    need_darwin!();
    let rig = Rig::good();
    let sha = sha256(&rig.good);
    let (v, s, u) = (
        "version=1.2.3".to_string(),
        format!("sha256={sha}"),
        url_for("1.2.3"),
    );
    let examples: Vec<(&str, String)> = vec![
        ("repeated version", format!("{v}\n{v}\n{s}\n{u}\n")),
        ("repeated sha", format!("{v}\n{s}\n{s}\n{u}\n")),
        ("repeated url", format!("{v}\n{s}\n{u}\n{u}\n")),
        ("repeated sha, no url", format!("{v}\n{s}\n{s}\n")),
        ("repeated url, no sha", format!("{v}\n{u}\n{u}\n")),
        (
            "empty field",
            format!("version=1..2\n{s}\n{}\n", url_for("1..2")),
        ),
        (
            "leading dot",
            format!("version=.1.2\n{s}\n{}\n", url_for(".1.2")),
        ),
        (
            "trailing dot",
            format!("version=1.2.\n{s}\n{}\n", url_for("1.2.")),
        ),
        ("missing version", format!("{s}\n{u}\n")),
        ("missing sha", format!("{v}\n{u}\n")),
        ("missing url", format!("{v}\n{s}\n")),
        ("CRLF", format!("{v}\r\n{s}\r\n{u}\r\n")),
        (
            "traversal",
            format!("version=../x\n{s}\n{}\n", url_for("../x")),
        ),
        (
            "four parts",
            format!("version=1.2.3.4\n{s}\n{}\n", url_for("1.2.3.4")),
        ),
        (
            "uppercase sha",
            format!("{v}\nsha256={}\n{u}\n", sha.to_uppercase()),
        ),
        (
            "url version differs",
            format!("{v}\n{s}\n{}\n", url_for("1.2.4")),
        ),
        (
            "other host",
            format!("{v}\n{s}\n{}\n", u.replace("github.com", "evil.test")),
        ),
        ("space in url", format!("{v}\n{s}\n{} \n", u)),
        ("stray line", format!("{v}\n{s}\n{u}\nextra=1\n")),
        ("indented key", format!("{v}\n {s}\n{u}\n")),
    ];
    for (name, text) in examples {
        rig.write_lock(&text);
        let r = rig.fetch();
        assert!(
            r.refusal_line()
                .starts_with("armature-monitor: release.lock"),
            "{name}: {}",
            r.err
        );
    }
    assert_eq!(rig.fx.requests(), 0);
    assert!(!rig.cache().exists(), "refused before the cache is touched");
    rig.write_lock(&format!("# note\n\n{v}\n{s}\n{u}"));
    assert_eq!(
        rig.fetch().code,
        0,
        "no trailing newline and comments are fine"
    );
}

/// The lock text a pin file may legitimately hold, as the spec says.
fn lock_is_valid(text: &str, good_sha: &str) -> Option<String> {
    let mut keys = (None, None, None);
    for line in text.split('\n') {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let slot = |k: &str| line.strip_prefix(k).map(str::to_string);
        match (slot("version="), slot("sha256="), slot("url=")) {
            (Some(v), _, _) if keys.0.is_none() => keys.0 = Some(v),
            (_, Some(s), _) if keys.1.is_none() => keys.1 = Some(s),
            (_, _, Some(u)) if keys.2.is_none() => keys.2 = Some(u),
            _ => return None,
        }
    }
    let (v, s, u) = (keys.0?, keys.1?, keys.2?);
    let parts: Vec<&str> = v.split('.').collect();
    let semver = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (semver && s == good_sha && u == url_for(&v)["url=".len()..]).then_some(v)
}

fn line_pool() -> Vec<String> {
    let sha = sha256(&good_binary());
    let mut pool = vec![
        "version=1.2.3".into(),
        "version=10.20.30".into(),
        "version=1.2".into(),
        "version=a.b.c".into(),
        "version=../x".into(),
        "version=".into(),
        format!("sha256={sha}"),
        format!("sha256={}", sha.to_uppercase()),
        format!("sha256={}", &sha[..63]),
        format!("sha256={}", "0".repeat(64)),
        url_for("1.2.3"),
        url_for("10.20.30"),
        url_for("1.2.4"),
        "url=http://github.com/x".into(),
        "# comment".into(),
        String::new(),
        "garbage".into(),
        " version=1.2.3".into(),
    ];
    pool.push(format!("{}\r", pool[0]));
    pool
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: cases(),
        ..ProptestConfig::default()
    })]
    #[test]
    fn an_arbitrary_lock_is_refused_cleanly_or_accepted_as_pinned(
        seed in prop_oneof![1 => Just(None), 2 => Just(Some("1.2.3")), 2 => Just(Some("10.20.30"))],
        picks in prop::collection::vec(prop_oneof![4 => 14usize..16, 1 => 0usize..19], 0..5),
        trailing_newline in any::<bool>(),
    ) {
        if supported() {
            let pool = line_pool();
            let rig = Rig::good();
            let sha = sha256(&rig.good);
            let mut lines: Vec<String> = Vec::new();
            if let Some(v) = seed {
                lines.extend([format!("version={v}"), format!("sha256={sha}"), url_for(v)]);
            }
            lines.extend(picks.iter().map(|&i| pool[i].clone()));
            let mut text = lines.join("\n");
            if trailing_newline { text.push('\n'); }
            rig.write_lock(&text);
            let r = rig.fetch();
            match lock_is_valid(&text, &sha) {
                Some(v) => {
                    prop_assert_eq!(r.code, 0, "{}: {}", text, r.err);
                    prop_assert_eq!(&r.out, &format!("{}/{v}/armature-monitor\n", rig.cache().display()));
                    prop_assert_eq!(&r.err, "");
                    let installed = std::fs::read(r.out.trim_end()).unwrap();
                    prop_assert_eq!(sha256(&installed), sha);
                }
                None => {
                    prop_assert_eq!(r.code, 1, "{}", text);
                    prop_assert_eq!(&r.out, "");
                    prop_assert!(r.err.starts_with("armature-monitor: ") && r.err.matches('\n').count() == 1, "{:?}", r.err);
                }
            }
        }
    }
}

#[test]
fn without_test_mode_the_test_base_is_ignored() {
    need_darwin!();
    let rig = Rig::good();
    rig.install();
    let before = rig.fx.requests();
    // Installed already, so nothing is fetched. With the gate working the bogus base is never
    // looked at; if TEST_MODE stopped gating it, "8080" would be refused.
    for mode in ["0", "", "true"] {
        let env = [
            ("ARMATURE_MONITOR_TEST_MODE", mode),
            ("ARMATURE_MONITOR_TEST_RELEASE_BASE", "8080"),
        ];
        let r = rig.run("bootstrap.sh", &["fetch"], "", &env);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "mode {mode:?}");
        assert_eq!(r.out, format!("{}\n", rig.bin().display()), "mode {mode:?}");
    }
    assert_eq!(rig.fx.requests(), before);
}

/// The production download line cannot run without the network, so its hardening is checked
/// as text: the flags must sit on the same curl command as the pinned `$url`.
#[test]
fn the_production_download_is_https_only_capped_and_the_only_other_curl_is_gated() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin/scripts/bootstrap.sh");
    let text = std::fs::read_to_string(path).unwrap();
    let joined = text.replace("\\\n", " ");
    let norm = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let curls: Vec<String> = joined
        .lines()
        .map(norm)
        .filter(|l| l.contains(" curl "))
        .collect();
    assert_eq!(curls.len(), 2, "{curls:?}");
    let secure = curls
        .iter()
        .find(|l| l.contains("--proto '=https'"))
        .expect("secure curl");
    let secure_flags = [
        "env -i PATH=\"$PATH\" HOME=\"$HOME\" curl -q --fail ",
        " --proto '=https' ",
        " --proto-redir '=https' ",
        " --tlsv1.2 ",
        " --max-filesize \"$MAX_BYTES\" ",
        " --max-time \"$MAX_TIME\" ",
        " -- \"$url\" ",
    ];
    for flag in secure_flags {
        assert!(secure.contains(flag), "{flag:?} missing from {secure}");
    }
    // The caps those flags use.
    let lines: Vec<String> = text.lines().map(norm).collect();
    assert_eq!(
        lines.iter().filter(|l| *l == "MAX_BYTES=67108864").count(),
        1
    );
    assert_eq!(lines.iter().filter(|l| *l == "MAX_TIME=90").count(), 1);
    // The other curl is plain http, loopback-only, and only reached when secure=0.
    let other = curls.iter().find(|l| *l != secure).unwrap();
    assert!(
        other.contains("--proto '=http' ") && !other.contains("https"),
        "{other}"
    );
    assert_eq!(text.matches("secure=0").count(), 1);
    let gate = "if [ \"${ARMATURE_MONITOR_TEST_MODE:-}\" = 1 ] && [ -n \"${ARMATURE_MONITOR_TEST_RELEASE_BASE:-}\" ]; then";
    let block = text.split(gate).nth(1).expect("the TEST_MODE gate");
    let block = &block[..block.find("\nfi\n").unwrap()];
    assert!(block.contains("secure=0") && block.contains("http://127.0.0.1:"));
    assert!(text.contains("if [ \"$secure\" = 1 ]; then"));
}

#[test]
fn a_symlinked_last_refusal_is_replaced_not_followed() {
    need_darwin!();
    let rig = Rig::good();
    let target = rig.tmp.path().join("precious");
    std::fs::write(&target, "armature-monitor: planted\n").unwrap();
    std::fs::create_dir_all(rig.home.join("Library/Caches")).unwrap();
    private_dir(&rig.cache());
    std::os::unix::fs::symlink(&target, rig.cache().join("last-refusal")).unwrap();
    let generic =
        "No armature-monitor is running for this project. Start a new session to start one.\n";
    assert_eq!(
        rig.run("open.sh", &[], "", &[]).out,
        generic,
        "a symlink is not trusted"
    );
    let mut bad = rig.good.clone();
    bad.push(b'#');
    rig.fx.set(Serve::Body(bad));
    assert_eq!(rig.fetch().refusal_line(), REFUSED_HASH);
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "armature-monitor: planted\n"
    );
    // mv replaced the link itself with a regular file holding the line.
    let link = rig.cache().join("last-refusal");
    assert!(!std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        rig.run("open.sh", &[], "", &[]).out,
        format!("{REFUSED_HASH}\n")
    );
}

#[test]
fn a_symlinked_binary_is_refused_and_replaced_without_touching_its_target() {
    need_darwin!();
    let rig = Rig::good();
    rig.install();
    // The target hashes to the pin, so only the symlink check can refuse it.
    let target = rig.tmp.path().join("other-binary");
    std::fs::copy(rig.bin(), &target).unwrap();
    let before = std::fs::metadata(&target).unwrap().modified().unwrap();
    std::fs::remove_file(rig.bin()).unwrap();
    std::os::unix::fs::symlink(&target, rig.bin()).unwrap();
    let c = rig.cached();
    assert_eq!((c.code, c.out.as_str()), (1, ""));
    let before_requests = rig.fx.requests();
    let r = rig.fetch();
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(rig.fx.requests(), before_requests + 1);
    assert!(!std::fs::symlink_metadata(rig.bin())
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read(rig.bin()).unwrap(), rig.good);
    assert_eq!(std::fs::read(&target).unwrap(), rig.good);
    assert_eq!(
        std::fs::metadata(&target).unwrap().modified().unwrap(),
        before
    );
}
