//! Spike: proves a headless Chrome can be driven against the real server.
//! Skips with a message when no Chrome is installed, so CI without one stays green.

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::browser::{drawing_runs, plan_launch, shell_in, Browser, Launch, LaunchFlag};
use common::rig::Rig;
use proptest::prelude::*;
use serde_json::json;

#[tokio::test]
async fn headless_chrome_reads_the_live_page() {
    let Some(browser) = Browser::launch() else {
        eprintln!("SKIP browser_smoke: no Chrome found (set CHROME=/path/to/chrome)");
        return;
    };
    let rig = Rig::start();
    let mut page = browser.open(&rig.launch_url()).await;
    page.wait_for_text("Connected").await;
    // The follower starts at the end of each transcript, so write after the page connects.
    rig.append_text("working");
    page.wait_for_text("developer").await;
    rig.append_edit("src/parser.rs", "fn parse() { todo!() }");

    // DOM text, and the agent's name beside its state.
    page.wait_for_text("src/parser.rs").await;
    let text = page.text().await;
    assert!(text.contains("developer"), "{text}");

    // Accessibility tree: roles and names, not only text.
    let ax = page.ax_nodes().await;
    assert!(
        ax.iter().any(|(r, n)| r == "heading" && n == "Agents"),
        "{ax:?}"
    );
    assert!(ax.iter().any(|(r, _)| r == "status"), "{ax:?}");

    // The page updates without a reload when the transcript grows (AC-13 mechanism),
    // and the new text is the file being written (AC-6 mechanism: file plus agent).
    rig.append_edit("src/second.rs", "fn second() {}");
    page.wait_for_text("src/second.rs").await;

    // Keyboard: a tall page scrolls on PageDown, and Home takes it back (AC-13 keyboard scroll).
    page.eval("document.body.style.minHeight='5000px'; window.scrollY")
        .await;
    page.press_key("PageDown").await;
    page.wait_for_js("window.scrollY > 0").await;
    page.press_key("Home").await;
    page.wait_for_js("window.scrollY === 0").await;

    let shot = rig.dir().join("smoke.png");
    page.screenshot(&shot).await;
    let png = std::fs::read(&shot).unwrap();
    assert_eq!(&png[1..4], b"PNG");

    // The server has no favicon, so Chrome logs one 404 for it. That is the only
    // console error the S1 page may produce; any other one fails the test.
    let errors: Vec<_> = page
        .console_errors()
        .await
        .into_iter()
        .filter(|e| !e.contains("/favicon.ico"))
        .collect();
    assert!(errors.is_empty(), "console errors: {errors:?}");
}

/// A mistyped `CHROME` must fail the run loudly, not skip every browser test.
#[test]
#[should_panic(expected = "is not a file")]
fn a_bad_explicit_chrome_path_panics() {
    common::browser::resolve_chrome(Some("/no/such/chrome".into()));
}

#[test]
fn no_explicit_chrome_path_falls_back_to_the_search() {
    // Whatever the machine has, an unset variable never panics.
    let _ = common::browser::resolve_chrome(None);
}

const SINGLE_PROCESS: &str = "--single-process";
const DRAWING: [&str; 3] = [
    "--enable-unsafe-webgpu",
    "--use-webgpu-adapter=swiftshader",
    "--use-angle=swiftshader",
];

fn args_of(launch: &Launch) -> Vec<String> {
    let command = launch.command(Path::new("/tmp/profile"));
    let args = command.get_args();
    args.map(|a| a.to_string_lossy().into_owned()).collect()
}

/// Any file that exists stands for an installed shell or an explicit Chrome.
fn some_file() -> PathBuf {
    std::env::current_exe().unwrap()
}

