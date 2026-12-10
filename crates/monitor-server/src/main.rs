mod adapters;
mod app;
mod cli;
mod http;
mod ports;

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use cli::CliError;

#[tokio::main]
async fn main() -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("HOME").map(Into::into);
    let cli = match cli::parse(std::env::args_os().skip(1), cwd, home) {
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
    // Hints go to stderr; the launch URL is the only line written to stdout.
    let diag: http::static_files::Diag = Arc::new(Mutex::new(std::io::stderr()));
    let opener = adapters::opener::SystemOpener;
    // Optional: without it `/hook` refuses every request. Never printed or logged.
    let hook_token = std::env::var("ARMATURE_MONITOR_HOOK_TOKEN").ok();
    match app::boot::start(&cli, hook_token, &opener, &mut std::io::stdout(), diag).await {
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
