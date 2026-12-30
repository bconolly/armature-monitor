mod adapters;
mod app;
mod cli;
mod http;
mod ports;
#[cfg(test)]
#[path = "../tests/common/short_dir.rs"]
mod short_dir;

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use cli::{CliError, Command};

#[tokio::main]
async fn main() -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("HOME").map(Into::into);
    let command = match cli::parse_command(std::env::args_os().skip(1), cwd, home) {
        Ok(c) => c,
        Err(CliError::Help) => {
            println!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(CliError::Bad(why)) => {
            eprintln!("armature-monitor: {why}\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match command {
        Command::Serve(cli) => serve_classic(&cli).await,
        Command::Managed { cli, session } => serve_managed(&cli, session).await,
        // The hooks print nothing and exit 0 whatever happens: a failing monitor
        // must never block a session or put text in Claude's context.
        Command::HookSessionStart => {
            app::managed::real::hook_session_start();
            ExitCode::SUCCESS
        }
        Command::HookSessionEnd => {
            app::managed::real::hook_session_end();
            ExitCode::SUCCESS
        }
        Command::Open => {
            println!("{}", app::managed::real::open_command());
            ExitCode::SUCCESS
        }
    }
}

async fn serve_classic(cli: &cli::Cli) -> ExitCode {
    // Hints go to stderr; the launch URL is the only line written to stdout.
    let diag: http::static_files::Diag = Arc::new(Mutex::new(std::io::stderr()));
    let opener = adapters::opener::SystemOpener;
    // Optional: without it `/hook` refuses every request. Never printed or logged.
    let hook_token = std::env::var("ARMATURE_MONITOR_HOOK_TOKEN").ok();
    match app::boot::start(cli, hook_token, &opener, &mut std::io::stdout(), diag).await {
        Ok(_) => {
            // The server and the follower run as tasks until the process is stopped.
            std::future::pending::<()>().await;
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("armature-monitor: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The plugin's monitor. Stdout stays empty; stderr is null when it is started detached.
async fn serve_managed(cli: &cli::Cli, session: monitor_core::plugin::SessionId) -> ExitCode {
    use app::managed::{run, Runtime};
    let diag: http::static_files::Diag = Arc::new(Mutex::new(std::io::stderr()));
    let registry = match adapters::instance::UnixRegistry::from_env() {
        Ok(r) => r,
        Err(_) => {
            eprintln!("armature-monitor: the run directory is unusable");
            return ExitCode::FAILURE;
        }
    };
    let rt = Runtime::new(
        registry,
        Arc::new(adapters::opener::SystemOpener),
        Arc::new(adapters::clock::SystemClock),
    );
    match run(&rt, cli, session, diag).await {
        Ok(_) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("armature-monitor: {why}");
            ExitCode::FAILURE
        }
    }
}

// Here and not beside the helper, so the integration tests that include it do not run
// these again.
#[cfg(test)]
mod short_dir_tests {
    use super::short_dir::short_base;
    use proptest::prelude::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    #[test]
    fn the_short_folder_follows_the_sandbox() {
        let temp = Path::new("/tmp/claude-501");
        assert_eq!(short_base(true, temp), temp);
        assert_eq!(short_base(false, temp), Path::new("/tmp"));
    }

    proptest! {
        #[test]
        fn the_short_base_is_the_temp_path_only_when_sandboxed(
            sandboxed in any::<bool>(),
            temp in any::<Vec<u8>>(),
        ) {
            let temp = PathBuf::from(OsString::from_vec(temp));
            let want = if sandboxed { temp.clone() } else { PathBuf::from("/tmp") };
            prop_assert_eq!(short_base(sandboxed, &temp), want);
        }
    }
}
