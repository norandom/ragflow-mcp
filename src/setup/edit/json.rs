//! JSON and JSONC edits on the `jsonc-parser` CST, ported from mmhmem
//! (`src/setup/edit/json.rs` of that project, Apache-2.0; task 2.4).
//!
//! Spec: `.kiro/specs/agent-setup`, criterion 4.1 (the installer changes only
//! its own entry, `ragflow`; every other key, comment, the whitespace and the
//! order of the keys stay as they are), criterion 4.2 (the new content of a
//! file is parsed again before it replaces the file) and criterion 4.5 (the
//! edits go through `jsonc-parser`, never through a replacement of text). The
//! library choice is in `research.md` §4 of the spec.
//!
//! Every function works on the document text in memory and never touches the
//! file system. Edits go through the concrete syntax tree
//! ([`jsonc_parser::cst::CstRootNode`]), so every byte outside the edited
//! entry (comments, whitespace, key order, trailing commas, CRLF line endings
//! and a UTF-8 byte order mark) is kept. Each result is parsed again before it
//! is returned, and a strict JSON input must still be strict JSON afterwards.
//! Errors carry a line, a column and a short fixed message, never document
//! text, because config files can hold secrets.
//!
//! A path is a list of object keys: `mcpServers` then `ragflow` for Claude
//! Desktop and Claude Code, `mcp`, `servers` then `ragflow` for OpenCode, and
//! one key of the settings file at a time (design.md §4 and §7). Arrays are
//! not edited: this crate has no array of hooks to edit.

use std::fmt;

use jsonc_parser::cst::{
    CstContainerNode, CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode,
};
use jsonc_parser::errors::{ParseError, ParseErrorKind};
use jsonc_parser::{JsonValue, ParseOptions, parse_to_value};
use serde_json::Value;

const BOM: char = '\u{feff}';

/// Whether a document is plain JSON or uses JSONC extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// Strict JSON (RFC 8259): no comments, trailing commas or other extensions.
    Json,
    /// JSON with comments or trailing commas, which strict JSON rejects. JSON5
    /// literals and missing commas are refused in both dialects.
    Jsonc,
}

/// Why a JSON edit was refused. Messages never contain document text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonEditError {
    /// The input document does not parse.
    Parse {
        /// 1-based line of the problem.
        line: usize,
        /// 1-based column of the problem.
        column: usize,
        /// Short, fixed description of the problem.
        message: String,
    },
    /// The edit produced text that does not parse (or that is no longer strict
    /// JSON when the input was); nothing should be written.
    InvalidOutput {
        /// Short, fixed description of the problem.
        message: String,
    },
    /// The path was empty.
    EmptyPath,
    /// The document's top-level value is not an object.
    RootNotObject,
    /// The key at this 0-based path index holds a value that is not an object,
    /// so the path cannot continue through it.
    NotAnObject {
        /// Index into the path of the offending key.
        index: usize,
    },
    /// The value at the path exists but is not an array. No function of this
    /// module builds this variant, because arrays are not edited here.
    NotAnArray,
    /// A number in the document cannot be represented as a JSON number
    /// (for example a hexadecimal JSONC literal).
    UnsupportedNumber,
}

impl fmt::Display for JsonEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse {
                line,
                column,
                message,
            } => write!(
                f,
                "not valid JSON (line {line}, column {column}: {message})"
            ),
            Self::InvalidOutput { message } => {
                write!(f, "the edited JSON would not be valid: {message}")
            }
            Self::EmptyPath => write!(f, "no key was given to edit"),
            Self::RootNotObject => write!(f, "the top-level JSON value is not an object"),
            Self::NotAnObject { index } => {
                write!(f, "key number {} in the path is not an object", index + 1)
            }
            Self::NotAnArray => write!(f, "the value at the path is not a list"),
            Self::UnsupportedNumber => write!(f, "a number in the file is not plain JSON"),
        }
    }
}

impl std::error::Error for JsonEditError {}

