//! Ported from mmhmem, `src/setup/edit/toml.rs` of that project (Apache-2.0; task 2.5).
//! TOML table edits on `toml_edit`: the `[mcp_servers.ragflow]` table of Codex
//! `config.toml` (design.md §7).
//!
//! Spec: `.kiro/specs/agent-setup`, criterion 4.1 (the installer changes only
//! its own entry, `ragflow`, and in it only the keys it owns: every other
//! key, comment, the whitespace and the order of the keys stay as they are),
//! criterion 4.2 (the new content of a file is parsed again before it
//! replaces the file) and criterion 4.5 (the edits go through `toml_edit`,
//! never through a replacement of text).
//!
//! Pure in-memory edits over `&str`: the parser finds the exact spans of a
//! table; a removal splices those lines out and an update edits the tree, so
//! every byte outside the edited keys (comments, blank lines, CRLF, order)
//! stays unchanged. Every result is re-parsed before it is returned. Errors
//! carry positions and fixed messages only; they never echo file contents
//! (which may hold tokens).
//!
//! A path is a list of keys: `mcp_servers` then `ragflow` for Codex. Arrays
//! of tables are not edited: a table at such a path is an unsupported layout.

use std::fmt;
use std::ops::Range;

use toml_edit::{Array, Document, DocumentMut, Item, Key, Table, Value};

/// Errors from the TOML editor. Messages never contain input text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TomlEditError {
    /// Invalid TOML at a 1-based line and column.
    Syntax {
        /// 1-based line of the problem.
        line: usize,
        /// 1-based column of the problem.
        column: usize,
    },
    /// A table or key is defined twice; `is_ragflow` when it names
    /// `mcp_servers` and `ragflow`.
    DuplicateTable {
        /// 1-based line of the second definition.
        line: usize,
        /// 1-based column of the second definition.
        column: usize,
        /// Whether the line names `mcp_servers` and `ragflow`.
        is_ragflow: bool,
    },
    /// The table exists as dotted keys, an inline table or an array of tables.
    UnsupportedLayout,
    /// A known field has the wrong type.
    UnexpectedType {
        /// The field: `command`, `args` or `env`.
        field: &'static str,
    },
    /// The edit would have produced invalid TOML; nothing was changed.
    InvalidOutput,
    /// An empty key path was given.
    EmptyPath,
    /// The file mixes CRLF and LF; an in-place update would rewrite them.
    MixedLineEndings,
}

impl fmt::Display for TomlEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax { line, column } => {
                write!(f, "invalid TOML at line {line}, column {column}")
            }
            Self::DuplicateTable { line, column, .. } => {
                write!(
                    f,
                    "duplicate TOML table or key at line {line}, column {column}"
                )
            }
            Self::UnsupportedLayout => f.write_str("unsupported table layout"),
            Self::UnexpectedType { field } => write!(f, "field `{field}` has an unexpected type"),
            Self::InvalidOutput => f.write_str("edit would make invalid TOML"),
            Self::EmptyPath => f.write_str("empty table path"),
            Self::MixedLineEndings => f.write_str("mixed line endings"),
        }
    }
}

impl std::error::Error for TomlEditError {}

/// The MCP server entry the installer manages in a TOML table: the shape
/// Codex accepts (design.md §7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerEntry {
    /// Executable to launch.
    pub command: String,
    /// Arguments; `None` when the entry has no `args` key, as Codex writes it.
    pub args: Option<Vec<String>>,
    /// Environment variables, in order.
    pub env: Vec<(String, String)>,
}

/// The 1-based line and column of `offset` in `input`.
fn line_col(input: &str, offset: usize) -> (usize, usize) {
    let end = offset.min(input.len());
    let end = (0..=end)
        .rev()
        .find(|i| input.is_char_boundary(*i))
        .unwrap_or(0);
    let before = &input[..end];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].chars().count() + 1)
}

/// `Syntax` or `DuplicateTable` for a document that does not parse. The
/// error carries a position and a fixed message, never the text of the line.
fn parse_error(input: &str, error: &toml_edit::TomlError) -> TomlEditError {
    let offset = error.span().map_or(0, |s| s.start);
    let (line, column) = line_col(input, offset);
    if error.message().contains("duplicate") {
        let text = input.lines().nth(line - 1).unwrap_or("");
        let flat: String = text.split_whitespace().collect();
        let is_ragflow = flat.contains("mcp_servers") && flat.contains("ragflow");
        TomlEditError::DuplicateTable {
            line,
            column,
            is_ragflow,
        }
    } else {
        TomlEditError::Syntax { line, column }
    }
}

