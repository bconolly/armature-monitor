//! Command line. Hand-parsed: five flags do not need a parser dependency.

use std::ffi::OsString;
use std::path::PathBuf;

use monitor_core::plugin::SessionId;

pub const USAGE: &str = "usage: armature-monitor [--project DIR] [--port N] [--open] \
[--claude-home DIR] [--active-window SECONDS]\n       \
armature-monitor serve --managed --session ID [--project DIR] [--port N] \
[--claude-home DIR] [--active-window SECONDS]\n       \
armature-monitor hook session-start|session-end\n       armature-monitor open";

const MAX_ACTIVE_WINDOW_SECS: u64 = 3600;
pub const DEFAULT_ACTIVE_WINDOW_SECS: u64 = 30;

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

/// What one invocation asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// The classic foreground monitor.
    Serve(Cli),
    /// The monitor the plugin starts detached. `cli.open` is always true: the
    /// page opens by itself.
    Managed {
        cli: Cli,
        session: SessionId,
    },
    HookSessionStart,
    HookSessionEnd,
    Open,
}

/// Picks the subcommand from the first argument, or falls back to the classic
/// flags. Every argument is checked and none is echoed in an error.
pub fn parse_command(
    args: impl IntoIterator<Item = OsString>,
    cwd: PathBuf,
    home: Option<PathBuf>,
) -> Result<Command, CliError> {
    let args: Vec<OsString> = args.into_iter().collect();
    let rest = |n: usize| args.get(n..).unwrap_or_default();
    match args.first().and_then(|a| a.to_str()) {
        Some("hook") => match (rest(1), rest(1).first().and_then(|a| a.to_str())) {
            ([_], Some("session-start")) => Ok(Command::HookSessionStart),
            ([_], Some("session-end")) => Ok(Command::HookSessionEnd),
            ([_], Some("--help" | "-h")) => Err(CliError::Help),
            _ => Err(CliError::Bad("hook takes session-start or session-end")),
        },
        Some("open") => match rest(1) {
            [] => Ok(Command::Open),
            [a] if matches!(a.to_str(), Some("--help" | "-h")) => Err(CliError::Help),
            _ => Err(CliError::Bad("open takes no arguments")),
        },
        Some("serve") => parse_managed(rest(1), cwd, home),
        _ => parse(args, cwd, home).map(Command::Serve),
    }
}

fn parse_managed(
    args: &[OsString],
    cwd: PathBuf,
    home: Option<PathBuf>,
) -> Result<Command, CliError> {
    let (mut managed, mut session, mut other) = (false, None, Vec::new());
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--managed") if !managed => managed = true,
            Some("--session") if session.is_none() => {
                let id = it
                    .next()
                    .and_then(|v| v.to_str())
                    .and_then(SessionId::parse);
                session = Some(id.ok_or(CliError::Bad(
                    "--session needs 1 to 64 letters, digits or hyphens",
                ))?);
            }
            Some("--managed" | "--session") => {
                return Err(CliError::Bad("a flag was given twice"));
            }
            // A value is never mistaken for one of ours, whatever it spells.
            Some("--project" | "--claude-home" | "--port" | "--active-window") => {
                other.push(arg.clone());
                other.extend(it.next().cloned());
            }
            _ => other.push(arg.clone()),
        }
    }
    let mut cli = parse(other, cwd, home)?;
    match (managed, session) {
        (true, Some(session)) => {
            cli.open = true;
            Ok(Command::Managed { cli, session })
        }
        _ => Err(CliError::Bad("serve needs --managed and --session")),
    }
}

impl Command {
    /// The argument list that parses back to this command.
    pub fn to_args(&self) -> Vec<OsString> {
        let own = |s: &str| OsString::from(s);
        match self {
            Command::HookSessionStart => vec![own("hook"), own("session-start")],
            Command::HookSessionEnd => vec![own("hook"), own("session-end")],
            Command::Open => vec![own("open")],
            Command::Serve(cli) => cli.to_args(cli.open),
            Command::Managed { cli, session } => {
                let mut v = vec![own("serve"), own("--managed"), own("--session")];
                v.push(own(session.as_str()));
                v.extend(cli.to_args(false));
                v
            }
        }
    }
}

impl Cli {
    fn to_args(&self, open: bool) -> Vec<OsString> {
        let mut v: Vec<OsString> = vec!["--project".into(), self.project.clone().into()];
        v.extend(["--port".into(), self.port.to_string().into()]);
        v.extend(["--claude-home".into(), self.claude_home.clone().into()]);
        v.extend([
            "--active-window".into(),
            self.active_window_secs.to_string().into(),
        ]);
        if open {
            v.push("--open".into());
        }
        v
    }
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
    let mut window = DEFAULT_ACTIVE_WINDOW_SECS;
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