/// Reports whether `input` is strict JSON or needs the JSONC parser.
///
/// Callers use this to avoid introducing JSONC features into a `.json` file.
pub fn dialect(input: &str) -> Result<Dialect, JsonEditError> {
    let (_, body) = split_bom(input);
    if parse_to_value(body, &strict_options()).is_ok() {
        return Ok(Dialect::Json);
    }
    parse_to_value(body, &jsonc_options()).map_err(parse_error)?;
    Ok(Dialect::Jsonc)
}

/// Returns the value at `path` (a list of object keys), or `None` when any key
/// along the path is absent or a parent is not an object. An empty path
/// returns the whole document value.
///
/// The keys of an object come out sorted, at every depth: the tree does not
/// keep their order, so without the sort the value changes from one run to the
/// next. A list keeps its order. Nothing is written back with a value that came
/// from here; a new entry is built with its keys in the order the agent has.
pub fn get(input: &str, path: &[&str]) -> Result<Option<Value>, JsonEditError> {
    let (_, body) = split_bom(input);
    let root = parse_root(body)?;
    let text = if path.is_empty() {
        root.value().map(|node| node.to_string())
    } else {
        find_prop(&root, path).and_then(|prop| prop.value().map(|node| node.to_string()))
    };
    match text {
        Some(text) => value_from_text(&text).map(|mut value| {
            value.sort_all_objects();
            Some(value)
        }),
        None => Ok(None),
    }
}

/// Inserts or replaces the value at `path`, creating missing parent objects.
///
/// Only the edited entry changes: a replaced value keeps its key, comma and
/// surrounding comments, and a new entry is appended to its parent object
/// using the document's indentation, newline style and trailing-comma style.
/// Setting a value equal to the current one returns the input unchanged.
pub fn set(input: &str, path: &[&str], value: &Value) -> Result<String, JsonEditError> {
    let (bom, body) = split_bom(input);
    let root = parse_root(body)?;
    let Some((last, parents)) = path.split_last() else {
        return Err(JsonEditError::EmptyPath);
    };
    if get(input, path)?.as_ref() == Some(value) {
        return Ok(input.to_owned());
    }
    let strict = is_strict(input)?;
    let mut current = root
        .object_value_or_create()
        .ok_or(JsonEditError::RootNotObject)?;
    for (index, key) in parents.iter().enumerate() {
        match current.get(key) {
            Some(prop) => {
                current = prop
                    .object_value()
                    .ok_or(JsonEditError::NotAnObject { index })?;
            }
            None => {
                current.append(key, nested_input(&path[index + 1..], value));
                return finish(bom, &root, strict);
            }
        }
    }
    match current.get(last) {
        Some(prop) => prop.set_value(to_input(value)),
        None => {
            current.append(last, to_input(value));
        }
    }
    finish(bom, &root, strict)
}

/// Removes the entry at `path` together with its now-dangling comma and the
/// rest of its line. An absent entry (or a non-object parent) leaves the input
/// unchanged. Parent objects are kept even when they become empty.
pub fn remove(input: &str, path: &[&str]) -> Result<String, JsonEditError> {
    remove_inner(input, path, 0)
}

/// Like [`remove`], but afterwards also removes up to `max_parents` parent
/// objects along `path`, deepest first, while each is left without properties
/// or comments. Passing the [`missing_parents`] count taken before a [`set`]
/// undoes the parents that `set` created and nothing else. The top-level
/// object itself is always kept.
pub fn remove_and_prune(
    input: &str,
    path: &[&str],
    max_parents: usize,
) -> Result<String, JsonEditError> {
    remove_inner(input, path, max_parents)
}

/// Counts the parent objects of `path` that are absent, i.e. how many objects
/// [`set`] would create. Returns 0 when the parents exist or `path` is empty.
pub fn missing_parents(input: &str, path: &[&str]) -> Result<usize, JsonEditError> {
    let (_, body) = split_bom(input);
    let root = parse_root(body)?;
    let parents = path.len().saturating_sub(1);
    let Some(mut current) = root.object_value() else {
        return Ok(parents);
    };
    for (index, key) in path.iter().take(parents).enumerate() {
        match current.get(key).and_then(|prop| prop.object_value()) {
            Some(object) => current = object,
            None => return Ok(parents - index),
        }
    }
    Ok(0)
}