fn parse(input: &str) -> Result<Document<&str>, TomlEditError> {
    Document::parse(input).map_err(|e| parse_error(input, &e))
}

/// Check that `input` is valid TOML (positions only in the error).
pub fn validate(input: &str) -> Result<(), TomlEditError> {
    parse(input).map(|_| ())
}

/// The `output` when it parses, `InvalidOutput` otherwise: text that an
/// agent would refuse is never returned.
fn checked(output: String) -> Result<String, TomlEditError> {
    match Document::parse(output.as_str()) {
        Ok(_) => Ok(output),
        Err(_) => Err(TomlEditError::InvalidOutput),
    }
}

/// The line ending of `input`: CRLF when it has one, else LF.
fn eol_of(input: &str) -> &'static str {
    if input.contains("\r\n") { "\r\n" } else { "\n" }
}

/// The string at `key`, `None` when the key is absent.
fn str_field(
    t: &dyn toml_edit::TableLike,
    key: &'static str,
) -> Result<Option<String>, TomlEditError> {
    match t.get(key) {
        None => Ok(None),
        Some(i) => i
            .as_str()
            .map(|s| Some(s.to_owned()))
            .ok_or(TomlEditError::UnexpectedType { field: key }),
    }
}

/// The entry as the table holds it: `args` is `None` when the key is absent.
fn entry_from(t: &dyn toml_edit::TableLike) -> Result<McpServerEntry, TomlEditError> {
    let bad = |field| TomlEditError::UnexpectedType { field };
    let mut e = McpServerEntry {
        command: str_field(t, "command")?.unwrap_or_default(),
        ..McpServerEntry::default()
    };
    if let Some(a) = t.get("args") {
        let arr = a.as_array().ok_or_else(|| bad("args"))?;
        let mut args = Vec::new();
        for v in arr {
            args.push(v.as_str().ok_or_else(|| bad("args"))?.to_owned());
        }
        e.args = Some(args);
    }
    if let Some(env) = t.get("env") {
        let tbl = env.as_table_like().ok_or_else(|| bad("env"))?;
        for (k, v) in tbl.iter() {
            let s = v.as_str().ok_or_else(|| bad("env"))?;
            e.env.push((k.to_owned(), s.to_owned()));
        }
    }
    Ok(e)
}

/// The item at `path`, `None` when a key of the path is absent.
fn item_at<'a>(root: &'a Item, path: &[&str]) -> Option<&'a Item> {
    path.iter().try_fold(root, |item, seg| item.get(*seg))
}

/// Read the table at `path` (for example `["mcp_servers", "ragflow"]`).
/// Returns `None` when it is absent. Unknown keys are ignored, and `args` is
/// `None` when the table has no `args` key.
pub fn get_table(input: &str, path: &[&str]) -> Result<Option<McpServerEntry>, TomlEditError> {
    if path.is_empty() {
        return Err(TomlEditError::EmptyPath);
    }
    let doc = parse(input)?;
    let Some(item) = item_at(doc.as_item(), path) else {
        return Ok(None);
    };
    match item.as_table_like() {
        Some(t) => entry_from(t).map(Some),
        None => Err(TomlEditError::UnsupportedLayout),
    }
}

/// End offset of the key/value lines directly under a header table
/// (sub-tables are separate regions; trailing comments stay outside).
fn body_end(table: &Table) -> usize {
    let mut end = 0;
    for (_, item) in table {
        let e = match item {
            Item::Value(v) => v.span().map_or(0, |s| s.end),
            Item::Table(t) if t.is_dotted() => body_end(t),
            _ => 0,
        };
        end = end.max(e);
    }
    end
}

/// True when `prefix` plus `key` is exactly `target`.
fn is_target(prefix: &[String], key: &str, target: &[&str]) -> bool {
    prefix.len() + 1 == target.len()
        && prefix.iter().zip(target).all(|(a, b)| a == b)
        && target.last() == Some(&key)
}

