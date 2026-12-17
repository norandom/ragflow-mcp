//! RAGFlow tools for MCP clients over stdio, and the commands of its binary.
//!
//! The crate is the Rust port of the `ragflow_claude_mcp` package (v0.2.1),
//! written after the spec in `.kiro/specs/rust-rewrite`. The modules are
//! filled in task by task; this root only declares them, and holds the texts
//! the binary prints for `--version`, `--help` and an unknown argument.

pub mod cache;
pub mod config;
pub mod deepening;
pub mod error;
pub mod mcp;
pub mod ragflow;
pub mod setup;
pub mod validation;

/// The version of the binary, as `--version` prints it: the name, the version and a
/// newline.
pub fn version_text() -> String {
    String::from(concat!(
        env!("CARGO_PKG_NAME"),
        " ",
        env!("CARGO_PKG_VERSION"),
        "\n"
    ))
}

/// The commands of the binary, as `--help` prints them.
pub fn help_text() -> String {
    String::from(concat!(
        env!("CARGO_PKG_NAME"),
        " ",
        env!("CARGO_PKG_VERSION"),
        r#"
RAGFlow tools for MCP clients.

Usage:
  ragflow-claude-mcp               Serve the tools on stdio (without an argument)
  ragflow-claude-mcp setup         Install the server into your agents (a menu)
  ragflow-claude-mcp update        Update the program to the newest release
  ragflow-claude-mcp --version     Print the version
  ragflow-claude-mcp --help        Print this help

Settings:
  RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or in the
  environment. RAGFLOW_CONFIG_PATH selects the settings file; otherwise the server
  reads config.json from its working directory.
  README.md lists the other settings, the tools and the clients.
"#
    ))
}

/// The one line the binary prints on stderr for an argument that is not one of its commands
/// (criterion 12.3 of the spec `agent-setup`). It names no argument, so that an argument
/// which carries a secret is not printed back.
pub const UNKNOWN_ARGUMENT_TEXT: &str = "ragflow-claude-mcp: that is not a command it knows, so the server was not started. Run 'ragflow-claude-mcp --help' for what it takes.";