fn remove_inner(input: &str, path: &[&str], max_parents: usize) -> Result<String, JsonEditError> {
    let (bom, body) = split_bom(input);
    let root = parse_root(body)?;
    if path.is_empty() {
        return Err(JsonEditError::EmptyPath);
    }
    let Some(prop) = find_prop(&root, path) else {
        return Ok(input.to_owned());
    };
    let strict = is_strict(input)?;
    remove_node(prop.into());
    prune_empty_parents(&root, path, max_parents);
    finish(bom, &root, strict)
}

/// Removes up to `max_parents` parent objects along `path` (deepest first)
/// that hold nothing.
fn prune_empty_parents(root: &CstRootNode, path: &[&str], max_parents: usize) {
    for depth in (1..path.len()).rev().take(max_parents) {
        let Some(prop) = find_prop(root, &path[..depth]) else {
            return;
        };
        let Some(object) = prop.object_value() else {
            return;
        };
        if !is_bare_empty(&object) {
            return;
        }
        prop.remove();
    }
}

/// True when the object has no properties and no comments inside.
fn is_bare_empty(object: &CstObject) -> bool {
    object.properties().is_empty() && !object.children().iter().any(|child| child.is_comment())
}

/// Finds the property at `path`, or `None` when any step is missing.
fn find_prop(root: &CstRootNode, path: &[&str]) -> Option<CstObjectProp> {
    let (last, parents) = path.split_last()?;
    let mut current = root.object_value()?;
    for key in parents {
        current = current.get(key)?.object_value()?;
    }
    current.get(last)
}

/// Serializes the edited tree, re-parses it and restores the BOM.
fn finish(bom: &str, root: &CstRootNode, strict: bool) -> Result<String, JsonEditError> {
    let body = root.to_string();
    let options = if strict {
        strict_options()
    } else {
        jsonc_options()
    };
    if let Err(err) = parse_to_value(&body, &options) {
        return Err(JsonEditError::InvalidOutput {
            message: safe_message(err.kind()),
        });
    }
    Ok(format!("{bom}{body}"))
}

/// True when the input is strict JSON, so the output must stay strict.
fn is_strict(input: &str) -> Result<bool, JsonEditError> {
    Ok(dialect(input)? == Dialect::Json)
}

fn parse_root(body: &str) -> Result<CstRootNode, JsonEditError> {
    CstRootNode::parse(body, &jsonc_options()).map_err(parse_error)
}

/// Splits a leading UTF-8 BOM off; the parser does not accept one.
fn split_bom(input: &str) -> (&str, &str) {
    match input.strip_prefix(BOM) {
        Some(body) => (&input[..BOM.len_utf8()], body),
        None => ("", input),
    }
}

fn strict_options() -> ParseOptions {
    ParseOptions {
        allow_comments: false,
        allow_loose_object_property_names: false,
        allow_trailing_commas: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

/// JSONC as the agents read it: strict JSON plus comments and trailing
/// commas. The parser's wider defaults (missing commas, JSON5 literals) would
/// accept files the agents themselves reject.
fn jsonc_options() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        ..strict_options()
    }
}

/// After removing the first entry of a one-line container, drops the space
/// it leaves behind the opening bracket (`[ 2, 3]` becomes `[2, 3]`).
fn trim_after_open(container: &CstContainerNode) {
    let children = container.children();
    if let (Some(space), Some(next)) = (children.get(1), children.get(2))
        && space.is_whitespace()
        && !next.is_newline()
        && !next.is_comment()
    {
        space.clone().remove();
    }
}

