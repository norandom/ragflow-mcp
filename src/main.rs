//! Thin binary around the library.
//!
//! The stdio server is wired in task 4.4 of the rust-rewrite spec. Until then
//! the binary only proves that it starts and keeps stdout empty.

use tracing_subscriber::EnvFilter;

fn main() {
    // Logs go to stderr: stdout carries nothing but MCP messages (criterion 1.4).
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("INFO"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "{} started; the stdio server is wired in task 4.4",
        env!("CARGO_PKG_NAME")
    );
}