fn collect(table: &Table, prefix: &mut Vec<String>, target: &[&str], out: &mut Vec<Range<usize>>) {
    for (k, item) in table {
        match item {
            Item::Table(t) => {
                prefix.push(k.to_owned());
                let under =
                    prefix.len() >= target.len() && prefix.iter().zip(target).all(|(a, b)| a == b);
                if under
                    && !t.is_dotted()
                    && !t.is_implicit()
                    && let Some(head) = t.span()
                {
                    out.push(head.start..body_end(t).max(head.end));
                }
                collect(t, prefix, target, out);
                prefix.pop();
            }
            Item::ArrayOfTables(_) if is_target(prefix, k, target) => {
                out.push(0..0);
            }
            _ => {}
        }
    }
}

/// Line-aligned byte ranges of the table at `path` and its sub-tables.
fn regions(input: &str, path: &[&str]) -> Result<Vec<Range<usize>>, TomlEditError> {
    if path.is_empty() {
        return Err(TomlEditError::EmptyPath);
    }
    let doc = parse(input)?;
    let mut spans = Vec::new();
    collect(doc.as_table(), &mut Vec::new(), path, &mut spans);
    if spans.iter().any(|s| s.is_empty()) {
        return Err(TomlEditError::UnsupportedLayout);
    }
    if item_at(doc.as_item(), path).is_some() && spans.is_empty() {
        return Err(TomlEditError::UnsupportedLayout);
    }
    spans.sort_by_key(|s| s.start);
    Ok(spans
        .into_iter()
        .map(|s| {
            let start = input[..s.start].rfind('\n').map_or(0, |i| i + 1);
            let tail = s.end.saturating_sub(1).max(start);
            let end = input[tail..]
                .find('\n')
                .map_or(input.len(), |i| tail + i + 1);
            start..end
        })
        .collect())
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Delete `range` and, to keep spacing tidy, one adjacent blank line.
fn delete_region(text: &mut String, range: Range<usize>) {
    let (s, e) = (range.start, range.end);
    text.replace_range(s..e, "");
    let prev_start = text[..s.saturating_sub(1)].rfind('\n').map_or(0, |i| i + 1);
    let prev_blank = s > 0 && is_blank(&text[prev_start..s]);
    let next_end = text[s..].find('\n').map_or(text.len(), |i| s + i + 1);
    let next_blank = s == text.len() || is_blank(&text[s..next_end]);
    if prev_blank && next_blank {
        text.replace_range(prev_start..s, "");
    } else if s == 0 && next_blank && next_end > s {
        text.replace_range(s..next_end, "");
    }
}

/// Set `key` to `new`. An existing value is replaced in place: the
/// whitespace and the inline comment around it stay, and so do the comment
/// or the blank line above the key and the spacing around its `=`. A
/// missing key is appended to the table.
fn put(t: &mut dyn toml_edit::TableLike, key: &str, mut new: Value) {
    if let Some(Item::Value(old)) = t.get_mut(key) {
        *new.decor_mut() = old.decor().clone();
        *old = new;
    } else {
        t.insert(key, Item::Value(new));
    }
}

/// Update only the managed fields of an existing table in place. Keys,
/// comments and blank lines the installer does not manage stay byte-identical;
/// an empty `env` keeps what the user has. `args` is `None` in the entry when
/// the agent writes no `args` key: a key that is there is removed then, and
/// its line goes with it.
fn update_existing(
    input: &str,
    path: &[&str],
    entry: &McpServerEntry,
) -> Result<String, TomlEditError> {
    let crlf = input.contains("\r\n");
    if crlf && input.replace("\r\n", "").contains('\n') {
        return Err(TomlEditError::MixedLineEndings);
    }
    let lf = input.replace("\r\n", "\n");
    let mut doc: DocumentMut = lf.parse().map_err(|_| TomlEditError::InvalidOutput)?;
    let mut table = doc.as_table_mut();
    for seg in path {
        table = table
            .get_mut(seg)
            .and_then(Item::as_table_mut)
            .ok_or(TomlEditError::UnsupportedLayout)?;
    }
    let cur = entry_from(&*table)?;
    if cur.command != entry.command || !table.contains_key("command") {
        put(table, "command", Value::from(entry.command.as_str()));
    }
    match entry.args.as_deref() {
        None => {
            table.remove("args");
        }
        Some(args) if cur.args.as_deref() != Some(args) => {
            let array: Array = args.iter().map(String::as_str).collect();
            put(table, "args", Value::Array(array));
        }
        Some(_) => {}
    }
    update_env(table, &cur, entry);
    let text = doc.to_string();
    checked(if crlf {
        text.replace('\n', "\r\n")
    } else {
        text
    })
}

fn update_env(table: &mut Table, cur: &McpServerEntry, entry: &McpServerEntry) {
    if entry.env.is_empty() {
        return;
    }
    if !table.contains_key("env") {
        table.insert("env", Item::Table(Table::new()));
    }
    let Some(env) = table.get_mut("env").and_then(Item::as_table_like_mut) else {
        return;
    };
    for (k, v) in &entry.env {
        let same = cur.env.iter().any(|(ck, cv)| ck == k && cv == v);
        if !same {
            put(env, k, Value::from(v.as_str()));
        }
    }
}

/// Insert or update the table at `path`. A new table is appended after a
/// blank line. An existing table is updated in place: only the managed
/// fields change (`command` when it differs; `args` written when the entry
/// has `Some` and the value differs, its key removed when the entry has
/// `None`; `env` entries only when non-empty, merged by key). A replaced
/// value keeps its whitespace and its inline comment, the comment or the
/// blank line above its key and the spacing of the key; every other key,
/// comment and blank line stays byte-identical. Setting identical values
/// returns the input unchanged.
pub fn set_table(
    input: &str,
    path: &[&str],
    entry: &McpServerEntry,
) -> Result<String, TomlEditError> {
    let spans = regions(input, path)?;
    if !spans.is_empty() {
        return update_existing(input, path, entry);
    }
    let eol = eol_of(input);
    let mut out = input.to_owned();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(eol);
    }
    let keys: Vec<String> = path
        .iter()
        .map(|k| Key::new(*k).display_repr().into_owned())
        .collect();
    out.push_str(&format!("[{}]{eol}", keys.join(".")));
    update_existing(&out, path, entry)
}