/// Removes an object property or array element with its dangling comma. When
/// it sat directly after the opening bracket, the space the library leaves
/// there is removed too.
fn remove_node(node: CstNode) {
    let tight = node
        .previous_sibling()
        .is_some_and(|prev| matches!(prev.token_char(), Some('[' | '{')));
    let parent = node.parent();
    node.remove();
    if let Some(parent) = parent.filter(|_| tight) {
        trim_after_open(&parent);
    }
}

fn parse_error(err: ParseError) -> JsonEditError {
    JsonEditError::Parse {
        line: err.line_display(),
        column: err.column_display(),
        message: safe_message(err.kind()),
    }
}

/// Parser messages are fixed text except string errors, which can quote input.
fn safe_message(kind: &ParseErrorKind) -> String {
    match kind {
        ParseErrorKind::String(_) => "Invalid string literal".to_owned(),
        other => other.to_string(),
    }
}

/// Builds `{ "a": { "b": value } }` for the remaining path keys.
fn nested_input(keys: &[&str], value: &Value) -> CstInputValue {
    keys.iter().rev().fold(to_input(value), |inner, key| {
        CstInputValue::Object(vec![((*key).to_owned(), inner)])
    })
}

fn to_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(n.to_string()),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(to_input).collect()),
        Value::Object(map) => CstInputValue::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), to_input(item)))
                .collect(),
        ),
    }
}

fn value_from_text(text: &str) -> Result<Value, JsonEditError> {
    match parse_to_value(text, &jsonc_options()).map_err(parse_error)? {
        Some(value) => from_jsonc(value),
        None => Ok(Value::Null),
    }
}

fn from_jsonc(value: JsonValue<'_>) -> Result<Value, JsonEditError> {
    Ok(match value {
        JsonValue::Null => Value::Null,
        JsonValue::Boolean(b) => Value::Bool(b),
        JsonValue::String(s) => Value::String(s.into_owned()),
        JsonValue::Number(raw) => Value::Number(
            raw.parse::<serde_json::Number>()
                .map_err(|_| JsonEditError::UnsupportedNumber)?,
        ),
        JsonValue::Array(items) => Value::Array(
            items
                .into_iter()
                .map(from_jsonc)
                .collect::<Result<_, _>>()?,
        ),
        JsonValue::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(key, item)| Ok((key.into_owned(), from_jsonc(item)?)))
                .collect::<Result<_, JsonEditError>>()?,
        ),
    })
}

#[cfg(test)]
mod tests {
    //! Golden tests for the JSON and JSONC edits (task 2.4): `set` followed by
    //! `remove` is byte-identical, replacing a value touches only its span, and
    //! invalid input is reported by line and column without echoing document
    //! text.

    use super::*;
    use serde_json::json;

    /// `mcp.servers.ragflow`: the entry of OpenCode in `opencode.json`.
    const MCP_PATH: &[&str] = &["mcp", "servers", "ragflow"];

    /// `mcpServers.ragflow`: the entry of Claude Code in `~/.claude.json` and
    /// of Claude Desktop in `claude_desktop_config.json`.
    const CLAUDE_PATH: &[&str] = &["mcpServers", "ragflow"];

    /// The binary as the installer places it on Linux and macOS.
    const BINARY: &str = "/home/user/.local/bin/ragflow-claude-mcp";

    /// The settings file of the server, as the entry names it.
    const SETTINGS: &str = "/home/user/.local/state/ragflow-mcp/config.json";

    /// The entry the installer writes for OpenCode: the type, the command as a
    /// list, and the environment.
    fn opencode_entry() -> Value {
        json!({
            "type": "local",
            "command": [BINARY],
            "environment": {"RAGFLOW_CONFIG_PATH": SETTINGS}
        })
    }

    /// The entry the installer writes for Claude Code and Claude Desktop: the
    /// command, no argument, and the environment.
    fn entry() -> Value {
        json!({
            "command": BINARY,
            "args": [],
            "env": {"RAGFLOW_CONFIG_PATH": SETTINGS}
        })
    }