    fn command(args: &[&str]) -> Result<Command, CliError> {
        parse_command(
            args.iter().map(OsString::from),
            PathBuf::from("/cwd"),
            Some(PathBuf::from("/home/u")),
        )
    }

    #[test]
    fn the_subcommands_are_read() {
        assert_eq!(
            command(&["hook", "session-start"]),
            Ok(Command::HookSessionStart)
        );
        assert_eq!(
            command(&["hook", "session-end"]),
            Ok(Command::HookSessionEnd)
        );
        assert_eq!(command(&["open"]), Ok(Command::Open));
        assert!(matches!(
            command(&["--project", "/p"]),
            Ok(Command::Serve(_))
        ));
    }

    #[test]
    fn managed_mode_implies_open_and_keeps_the_session() {
        let c = command(&[
            "serve",
            "--managed",
            "--session",
            "abc-1",
            "--project",
            "/p",
        ]);
        let Ok(Command::Managed { cli, session }) = c else {
            panic!("{c:?}")
        };
        assert!(cli.open);
        assert_eq!((cli.project, session.as_str()), ("/p".into(), "abc-1"));
    }

    #[test]
    fn a_flag_value_that_spells_one_of_ours_stays_a_value() {
        let c = command(&[
            "serve",
            "--managed",
            "--session",
            "s",
            "--project",
            "--managed",
        ]);
        let Ok(Command::Managed { cli, .. }) = c else {
            panic!("{c:?}")
        };
        assert_eq!(cli.project, PathBuf::from("--managed"));
    }

    #[test]
    fn help_is_asked_of_each_subcommand() {
        assert_eq!(command(&["hook", "--help"]), Err(CliError::Help));
        assert_eq!(command(&["hook", "-h"]), Err(CliError::Help));
        assert_eq!(command(&["open", "-h"]), Err(CliError::Help));
        assert_eq!(command(&["open", "--help"]), Err(CliError::Help));
    }

    #[test]
    fn subcommands_refuse_stray_and_missing_pieces() {
        for args in [
            &["hook"][..],
            &["hook", "session-start", "x"],
            &["hook", "nope"],
            &["open", "x"],
            &["serve"],
            &["serve", "--managed"],
            &["serve", "--session", "s"],
            &["serve", "--managed", "--session"],
            &["serve", "--managed", "--session", "bad id"],
            &["serve", "--managed", "--session", &"a".repeat(65)],
            &["serve", "--managed", "--managed", "--session", "s"],
            &["serve", "--managed", "--session", "s", "--session", "t"],
            &["serve", "--managed", "--session", "s", "--nope"],
        ] {
            assert!(matches!(command(args), Err(CliError::Bad(_))), "{args:?}");
        }
    }

    #[test]
    fn classic_flags_still_parse_unchanged_through_the_dispatcher() {
        let c = command(&["--project", "/p", "--open"]);
        assert_eq!(
            c,
            Ok(Command::Serve(Cli {
                project: "/p".into(),
                port: 0,
                open: true,
                claude_home: "/home/u/.claude".into(),
                active_window_secs: 30
            }))
        );
    }

    proptest! {
        #[test]
        fn arbitrary_arguments_never_panic(args in proptest::collection::vec(any::<String>(), 0..6)) {
            let _ = parse(args.iter().map(OsString::from), "/c".into(), None);
        }

        #[test]
        fn commands_never_panic_on_any_arguments(args in proptest::collection::vec(
            prop_oneof![
                Just("hook".to_string()), Just("open".to_string()), Just("serve".to_string()),
                Just("session-start".to_string()), Just("--managed".to_string()),
                Just("--session".to_string()), Just("--project".to_string()), any::<String>(),
            ], 0..8)) {
            let _ = parse_command(args.iter().map(OsString::from), "/c".into(), None);
        }

        #[test]
        fn every_subcommand_round_trips(
            project in "[ -~]{1,40}",
            home in "[ -~]{1,40}",
            port in any::<u16>(),
            window in 1u64..=3600,
            open in any::<bool>(),
            sid in "[A-Za-z0-9-]{1,64}",
        ) {
            let cli = Cli { project: project.into(), port, open, claude_home: home.into(),
                active_window_secs: window };
            let session = SessionId::parse(&sid).unwrap();
            let managed_cli = Cli { open: true, ..Cli { project: cli.project.clone(),
                claude_home: cli.claude_home.clone(), ..cli } };
            let again = |c: &Command| parse_command(c.to_args(), "/other".into(), None);
            for c in [Command::HookSessionStart, Command::HookSessionEnd, Command::Open,
                Command::Serve(cli),
                Command::Managed { cli: managed_cli, session }] {
                prop_assert_eq!(again(&c), Ok(c));
            }
        }

        #[test]
        fn a_port_in_range_round_trips(p in any::<u16>()) {
            let c = run(&["--port", &p.to_string()]).unwrap();
            prop_assert_eq!(c.port, p);
        }
    }
}