/// Remove the table at `path` with its sub-tables. Absent: input unchanged.
pub fn remove_table(input: &str, path: &[&str]) -> Result<String, TomlEditError> {
    let spans = regions(input, path)?;
    let mut out = input.to_owned();
    for span in spans.into_iter().rev() {
        delete_region(&mut out, span);
    }
    checked(out)
}

#[path = "toml_json.rs"]
mod json_view;
pub use json_view::get_item_json;
#[path = "toml_keys.rs"]
mod keys;
pub use keys::remove_keys;

#[cfg(test)]
mod tests {
    //! Golden tests for the TOML table edits (task 2.5): `set_table` followed
    //! by `remove_table` is byte-identical, an update touches only the keys
    //! the installer owns, and invalid input is reported by line and column
    //! without echoing document text.

    use super::*;

    /// `[mcp_servers.ragflow]`: the entry of Codex in `config.toml`.
    const P: &[&str] = &["mcp_servers", "ragflow"];

    /// The binary as the installer places it on Linux and macOS.
    const BINARY: &str = "/home/user/.local/bin/ragflow-claude-mcp";

    /// The settings file of the server, as the entry names it.
    const SETTINGS: &str = "/home/user/.local/state/ragflow-mcp/config.json";

    /// The entry the installer writes for Codex: the command, no `args`, and
    /// the environment variable.
    fn entry() -> McpServerEntry {
        McpServerEntry {
            command: BINARY.into(),
            args: None,
            env: vec![("RAGFLOW_CONFIG_PATH".into(), SETTINGS.into())],
        }
    }

    /// Documents without the table: empty, comments, CRLF, neighbours, and
    /// the name of the table inside a string.
    fn fixtures() -> Vec<String> {
        vec![
            String::new(),
            "model = \"x\"\n".into(),
            "# top comment\n\nmodel = \"x\"\n\n\n# trailing\n".into(),
            "a = 1\r\nb = 2\r\n\r\n[other]\r\nk = \"v\"\r\n".into(),
            "[mcp_servers.alpha]\ncommand = \"a\"\n\n[mcp_servers.zeta]\ncommand = \"z\"\n".into(),
            "[mcp_servers.alpha]\ncommand = \"a\"\nargs = [\"x\"]\n".into(),
            "x.y = 1\nx.z = { a = 1, b = [1, 2] }\n[t]\ninline = { k = \"v\" }\n".into(),
            "[mcp_servers]\n# note\n\n[mcp_servers.alpha]\ncommand = \"a\" # c\n\n".into(),
            "\n".into(),
            "s = \"\"\"\n[mcp_servers.ragflow]\n\"\"\"\n".into(),
        ]
    }

