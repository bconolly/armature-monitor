//! The Claude Code plugin's configuration files: marketplace, manifest, hooks and the
//! open command. Fixed configuration, so there is no parser or state logic to property
//! test; each rule is a pure check over parsed data, and the example tests below feed
//! each check a corrupted copy to prove it can fail.

use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const NAME: &str = "armature-monitor";
// The only form a live run has proven (docs/dev/plugin-mechanics.md row 8): an unquoted `!`
// line with a `:*` rule. `:*` is safe because open.sh ignores all arguments, and the pre-run
// line below is pinned to carry none.
const OPEN_RULE: &str = "Bash(${CLAUDE_PLUGIN_ROOT}/scripts/open.sh:*)";
const OPEN_PRERUN: &str = "!`${CLAUDE_PLUGIN_ROOT}/scripts/open.sh`";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn json_file(p: &Path) -> Value {
    serde_json::from_str(&read(p)).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn lock_version() -> String {
    let text = read(&root().join("plugin/release.lock"));
    let v: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("version="))
        .collect();
    assert_eq!(v.len(), 1, "release.lock must hold one version= line");
    v[0].to_string()
}

fn check_marketplace(m: &Value, plugin_name: &str, base: &Path) -> Result<(), String> {
    if m["name"].as_str() != Some(NAME) {
        return Err("marketplace name".into());
    }
    if m["owner"]["name"].as_str().is_none_or(str::is_empty) {
        return Err("owner.name".into());
    }
    let plugins = m["plugins"].as_array().ok_or("plugins")?;
    if plugins.len() != 1 {
        return Err("exactly one plugin".into());
    }
    if plugins[0]["name"].as_str() != Some(plugin_name) {
        return Err("plugin name differs from plugin.json".into());
    }
    if plugins[0]["source"].as_str() != Some("./plugin") {
        return Err("source".into());
    }
    if !base.join("plugin/.claude-plugin/plugin.json").is_file() {
        return Err("source path has no plugin.json".into());
    }
    Ok(())
}

fn check_plugin(p: &Value, lock: &str) -> Result<(), String> {
    // hooks/ and commands/ load from their default places; a key here would declare them twice.
    let keys = p.as_object().ok_or("object")?;
    if keys
        .keys()
        .any(|k| !["name", "version", "description", "author"].contains(&k.as_str()))
    {
        return Err("unexpected key".into());
    }
    let name = p["name"].as_str().ok_or("name")?;
    if name != NAME || name.starts_with("claude-") || name.starts_with("anthropic-") {
        return Err("name".into());
    }
    if p["version"].as_str() != Some(lock) {
        return Err("version differs from release.lock".into());
    }
    if p["description"].as_str().is_none_or(str::is_empty) {
        return Err("description".into());
    }
    Ok(())
}

fn check_hooks(h: &Value, plugin_dir: &Path) -> Result<(), String> {
    let events = h["hooks"].as_object().ok_or("top-level hooks key")?;
    let mut keys: Vec<&str> = events.keys().map(String::as_str).collect();
    keys.sort_unstable();
    if keys != ["SessionEnd", "SessionStart"] {
        return Err(format!("events {keys:?}"));
    }
    for (event, script, min) in [
        ("SessionStart", "session-start.sh", 1.0),
        ("SessionEnd", "session-end.sh", 2.0),
    ] {
        let groups = events[event].as_array().ok_or("groups")?;
        if groups.len() != 1 {
            return Err(format!("{event}: one group"));
        }
        let hooks = groups[0]["hooks"].as_array().ok_or("hooks")?;
        if hooks.len() != 1 {
            return Err(format!("{event}: one hook"));
        }
        let hook = &hooks[0];
        if hook["type"].as_str() != Some("command") {
            return Err(format!("{event}: type"));
        }
        let want = format!("\"${{CLAUDE_PLUGIN_ROOT}}/scripts/{script}\"");
        if hook["command"].as_str() != Some(want.as_str()) {
            return Err(format!("{event}: command"));
        }
        match hook["timeout"].as_f64() {
            Some(t) if t >= min => {}
            _ => return Err(format!("{event}: timeout")),
        }
        let path = plugin_dir.join("scripts").join(script);
        let mode = fs::metadata(&path)
            .map_err(|e| e.to_string())?
            .permissions()
            .mode();
        if mode & 0o777 != 0o755 {
            return Err(format!("{script}: mode {mode:o}"));
        }
    }
    Ok(())
}

