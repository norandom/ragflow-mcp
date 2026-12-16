//! Ported from mmhmem, `src/setup/record_drift.rs` of that project
//! (Apache-2.0; task 2.7): entry normalization, drift detection and the
//! recovery scan (spec `.kiro/specs/agent-setup`, design.md §6 "Drift";
//! criteria 6.3 and 6.4).
//!
//! **Normalization rule.** A managed entry's hash is SHA-256 over:
//!
//! - `json_entry`: the value at the pointer (read with `edit::json::get`,
//!   so JSONC comments and a BOM do not matter) in canonical JSON: object
//!   keys sorted by code point, no whitespace, `serde_json` number and string
//!   formatting.
//! - `toml_table`: the item at the key path as JSON via
//!   `edit::toml::get_item_json` (typed floats and date-times, see there),
//!   in the same canonical JSON. Formatting, comments and key order are
//!   ignored.
//! - With `managed_keys` set, a `json_entry` or `toml_table` object is cut
//!   down to those keys first (an absent key stays absent), so keys the user
//!   adds inside the installer's entry are not drift. A managed key names a
//!   key of the entry; one written `env.RAGFLOW_CONFIG_PATH` names a single
//!   key inside an object of the entry, so that another variable beside it
//!   in `env` is the user's and is not hashed either. An object that holds
//!   none of those keys is `Missing` (only user keys are left).
//! - `file`: the file bytes, with CRLF turned into LF when the file is UTF-8
//!   text without NUL bytes; other files are hashed raw.
//! - `binary`: the raw file bytes. `path_entry`: the folder's UTF-8 text.
//!
//! So edits elsewhere in a shared file never count as drift (criterion 6.4).
//! Nothing here returns file contents: reasons are fixed messages or
//! positions.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::setup::edit;
use crate::setup::record::{InstallRecord, KeySegment, ManagedEntry, Scope, Sha256Hex, Target};

/// What is on disk for a managed entry right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    /// The entry exists; the hash of its normalized value.
    Present(Sha256Hex),
    /// The file or the entry inside it is gone.
    Missing,
    /// The file cannot be read or parsed (fixed reason, no contents).
    Unreadable(String),
}

/// Outside inputs the disk check needs besides files.
#[derive(Debug, Clone, Copy, Default)]
pub struct Probe<'a> {
    /// The folders on the user's `PATH` (`None`: not inspected, so a
    /// `path_entry` is reported unreadable).
    pub user_path: Option<&'a [PathBuf]>,
}

/// Drift of one `done` entry (criterion 6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    /// Disk matches the record.
    Unchanged,
    /// The entry was changed outside the installer.
    Changed {
        /// Hash in the record.
        expected: Sha256Hex,
        /// Hash on disk.
        actual: Sha256Hex,
    },
    /// The file or entry was deleted outside the installer.
    Missing,
    /// The file cannot be read or parsed.
    Unreadable {
        /// Fixed reason, no contents.
        reason: String,
    },
}

/// One entry's drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftReport {
    /// Whose entry.
    pub scope: Scope,
    /// The entry.
    pub target: Target,
    /// What changed.
    pub drift: Drift,
}

/// What happened to an `applying` entry after an interruption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// The target was written; finish with `finish_change`.
    Applied,
    /// The target was not written; undo with `undo_change`.
    NotApplied,
    /// Disk matches neither the old nor the new state; ask the user.
    Diverged {
        /// Hash on disk (`None`: the entry is absent).
        actual: Option<Sha256Hex>,
    },
    /// The file cannot be read or parsed.
    Unreadable {
        /// Fixed reason, no contents.
        reason: String,
    },
}

/// One `applying` entry's recovery state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Whose entry.
    pub scope: Scope,
    /// The entry.
    pub target: Target,
    /// What to do.
    pub recovery: Recovery,
}