    #[test]
    fn add_then_remove_is_byte_identical() {
        for input in fixtures() {
            let added = set_table(&input, P, &entry()).unwrap();
            assert_ne!(added, input);
            assert_eq!(remove_table(&added, P).unwrap(), input, "fixture {input:?}");
        }
    }

    #[test]
    fn golden_new_entry_for_codex_has_no_args() {
        let added = set_table("a = 1\n", P, &entry()).unwrap();
        let expected = format!(
            "a = 1\n\n[mcp_servers.ragflow]\ncommand = \"{BINARY}\"\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"{SETTINGS}\"\n"
        );
        assert_eq!(added, expected);
        assert!(!added.contains("args"));
        assert_eq!(get_table(&added, P).unwrap(), Some(entry()));
        // An empty file gets the table without a leading blank line.
        let added = set_table("", P, &entry()).unwrap();
        assert!(added.starts_with("[mcp_servers.ragflow]\ncommand = "));
    }

    #[test]
    fn set_round_trips_via_get_and_keeps_windows_paths() {
        let e = McpServerEntry {
            command: r"C:\Users\me\AppData\Local\Programs\ragflow-mcp\ragflow-claude-mcp.exe"
                .into(),
            args: Some(vec![r"C:\work dir".into()]),
            env: vec![(r"USERPROFILE".into(), r"C:\Users\me".into())],
        };
        let out = set_table("a = 1\n", P, &e).unwrap();
        assert_eq!(get_table(&out, P).unwrap(), Some(e));
        assert!(out.starts_with("a = 1\n\n[mcp_servers.ragflow]\n"));
    }

    #[test]
    fn crlf_input_gets_crlf_block() {
        let out = set_table("a = 1\r\n", P, &entry()).unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'));
        assert_eq!(get_table(&out, P).unwrap(), Some(entry()));
    }

    #[test]
    fn replace_keeps_position_and_other_content() {
        let input = "# head\n[a]\nk = 1\n\n[mcp_servers.ragflow]\ncommand = \"old\"\n[mcp_servers.ragflow.env]\nX = \"1\"\n\n# tail\n[z]\nq = 2\n";
        let out = set_table(input, P, &entry()).unwrap();
        assert!(out.starts_with("# head\n[a]\nk = 1\n\n[mcp_servers.ragflow]\ncommand = "));
        assert!(out.ends_with("\n# tail\n[z]\nq = 2\n"));
        let mut want = entry();
        want.env.insert(0, ("X".into(), "1".into()));
        assert_eq!(get_table(&out, P).unwrap(), Some(want));
        assert_eq!(out.matches("[mcp_servers.ragflow]").count(), 1);
    }

    #[test]
    fn remove_only_the_target() {
        let input = "[mcp_servers.a]\ncommand = \"a\"\n\n[mcp_servers.ragflow]\ncommand = \"m\"\n\n[mcp_servers.z]\ncommand = \"z\"\n";
        let out = remove_table(input, P).unwrap();
        assert_eq!(
            out,
            "[mcp_servers.a]\ncommand = \"a\"\n\n[mcp_servers.z]\ncommand = \"z\"\n"
        );
    }

    #[test]
    fn remove_absent_is_unchanged() {
        for input in fixtures() {
            assert_eq!(remove_table(&input, P).unwrap(), input);
        }
    }

    #[test]
    fn get_absent_is_none_and_wrong_type_errors() {
        assert_eq!(get_table("a = 1\n", P).unwrap(), None);
        let e = get_table("[mcp_servers.ragflow]\ncommand = 3\n", P).unwrap_err();
        assert_eq!(e, TomlEditError::UnexpectedType { field: "command" });
    }

    #[test]
    fn get_reads_absent_args_as_none_and_present_args_as_some() {
        let e = McpServerEntry {
            command: "c".into(),
            args: None,
            env: vec![],
        };
        let absent = "[mcp_servers.ragflow]\ncommand = \"c\"\n";
        assert_eq!(get_table(absent, P).unwrap(), Some(e.clone()));
        let e = McpServerEntry {
            args: Some(vec![]),
            ..e
        };
        assert_eq!(
            get_table("[mcp_servers.ragflow]\ncommand = \"c\"\nargs = []\n", P).unwrap(),
            Some(e.clone())
        );
        let e = McpServerEntry {
            args: Some(vec!["serve".into()]),
            ..e
        };
        assert_eq!(
            get_table(
                "[mcp_servers.ragflow]\ncommand = \"c\"\nargs = [\"serve\"]\n",
                P
            )
            .unwrap(),
            Some(e)
        );
        for (input, field) in [
            ("args = \"x\"\n", "args"),
            ("args = [1]\n", "args"),
            ("args = { a = 1 }\n", "args"),
            ("env = 1\n", "env"),
            ("env = { K = 1 }\n", "env"),
        ] {
            let input = format!("[mcp_servers.ragflow]\n{input}");
            assert_eq!(
                get_table(&input, P),
                Err(TomlEditError::UnexpectedType { field }),
                "{input}"
            );
        }
    }

