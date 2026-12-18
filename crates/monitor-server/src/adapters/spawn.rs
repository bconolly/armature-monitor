//! Starts the managed monitor as a detached process.
//!
//! The hook's own environment carries Claude Code's messaging token and socket,
//! so the child gets a cleared environment and nothing else, and never holds the
//! hook's pipes open. Nothing here logs the environment or the arguments.

use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::ports::Spawner;

/// The only variables the monitor needs: where the home and the run directory
/// are, how to find `open`, and the time zone for dates.
const KEPT_ENV: [&str; 4] = ["HOME", "PATH", "TMPDIR", "TZ"];

pub struct DetachedSpawner {
    program: PathBuf,
}

impl DetachedSpawner {
    pub fn new(program: PathBuf) -> Self {
        DetachedSpawner { program }
    }

    /// This same binary, for `serve --managed`.
    pub fn current_exe() -> io::Result<Self> {
        std::env::current_exe().map(Self::new)
    }
}

impl Spawner for DetachedSpawner {
    /// `process_group(0)` puts the child in a group of its own, so a signal sent
    /// to the hook's group does not reach it. A new session (`setsid`) would
    /// also drop the controlling terminal, but std reaches it only through the
    /// unsafe `pre_exec` or a new dependency, and neither is used here.
    fn spawn_detached(&self, args: &[OsString]) -> io::Result<()> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args).env_clear().current_dir("/");
        for name in KEPT_ENV {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    /// Reads descriptors 0 to 2 as lsof's `f0 n/dev/null ...` words (-Ffn: Linux lsof omits the
    /// f field under -Fn alone). lsof is not on every
    /// Linux runner; /proc says the same there.
    const FDS_PROBE: &str = "if command -v lsof >/dev/null 2>&1; then \
         FDS=$(lsof -a -p $$ -d 0,1,2 -Ffn | paste -sd' ' -); \
         else FDS=; for n in 0 1 2; do FDS=\"$FDS f$n n$(readlink /proc/$$/fd/$n)\"; done; fi";

    /// A script that records what it was given, standing in for the monitor.
    fn fake(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("fake-monitor");
        let out = dir.join("seen");
        // The descriptors are read before the report's own redirection starts.
        let script = format!(
            "#!/bin/sh\n{FDS}\n{{\nenv\n\
             echo \"ARGS=$*\"\necho \"PID=$$\"\n\
             echo \"CWD=$(pwd)\"\n\
             echo \"PGID=$(ps -o pgid= -p $$ | tr -d ' ')\"\n\
             echo \"FDS=$FDS\"\n\
             }} > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
            out.display(),
            FDS = FDS_PROBE
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn wait_for(path: &std::path::Path) -> String {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Ok(s) = std::fs::read_to_string(path) {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the fake monitor never wrote its report");
    }

    fn field<'a>(report: &'a str, name: &str) -> &'a str {
        report
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("no {name} in the report"))
    }

    #[test]
    fn the_detached_child_gets_a_cleared_environment_its_own_group_and_null_stdio() {
        // Set only in this test's process (nextest runs each test alone); the
        // child must not see it, as it must not see Claude Code's token.
        std::env::set_var("ARMATURE_TEST_SECRET", "must-not-reach-the-child");
        let dir = tempfile::tempdir().unwrap();
        let spawner = DetachedSpawner::new(fake(dir.path()));
        spawner
            .spawn_detached(&["serve".into(), "--managed".into()])
            .unwrap();
        let report = wait_for(&dir.path().join("seen"));

        let names: Vec<&str> = report
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, _)| k))
            .filter(|k| k.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
            .collect();
        // The shell adds PWD, SHLVL and `_` itself; the report's own keys are ours.
        let own = ["ARGS", "PID", "PGID", "FDS", "CWD"];
        let env: Vec<&&str> = names
            .iter()
            .filter(|k| !own.contains(k) && !["PWD", "SHLVL", "_", "OLDPWD"].contains(*k))
            .collect();
        assert!(
            env.iter().all(|k| KEPT_ENV.contains(*k)),
            "unexpected variables {env:?}"
        );
        assert!(!report.contains("must-not-reach-the-child"));

        assert_eq!(field(&report, "ARGS"), "serve --managed");
        // Not the hook's directory, which may be the project and could be unmounted.
        assert_eq!(field(&report, "CWD"), "/");
        assert_eq!(field(&report, "PGID"), field(&report, "PID"));
        let own_group = field(&report, "PGID") != std::process::id().to_string();
        assert!(own_group);
        assert!(
            field(&report, "FDS").ends_with("f0 n/dev/null f1 n/dev/null f2 n/dev/null"),
            "{report}"
        );
    }

    #[test]
    fn a_missing_program_is_an_error_not_a_panic() {
        let s = DetachedSpawner::new("/nonexistent/armature-monitor".into());
        assert!(s.spawn_detached(&[]).is_err());
    }
}
