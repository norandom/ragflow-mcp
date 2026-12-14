//! RAGFlow tools for MCP clients over stdio.
//!
//! The crate is the Rust port of the `ragflow_claude_mcp` package (v0.2.1),
//! written after the spec in `.kiro/specs/rust-rewrite`. The modules are
//! filled in task by task; this root only declares them.

pub mod cache;
pub mod config;
pub mod deepening;
pub mod error;
pub mod mcp;
pub mod ragflow;
pub mod validation;