    #[test]
    fn dotted_layout_is_unsupported_not_corrupted() {
        let input = "[mcp_servers]\nragflow = { command = \"x\" }\n";
        assert_eq!(
            set_table(input, P, &entry()),
            Err(TomlEditError::UnsupportedLayout)
        );
        assert_eq!(
            remove_table(input, P),
            Err(TomlEditError::UnsupportedLayout)
        );
        assert!(get_table(input, P).unwrap().is_some());
    }

    #[test]
    fn array_of_tables_is_unsupported() {
        let input = "[[mcp_servers.ragflow]]\ncommand = \"x\"\n";
        for r in [
            set_table(input, P, &entry()).map(|_| ()),
            remove_table(input, P).map(|_| ()),
            get_table(input, P).map(|_| ()),
        ] {
            assert_eq!(r, Err(TomlEditError::UnsupportedLayout));
        }
    }

    /// A table a user edited by hand: comments inside, keys the installer
    /// does not own, and an `args` the agent would not write.
    const USER_TABLE: &str = "# keep\n[mcp_servers.ragflow]\ncommand = \"old\" # why\n# user note\ntool_timeout_sec = 9\nenabled_tools = [\"a\"]\n\nargs = [\"serve\", \"--stdio\"]\n\n[mcp_servers.ragflow.env]\n# mine\nTOKEN = \"x\"\n\n[z]\nq = 2\n";

    /// An entry with exactly the `command` and `args` of `USER_TABLE`.
    fn same_as_user_table() -> McpServerEntry {
        McpServerEntry {
            command: "old".into(),
            args: Some(vec!["serve".into(), "--stdio".into()]),
            ..Default::default()
        }
    }

    #[test]
    fn set_keeps_user_keys_and_comments() {
        let e = McpServerEntry {
            command: "new".into(),
            ..same_as_user_table()
        };
        let out = set_table(USER_TABLE, P, &e).unwrap();
        assert_eq!(out, USER_TABLE.replace("\"old\" # why", "\"new\" # why"));
    }

    #[test]
    fn set_with_identical_values_is_byte_identical() {
        assert_eq!(
            set_table(USER_TABLE, P, &same_as_user_table()).unwrap(),
            USER_TABLE
        );
        let once = set_table("a = 1\n", P, &entry()).unwrap();
        assert_eq!(set_table(&once, P, &entry()).unwrap(), once);
    }

    #[test]
    fn empty_env_keeps_the_user_env_and_a_variable_is_added_beside_it() {
        let out = set_table(USER_TABLE, P, &same_as_user_table()).unwrap();
        assert!(out.contains("# mine\nTOKEN = \"x\"\n"));
        let with_env = McpServerEntry {
            env: vec![("RUST_LOG".into(), "info".into())],
            ..same_as_user_table()
        };
        let out = set_table(USER_TABLE, P, &with_env).unwrap();
        assert!(out.contains("# mine\nTOKEN = \"x\"\nRUST_LOG = \"info\"\n"));
        // A variable that is there with the same value is not written again.
        let with_token = McpServerEntry {
            env: vec![("TOKEN".into(), "x".into())],
            ..same_as_user_table()
        };
        assert_eq!(set_table(USER_TABLE, P, &with_token).unwrap(), USER_TABLE);
    }

    #[test]
    fn crlf_existing_table_update_keeps_crlf_and_mixed_is_refused() {
        let crlf = USER_TABLE.replace('\n', "\r\n");
        let e = McpServerEntry {
            command: "new".into(),
            ..same_as_user_table()
        };
        let out = set_table(&crlf, P, &e).unwrap();
        assert_eq!(out, crlf.replace("\"old\" # why", "\"new\" # why"));
        assert!(!out.replace("\r\n", "").contains('\n'));
        let mixed = format!("{crlf}x = 1\n");
        assert_eq!(
            set_table(&mixed, P, &e),
            Err(TomlEditError::MixedLineEndings)
        );
        // A new table in a mixed file is refused too.
        assert_eq!(
            set_table("a = 1\r\nb = 2\n", P, &entry()),
            Err(TomlEditError::MixedLineEndings)
        );
    }