    /// `set` then `remove_and_prune` with the `missing_parents` count taken
    /// before `set` must give back the input; with existing parents a plain
    /// `remove` must too. Returns the text after the `set`.
    fn assert_round_trip(input: &str, path: &[&str], entry: &Value) -> String {
        assert_eq!(
            get(input, path).unwrap(),
            None,
            "fixture already has the key"
        );
        let created = missing_parents(input, path).unwrap();
        let added = set(input, path, entry).unwrap();
        assert_eq!(get(&added, path).unwrap().as_ref(), Some(entry));
        let removed = remove_and_prune(&added, path, created).unwrap();
        assert_eq!(removed, input, "round trip changed bytes; added:\n{added}");
        if created == 0 {
            assert_eq!(remove(&added, path).unwrap(), input);
        }
        added
    }

    /// Replacing the value of `path` must keep everything outside `old`'s span.
    fn assert_span_only(input: &str, path: &[&str], old: &str, value: &Value) -> String {
        let start = input.find(old).expect("old value text in fixture");
        let end = start + old.len();
        let out = set(input, path, value).unwrap();
        assert!(out.starts_with(&input[..start]), "prefix changed:\n{out}");
        assert!(out.ends_with(&input[end..]), "suffix changed:\n{out}");
        assert_eq!(get(&out, path).unwrap().as_ref(), Some(value));
        out
    }

    const COMMENTS: &str = r#"// Claude Desktop config
{
  /* servers the app starts */
  "mcpServers": {
    "other": { "command": "other" } // keep me
  },
  "theme": "dark" /* trailing block */
}
"#;

    #[test]
    fn round_trip_line_and_block_comments() {
        let added = assert_round_trip(COMMENTS, CLAUDE_PATH, &entry());
        assert!(added.contains("// keep me"));
        assert!(added.contains("/* trailing block */"));
        assert_eq!(dialect(&added).unwrap(), Dialect::Jsonc);
    }

    const ODD_WHITESPACE: &str =
        "{\n\t\"mcpServers\" :{\n\t\t\"a\"  :   1 ,\n\t\t\"b\":2\n\t} ,\n   \"x\":  true\n}";

    #[test]
    fn round_trip_odd_whitespace_uses_tab_indent() {
        let added = assert_round_trip(ODD_WHITESPACE, CLAUDE_PATH, &entry());
        assert!(added.contains("\n\t\t\"ragflow\": {"), "added:\n{added}");
    }

    const TRAILING_COMMAS: &str =
        "{\n  \"mcp\": {\n    \"servers\": {\n      \"x\": 1,\n    },\n  },\n}\n";

    #[test]
    fn round_trip_trailing_commas() {
        let added = assert_round_trip(TRAILING_COMMAS, MCP_PATH, &opencode_entry());
        assert!(added.contains("\"x\": 1,\n"), "added:\n{added}");
    }

    const CRLF: &str = "{\r\n  \"mcpServers\": {\r\n    \"a\": 1\r\n  }\r\n}\r\n";

    #[test]
    fn round_trip_crlf_keeps_crlf_in_new_entry() {
        let added = assert_round_trip(CRLF, CLAUDE_PATH, &entry());
        assert!(
            !added.replace("\r\n", "").contains('\n'),
            "bare LF in:\n{added:?}"
        );
    }

    #[test]
    fn round_trip_bom_is_kept() {
        let input = format!("\u{feff}{CRLF}");
        let added = assert_round_trip(&input, CLAUDE_PATH, &entry());
        assert!(added.starts_with('\u{feff}'));
        assert_eq!(dialect(&input).unwrap(), Dialect::Json);
    }

    #[test]
    fn round_trip_bom_with_comments_is_kept() {
        let input = format!("\u{feff}{COMMENTS}");
        let added = assert_round_trip(&input, CLAUDE_PATH, &entry());
        assert!(added.starts_with('\u{feff}'));
        assert_eq!(dialect(&added).unwrap(), Dialect::Jsonc);
        assert!(added.contains("// keep me"));
        assert!(added.contains("/* trailing block */"));
    }

