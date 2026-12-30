//! Guards on the CI workflow and dependency records, so a later edit cannot
//! quietly loosen them. Text checks on purpose: no YAML or TOML dependency.

const CI: &str = include_str!("../../../.github/workflows/ci.yml");
const RECORD: &str = include_str!("../../../docs/plan/dependencies.md");
const LOCK: &str = include_str!("../../../Cargo.lock");
const CLIENT: &str = include_str!("../../monitor-client/Cargo.toml");

/// `(file name, text)` of every workflow on disk, so a new one cannot be missed.
fn workflows() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows");
    std::fs::read_dir(dir)
        .expect("list the workflows")
        .map(|entry| entry.expect("workflow entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
        .map(|p| {
            let name = p
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read_to_string(&p).expect("read a workflow"))
        })
        .collect()
}

/// `(owner/action, ref, trailing comment)` for every `uses:` line in any workflow.
fn uses() -> Vec<(String, String, String)> {
    workflows()
        .iter()
        .flat_map(|(_, text)| text.lines())
        .filter_map(|line| line.split_once("uses:"))
        .map(|(_, rest)| {
            let (target, comment) = rest.split_once('#').unwrap_or((rest, ""));
            let (action, sha) = target.trim().split_once('@').expect("uses without @ref");
            (action.into(), sha.into(), comment.trim().into())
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
        // One action may be pinned at two commits, each with its own row.
        let recorded = RECORD
            .lines()
            .any(|l| l.starts_with(&format!("| {action} |")) && l.contains(&sha));
        assert!(
            recorded,
            "dependencies.md does not record the full SHA of {action}"
        );
    }
}

#[test]
fn every_workflow_is_scanned_for_actions() {
    let found = |text: &str| text.lines().filter(|l| l.contains("uses:")).count();
    let all = workflows();
    for name in ["check.yml", "ci.yml", "release.yml"] {
        let text = all.iter().find(|(n, _)| n == name).map(|(_, t)| t);
        assert!(text.is_some_and(|t| found(t) > 0), "{name} is not scanned");
    }
    assert_eq!(
        uses().len(),
        all.iter().map(|(_, t)| found(t)).sum::<usize>()
    );
}

// The loopback-http override of scripts/check-release-pin.sh is for fixture tests only.
#[test]
fn no_workflow_sets_the_pin_check_test_override() {
    for (name, text) in workflows() {
        assert!(!text.contains("ARMATURE_MONITOR_TEST"), "{name}");
    }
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

/// Whether a `.gitleaksignore` line is blank, a comment, or one whole fingerprint
/// (`commit:path:rule:line`). A bare path or rule would hide every later secret there.
fn ignore_line_ok(line: &str) -> bool {
    if line.is_empty() || line.starts_with('#') {
        return true;
    }
    let parts: Vec<_> = line.split(':').collect();
    let [commit, path, rule, number] = parts[..] else {
        return false;
    };
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let rule_byte = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    commit.len() == 40
        && commit.bytes().all(hex)
        && !path.is_empty()
        && !path.contains(['*', '?'])
        && !rule.is_empty()
        && rule.bytes().all(rule_byte)
        && !number.starts_with(['0', '+'])
        && number.bytes().all(|b| b.is_ascii_digit())
        && !number.is_empty()
}

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn gitleaksignore_holds_only_comments_and_whole_fingerprints() {
    let text = include_str!("../../../.gitleaksignore");
    for line in text.lines() {
        assert!(
            ignore_line_ok(line),
            "too broad for .gitleaksignore: {line}"
        );
    }
}

#[test]
fn a_broad_ignore_entry_is_refused() {
    for line in [
        "src/lib.rs".to_string(),
        "private-key".to_string(),
        "src/lib.rs:private-key:32".to_string(),
        "0123456:src/lib.rs:private-key:32".to_string(),
        format!("{COMMIT}:src/*.rs:private-key:32"),
        format!("{COMMIT}:src/lib.rs:private-key:0"),
        format!("{COMMIT}:src/lib.rs:private-key"),
        format!("{COMMIT}:src/lib.rs:private-key:32:more"),
    ] {
        assert!(!ignore_line_ok(&line), "{line} passed");
    }
}

// A config file can allow a whole path or rule, so there must be none.
#[test]
fn there_is_no_gitleaks_config_file() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.gitleaks.toml");
    assert!(!std::path::Path::new(file).exists());
}

mod properties {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn every_whole_fingerprint_passes(
            commit in "[0-9a-f]{40}",
            path in "[^:*?\r\n]{1,40}",
            rule in "[a-z0-9-]{1,30}",
            number in 1u32..,
        ) {
            let line = format!("{commit}:{path}:{rule}:{number}");
            prop_assert!(ignore_line_ok(&line), "{}", line);
        }

        #[test]
        fn fewer_than_four_parts_never_passes(
            parts in prop::collection::vec("[0-9a-z/.*-]{1,40}", 1..4),
        ) {
            let line = parts.join(":");
            prop_assert!(!ignore_line_ok(&line), "{}", line);
        }

        #[test]
        fn an_accepted_entry_names_a_commit_and_a_line(line in "\\PC{0,80}") {
            if ignore_line_ok(&line) && !line.is_empty() && !line.starts_with('#') {
                let parts: Vec<_> = line.split(':').collect();
                prop_assert_eq!(parts.len(), 4);
                prop_assert_eq!(parts[0].len(), 40);
                prop_assert!(parts[3].parse::<u128>().map_or(true, |n| n > 0));
            }
        }
    }
}