fn check_open(text: &str) -> Result<(), String> {
    let rest = text.strip_prefix("---\n").ok_or("front matter")?;
    let (front, body) = rest.split_once("\n---\n").ok_or("front matter end")?;
    let allowed: Vec<&str> = front
        .lines()
        .filter_map(|l| l.strip_prefix("allowed-tools:"))
        .collect();
    if allowed.len() != 1 || allowed[0].trim() != OPEN_RULE {
        return Err("allowed-tools".into());
    }
    if !front
        .lines()
        .any(|l| l.starts_with("description:") && l.len() > 14)
    {
        return Err("description".into());
    }
    let pre: Vec<&str> = body.lines().filter(|l| l.starts_with('!')).collect();
    if pre != [OPEN_PRERUN] {
        return Err(format!("pre-run lines {pre:?}"));
    }
    for bad in ["$ARGUMENTS", "http", "launch", "code="] {
        if text.contains(bad) {
            return Err(format!("contains {bad}"));
        }
    }
    Ok(())
}

fn real_plugin_name() -> String {
    json_file(&root().join("plugin/.claude-plugin/plugin.json"))["name"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn marketplace_matches_the_plugin() {
    let r = root();
    let m = json_file(&r.join(".claude-plugin/marketplace.json"));
    assert_eq!(check_marketplace(&m, &real_plugin_name(), &r), Ok(()));
}

#[test]
fn marketplace_checks_can_fail() {
    let r = root();
    let good = json_file(&r.join(".claude-plugin/marketplace.json"));
    let bad = |f: &dyn Fn(&mut Value)| {
        let mut m = good.clone();
        f(&mut m);
        check_marketplace(&m, NAME, &r).is_err()
    };
    assert!(bad(&|m| m["name"] = json!("other")));
    assert!(bad(&|m| m["owner"] = json!({})));
    assert!(bad(&|m| m["plugins"][0]["name"] = json!("x")));
    assert!(bad(&|m| m["plugins"][0]["source"] = json!("plugin")));
    assert!(bad(&|m| m["plugins"][0]["source"] = json!("./nope")));
    assert!(bad(&|m| m["plugins"] = json!([])));
}

#[test]
fn plugin_json_is_minimal_and_pinned_to_the_lock() {
    let p = json_file(&root().join("plugin/.claude-plugin/plugin.json"));
    assert_eq!(check_plugin(&p, &lock_version()), Ok(()));
}

#[test]
fn plugin_checks_can_fail() {
    let good = json_file(&root().join("plugin/.claude-plugin/plugin.json"));
    let lock = lock_version();
    let bad = |f: &dyn Fn(&mut Value)| {
        let mut p = good.clone();
        f(&mut p);
        check_plugin(&p, &lock).is_err()
    };
    assert!(bad(&|p| p["name"] = json!("claude-monitor")));
    assert!(bad(&|p| p["name"] = json!("anthropic-monitor")));
    assert!(bad(&|p| p["version"] = json!("9.9.9")));
    assert!(bad(&|p| p["description"] = json!("")));
    assert!(bad(&|p| p["hooks"] = json!("./hooks/hooks.json")));
    assert!(bad(&|p| p["commands"] = json!("./commands")));
}

#[test]
fn hooks_run_the_executable_scripts_with_timeouts() {
    let r = root();
    let h = json_file(&r.join("plugin/hooks/hooks.json"));
    assert_eq!(check_hooks(&h, &r.join("plugin")), Ok(()));
}

#[test]
fn hooks_checks_can_fail() {
    let r = root();
    let plugin = r.join("plugin");
    let good = json_file(&plugin.join("hooks/hooks.json"));
    let bad = |f: &dyn Fn(&mut Value)| {
        let mut h = good.clone();
        f(&mut h);
        check_hooks(&h, &plugin).is_err()
    };
    let cmd = |e: &str| format!("/hooks/{e}/0/hooks/0/command");
    assert!(bad(&|h| *h.pointer_mut(&cmd("SessionStart")).unwrap() =
        json!("${CLAUDE_PLUGIN_ROOT}/scripts/session-start.sh")));
    assert!(bad(&|h| *h.pointer_mut(&cmd("SessionEnd")).unwrap() =
        json!("\"${CLAUDE_PLUGIN_ROOT}/scripts/open.sh\"")));
    assert!(bad(&|h| {
        h["hooks"]["SessionStart"][0]["hooks"][0]
            .as_object_mut()
            .unwrap()
            .remove("timeout");
    }));
    assert!(bad(
        &|h| h["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"] = json!(1)
    ));
    assert!(bad(
        &|h| h["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"] = json!("5")
    ));
    assert!(bad(&|h| h["hooks"]["Stop"] = json!([])));
    assert!(bad(&|h| *h
        .pointer_mut("/hooks/SessionEnd/0/hooks/0/type")
        .unwrap() = json!("http")));
    assert!(bad(&|h| h["hooks"] = json!(null)));
}

#[test]
fn open_command_is_pinned_and_argument_free() {
    let text = read(&root().join("plugin/commands/open.md"));
    assert_eq!(check_open(&text), Ok(()));
}

#[test]
fn open_checks_can_fail() {
    let good = read(&root().join("plugin/commands/open.md"));
    let bad = |from: &str, to: &str| {
        assert!(good.contains(from), "fixture lacks {from}");
        check_open(&good.replace(from, to)).is_err()
    };
    assert!(bad(OPEN_RULE, "Bash"));
    assert!(bad(OPEN_RULE, "Bash(*)"));
    assert!(bad(
        OPEN_RULE,
        "Bash(${CLAUDE_PLUGIN_ROOT}/scripts/open.sh)"
    ));
    assert!(bad(OPEN_RULE, &format!("{OPEN_RULE}, Read")));
    assert!(bad(OPEN_RULE, "Bash(${CLAUDE_PLUGIN_ROOT}/scripts/*:*)"));
    assert!(bad(
        OPEN_PRERUN,
        "!`${CLAUDE_PLUGIN_ROOT}/scripts/open.sh $ARGUMENTS`"
    ));
    assert!(bad(
        OPEN_PRERUN,
        "!`${CLAUDE_PLUGIN_ROOT}/scripts/open.sh now`"
    ));
    assert!(bad(
        OPEN_PRERUN,
        "!`\"${CLAUDE_PLUGIN_ROOT}/scripts/open.sh\"`"
    ));
    assert!(check_open(&format!("{good}\nSee http://x")).is_err());
    assert!(check_open(&format!("{good}\nlaunch it")).is_err());
    assert!(check_open(&format!("{good}\ncode=1")).is_err());
    assert!(check_open("no front matter").is_err());
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        out.push(p.clone());
        if p.is_dir() && !fs::symlink_metadata(&p).unwrap().file_type().is_symlink() {
            walk(&p, out);
        }
    }
}

#[test]
fn no_plugin_file_is_a_symlink() {
    let r = root();
    let mut all = vec![r.join(".claude-plugin")];
    walk(&r.join(".claude-plugin"), &mut all);
    all.push(r.join("plugin"));
    walk(&r.join("plugin"), &mut all);
    for p in all {
        let t = fs::symlink_metadata(&p).unwrap().file_type();
        assert!(!t.is_symlink(), "{} is a symlink", p.display());
    }
}