#[test]
fn a_sandboxed_mac_launch_uses_the_pinned_shell_and_flags() {
    let shell = some_file();
    let launch = plan_launch(true, true, &[], None, &shell).unwrap();
    assert_eq!(launch.command(Path::new("/tmp/p")).get_program(), shell);
    let args = args_of(&launch);
    for flag in DRAWING.iter().chain([&SINGLE_PROCESS]) {
        assert!(args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }

    // Without a GPU the drawing flags would give it one back.
    let off = plan_launch(true, true, &[LaunchFlag::DisableGpu], None, &shell).unwrap();
    let args = args_of(&off);
    assert!(args.iter().any(|a| a == SINGLE_PROCESS), "{args:?}");
    assert!(args.iter().any(|a| a == "--disable-gpu"), "{args:?}");
    assert!(
        !args.iter().any(|a| DRAWING.contains(&a.as_str())),
        "{args:?}"
    );

    // An explicit CHROME still wins, with the same sandbox flags.
    let chrome = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let explicit = Some(chrome.clone().into_os_string());
    let launch = plan_launch(true, true, &[], explicit, &shell).unwrap();
    assert_eq!(launch.command(Path::new("/tmp/p")).get_program(), chrome);
    assert!(args_of(&launch).iter().any(|a| a == SINGLE_PROCESS));
}

#[test]
#[should_panic(expected = "scripts/get-test-chrome.sh")]
fn a_sandboxed_mac_launch_without_the_shell_fails_and_names_the_script() {
    let _ = plan_launch(true, true, &[], None, Path::new("/no/such/shell"));
}

/// A launch without its own profile would open the owner's.
#[test]
#[should_panic(expected = "profile")]
fn a_launch_without_a_profile_is_refused() {
    let explicit = Some(some_file().into_os_string());
    let launch = plan_launch(false, false, &[], explicit, &some_file()).unwrap();
    let _ = launch.command(Path::new(""));
}

proptest! {
    #[test]
    fn sandbox_flags_appear_only_on_a_sandboxed_mac(
        sandboxed in any::<bool>(),
        macos in any::<bool>(),
        explicit in any::<bool>(),
        disabled in 0usize..3,
    ) {
        let flags = vec![LaunchFlag::DisableGpu; disabled];
        let chrome: Option<OsString> = explicit.then(|| some_file().into_os_string());
        let inside = sandboxed && macos;
        let launch = plan_launch(sandboxed, macos, &flags, chrome, &some_file());
        // Only the search of the usual places can come back empty.
        prop_assert!(launch.is_some() || (!explicit && !inside));
        let Some(launch) = launch else { return Ok(()) };
        let args = args_of(&launch);
        let has = |flag: &str| args.iter().any(|a| a == flag);
        prop_assert_eq!(has(SINGLE_PROCESS), inside);
        for flag in DRAWING {
            prop_assert_eq!(has(flag), inside && disabled == 0, "{}", flag);
        }
        prop_assert!(args.iter().any(|a| a == "--user-data-dir=/tmp/profile"), "{:?}", args);
    }
}

#[test]
fn the_download_script_installs_where_the_tests_look() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = std::fs::canonicalize(root).unwrap();
    let out = std::process::Command::new("bash")
        .arg(root.join("scripts/get-test-chrome.sh"))
        .arg("--print-path")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = String::from_utf8(out.stdout).unwrap();
    assert_eq!(PathBuf::from(printed.trim_end()), shell_in(&root));
}

/// AC-65: in the macOS sandbox the drawing tests must draw, so a missing adapter is no skip there.
#[test]
fn a_sandboxed_mac_without_a_webgpu_adapter_fails_the_drawing_tests() {
    let why = drawing_runs(&json!("requestAdapter gave null"), true, true).unwrap_err();
    assert!(why.contains("requestAdapter gave null"), "{why}");
}

proptest! {
    #[test]
    fn a_drawing_test_is_skipped_only_outside_the_mac_sandbox(
        probe in prop_oneof![Just("ok".to_string()), "[a-z ]{0,30}"],
        sandboxed in any::<bool>(),
        macos in any::<bool>(),
    ) {
        let verdict = drawing_runs(&json!(probe), sandboxed, macos);
        match verdict {
            Ok(runs) => {
                prop_assert_eq!(runs, probe == "ok");
                prop_assert!(runs || !(sandboxed && macos));
            }
            Err(_) => prop_assert!(probe != "ok" && sandboxed && macos),
        }
    }
}
