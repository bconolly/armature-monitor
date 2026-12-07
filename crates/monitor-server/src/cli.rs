//! Command line. Hand-parsed: five flags do not need a parser dependency.

use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "usage: armature-monitor [--project DIR] [--port N] [--open] \
[--claude-home DIR] [--active-window SECONDS]";

const MAX_ACTIVE_WINDOW_SECS: u64 = 3600;

#[derive(Debug, PartialEq, Eq)]
pub struct Cli {
    pub project: PathBuf,
    /// 0 picks a free port.
    pub port: u16,
    pub open: bool,
    pub claude_home: PathBuf,
    pub active_window_secs: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CliError {
    Help,
    /// What was wrong, without echoing the argument.
    Bad(&'static str),
}

/// `cwd` and `home` are passed in so the parse needs no environment.
pub fn parse<I>(args: I, cwd: PathBuf, home: Option<PathBuf>) -> Result<Cli, CliError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut project = cwd;
    let mut port = 0u16;
    let mut open = false;
    let mut claude_home = home.map(|h| h.join(".claude"));
    let mut window = 30u64;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |what: &'static str| it.next().ok_or(CliError::Bad(what));
        match arg.to_str() {
            Some("--help" | "-h") => return Err(CliError::Help),
            Some("--open") => open = true,
            Some("--project") => project = PathBuf::from(value("--project needs a directory")?),
            Some("--claude-home") => {
                claude_home = Some(PathBuf::from(value("--claude-home needs a directory")?));
            }
            Some("--port") => {
                port = value("--port needs a number")?
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or(CliError::Bad("--port must be 0 to 65535"))?;
            }
            Some("--active-window") => {
                window = value("--active-window needs a number")?
                    .to_str()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| (1..=MAX_ACTIVE_WINDOW_SECS).contains(n))
                    .ok_or(CliError::Bad("--active-window must be 1 to 3600 seconds"))?;
            }
            _ => return Err(CliError::Bad("unknown argument")),
        }
    }
    Ok(Cli {
        project,
        port,
        open,
        claude_home: claude_home.ok_or(CliError::Bad("no home directory: pass --claude-home"))?,
        active_window_secs: window,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn run(args: &[&str]) -> Result<Cli, CliError> {
        parse(
            args.iter().map(OsString::from),
            PathBuf::from("/cwd"),
            Some(PathBuf::from("/home/u")),
        )
    }

    #[test]
    fn defaults() {
        assert_eq!(
            run(&[]),
            Ok(Cli {
                project: "/cwd".into(),
                port: 0,
                open: false,
                claude_home: "/home/u/.claude".into(),
                active_window_secs: 30,
            })
        );
    }

    #[test]
    fn every_flag_is_read() {
        let c = run(&[
            "--project",
            "/p",
            "--port",
            "7000",
            "--open",
            "--claude-home",
            "/h",
            "--active-window",
            "5",
        ])
        .unwrap();
        assert_eq!(
            (
                c.project,
                c.port,
                c.open,
                c.claude_home,
                c.active_window_secs
            ),
            ("/p".into(), 7000, true, "/h".into(), 5)
        );
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        for args in [
            &["--port"][..],
            &["--port", "70000"],
            &["--port", "x"],
            &["--active-window", "0"],
            &["--active-window", "99999"],
            &["--project"],
            &["--nope"],
            &["stray"],
        ] {
            assert!(matches!(run(args), Err(CliError::Bad(_))), "{args:?}");
        }
        assert_eq!(run(&["--help"]), Err(CliError::Help));
    }

    #[test]
    fn without_a_home_the_claude_home_flag_is_required() {
        let no_home = |a: &[&str]| parse(a.iter().map(OsString::from), "/c".into(), None);
        assert!(matches!(no_home(&[]), Err(CliError::Bad(_))));
        assert!(no_home(&["--claude-home", "/h"]).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_argument_is_refused() {
        use std::os::unix::ffi::OsStringExt;
        let r = parse([OsString::from_vec(vec![0xff])], "/c".into(), None);
        assert!(matches!(r, Err(CliError::Bad(_))));
    }

    proptest! {
        #[test]
        fn arbitrary_arguments_never_panic(args in proptest::collection::vec(any::<String>(), 0..6)) {
            let _ = parse(args.iter().map(OsString::from), "/c".into(), None);
        }

        #[test]
        fn a_port_in_range_round_trips(p in any::<u16>()) {
            let c = run(&["--port", &p.to_string()]).unwrap();
            prop_assert_eq!(c.port, p);
        }
    }
}