    /// A document of `levels` nested objects around a leaf, and its keys.
    fn deep_document(levels: usize) -> (String, Vec<String>) {
        let keys: Vec<String> = (0..levels).map(|i| format!("k{i}")).collect();
        let mut text = String::new();
        for (depth, key) in keys.iter().enumerate() {
            let pad = "  ".repeat(depth + 1);
            text.push_str(&format!("{{\n{pad}\"{key}\": "));
        }
        text.push_str("{\n");
        text.push_str(&format!("{}\"leaf\": [1, 2]\n", "  ".repeat(levels + 1)));
        for depth in (0..=levels).rev() {
            text.push_str(&format!("{}}}\n", "  ".repeat(depth)));
        }
        (text.trim_end().to_owned() + "\n", keys)
    }

    #[test]
    fn round_trip_deep_nesting_beyond_twelve_levels() {
        let (input, keys) = deep_document(14);
        let mut path: Vec<&str> = keys.iter().map(String::as_str).collect();
        path.push("ragflow");
        let added = assert_round_trip(&input, &path, &entry());
        assert!(added.contains("\"leaf\": [1, 2]"));
        let mut leaf = path.clone();
        leaf.pop();
        leaf.push("leaf");
        assert_eq!(get(&input, &leaf).unwrap(), Some(json!([1, 2])));
    }

    #[test]
    fn round_trip_empty_object_document() {
        assert_round_trip("{}", &["ragflow"], &entry());
        assert_round_trip("{}\n", MCP_PATH, &opencode_entry());
    }

    #[test]
    fn empty_file_gets_an_object() {
        let added = set("", MCP_PATH, &opencode_entry()).unwrap();
        assert_eq!(get(&added, MCP_PATH).unwrap(), Some(opencode_entry()));
        assert_eq!(missing_parents("", MCP_PATH).unwrap(), 2);
        assert_eq!(remove_and_prune(&added, MCP_PATH, 2).unwrap(), "{}\n");
        assert_eq!(get("", MCP_PATH).unwrap(), None);
        assert_eq!(remove("", MCP_PATH).unwrap(), "");
    }

    const EMPTY_PARENT: &str =
        "{\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"mcp\": {}\n}\n";

    #[test]
    fn round_trip_empty_parent_object() {
        assert_round_trip(EMPTY_PARENT, MCP_PATH, &opencode_entry());
        assert_eq!(missing_parents(EMPTY_PARENT, MCP_PATH).unwrap(), 1);
        let added = set(EMPTY_PARENT, MCP_PATH, &opencode_entry()).unwrap();
        // Plain remove keeps the created "servers" parent.
        assert_eq!(
            get(&remove(&added, MCP_PATH).unwrap(), &["mcp", "servers"]).unwrap(),
            Some(json!({}))
        );
    }

