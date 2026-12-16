//! Format-preserving edits of JSON and JSONC configuration files (design.md
//! §6): every edit keeps comments, whitespace and key order, and its result is
//! re-parsed before use.

pub mod json;