/// Turn CRLF into LF.
pub fn normalize_text(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Canonical JSON: keys sorted, no whitespace.
pub fn normalize_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                write_canonical(&map[k.as_str()], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(v, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

/// Keep only the `managed` keys of an object entry (absent keys stay absent,
/// so they are part of the hash as absent). Non-objects and `None` are
/// returned whole. An object that holds none of the `managed` keys is
/// `None`: only the user's own keys are left, so the installer's entry is
/// gone.
///
/// A managed key is a key of the entry. One with a dot, `env.RAGFLOW_CONFIG_PATH`,
/// names a key inside an object of the entry: the view keeps that object with
/// that key only, so the other variables of the user are not hashed.
fn managed_view(value: Value, managed: Option<&[KeySegment]>) -> Option<Value> {
    match (value, managed) {
        (Value::Object(mut map), Some(keys)) => {
            // `shift_remove_entry` keeps the order of the map: this crate's
            // `serde_json` swap-removes on `remove`.
            let mut kept = serde_json::Map::new();
            for key in keys {
                let parts: Vec<&str> = key.as_str().split('.').collect();
                match parts.as_slice() {
                    [whole] => {
                        if let Some((name, value)) = map.shift_remove_entry(*whole) {
                            kept.insert(name, value);
                        }
                    }
                    [first, rest @ ..] => {
                        let mut nested = map.get(*first);
                        for part in rest {
                            nested = nested.and_then(Value::as_object).and_then(|o| o.get(*part));
                        }
                        if let Some(leaf) = nested {
                            kept.insert((*first).to_owned(), nested_object(rest, leaf.clone()));
                        }
                    }
                    [] => {}
                }
            }
            (!kept.is_empty()).then_some(Value::Object(kept))
        }
        (value, _) => Some(value),
    }
}

/// The value `leaf` under the object path `path`: `{a: {b: leaf}}`.
fn nested_object(path: &[&str], leaf: Value) -> Value {
    path.iter().rev().fold(leaf, |inner, part| {
        let mut map = serde_json::Map::new();
        map.insert((*part).to_owned(), inner);
        Value::Object(map)
    })
}

fn hash_value(value: &Value) -> Observation {
    Observation::Present(Sha256Hex::of(normalize_json(value).as_bytes()))
}

fn hash_managed(value: Value, managed: Option<&[KeySegment]>) -> Observation {
    managed_view(value, managed).map_or(Observation::Missing, |v| hash_value(&v))
}

/// The hash recorded for a `path_entry` target.
pub fn path_entry_hash(value: &Path) -> Sha256Hex {
    Sha256Hex::of(value.to_string_lossy().as_bytes())
}

/// Observe `target` in the file content `bytes` (for example the planned
/// bytes before they are written, to get the `after` hash). A `path_entry`
/// target is always `Present` with [`path_entry_hash`].
pub fn observe_in(target: &Target, bytes: &[u8]) -> Observation {
    match target {
        Target::File { .. } => Observation::Present(Sha256Hex::of(&normalize_file(bytes))),
        Target::Binary { .. } => Observation::Present(Sha256Hex::of(bytes)),
        Target::PathEntry { value } => Observation::Present(path_entry_hash(value)),
        Target::JsonEntry {
            pointer,
            managed_keys,
            ..
        } => with_text(bytes, |t| observe_json(t, pointer, managed_keys.as_deref())),
        Target::TomlTable {
            key, managed_keys, ..
        } => with_text(bytes, |t| observe_toml(t, key, managed_keys.as_deref())),
    }
}

/// Observe `target` on disk now.
pub fn observe(target: &Target, probe: &Probe<'_>) -> Observation {
    let file = match target {
        Target::PathEntry { value } => return observe_path_entry(value, probe),
        Target::Binary { path } => path,
        Target::File { file } | Target::JsonEntry { file, .. } | Target::TomlTable { file, .. } => {
            file
        }
    };
    match fs_err::read(file) {
        Ok(bytes) => observe_in(target, &bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Observation::Missing,
        Err(e) => Observation::Unreadable(format!("the file could not be read ({})", e.kind())),
    }
}

fn normalize_file(bytes: &[u8]) -> Vec<u8> {
    if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        normalize_text(bytes)
    } else {
        bytes.to_vec()
    }
}

fn with_text(bytes: &[u8], f: impl FnOnce(&str) -> Observation) -> Observation {
    match std::str::from_utf8(bytes) {
        Ok(text) => f(text),
        Err(_) => Observation::Unreadable("the file is not UTF-8 text".to_owned()),
    }
}

fn segments(path: &[KeySegment]) -> Vec<&str> {
    path.iter().map(KeySegment::as_str).collect()
}

fn observe_json(text: &str, pointer: &[KeySegment], managed: Option<&[KeySegment]>) -> Observation {
    match edit::json::get(text, &segments(pointer)) {
        Ok(Some(value)) => hash_managed(value, managed),
        Ok(None) => Observation::Missing,
        Err(e) => Observation::Unreadable(e.to_string()),
    }
}

fn observe_toml(text: &str, key: &[KeySegment], managed: Option<&[KeySegment]>) -> Observation {
    match edit::toml::get_item_json(text, &segments(key)) {
        Ok(Some(value)) => hash_managed(value, managed),
        Ok(None) => Observation::Missing,
        Err(e) => Observation::Unreadable(e.to_string()),
    }
}

/// Compare folder paths the way `PATH` lookups do: trailing separators are
/// ignored, and on Windows ASCII case too.
fn same_folder(a: &Path, b: &Path) -> bool {
    let trim = |p: &Path| p.to_string_lossy().trim_end_matches(['/', '\\']).to_owned();
    let (a, b) = (trim(a), trim(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

fn observe_path_entry(value: &Path, probe: &Probe<'_>) -> Observation {
    match probe.user_path {
        None => Observation::Unreadable("the PATH was not inspected".to_owned()),
        Some(list) if list.iter().any(|p| same_folder(p, value)) => {
            Observation::Present(path_entry_hash(value))
        }
        Some(_) => Observation::Missing,
    }
}

fn drift_of(entry: &ManagedEntry, probe: &Probe<'_>) -> Drift {
    let Some(expected) = entry.sha256.clone() else {
        return Drift::Missing;
    };
    match observe(&entry.target, probe) {
        Observation::Present(actual) if actual == expected => Drift::Unchanged,
        Observation::Present(actual) => Drift::Changed { expected, actual },
        Observation::Missing => Drift::Missing,
        Observation::Unreadable(reason) => Drift::Unreadable { reason },
    }
}

/// Compare every `done` entry with the disk (criterion 6.4). `applying`
/// entries are left to [`recovery_scan`].
pub fn detect_drift(record: &InstallRecord, probe: &Probe<'_>) -> Vec<DriftReport> {
    record
        .done()
        .into_iter()
        .map(|(scope, e)| DriftReport {
            scope,
            target: e.target.clone(),
            drift: drift_of(e, probe),
        })
        .collect()
}

fn recovery_of(entry: &ManagedEntry, probe: &Probe<'_>) -> Recovery {
    let actual = match observe(&entry.target, probe) {
        Observation::Present(h) => Some(h),
        Observation::Missing => None,
        Observation::Unreadable(reason) => return Recovery::Unreadable { reason },
    };
    if actual == entry.sha256 {
        Recovery::Applied
    } else if actual == entry.before_sha256 {
        Recovery::NotApplied
    } else {
        Recovery::Diverged { actual }
    }
}

/// List every `applying` entry with what the disk shows (criterion 6.3):
/// the next run finishes `Applied` ones, undoes `NotApplied` ones and asks
/// about the rest.
pub fn recovery_scan(record: &InstallRecord, probe: &Probe<'_>) -> Vec<RecoveryReport> {
    record
        .applying()
        .into_iter()
        .map(|(scope, e)| RecoveryReport {
            scope,
            target: e.target.clone(),
            recovery: recovery_of(e, probe),
        })
        .collect()
}

/// Tests of the drift and the recovery (task 2.7): entry-level hashes,
/// unrelated edits, missing files and entries, user keys inside a managed
/// entry, the recovery scan after a crash at each journal step, and the
/// guarantee that nothing is stored but a hash.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::setup::fsx;
    use crate::setup::record::tests::{json_target, sample_record};
    use crate::setup::record::{
        AgentId, EntryState, PendingChange, RecordStore, UtcTimestamp, key_path,
    };

    /// Claude Code's file: the entry of the installer and a key of the user.
    const JSON_V1: &str = "{\n  // user comment\n  \"theme\": \"dark\",\n  \"mcpServers\": {\n    \"ragflow\": { \"type\": \"stdio\", \"command\": \"/bin/ragflow-claude-mcp\", \"args\": [], \"env\": { \"RAGFLOW_CONFIG_PATH\": \"/state/ragflow-mcp/config.json\" } }\n  }\n}\n";
    /// Codex's file: the table of the installer.
    const TOML_V1: &str = "model = \"o3\"\n\n[mcp_servers.ragflow]\ncommand = \"/bin/ragflow-claude-mcp\"\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"/state/ragflow-mcp/config.json\"\n";
    /// OpenCode's file: the entry of the installer, with keys it manages.
    const OPENCODE: &str = "{\n  \"mcp\": {\n    \"servers\": {\n      \"ragflow\": { \"type\": \"local\", \"command\": [\"/bin/ragflow-claude-mcp\"] }\n    }\n  }\n}\n";

    fn present(obs: Observation) -> Sha256Hex {
        match obs {
            Observation::Present(h) => h,
            other => panic!("expected a present entry, got {other:?}"),
        }
    }

    /// A change of `target` from the hash `before` to the hash `after`.
    fn change(
        target: &Target,
        before: Option<Sha256Hex>,
        after: Option<Sha256Hex>,
    ) -> PendingChange {
        PendingChange {
            target: target.clone(),
            before,
            after,
            backup: None,
            created_file: false,
            missing_parents: Some(0),
        }
    }

    /// A record whose single `done` entry is `target` as it is on disk now.
    fn record_for(scope: Scope, target: &Target) -> InstallRecord {
        let mut record = InstallRecord::new();
        let after = present(observe(target, &Probe::default()));
        record.begin_change(scope, change(target, None, Some(after)));
        record.finish_change(scope, target).unwrap();
        record
    }

    fn only_drift(record: &InstallRecord) -> Drift {
        let reports = detect_drift(record, &Probe::default());
        assert_eq!(reports.len(), 1);
        reports.into_iter().next().unwrap().drift
    }

    fn toml_target(file: &Path) -> Target {
        Target::TomlTable {
            file: file.to_path_buf(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: None,
        }
    }

    fn opencode_target(file: &Path) -> Target {
        Target::JsonEntry {
            file: file.to_path_buf(),
            pointer: key_path(&["mcp", "servers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["type", "command"]).unwrap()),
        }
    }

    #[test]
    fn normalize_sorts_keys_drops_whitespace_and_turns_crlf_into_lf() {
        let value = serde_json::json!({"b": 1, "a": {"d": [1, 2], "c": "x\n"}});
        assert_eq!(
            normalize_json(&value),
            "{\"a\":{\"c\":\"x\\n\",\"d\":[1,2]},\"b\":1}"
        );
        assert_eq!(normalize_json(&serde_json::json!([])), "[]");
        assert_eq!(normalize_json(&serde_json::json!({})), "{}");
        assert_eq!(normalize_text(b"a\r\nb\r\r\n\n"), b"a\nb\r\n\n");
        assert_eq!(normalize_text(b""), b"");
    }

    #[test]
    fn json_unrelated_edit_is_unchanged_and_entry_edit_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, JSON_V1).unwrap();
        let target = json_target(&file);
        let record = record_for(Scope::Agent(AgentId::ClaudeCode), &target);
        let unrelated = JSON_V1
            .replace("\"dark\"", "\"light\", \"extra\": [1, 2]")
            .replace(
                "\"type\": \"stdio\", \"command\": \"/bin/ragflow-claude-mcp\", \"args\": []",
                "\"args\": [], \"command\": \"/bin/ragflow-claude-mcp\", \"type\": \"stdio\"",
            )
            .replace('\n', "\r\n");
        std::fs::write(&file, unrelated).unwrap();
        assert_eq!(only_drift(&record), Drift::Unchanged);
        std::fs::write(
            &file,
            JSON_V1.replace("/bin/ragflow-claude-mcp", "/moved/ragflow-claude-mcp"),
        )
        .unwrap();
        let Drift::Changed { expected, actual } = only_drift(&record) else {
            panic!("expected drift");
        };
        assert_eq!(Some(expected), record.done()[0].1.sha256.clone());
        assert_ne!(actual, record.done()[0].1.sha256.clone().unwrap());
    }

    #[test]
    fn toml_unrelated_edit_is_unchanged_and_entry_edit_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let target = toml_target(&file);
        let record = record_for(Scope::Agent(AgentId::Codex), &target);
        let unrelated = "# mine\nmodel = \"gpt-5\"\n\n[mcp_servers.ragflow]\ncommand = \"/bin/ragflow-claude-mcp\" # the server\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"/state/ragflow-mcp/config.json\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        std::fs::write(&file, unrelated).unwrap();
        assert_eq!(only_drift(&record), Drift::Unchanged);
        let inline = "model = \"o3\"\nmcp_servers.ragflow = { command = \"/bin/ragflow-claude-mcp\", env = { RAGFLOW_CONFIG_PATH = \"/state/ragflow-mcp/config.json\" } }\n";
        std::fs::write(&file, inline).unwrap();
        assert_eq!(only_drift(&record), Drift::Unchanged, "layout is not drift");
        std::fs::write(&file, TOML_V1.replace("/bin/", "/moved/")).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn toml_types_are_not_confused() {
        let parse = |text: &str| {
            normalize_json(
                &crate::setup::edit::toml::get_item_json(text, &["t"])
                    .unwrap()
                    .unwrap(),
            )
        };
        assert_ne!(parse("[t]\na = 1\n"), parse("[t]\na = 1.0\n"));
        assert_ne!(
            parse("[t]\na = \"1979-05-27\"\n"),
            parse("[t]\na = 1979-05-27\n")
        );
        assert_eq!(parse("[t]\nb = 2\na = 1\n"), "{\"a\":1,\"b\":2}");
    }

    #[test]
    fn missing_file_and_missing_entry_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let record = record_for(Scope::Agent(AgentId::Codex), &toml_target(&file));
        std::fs::write(&file, "model = \"o3\"\n").unwrap();
        assert_eq!(only_drift(&record), Drift::Missing);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(only_drift(&record), Drift::Missing);
        let json = dir.path().join("claude_desktop_config.json");
        std::fs::write(&json, JSON_V1).unwrap();
        let record = record_for(Scope::Agent(AgentId::ClaudeDesktop), &json_target(&json));
        std::fs::write(&json, "{\"mcpServers\": {}}").unwrap();
        assert_eq!(only_drift(&record), Drift::Missing);
        std::fs::write(&json, "{\"mcpServers\": 1}").unwrap();
        assert_eq!(
            only_drift(&record),
            Drift::Missing,
            "a parent that is not an object holds no entry"
        );
        assert!(matches!(
            detect_drift(&record, &Probe::default())[0],
            DriftReport {
                scope: Scope::Agent(AgentId::ClaudeDesktop),
                ..
            }
        ));
    }

    #[test]
    fn broken_shared_file_is_unreadable_without_contents() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let record = record_for(Scope::Agent(AgentId::Codex), &toml_target(&file));
        std::fs::write(&file, "api_key = \"sk-SECRET\n[[[").unwrap();
        let Drift::Unreadable { reason } = only_drift(&record) else {
            panic!("expected unreadable");
        };
        assert!(!reason.contains("sk-SECRET"), "{reason}");
        assert!(reason.contains("line"), "{reason}");
        let json = dir.path().join(".claude.json");
        std::fs::write(&json, JSON_V1).unwrap();
        let record = record_for(Scope::Agent(AgentId::ClaudeCode), &json_target(&json));
        std::fs::write(&json, "{\"mcpServers\": {\"ragflow\": \"sk-SECRET").unwrap();
        let Drift::Unreadable { reason } = only_drift(&record) else {
            panic!("expected unreadable");
        };
        assert!(!reason.contains("sk-SECRET"), "{reason}");
        assert!(reason.contains("line"), "{reason}");
        // A file that is not UTF-8 text holds no entry either.
        std::fs::write(&json, [0xff, 0xfe, b'{', b'}']).unwrap();
        assert!(matches!(only_drift(&record), Drift::Unreadable { .. }));
    }

    #[test]
    fn whole_file_ignores_crlf_and_other_bytes_are_hashed_raw() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.md");
        std::fs::write(&text, "a\nb\n").unwrap();
        let record = record_for(Scope::Install, &Target::File { file: text.clone() });
        std::fs::write(&text, "a\r\nb\r\n").unwrap();
        assert_eq!(only_drift(&record), Drift::Unchanged);
        std::fs::write(&text, "a\r\nB\r\n").unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
        // Not text: hashed raw, so there CRLF is a change.
        let raw = dir.path().join("data.bin");
        std::fs::write(&raw, b"a\r\n\0").unwrap();
        let target = Target::File { file: raw.clone() };
        assert_eq!(
            observe(&target, &Probe::default()),
            Observation::Present(Sha256Hex::of(b"a\r\n\0"))
        );
        let record = record_for(Scope::Install, &target);
        std::fs::write(&raw, b"a\n\0").unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn binary_is_hashed_raw_and_path_entry_needs_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("ragflow-claude-mcp.exe");
        std::fs::write(&bin, b"MZ\r\n\0").unwrap();
        let target = Target::Binary { path: bin.clone() };
        assert_eq!(
            present(observe(&target, &Probe::default())),
            Sha256Hex::of(b"MZ\r\n\0")
        );
        let folder = dir.path().join("bin");
        let entry = Target::PathEntry {
            value: folder.clone(),
        };
        assert!(matches!(
            observe(&entry, &Probe::default()),
            Observation::Unreadable(_)
        ));
        let with = [
            PathBuf::from("/usr/bin"),
            PathBuf::from(format!("{}/", folder.display())),
        ];
        let probe = Probe {
            user_path: Some(&with),
        };
        assert_eq!(present(observe(&entry, &probe)), path_entry_hash(&folder));
        let without = [PathBuf::from("/usr/bin")];
        let probe = Probe {
            user_path: Some(&without),
        };
        assert_eq!(observe(&entry, &probe), Observation::Missing);
        std::fs::remove_file(&bin).unwrap();
        assert_eq!(observe(&target, &Probe::default()), Observation::Missing);
    }

    #[test]
    fn drift_lists_every_entry_in_record_order() {
        let dir = tempfile::tempdir().unwrap();
        let record = sample_record(dir.path());
        let reports = detect_drift(&record, &Probe::default());
        let kinds: Vec<&str> = reports
            .iter()
            .map(|r| match &r.target {
                Target::Binary { .. } => "binary",
                Target::PathEntry { .. } => "path_entry",
                Target::TomlTable { .. } => "toml_table",
                Target::JsonEntry { file, .. } => match file.file_name().unwrap().to_str() {
                    Some("claude_desktop_config.json") => "json:desktop",
                    _ => "json:opencode",
                },
                Target::File { .. } => "file",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "binary",
                "path_entry",
                "toml_table",
                "json:desktop",
                "json:opencode"
            ]
        );
        assert_eq!(
            reports.iter().map(|r| r.scope).collect::<Vec<_>>(),
            [
                Scope::Install,
                Scope::Install,
                Scope::Agent(AgentId::Codex),
                Scope::Agent(AgentId::Codex),
                Scope::Agent(AgentId::Codex),
            ]
        );
        assert_eq!(reports[0].drift, Drift::Missing);
        assert_eq!(
            reports[1].drift,
            Drift::Unreadable {
                reason: "the PATH was not inspected".to_owned()
            }
        );
        for report in &reports[2..] {
            assert_eq!(report.drift, Drift::Missing);
        }
    }

    #[test]
    fn json_user_key_inside_entry_is_unchanged_and_managed_key_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.jsonc");
        std::fs::write(&file, OPENCODE).unwrap();
        let record = record_for(Scope::Agent(AgentId::OpenCode), &opencode_target(&file));
        let user = OPENCODE.replace(
            "\"type\": \"local\",",
            "\"type\": \"local\", \"enabled\": false,",
        );
        std::fs::write(&file, user).unwrap();
        assert_eq!(only_drift(&record), Drift::Unchanged);
        std::fs::write(
            &file,
            OPENCODE.replace("ragflow-claude-mcp", "other-server"),
        )
        .unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
        std::fs::write(&file, OPENCODE.replace("\"type\": \"local\", ", "")).unwrap();
        assert!(
            matches!(only_drift(&record), Drift::Changed { .. }),
            "a managed key that disappears is a change"
        );
    }

    #[test]
    fn json_entry_without_managed_keys_hashes_the_whole_value() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.jsonc");
        std::fs::write(&file, OPENCODE).unwrap();
        let Target::JsonEntry {
            file: f, pointer, ..
        } = opencode_target(&file)
        else {
            unreachable!()
        };
        let whole = Target::JsonEntry {
            file: f,
            pointer,
            managed_keys: None,
        };
        let record = record_for(Scope::Agent(AgentId::OpenCode), &whole);
        let user = OPENCODE.replace(
            "\"type\": \"local\",",
            "\"type\": \"local\", \"enabled\": false,",
        );
        std::fs::write(&file, user).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn toml_user_key_inside_table_is_unchanged_and_managed_key_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let target = Target::TomlTable {
            file: file.clone(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["command"]).unwrap()),
        };
        let record = record_for(Scope::Agent(AgentId::Codex), &target);
        std::fs::write(&file, format!("{TOML_V1}OPENAI_API_KEY = \"sk-user\"\n")).unwrap();
        assert_eq!(
            only_drift(&record),
            Drift::Unchanged,
            "a variable the user adds beside the one of the installer is not hashed"
        );
        std::fs::write(&file, TOML_V1.replace("/bin/", "/moved/")).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn a_dotted_managed_key_names_one_key_of_an_object_of_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let managed = Some(key_path(&["command", "env.RAGFLOW_CONFIG_PATH"]).unwrap());
        let target = Target::TomlTable {
            file: file.clone(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: managed.clone(),
        };
        let record = record_for(Scope::Agent(AgentId::Codex), &target);
        // Another variable beside the one of the installer, inside `env`.
        std::fs::write(&file, format!("{TOML_V1}OPENAI_API_KEY = \"sk-user\"\n")).unwrap();
        assert_eq!(
            only_drift(&record),
            Drift::Unchanged,
            "only RAGFLOW_CONFIG_PATH of `env` is hashed"
        );
        std::fs::write(&file, TOML_V1.replace("/state/ragflow-mcp", "/elsewhere")).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));

        // The same for a JSON entry, as Claude Desktop holds it.
        let desktop = Target::JsonEntry {
            file: file.clone(),
            pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
            managed_keys: managed,
        };
        let entry = "\"command\": \"/bin/ragflow-claude-mcp\"";
        let path = "\"RAGFLOW_CONFIG_PATH\": \"/state/config.json\"";
        let json = |entry: &str, env: &str| {
            format!("{{\"mcpServers\": {{\"ragflow\": {{{entry}, \"env\": {{{env}}}}}}}}}\n")
        };
        std::fs::write(&file, json(entry, path)).unwrap();
        let record = record_for(Scope::Agent(AgentId::ClaudeDesktop), &desktop);
        std::fs::write(
            &file,
            json(
                &format!("{entry}, \"args\": []"),
                &format!("{path}, \"OPENAI_API_KEY\": \"sk-user\""),
            )
            .replace(
                "\"ragflow\": {",
                "\"other\": {\"command\": \"x\"}, \"ragflow\": {",
            ),
        )
        .unwrap();
        assert_eq!(
            only_drift(&record),
            Drift::Unchanged,
            "another key of the entry, another variable in `env` and another server are not hashed"
        );
        std::fs::write(&file, json(entry, &path.replace("/state/", "/moved/"))).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn managed_keys_are_the_top_level_keys_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let target = Target::TomlTable {
            file: file.clone(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["command", "env"]).unwrap()),
        };
        let record = record_for(Scope::Agent(AgentId::Codex), &target);
        // `env` is a managed key, so everything under it counts: a variable
        // the user adds there is a change.
        std::fs::write(&file, format!("{TOML_V1}OPENAI_API_KEY = \"sk-user\"\n")).unwrap();
        assert!(matches!(only_drift(&record), Drift::Changed { .. }));
    }

    #[test]
    fn an_entry_left_with_only_user_keys_is_missing() {
        let json = opencode_target(Path::new("/h/opencode.jsonc"));
        let user_only = "{\"mcp\": {\"servers\": {\"ragflow\": {\"enabled\": false}}}}";
        assert_eq!(
            observe_in(&json, user_only.as_bytes()),
            Observation::Missing
        );
        let empty = "{\"mcp\": {\"servers\": {\"ragflow\": {}}}}";
        assert_eq!(observe_in(&json, empty.as_bytes()), Observation::Missing);
        let one_left = "{\"mcp\": {\"servers\": {\"ragflow\": {\"type\": \"local\", \"x\": 1}}}}";
        assert!(matches!(
            observe_in(&json, one_left.as_bytes()),
            Observation::Present(_)
        ));
        let toml = Target::TomlTable {
            file: Path::new("/h/config.toml").to_path_buf(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["command"]).unwrap()),
        };
        let user_only = "[mcp_servers.ragflow]\nmodel = \"mine\"\n";
        assert_eq!(
            observe_in(&toml, user_only.as_bytes()),
            Observation::Missing
        );
        let whole = Target::JsonEntry {
            file: Path::new("/h/opencode.jsonc").to_path_buf(),
            pointer: key_path(&["mcp", "servers", "ragflow"]).unwrap(),
            managed_keys: None,
        };
        assert!(matches!(
            observe_in(&whole, empty.as_bytes()),
            Observation::Present(_)
        ));
    }

    #[test]
    fn json_entry_after_hash_comes_from_planned_bytes() {
        let planned = JSON_V1.replace("/bin/", "/moved/");
        let target = json_target(Path::new("/h/.claude.json"));
        let after = present(observe_in(&target, planned.as_bytes()));
        // The hash is over the entry alone, in canonical JSON: the comment,
        // the other key and the layout of the file are not part of it.
        let canonical = "{\"args\":[],\"command\":\"/moved/ragflow-claude-mcp\",\
             \"env\":{\"RAGFLOW_CONFIG_PATH\":\"/state/ragflow-mcp/config.json\"},\"type\":\"stdio\"}";
        assert_eq!(after, Sha256Hex::of(canonical.as_bytes()));
        // Once the planned bytes are on disk, the entry gives the same hash.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        let target = json_target(&file);
        fsx::write_atomic(&file, planned.as_bytes()).unwrap();
        assert_eq!(
            observe(&target, &Probe::default()),
            Observation::Present(after)
        );
    }

    /// Disk at v1 with a `done` record; then a run that changes the entry
    /// to v2.
    struct Crash {
        dir: tempfile::TempDir,
        store: RecordStore,
        file: PathBuf,
        target: Target,
        v1: Sha256Hex,
        v2: Sha256Hex,
        v2_text: String,
    }

    /// The agent of the crash fixture.
    const SCOPE: Scope = Scope::Agent(AgentId::OpenCode);

    fn crash_setup() -> Crash {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path().join("state"));
        let file = dir.path().join("opencode.json");
        std::fs::write(&file, JSON_V1).unwrap();
        let target = json_target(&file);
        store.save(&record_for(SCOPE, &target)).unwrap();
        let v2_text = JSON_V1.replace("/bin/", "/moved/");
        let v1 = present(observe_in(&target, JSON_V1.as_bytes()));
        let v2 = present(observe_in(&target, v2_text.as_bytes()));
        Crash {
            dir,
            store,
            file,
            target,
            v1,
            v2,
            v2_text,
        }
    }

    /// Journal step 1 and 2 of a run that changes the entry to v2: the
    /// backup, then `applying` saved.
    fn begin(c: &Crash) {
        let mut record = c.store.load().unwrap().unwrap();
        let at = UtcTimestamp::now();
        let backup = c.store.backup(&c.file, &at).unwrap();
        let change = PendingChange {
            target: c.target.clone(),
            before: Some(c.v1.clone()),
            after: Some(c.v2.clone()),
            backup,
            created_file: false,
            missing_parents: Some(0),
        };
        c.store.journal_begin(&mut record, SCOPE, change).unwrap();
    }

    fn scan(c: &Crash) -> (InstallRecord, Vec<RecoveryReport>) {
        let record = c.store.load().unwrap().unwrap();
        let reports = recovery_scan(&record, &Probe::default());
        (record, reports)
    }

    #[test]
    fn crash_after_backup_before_record_save_leaves_a_clean_record() {
        let c = crash_setup();
        let at = UtcTimestamp::now();
        let backup = c.store.backup(&c.file, &at).unwrap().unwrap();
        let (record, reports) = scan(&c);
        assert!(reports.is_empty());
        assert_eq!(only_drift(&record), Drift::Unchanged);
        assert_eq!(
            std::fs::read(backup.resolve(c.store.dir())).unwrap(),
            JSON_V1.as_bytes()
        );
    }

    #[test]
    fn crash_after_applying_saved_before_target_write_is_not_applied() {
        let c = crash_setup();
        begin(&c);
        // What the crash left on disk: the entry is `applying`, with both
        // hashes and the backup.
        let on_disk = c.store.load().unwrap().unwrap();
        let entry = on_disk.find(SCOPE, &c.target).unwrap();
        assert_eq!(entry.state, EntryState::Applying);
        assert_eq!(
            (entry.sha256.clone(), entry.before_sha256.clone()),
            (Some(c.v2.clone()), Some(c.v1.clone()))
        );
        assert!(entry.was_managed && entry.backup.is_some());
        assert_eq!(on_disk.done().len(), 0);
        let (mut record, reports) = scan(&c);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].recovery, Recovery::NotApplied);
        assert_eq!(reports[0].target, c.target);
        record.undo_change(SCOPE, &c.target).unwrap();
        assert!(record.applying().is_empty());
        assert_eq!(only_drift(&record), Drift::Unchanged);
        let entry = record.find(SCOPE, &c.target).unwrap();
        assert_eq!(entry.state, EntryState::Done);
        assert_eq!(entry.sha256, Some(c.v1));
    }

    #[test]
    fn crash_after_target_write_before_done_is_applied() {
        let c = crash_setup();
        begin(&c);
        fsx::write_atomic(&c.file, c.v2_text.as_bytes()).unwrap();
        let (mut record, reports) = scan(&c);
        assert_eq!(reports[0].recovery, Recovery::Applied);
        c.store
            .journal_finish(&mut record, SCOPE, &c.target)
            .unwrap();
        let record = c.store.load().unwrap().unwrap();
        assert!(record.applying().is_empty());
        assert_eq!(only_drift(&record), Drift::Unchanged);
        let entry = record.find(SCOPE, &c.target).unwrap();
        assert!(entry.backup.is_some());
        assert_eq!(entry.before_sha256, None);
        assert_eq!(entry.sha256, Some(c.v2));
    }

    #[test]
    fn crash_then_outside_edit_is_diverged() {
        let c = crash_setup();
        begin(&c);
        std::fs::write(&c.file, "{\"mcpServers\": {\"ragflow\": 1}}").unwrap();
        let (_, reports) = scan(&c);
        assert!(matches!(
            reports[0].recovery,
            Recovery::Diverged { actual: Some(_) }
        ));
        // Gone altogether: neither the old nor the new state.
        std::fs::remove_file(&c.file).unwrap();
        let (_, reports) = scan(&c);
        assert_eq!(reports[0].recovery, Recovery::Diverged { actual: None });
        // A file that cannot be parsed is not compared at all.
        std::fs::write(&c.file, "{\"mcpServers\": {\"ragflow\": \"sk-SECRET").unwrap();
        let (_, reports) = scan(&c);
        let Recovery::Unreadable { reason } = &reports[0].recovery else {
            panic!("expected unreadable");
        };
        assert!(!reason.contains("sk-SECRET"), "{reason}");
    }

    #[test]
    fn crash_during_new_entry_or_removal_is_classified() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.md");
        let target = Target::File { file: file.clone() };
        let mut record = InstallRecord::new();
        let content = present(observe_in(&target, b"line\n"));
        record.begin_change(Scope::Install, change(&target, None, Some(content.clone())));
        // A new entry whose file is not there yet: nothing was written.
        let first = recovery_scan(&record, &Probe::default());
        assert_eq!(first[0].recovery, Recovery::NotApplied);
        std::fs::write(&file, "line\n").unwrap();
        record.finish_change(Scope::Install, &target).unwrap();
        record.begin_change(Scope::Install, change(&target, Some(content), None));
        // A removal whose file is gone: it was written.
        std::fs::remove_file(&file).unwrap();
        let removal = recovery_scan(&record, &Probe::default());
        assert_eq!(removal[0].recovery, Recovery::Applied);
        // Still there: the removal did not happen.
        std::fs::write(&file, "line\n").unwrap();
        let removal = recovery_scan(&record, &Probe::default());
        assert_eq!(removal[0].recovery, Recovery::NotApplied);
    }

    #[test]
    fn interrupted_changes_are_finished_or_undone() {
        // One run changes two managed entries: it backs both up, saves them
        // as `applying`, writes the first target, and is interrupted before
        // it writes the second.
        let c = crash_setup();
        let file = c.dir.path().join("config.toml");
        std::fs::write(&file, TOML_V1).unwrap();
        let second = toml_target(&file);
        let t2_text = TOML_V1.replace("/bin/", "/moved/");
        let t1 = present(observe_in(&second, TOML_V1.as_bytes()));
        let t2 = present(observe_in(&second, t2_text.as_bytes()));
        let codex = Scope::Agent(AgentId::Codex);
        // Both entries are managed and `done` before the run.
        let mut record = c.store.load().unwrap().unwrap();
        record.agents.insert(
            AgentId::Codex,
            record_for(codex, &second).agents[&AgentId::Codex].clone(),
        );
        c.store.save(&record).unwrap();
        let at = UtcTimestamp::now();
        c.store
            .journal_begin(
                &mut record,
                codex,
                PendingChange {
                    target: second.clone(),
                    before: Some(t1.clone()),
                    after: Some(t2.clone()),
                    backup: c.store.backup(&file, &at).unwrap(),
                    created_file: false,
                    missing_parents: Some(0),
                },
            )
            .unwrap();
        begin(&c);
        fsx::write_atomic(&c.file, c.v2_text.as_bytes()).unwrap();
        let on_disk = c.store.load().unwrap().unwrap();
        assert_eq!(on_disk.applying().len(), 2);
        assert!(on_disk.done().is_empty());

        // The next start: the disk says which is which.
        let mut record = on_disk;
        let reports = recovery_scan(&record, &Probe::default());
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].scope, codex);
        assert_eq!(reports[0].recovery, Recovery::NotApplied);
        assert_eq!(reports[1].scope, SCOPE);
        assert_eq!(reports[1].recovery, Recovery::Applied);
        for report in reports {
            match report.recovery {
                Recovery::Applied => record.finish_change(report.scope, &report.target).unwrap(),
                Recovery::NotApplied => record.undo_change(report.scope, &report.target).unwrap(),
                other => panic!("nothing diverged here: {other:?}"),
            }
        }
        c.store.save(&record).unwrap();

        // After the save the record is clean and says what is on disk.
        let record = c.store.load().unwrap().unwrap();
        assert!(record.applying().is_empty());
        assert!(record.is_consistent());
        assert_eq!(record.done().len(), 2);
        let drifts: Vec<Drift> = detect_drift(&record, &Probe::default())
            .into_iter()
            .map(|r| r.drift)
            .collect();
        assert_eq!(drifts, [Drift::Unchanged, Drift::Unchanged]);
        let written = record.find(SCOPE, &c.target).unwrap();
        assert_eq!(written.sha256, Some(c.v2));
        assert!(written.backup.is_some());
        let undone = record.find(codex, &second).unwrap();
        assert_eq!(
            (undone.state, undone.sha256.clone()),
            (EntryState::Done, Some(t1))
        );
        assert_eq!(undone.before_sha256, None);
    }

    #[test]
    fn secret_inside_a_json_entry_is_stored_only_as_a_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path().join("state"));
        let file = dir.path().join(".claude.json");
        let secret = "sk-test-0123456789abcdef";
        let doc = format!(
            "{{\"mcpServers\": {{\"ragflow\": {{\"command\": \"/bin/ragflow-claude-mcp\", \"env\": {{\"RAGFLOW_API_KEY\": \"{secret}\"}}}}}}}}"
        );
        std::fs::write(&file, &doc).unwrap();
        let target = json_target(&file);
        let record = record_for(Scope::Agent(AgentId::ClaudeDesktop), &target);
        store.save(&record).unwrap();
        let text = std::fs::read_to_string(store.record_path()).unwrap();
        assert!(
            !text.contains(secret) && !text.contains("RAGFLOW_API_KEY") && !text.contains("sk-")
        );
        let canonical = "{\"command\":\"/bin/ragflow-claude-mcp\",\"env\":{\"RAGFLOW_API_KEY\":\"sk-test-0123456789abcdef\"}}";
        let hash = Sha256Hex::of(canonical.as_bytes());
        assert_eq!(record.done()[0].1.sha256, Some(hash.clone()));
        assert!(text.contains(hash.as_str()));
    }
}
