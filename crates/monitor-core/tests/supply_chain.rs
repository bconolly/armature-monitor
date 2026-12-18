//! Guards on the CI workflow and dependency records, so a later edit cannot
//! quietly loosen them. Text checks on purpose: no YAML or TOML dependency.

const CI: &str = include_str!("../../../.github/workflows/ci.yml");
const RELEASE: &str = include_str!("../../../.github/workflows/release.yml");
const RECORD: &str = include_str!("../../../docs/plan/dependencies.md");
const LOCK: &str = include_str!("../../../Cargo.lock");
const CLIENT: &str = include_str!("../../monitor-client/Cargo.toml");

/// `(owner/action, ref, trailing comment)` for every `uses:` line in either workflow.
fn uses() -> Vec<(&'static str, &'static str, &'static str)> {
    CI.lines()
        .chain(RELEASE.lines())
        .filter_map(|line| line.split_once("uses:"))
        .map(|(_, rest)| {
            let (target, comment) = rest.split_once('#').unwrap_or((rest, ""));
            let (action, sha) = target.trim().split_once('@').expect("uses without @ref");
            (action, sha, comment.trim())
        })
        .collect()
}

#[test]
fn every_action_is_pinned_to_a_full_sha_and_recorded() {
    assert!(!uses().is_empty());
    for (action, sha, comment) in uses() {
        assert!(
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "{action}@{sha} is not a full commit SHA"
        );
        assert!(!comment.is_empty(), "{action} has no version comment");
        let row = RECORD
            .lines()
            .find(|l| l.starts_with(&format!("| {action} |")));
        assert!(
            row.is_some_and(|r| r.contains(sha)),
            "dependencies.md does not record the full SHA of {action}"
        );
    }
}

#[test]
fn both_workflows_are_scanned_for_actions() {
    let found = |text: &str| text.lines().filter(|l| l.contains("uses:")).count();
    assert!(found(CI) > 0 && found(RELEASE) > 0);
    assert_eq!(uses().len(), found(CI) + found(RELEASE));
}

// The loopback-http override of scripts/check-release-pin.sh is for fixture tests only.
#[test]
fn the_ci_pin_check_never_sets_the_test_override() {
    assert!(!CI.contains("ARMATURE_MONITOR_TEST"));
    assert!(!RELEASE.contains("ARMATURE_MONITOR_TEST"));
}

#[test]
fn superseded_runs_are_cancelled_per_event_and_ref() {
    let block = CI
        .split_once("\nconcurrency:\n")
        .expect("no concurrency group")
        .1;
    let block = block.split_once("\njobs:").expect("jobs follow").0;
    // Sharing a group across events would let a push run cancel the pull
    // request run, which alone checks commit size.
    assert!(block.contains("github.event_name"));
    assert!(block.contains("github.ref"));
    assert!(block.contains("cancel-in-progress:"));
}

// nextest skips doc tests, and the compile-fail guard on redacted bodies is one.
#[test]
fn doc_tests_run_as_a_gating_step() {
    let mut lines = CI.lines();
    assert!(
        lines.any(|l| l == "      - run: cargo test --locked -p monitor-core --doc"),
        "no doc test step"
    );
    // A bare one-line step: no `if` or `continue-on-error` can soften it.
    let next = lines.find(|l| !l.trim_start().starts_with('#'));
    assert!(next.is_none_or(|l| l.starts_with("      - ")), "{next:?}");
}

#[test]
fn audit_fails_on_warnings() {
    let audits: Vec<_> = CI
        .lines()
        .filter(|l| l.contains("run: cargo audit"))
        .collect();
    assert_eq!(audits.len(), 1);
    assert!(
        audits[0].ends_with("cargo audit --deny warnings"),
        "{}",
        audits[0]
    );
}

#[test]
fn runner_images_are_named_versions() {
    for line in CI
        .lines()
        .filter(|l| l.trim_start().starts_with("runs-on:"))
    {
        assert!(!line.contains("latest"), "floating runner image: {line}");
    }
}

#[test]
fn unused_proptest_features_stay_out_of_the_lock_file() {
    for name in ["borsh", "proc-macro-crate", "toml_edit", "rusty-fork"] {
        assert!(
            !LOCK.contains(&format!("name = \"{name}\"\n")),
            "{name} is back in Cargo.lock"
        );
    }
}

#[test]
fn browser_crates_are_pinned_exactly() {
    let section = CLIENT
        .split_once("[target.'cfg(target_arch = \"wasm32\")'.dependencies]")
        .expect("wasm32 section")
        .1;
    for name in [
        "wasm-bindgen",
        "js-sys",
        "wasm-bindgen-futures",
        "wgpu",
        "web-sys",
    ] {
        let line = section
            .lines()
            .find(|l| l.starts_with(&format!("{name} = ")))
            .unwrap_or_else(|| panic!("{name} is not listed"));
        assert!(line.contains("\"="), "{name} is not an exact pin: {line}");
    }
}