    /// A `config.toml` of a user: keys of the user in the table, comments,
    /// odd spacing around the `=` of the key the installer owns, and a
    /// second variable in the `env` of the entry.
    const USER_KEYS: &str = "# Codex config\nmodel = \"x\"\n\n[mcp_servers.ragflow] # added by hand\n\n# the server\ncommand   =   \"old\"   # why\nenabled = true\ncwd = \"C:\\\\work\"   # where\nstartup_timeout_sec = 30\n\n[mcp_servers.ragflow.env]\n# mine\nTOKEN = \"x\"\nOTHER = \"y\" # keep\n";

    #[test]
    fn user_keys_stay_byte_identical_through_set_table() {
        let out = set_table(USER_KEYS, P, &entry()).unwrap();
        let expected = USER_KEYS
            .replace("\"old\"", &format!("\"{BINARY}\""))
            .replace(
                "OTHER = \"y\" # keep\n",
                &format!("OTHER = \"y\" # keep\nRAGFLOW_CONFIG_PATH = \"{SETTINGS}\"\n"),
            );
        assert_eq!(out, expected);
        // A second pass changes nothing.
        assert_eq!(set_table(&out, P, &entry()).unwrap(), out);
        let mut want = entry();
        want.env = vec![
            ("TOKEN".into(), "x".into()),
            ("OTHER".into(), "y".into()),
            ("RAGFLOW_CONFIG_PATH".into(), SETTINGS.into()),
        ];
        assert_eq!(get_table(&out, P).unwrap(), Some(want));
        for kept in [
            "[mcp_servers.ragflow] # added by hand\n\n# the server\n",
            "command   =   ",
            "enabled = true\n",
            "cwd = \"C:\\\\work\"   # where\n",
            "startup_timeout_sec = 30\n",
            "# mine\n",
            "OTHER = \"y\" # keep\n",
        ] {
            assert!(out.contains(kept), "{kept:?} is gone from:\n{out}");
        }
    }

    #[test]
    fn args_none_removes_an_existing_args_key() {
        // The comment above the key and the inline comment go with the key.
        let input = "[mcp_servers.ragflow]\ncommand = \"old\"\n# my args\nargs = [\"serve\"] # mine\ncwd = \"/tmp\"\n";
        let e = McpServerEntry {
            command: "old".into(),
            args: None,
            env: vec![],
        };
        let out = set_table(input, P, &e).unwrap();
        assert_eq!(
            out,
            "[mcp_servers.ragflow]\ncommand = \"old\"\ncwd = \"/tmp\"\n"
        );
        assert_eq!(get_table(&out, P).unwrap(), Some(e.clone()));
        // CRLF stays CRLF.
        let crlf = input.replace('\n', "\r\n");
        let out = set_table(&crlf, P, &e).unwrap();
        assert_eq!(
            out,
            "[mcp_servers.ragflow]\r\ncommand = \"old\"\r\ncwd = \"/tmp\"\r\n"
        );
    }

    #[test]
    fn args_none_writes_nothing_when_the_key_is_absent() {
        let input = "[mcp_servers.ragflow]\ncommand = \"old\"\n";
        let e = McpServerEntry {
            command: "old".into(),
            args: None,
            env: vec![],
        };
        assert_eq!(set_table(input, P, &e).unwrap(), input);
        // With the variable of the entry: only the sub-table is added.
        let e = McpServerEntry {
            env: vec![("RAGFLOW_CONFIG_PATH".into(), SETTINGS.into())],
            ..e
        };
        let out = set_table(input, P, &e).unwrap();
        assert_eq!(
            out,
            format!("{input}\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"{SETTINGS}\"\n")
        );
    }

