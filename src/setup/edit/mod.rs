//! Format-preserving edits of JSON, JSONC and TOML configuration files
//! (design.md §6): every edit keeps comments, whitespace and key order, and
//! its result is re-parsed before use.

pub mod json;
pub mod toml;
