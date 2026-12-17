//! The binary: the MCP server of the library on stdio, and its commands.
//!
//! The logs go to stderr, at INFO unless `RUST_LOG` says otherwise (criteria 9.1 and 9.5),
//! and stdout carries nothing but the messages of the protocol (criterion 1.4). The server
//! ends when stdin ends or when it is interrupted, with exit code 0 both times (criteria 9.3
//! and 9.4), and with code 1 when the SDK reports an error, as v0.2.1 does.
//!
//! Without an argument the binary serves on stdio. `--version` and `--help` print and exit
//! with code 0. `setup` is the installer and `update` the updater (the spec `agent-setup`,
//! Requirements 5 and 8). Any other argument prints one line on stderr and exits with code
//! 2, without starting the server (Requirement 12 of the spec `agent-setup`).

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use rmcp::service::{QuitReason, ServerInitializeError, serve_server};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use ragflow_claude_mcp::config::ProcessEnv;
use ragflow_claude_mcp::mcp::{RagflowMcp, SharedState};
use ragflow_claude_mcp::setup::ui;
use ragflow_claude_mcp::setup::update_check;
use ragflow_claude_mcp::validation::redact;
use ragflow_claude_mcp::{UNKNOWN_ARGUMENT_TEXT, help_text, version_text};

/// The exit code of an argument that is not a command (criterion 12.3).
const EXIT_CODE_BAD_ARGUMENT: u8 = 2;

fn main() -> ExitCode {
    // `args_os`: an argument that is not text is an unknown argument like any other, and
    // must not end the process before it has said so.
    match std::env::args_os().nth(1) {
        None => serve_on_stdio(),
        Some(argument) => match argument.to_str() {
            Some("--version") | Some("-V") => print_out(version_text()),
            Some("--help") | Some("-h") => print_out(help_text()),
            Some("setup") => run_setup(),
            Some("update") => run_update(),
            _ => bad_argument(),
        },
    }
}

/// Prints `text` on stdout and gives the exit code of a command that succeeded. A stdout
/// that cannot be written, such as a pipe that closed, is not an error.
fn print_out(text: String) -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

/// Prints the line of an unknown argument on stderr, without the argument, and gives the
/// exit code (criterion 12.3).
fn bad_argument() -> ExitCode {
    eprintln!("{UNKNOWN_ARGUMENT_TEXT}");
    ExitCode::from(EXIT_CODE_BAD_ARGUMENT)
}

/// `setup`: the installer, with its exit code (criterion 5.9). The arguments after it are
/// internal, for the install command and for the tests, and are hidden from `--help`; one
/// that is not known prints the fixed sentence on stderr and gives the code of a bad
/// argument (criterion 5.8). Nothing typed after `setup` is printed back, so that an
/// argument which carries a secret stays secret.
fn run_setup() -> ExitCode {
    let rest: Vec<String> = std::env::args_os()
        .skip(2)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    match ui::SetupArgs::parse(&rest) {
        Ok(args) => ExitCode::from(ui::run(args)),
        Err(_) => {
            eprintln!("{}", ui::text::BAD_ARGUMENT);
            ExitCode::from(EXIT_CODE_BAD_ARGUMENT)
        }
    }
}

/// `update`: the updater, with its exit code (criterion 5.9). The arguments after it are
/// internal, for the restart after an update and for the tests, and are hidden from
/// `--help`; one that is not known prints the fixed sentence on stderr and gives the code
/// of a bad argument (criterion 5.8). Nothing typed after `update` is printed back.
fn run_update() -> ExitCode {
    let rest: Vec<String> = std::env::args_os()
        .skip(2)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    match ui::update::UpdateArgs::parse(&rest) {
        Ok(args) => ExitCode::from(ui::update::run(args)),
        Err(_) => {
            eprintln!("{}", ui::text_update::BAD_ARGUMENT);
            ExitCode::from(EXIT_CODE_BAD_ARGUMENT)
        }
    }
}

/// Serves the tools on stdio, as without an argument, and gives the exit code. The log
/// subscriber is set up here: the commands of the binary write nothing on stderr but their
/// own text (criterion 12.4).
fn serve_on_stdio() -> ExitCode {
    // Logs go to stderr: stdout carries nothing but MCP messages (criterion 1.4).
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("INFO"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    info!(
        version = env!("CARGO_PKG_VERSION"),
        "{} started on stdio",
        env!("CARGO_PKG_NAME")
    );
    // The notice of an update (criterion 8.9) is looked up in a thread of its own, only with
    // an install record; the server does not wait for it.
    update_check::start_from_process();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            error!("Server error: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(serve());
    // Not `drop`: it waits for the tasks of the blocking pool that were started before, and a
    // read of stdin that waits for the next message never ends (tokio, `io::stdin`), so the
    // server would not exit after an interrupt.
    runtime.shutdown_background();
    code
}

/// Serves the tools on stdio until stdin ends or the server is interrupted, and gives the
/// exit code.
async fn serve() -> ExitCode {
    let state = Arc::new(SharedState::new(Arc::new(ProcessEnv)));
    // The interrupt is watched while the SDK waits for `initialize` as well: an interrupt
    // ends the server whenever it comes.
    tokio::select! {
        code = listen(RagflowMcp::new(state)) => code,
        () = interrupted() => {
            info!("Server shutdown requested");
            ExitCode::SUCCESS
        }
    }
}

/// Serves `server` on stdio until its input ends, without watching for an interrupt, and
/// gives the exit code.
async fn listen(server: RagflowMcp) -> ExitCode {
    // The SDK answers `initialize` itself before it gives the service, so stdin can end
    // first (criterion 9.3).
    //
    // The two standard streams are the stdio transport. The SDK has a function for them,
    // `rmcp::transport::io::stdio`, behind its feature `transport-io`, which the crate does
    // not turn on; the pair of the two handles is the same transport.
    let transport = (tokio::io::stdin(), tokio::io::stdout());
    let service = match serve_server(server, transport).await {
        Ok(service) => service,
        Err(ServerInitializeError::ConnectionClosed(_)) => return ExitCode::SUCCESS,
        Err(error) => return failed(&error.to_string()),
    };
    match service.waiting().await {
        Ok(QuitReason::Closed | QuitReason::Cancelled) => ExitCode::SUCCESS,
        Ok(QuitReason::JoinError(error)) | Err(error) => failed(&error.to_string()),
        Ok(reason) => failed(&format!("the SDK ended the service: {reason:?}")),
    }
}

/// Logs a failure of the server as v0.2.1 does, with the detail redacted, and gives the exit
/// code of a failure.
fn failed(detail: &str) -> ExitCode {
    error!("Server error: {}", redact(detail));
    ExitCode::FAILURE
}

/// Ends when the server is interrupted: by Ctrl+C, and on Windows by Ctrl+Break too. Either
/// ends v0.2.1, where both raise `KeyboardInterrupt`.
///
/// When the port cannot listen for an interrupt, that is logged and this never ends: a server
/// that cannot be interrupted must not end by itself.
async fn interrupted() {
    if let Err(error) = interrupt().await {
        error!("Cannot listen for an interrupt: {error}");
        std::future::pending::<()>().await;
    }
}

#[cfg(windows)]
async fn interrupt() -> std::io::Result<()> {
    let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
    let mut ctrl_break = tokio::signal::windows::ctrl_break()?;
    let event = tokio::select! {
        event = ctrl_c.recv() => event,
        event = ctrl_break.recv() => event,
    };
    event.ok_or_else(|| std::io::Error::other("the listener of the interrupt ended"))
}

#[cfg(not(windows))]
async fn interrupt() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}