    const OPENCODE: &str = r#"{
  "$schema": "https://opencode.ai/config.json",
  // MCP servers OpenCode starts
  "mcp": {
    "servers": {
      // the RAGFlow server
      "ragflow": { "type": "local", "command": ["old"] }, // installed 2025
      /* another server */
      "github": { "type": "remote", "url": "https://example.test" },
    },
  },
}
"#;

    #[test]
    fn replace_existing_entry_changes_only_its_span() {
        let old = r#"{ "type": "local", "command": ["old"] }"#;
        let out = assert_span_only(OPENCODE, MCP_PATH, old, &opencode_entry());
        assert!(out.contains("// the RAGFlow server\n      \"ragflow\": {"));
        assert!(out.contains("}, // installed 2025\n"));
    }

    #[test]
    fn replace_scalar_changes_only_its_span() {
        assert_span_only(COMMENTS, &["theme"], "\"dark\"", &json!("light"));
    }

    #[test]
    fn set_equal_value_is_a_no_op() {
        let current = json!({"type": "local", "command": ["old"]});
        assert_eq!(set(OPENCODE, MCP_PATH, &current).unwrap(), OPENCODE);
    }

    #[test]
    fn remove_existing_entry_keeps_neighbours_and_comments() {
        let out = remove(OPENCODE, MCP_PATH).unwrap();
        assert_eq!(get(&out, MCP_PATH).unwrap(), None);
        assert!(out.contains("// MCP servers OpenCode starts"));
        assert!(out.contains("/* another server */"));
        assert!(!out.contains("installed 2025"));
        assert!(get(&out, &["mcp", "servers", "github"]).unwrap().is_some());
    }

    #[test]
    fn remove_absent_key_returns_input() {
        for input in [COMMENTS, ODD_WHITESPACE, TRAILING_COMMAS, CRLF, "{}", ""] {
            assert_eq!(remove(input, MCP_PATH).unwrap(), input);
            assert_eq!(remove_and_prune(input, MCP_PATH, 2).unwrap(), input);
        }
        // A non-object parent means the key is absent.
        assert_eq!(remove(COMMENTS, &["theme", "x"]).unwrap(), COMMENTS);
    }

    #[test]
    fn get_reads_values_through_comments() {
        assert_eq!(
            get(OPENCODE, &["mcp", "servers", "github", "type"]).unwrap(),
            Some(json!("remote"))
        );
        assert_eq!(get(COMMENTS, &["missing", "x"]).unwrap(), None);
        assert_eq!(get(COMMENTS, &["theme", "x"]).unwrap(), None);
    }

    #[test]
    fn dialect_detects_jsonc_features() {
        assert_eq!(dialect(CRLF).unwrap(), Dialect::Json);
        assert_eq!(dialect(EMPTY_PARENT).unwrap(), Dialect::Json);
        assert_eq!(dialect(COMMENTS).unwrap(), Dialect::Jsonc);
        assert_eq!(dialect(TRAILING_COMMAS).unwrap(), Dialect::Jsonc);
    }

    #[test]
    fn strict_json_stays_strict_after_edits() {
        let added = set(EMPTY_PARENT, MCP_PATH, &opencode_entry()).unwrap();
        assert_eq!(dialect(&added).unwrap(), Dialect::Json);
        let added = set(CRLF, CLAUDE_PATH, &entry()).unwrap();
        assert_eq!(dialect(&added).unwrap(), Dialect::Json);
    }

    #[test]
    fn structural_errors() {
        assert_eq!(set("{}", &[], &entry()), Err(JsonEditError::EmptyPath));
        assert_eq!(remove("{}", &[]), Err(JsonEditError::EmptyPath));
        assert_eq!(
            set("[1]", MCP_PATH, &entry()),
            Err(JsonEditError::RootNotObject)
        );
        assert_eq!(
            set(COMMENTS, &["theme", "x"], &entry()),
            Err(JsonEditError::NotAnObject { index: 0 })
        );
    }

    #[test]
    fn invalid_input_reports_line_and_column() {
        let input = String::from("{\n  \"a\": 1,\n  \"b\" 2\n}\n");
        let err = set(&input, MCP_PATH, &opencode_entry()).unwrap_err();
        let JsonEditError::Parse { line, column, .. } = &err else {
            panic!("expected a parse error, got {err:?}");
        };
        assert_eq!((*line, *column), (3, 7));
        assert!(err.to_string().contains("line 3, column 7"));
        assert!(matches!(
            get(&input, MCP_PATH),
            Err(JsonEditError::Parse { .. })
        ));
        assert!(matches!(
            remove(&input, MCP_PATH),
            Err(JsonEditError::Parse { .. })
        ));
        assert!(matches!(dialect(&input), Err(JsonEditError::Parse { .. })));
        // A refused edit returns an error and never a half-edited text, so
        // the input is untouched.
        assert_eq!(input, "{\n  \"a\": 1,\n  \"b\" 2\n}\n");
    }

    #[test]
    fn errors_never_echo_secrets() {
        let secret = "sk-ant-SECRET0123456789";
        let inputs = [
            format!("{{\n  \"token\": \"{secret}\" \"x\"\n}}"),
            format!("{{\n  \"token\": \"{secret}\\u{{zzzz}}\"\n}}"),
            format!("{{\n  \"token\": \"{secret}"),
            format!("{{ {secret}: 1 }} {secret}"),
        ];
        for input in &inputs {
            let err = set(input, MCP_PATH, &json!(secret)).unwrap_err();
            assert!(!err.to_string().contains("SECRET"), "{err}");
            assert!(!format!("{err:?}").contains("SECRET"), "{err:?}");
        }
    }

    #[test]
    fn prune_keeps_parents_with_comments_or_other_keys() {
        let input = "{\n  \"mcp\": {\n    \"servers\": {\n      // note\n      \"ragflow\": 1\n    },\n    \"x\": 2\n  }\n}\n";
        let out = remove_and_prune(input, MCP_PATH, 2).unwrap();
        assert!(out.contains("// note"), "out:\n{out}");
        assert_eq!(get(&out, &["mcp", "x"]).unwrap(), Some(json!(2)));
        let input = "{\n  \"mcp\": {\n    \"servers\": {\n      \"ragflow\": 1\n    },\n    \"x\": 2\n  }\n}\n";
        let out = remove_and_prune(input, MCP_PATH, 2).unwrap();
        assert_eq!(out, "{\n  \"mcp\": {\n    \"x\": 2\n  }\n}\n");
    }

    #[test]
    fn golden_new_entry_follows_document_style() {
        let added = set(COMMENTS, CLAUDE_PATH, &entry()).unwrap();
        let expected = r#"// Claude Desktop config
{
  /* servers the app starts */
  "mcpServers": {
    "other": { "command": "other" }, // keep me
    "ragflow": {
      "command": "/home/user/.local/bin/ragflow-claude-mcp",
      "args": [],
      "env": {
        "RAGFLOW_CONFIG_PATH": "/home/user/.local/state/ragflow-mcp/config.json"
      }
    }
  },
  "theme": "dark" /* trailing block */
}
"#;
        assert_eq!(added, expected);

        // The keys of a new value keep the order of the value given to `set`,
        // so the entry of OpenCode is written as its own command writes it.
        let added = set(EMPTY_PARENT, MCP_PATH, &opencode_entry()).unwrap();
        let expected = r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "ragflow": {
        "type": "local",
        "command": ["/home/user/.local/bin/ragflow-claude-mcp"],
        "environment": {
          "RAGFLOW_CONFIG_PATH": "/home/user/.local/state/ragflow-mcp/config.json"
        }
      }
    }
  }
}
"#;
        assert_eq!(added, expected);

        let added = set(TRAILING_COMMAS, MCP_PATH, &json!(1)).unwrap();
        assert!(
            added.contains("\"x\": 1,\n      \"ragflow\": 1,\n    },"),
            "{added}"
        );
    }

    #[test]
    fn one_line_objects_and_parser_strictness() {
        let input = "{\"a\": 1, \"b\": 2}";
        assert_eq!(remove(input, &["a"]).unwrap(), "{\"b\": 2}");
        assert_eq!(remove(input, &["b"]).unwrap(), "{\"a\": 1}");
        // Missing commas and JSON5 literals are rejected, as the agents would.
        for bad in [
            "{\"a\": 1 \"b\": 2}",
            "{a: 1}",
            "{\"a\": 'x'}",
            "{\"a\": 0x1}",
        ] {
            assert!(
                matches!(get(bad, &["a"]), Err(JsonEditError::Parse { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn get_returns_the_keys_of_an_object_sorted() {
        let document = r#"{"z": {"b": 1, "a": 2}, "a": [3, 1], "m": 0}"#;
        for _ in 0..20 {
            let value = get(document, &[]).expect("valid").expect("a value");
            assert_eq!(value.to_string(), r#"{"a":[3,1],"m":0,"z":{"a":2,"b":1}}"#);
        }
    }
}