    #[test]
    fn some_args_are_written_when_they_differ_and_kept_when_they_match() {
        // The comment above the key and the spacing around its `=` stay too.
        let base =
            "[mcp_servers.ragflow]\ncommand = \"c\"\n# arguments\nargs   =   [\"a\"] # why\n";
        let same = McpServerEntry {
            command: "c".into(),
            args: Some(vec!["a".into()]),
            env: vec![],
        };
        assert_eq!(set_table(base, P, &same).unwrap(), base);
        let other = McpServerEntry {
            args: Some(vec!["b".into()]),
            ..same.clone()
        };
        assert_eq!(
            set_table(base, P, &other).unwrap(),
            "[mcp_servers.ragflow]\ncommand = \"c\"\n# arguments\nargs   =   [\"b\"] # why\n"
        );
        // Written when the key is absent, also when the list is empty.
        let absent = "[mcp_servers.ragflow]\ncommand = \"c\"\n";
        assert_eq!(
            set_table(absent, P, &other).unwrap(),
            "[mcp_servers.ragflow]\ncommand = \"c\"\nargs = [\"b\"]\n"
        );
        let empty = McpServerEntry {
            args: Some(vec![]),
            ..same
        };
        assert_eq!(
            set_table(absent, P, &empty).unwrap(),
            "[mcp_servers.ragflow]\ncommand = \"c\"\nargs = []\n"
        );
    }

    #[test]
    fn duplicate_table_is_detected() {
        let input =
            "[mcp_servers.ragflow]\ncommand = \"a\"\n\n[mcp_servers.ragflow]\ncommand = \"b\"\n";
        for r in [
            get_table(input, P).map(|_| ()),
            set_table(input, P, &entry()).map(|_| ()),
            remove_table(input, P).map(|_| ()),
            remove_keys(input, P, &["command"]).map(|_| ()),
            get_item_json(input, P).map(|_| ()),
        ] {
            assert_eq!(
                r,
                Err(TomlEditError::DuplicateTable {
                    line: 4,
                    column: 14,
                    is_ragflow: true,
                })
            );
        }
        let other = "[x]\na = 1\n[x]\n";
        assert!(matches!(
            validate(other),
            Err(TomlEditError::DuplicateTable {
                is_ragflow: false,
                ..
            })
        ));
    }

    #[test]
    fn invalid_toml_reports_line_and_column_without_echo() {
        let input = "ok = 1\ntoken = sk-SECRET123 oops\n";
        let err = validate(input).unwrap_err();
        let TomlEditError::Syntax { line, column } = err else {
            panic!("expected syntax error, got {err:?}");
        };
        assert_eq!(line, 2);
        assert!(column >= 1);
        assert_eq!(
            err.to_string(),
            format!("invalid TOML at line {line}, column {column}")
        );
        for r in [
            set_table(input, P, &entry()).map(|_| ()),
            remove_table(input, P).map(|_| ()),
            remove_keys(input, P, &["command"]).map(|_| ()),
            get_table(input, P).map(|_| ()),
            get_item_json(input, P).map(|_| ()),
        ] {
            let e = r.unwrap_err();
            assert_eq!(e, TomlEditError::Syntax { line: 2, column }, "{e}");
            assert!(!e.to_string().contains("SECRET"), "{e}");
            assert!(!format!("{e:?}").contains("SECRET"), "{e:?}");
        }
    }

    #[test]
    fn empty_path_is_rejected() {
        for r in [
            get_table("", &[]).map(|_| ()),
            set_table("", &[], &entry()).map(|_| ()),
            remove_table("", &[]).map(|_| ()),
            remove_keys("", &[], &["command"]).map(|_| ()),
            get_item_json("", &[]).map(|_| ()),
        ] {
            assert_eq!(r, Err(TomlEditError::EmptyPath));
        }
    }

    #[test]
    fn error_texts_are_fixed_and_carry_positions_only() {
        let cases = [
            (
                TomlEditError::Syntax { line: 2, column: 9 },
                "invalid TOML at line 2, column 9",
            ),
            (
                TomlEditError::DuplicateTable {
                    line: 4,
                    column: 14,
                    is_ragflow: true,
                },
                "duplicate TOML table or key at line 4, column 14",
            ),
            (TomlEditError::UnsupportedLayout, "unsupported table layout"),
            (
                TomlEditError::UnexpectedType { field: "args" },
                "field `args` has an unexpected type",
            ),
            (TomlEditError::InvalidOutput, "edit would make invalid TOML"),
            (TomlEditError::EmptyPath, "empty table path"),
            (TomlEditError::MixedLineEndings, "mixed line endings"),
        ];
        for (error, text) in cases {
            assert_eq!(error.to_string(), text);
        }
    }
}
