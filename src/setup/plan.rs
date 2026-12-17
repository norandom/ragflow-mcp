//! Ported from mmhmem, `src/setup/plan.rs` and `src/setup/plan_tests.rs` of
//! that project (Apache-2.0; task 2.6): the plan of a run, its changes and
//! the diff of the review screen (spec `.kiro/specs/agent-setup`, design.md
//! §6; criteria 4.3, 6.3, 9.3 and 10.2).
//!
//! A [`Plan`] is built once, shown on the review screen and then applied
//! unchanged (criterion 9.3): the apply in `plan_apply.rs` writes exactly each
//! [`Change::after`]; nothing is recomputed after the user confirms. The
//! modules next to this file do the rest:
//!
//! - `plan_check.rs`: the check of one agent's changes before the first
//!   write (stale files, re-parse of the new content, plan coherence).
//! - `plan_apply.rs`: the journaled apply and the rollback.
//!
//! **One change per entry, chained per file.** A [`Change`] carries one
//! record [`Target`] plus the *whole-file* bytes before and after it. When
//! several entries live in one file, the planner emits one change per entry
//! in order, and each later change's `before` is exactly the previous
//! change's `after`. Every change is therefore reviewed with its own diff,
//! written as exactly the reviewed bytes, and journaled as its own record
//! entry. The pre-write check refuses a chain that does not follow on, and a
//! later change that would alter an earlier change's entry, so the record
//! always matches the final file.
//!
//! **Per change, in order (criteria 4.3 and 6.3):** check the file still
//! holds `before`; back up the file into the run's backup folder; save the
//! record with the entry `applying` (its `after` hash computed from the
//! planned bytes); write the file atomically (owner-only when
//! [`Change::owner_only`], or delete it when `after` is `None`); save the
//! record with the entry `done`.
//!
//! **Per agent (criteria 4.2 and 4.4):** all of an agent's changes are
//! checked before the first write. A stale file or invalid new content skips
//! the whole agent with nothing written. A failure during the writes restores
//! that agent's files from this run's backups in reverse order, puts its
//! record entries back as they were, and the other agents continue.
//!
//! **Nothing here shows or logs file contents (criterion 10.2).** The
//! `Debug` of [`Change`] shows only lengths, and messages name files, never
//! contents. The settings file holds the keys of the user: it is for the
//! owner only and its change has [`Change::hide_diff`] as well, so the review
//! screen shows one line for it and never a diff.
//!
//! **The difference of an entry shows the entry alone (criteria 6.4 and
//! 10.2).** The file of an agent is shared: it holds the other servers of the
//! user, with their secrets. So the diff of a `json_entry` or a `toml_table`
//! is made of the value of that entry alone, before and after, as the editors
//! read it ([`crate::setup::edit::json::get`], [`crate::setup::edit::toml`]),
//! never of the lines around it. What was changed outside the installer is
//! seen there, and nothing else is.

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::setup::edit;
use crate::setup::record::{
    BackupPath, KeySegment, ManagedEntry, Scope, Sha256Hex, Target, UtcTimestamp,
};
use crate::setup::user_path::PathValue;

/// The diff line shown instead of the contents of an owner-only file or of a
/// change with [`Change::hide_diff`].
pub const HIDDEN_DIFF: &str = "contents hidden (contains a key)";
/// The diff line shown for content that is not UTF-8 text.
pub const BINARY_DIFF: &str = "contents not shown (not text)";
/// The diff line shown when a change leaves the file bytes as they are.
pub const NO_DIFF: &str = "no change to the file contents";
/// The name of the side of an entry diff where the entry does not exist: the
/// entry is added or removed.
pub const NO_ENTRY: &str = "(no entry)";

/// What a change does to its entry (for the review screen: `+`, `~` or `-`
/// before the one line of [`Change::summary`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The installer's entry or file is new.
    Add,
    /// The installer's entry or file is changed.
    Update,
    /// The installer's entry or file is taken out.
    Remove,
}

/// Everything one run will change, in apply order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// When the run started: names the backup folder, one per run.
    pub run: UtcTimestamp,
    /// The changes, grouped by agent in the order the agents first appear.
    pub changes: Vec<Change>,
}

/// One planned change of one record entry, with whole-file bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Change {
    /// Whose entry (an agent, or install-wide).
    pub scope: Scope,
    /// The record entry this change adds, updates or removes.
    pub target: Target,
    /// The file written; must be the file `target` names (for a
    /// [`Target::PathEntry`]: the folder).
    pub file: PathBuf,
    /// What the change does.
    pub action: Action,
    /// The whole file as read at plan time (`None`: the file did not exist).
    /// For a [`Target::PathEntry`]: the user's `PATH` value
    /// ([`PathValue::encode`]).
    pub before: Option<Vec<u8>>,
    /// The exact whole file to write (`None`: delete the file; only for a
    /// [`Target::File`] or a [`Target::Binary`] the installer owns).
    pub after: Option<Vec<u8>>,
    /// Write with [`crate::setup::fsx::write_owner_only`]: the file holds a
    /// key, so only its owner may read it (criterion 10.1). Its contents are
    /// never shown or logged.
    pub owner_only: bool,
    /// Never show the contents in the diff, but keep the file's permissions.
    /// Set for the settings file, which holds the keys of the user and is for
    /// the owner only too (criterion 10.2: no key is ever written into a
    /// diff), and for any shared file that may hold a key. The review screen
    /// shows the one line of [`Change::summary`] for it, and [`Change::diff`]
    /// gives [`HIDDEN_DIFF`].
    pub hide_diff: bool,
    /// Parent keys the change creates (JSON and TOML), or the folders created
    /// for the binary: stored in the record so removal prunes only those.
    pub missing_parents: Option<u32>,
    /// One plain-language line for the review screen.
    pub summary: String,
}

impl fmt::Debug for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = |b: &Option<Vec<u8>>| b.as_ref().map(Vec::len);
        f.debug_struct("Change")
            .field("scope", &self.scope)
            .field("target", &self.target)
            .field("file", &self.file)
            .field("action", &self.action)
            .field("before_len", &len(&self.before))
            .field("after_len", &len(&self.after))
            .field("owner_only", &self.owner_only)
            .field("hide_diff", &self.hide_diff)
            .field("missing_parents", &self.missing_parents)
            .field("summary", &self.summary)
            .finish()
    }
}

impl Change {
    /// A unified diff for the review screen. Owner-only and hidden-diff
    /// changes give [`HIDDEN_DIFF`] and identical bytes [`NO_DIFF`]. An
    /// entry shows alone, before and after, as its editor reads it
    /// (criterion 10.2): a [`Target::JsonEntry`] through
    /// [`crate::setup::edit::json::get`] and a [`Target::TomlTable`] through
    /// [`crate::setup::edit::toml::get_item_json`], with the side where the
    /// entry is absent empty. A whole file shows whole, the entry of `PATH`
    /// shows its folders, and a program only [`BINARY_DIFF`].
    pub fn diff(&self) -> String {
        if self.owner_only || self.hide_diff {
            return HIDDEN_DIFF.to_owned();
        }
        if self.before == self.after {
            return NO_DIFF.to_owned();
        }
        let name = self.file.display().to_string();
        match &self.target {
            Target::JsonEntry { pointer, .. } => {
                let keys = words(pointer);
                return entry_diff(&self.before, &self.after, &name, |text| {
                    edit::json::get(text, &keys).ok().flatten()
                });
            }
            Target::TomlTable { key, .. } => {
                let keys = words(key);
                return entry_diff(&self.before, &self.after, &name, |text| {
                    edit::toml::get_item_json(text, &keys).ok().flatten()
                });
            }
            Target::PathEntry { .. } => return path_diff(&self.before, &self.after),
            Target::Binary { .. } => return BINARY_DIFF.to_owned(),
            Target::File { .. } => {}
        }
        let (Ok(old), Ok(new)) = (text_of(&self.before), text_of(&self.after)) else {
            return BINARY_DIFF.to_owned();
        };
        let old_name = if self.before.is_some() {
            name.as_str()
        } else {
            "(new file)"
        };
        let new_name = if self.after.is_some() {
            name.as_str()
        } else {
            "(deleted)"
        };
        similar::TextDiff::from_lines(old, new)
            .unified_diff()
            .header(old_name, new_name)
            .to_string()
    }
}

/// The path of an entry as the editors take it.
fn words(path: &[KeySegment]) -> Vec<&str> {
    path.iter().map(KeySegment::as_str).collect()
}

/// The unified diff of the value of one entry, before and after, pretty as
/// the editors print it (the keys of every object sorted). `value` reads the
/// entry in the text of its file; a side where nothing can be read (the
/// entry is not there, or the file does not parse) is empty, so the entry
/// shows as added or removed. Nothing of the rest of the file is shown
/// (criterion 10.2).
fn entry_diff(
    before: &Option<Vec<u8>>,
    after: &Option<Vec<u8>>,
    name: &str,
    value: impl Fn(&str) -> Option<Value>,
) -> String {
    let side = |bytes: &Option<Vec<u8>>| {
        let text = bytes
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok());
        text.and_then(&value).map_or_else(String::new, |value| {
            format!(
                "{}\n",
                serde_json::to_string_pretty(&value).unwrap_or_default()
            )
        })
    };
    let (old, new) = (side(before), side(after));
    if old == new {
        return NO_DIFF.to_owned();
    }
    let side_name = |text: &str| {
        if text.is_empty() { NO_ENTRY } else { name }
    };
    similar::TextDiff::from_lines(&old, &new)
        .unified_diff()
        .header(side_name(&old), side_name(&new))
        .to_string()
}

/// The `PATH` folders before and after, one per line.
fn path_diff(before: &Option<Vec<u8>>, after: &Option<Vec<u8>>) -> String {
    let lines = |b: &Option<Vec<u8>>| -> String {
        b.as_deref()
            .and_then(|b| PathValue::decode(b).ok())
            .map(|v| v.entries())
            .unwrap_or_default()
            .iter()
            .map(|p| format!("{}\n", p.display()))
            .collect()
    };
    let (old, new) = (lines(before), lines(after));
    similar::TextDiff::from_lines(&old, &new)
        .unified_diff()
        .header("PATH", "PATH")
        .to_string()
}

/// The bytes as text (`""` when absent).
fn text_of(bytes: &Option<Vec<u8>>) -> Result<&str, std::str::Utf8Error> {
    bytes.as_deref().map_or(Ok(""), std::str::from_utf8)
}

impl Plan {
    /// An empty plan for the run started at `run`.
    pub fn new(run: UtcTimestamp) -> Self {
        Self {
            run,
            changes: Vec::new(),
        }
    }

    /// The scopes in the plan, in the order they first appear.
    pub fn scopes(&self) -> Vec<Scope> {
        let mut scopes = Vec::new();
        for change in &self.changes {
            if !scopes.contains(&change.scope) {
                scopes.push(change.scope);
            }
        }
        scopes
    }

    /// The changes of `scope`, in plan order.
    pub fn changes_for(&self, scope: Scope) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter(move |c| c.scope == scope)
    }
}

/// The file a target lives in (`None` for a `PATH` entry, which is not a
/// file change).
pub fn target_file(target: &Target) -> Option<&Path> {
    match target {
        Target::File { file }
        | Target::JsonEntry { file, .. }
        | Target::TomlTable { file, .. }
        | Target::Binary { path: file } => Some(file),
        Target::PathEntry { .. } => None,
    }
}

/// Why an agent was skipped with nothing written (criterion 4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    /// The file no longer holds the bytes shown on the review screen.
    Stale {
        /// The changed file.
        file: PathBuf,
    },
    /// The planned content or the plan itself is not valid.
    Invalid {
        /// The file concerned.
        file: PathBuf,
        /// Fixed reason with positions only, no contents.
        reason: String,
    },
    /// The file could not be read to compare it with the plan.
    Unreadable {
        /// The file concerned.
        file: PathBuf,
        /// The OS error kind, no contents.
        reason: String,
    },
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stale { file } => write!(
                f,
                "{} changed since you reviewed the changes; nothing was changed",
                file.display()
            ),
            Self::Invalid { file, reason } => write!(
                f,
                "the new content for {} is not valid ({reason}); nothing was changed",
                file.display()
            ),
            Self::Unreadable { file, reason } => write!(
                f,
                "{} could not be read ({reason}); nothing was changed",
                file.display()
            ),
        }
    }
}

/// How one agent's part of the plan ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every change was written and recorded.
    Applied,
    /// A change failed or the check failed; the agent's files and record
    /// entries were restored.
    RolledBack {
        /// Plain reason (file names and OS errors, no contents).
        reason: String,
    },
    /// Restoring failed for some files; they are named in `problems`.
    RollbackIncomplete {
        /// Why the rollback started.
        reason: String,
        /// One line per file that could not be restored.
        problems: Vec<String>,
    },
    /// Nothing was written for the agent.
    Skipped(Skip),
}

/// One applied change, kept for a later rollback. Holds no file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Applied {
    /// The entry that was changed.
    pub(super) target: Target,
    /// The file that was written (for a `PATH` entry: the folder).
    pub(super) file: PathBuf,
    /// The backup of the run, relative to the record folder (`None`: the
    /// file did not exist).
    pub(super) backup: Option<BackupPath>,
    /// The record entry as it was before the change (`None`: none).
    pub(super) prior: Option<ManagedEntry>,
    /// The hash of the entry before the change (`None`: absent).
    pub(super) before_hash: Option<Sha256Hex>,
    /// The hash of the entry after the change (`None`: removed).
    pub(super) after_hash: Option<Sha256Hex>,
    /// The file is for the owner only.
    pub(super) owner_only: bool,
    /// For a `PATH` entry: the value to write back on rollback (`None`:
    /// there was no value).
    pub(super) path_restore: Option<Option<PathValue>>,
}

/// The result for one agent (or the install-wide scope).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReport {
    /// Whose changes.
    pub scope: Scope,
    /// How it ended.
    pub outcome: Outcome,
    /// The changes written, in apply order, until they are undone.
    pub(super) applied: Vec<Applied>,
    /// This run created the agent's record.
    pub(super) created_agent: bool,
}

impl AgentReport {
    /// The backups taken for this agent's applied changes, relative to the
    /// record folder (criterion 6.1: the record says where they are).
    pub fn backups(&self) -> Vec<&BackupPath> {
        self.applied
            .iter()
            .filter_map(|a| a.backup.as_ref())
            .collect()
    }

    /// The files this agent's applied changes wrote, in apply order.
    pub fn files(&self) -> Vec<&Path> {
        self.applied.iter().map(|a| a.file.as_path()).collect()
    }
}

/// The result of `apply` and `apply_with`, one report per scope in plan
/// order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    /// Per-scope results.
    pub agents: Vec<AgentReport>,
}

impl ApplyReport {
    /// The report for `scope`.
    pub fn agent(&self, scope: Scope) -> Option<&AgentReport> {
        self.agents.iter().find(|a| a.scope == scope)
    }
}

/// Why `rollback_agent` could not run or finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackError {
    /// The report holds no applied changes for this scope.
    NotApplied,
    /// Some files could not be restored (one line per file).
    Incomplete {
        /// One line per file, no contents.
        problems: Vec<String>,
    },
}

impl fmt::Display for RollbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotApplied => f.write_str("there are no applied changes to restore"),
            Self::Incomplete { problems } => {
                write!(
                    f,
                    "some files could not be restored: {}",
                    problems.join("; ")
                )
            }
        }
    }
}

impl std::error::Error for RollbackError {}

/// Tests of the plan (task 2.6): the diff of the review screen, the texts of
/// a skip and of a failed rollback, and the order of the scopes. The fixtures
/// at the top are shared by the tests of `plan_check.rs` and `plan_apply.rs`,
/// so the module is visible in the crate. Temporary folders only.
#[cfg(test)]
pub(crate) mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::setup::edit;
    use crate::setup::record::{
        AgentId, Drift, InstallRecord, Observation, PendingChange, Probe, RecordStore,
        detect_drift, key_path, observe_in,
    };
    use crate::setup::user_path::ValueKind;

    /// The scopes of the tests: Codex, Claude Code, Claude Desktop, OpenCode.
    pub(crate) const CODEX: Scope = Scope::Agent(AgentId::Codex);
    pub(crate) const CLAUDE: Scope = Scope::Agent(AgentId::ClaudeCode);
    pub(crate) const DESKTOP: Scope = Scope::Agent(AgentId::ClaudeDesktop);
    pub(crate) const OPENCODE: Scope = Scope::Agent(AgentId::OpenCode);

    /// Codex's file before the installer adds its table, and after.
    pub(crate) const TOML_BEFORE: &str = "# my settings\nmodel = \"o3\"\n";
    pub(crate) const TOML_AFTER: &str = "# my settings\nmodel = \"o3\"\n\n[mcp_servers.ragflow]\ncommand = \"/home/u/.local/bin/ragflow-claude-mcp\"\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"/home/u/.local/state/ragflow-mcp/config.json\"\n";

    /// The file of Claude before the installer adds anything: a comment and a
    /// key of the user, no `mcpServers` yet.
    pub(crate) const SETTINGS: &str = "{\n  // mine\n  \"theme\": \"dark\"\n}\n";

    /// A temporary home with a record store next to it.
    pub(crate) struct Env {
        /// The temporary folder; everything goes when it drops.
        pub(crate) _dir: tempfile::TempDir,
        /// The home folder of the test.
        pub(crate) root: PathBuf,
        /// The record store of the test.
        pub(crate) store: RecordStore,
    }

    pub(crate) fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        std::fs::create_dir_all(&root).unwrap();
        let store = RecordStore::new(dir.path().join("state"));
        Env {
            _dir: dir,
            root,
            store,
        }
    }

    pub(crate) fn run() -> UtcTimestamp {
        UtcTimestamp::try_from("2026-11-04T09:30:00Z".to_owned()).unwrap()
    }

    /// A plan of `changes` for the run of the tests.
    pub(crate) fn plan(changes: Vec<Change>) -> Plan {
        Plan {
            run: run(),
            changes,
        }
    }

    pub(crate) fn read(path: &Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    /// A change of `target` from `before` to `after` (`None`: no file, or a
    /// deleted file), with its file and its action taken from the target.
    pub(crate) fn change(
        scope: Scope,
        target: Target,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
    ) -> Change {
        let action = match (before, after) {
            (_, None) => Action::Remove,
            (None, Some(_)) => Action::Add,
            (Some(_), Some(_)) => Action::Update,
        };
        Change {
            scope,
            file: target_file(&target).unwrap().to_path_buf(),
            target,
            action,
            before: before.map(<[u8]>::to_vec),
            after: after.map(<[u8]>::to_vec),
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: "test change".to_owned(),
        }
    }

    pub(crate) fn file_target(file: &Path) -> Target {
        Target::File {
            file: file.to_path_buf(),
        }
    }

    /// The table `[mcp_servers.ragflow]` of Codex.
    pub(crate) fn toml_target(file: &Path) -> Target {
        Target::TomlTable {
            file: file.to_path_buf(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: None,
        }
    }

    pub(crate) fn json_target(file: &Path, keys: &[&str]) -> Target {
        Target::JsonEntry {
            file: file.to_path_buf(),
            pointer: key_path(keys).unwrap(),
            managed_keys: None,
        }
    }

    /// A JSON entry change computed with `edit::json::set`, as an agent
    /// plans it: `keys` set to `value` in `before` (a missing file is `{}`).
    pub(crate) fn json_set(
        scope: Scope,
        file: &Path,
        before: Option<&str>,
        keys: &[&str],
        value: &Value,
    ) -> Change {
        let input = before.unwrap_or("{}\n");
        let after = edit::json::set(input, keys, value).unwrap();
        let mut c = change(
            scope,
            json_target(file, keys),
            before.map(str::as_bytes),
            Some(after.as_bytes()),
        );
        c.action = Action::Add;
        c.missing_parents =
            Some(u32::try_from(edit::json::missing_parents(input, keys).unwrap()).unwrap());
        c
    }

    /// The entry of Claude Code and Claude Desktop, as the tests of
    /// `edit/json.rs` build it.
    pub(crate) fn mcp_entry() -> Value {
        json!({
            "command": "/home/u/.local/bin/ragflow-claude-mcp",
            "args": [],
            "env": {"RAGFLOW_CONFIG_PATH": "/home/u/.local/state/ragflow-mcp/config.json"}
        })
    }

    /// A second entry of the tests, `mcpServers.notes`.
    pub(crate) fn notes_entry() -> Value {
        json!({ "command": "notes" })
    }

    /// Two changes of one file: the entry `ragflow` of Claude, then a second
    /// entry in the same file, whose `before` is the `after` of the first.
    pub(crate) fn two_changes(file: &Path) -> (Change, Change) {
        let first = json_set(
            CLAUDE,
            file,
            Some(SETTINGS),
            &["mcpServers", "ragflow"],
            &mcp_entry(),
        );
        let mid = std::str::from_utf8(first.after.as_deref().unwrap()).unwrap();
        let second = json_set(
            CLAUDE,
            file,
            Some(mid),
            &["mcpServers", "notes"],
            &notes_entry(),
        );
        (first, second)
    }

    /// The hash `target` has in `bytes`; the entry must be there.
    pub(crate) fn present(target: &Target, bytes: &[u8]) -> Sha256Hex {
        match observe_in(target, bytes) {
            Observation::Present(h) => h,
            other => panic!("expected an entry, got {other:?}"),
        }
    }

    /// A record holding `target` as `done` with its hash in `bytes`.
    pub(crate) fn managed(record: &mut InstallRecord, scope: Scope, target: &Target, bytes: &[u8]) {
        record.begin_change(
            scope,
            PendingChange {
                target: target.clone(),
                before: None,
                after: Some(present(target, bytes)),
                backup: None,
                created_file: false,
                missing_parents: Some(1),
            },
        );
        record.finish_change(scope, target).unwrap();
    }

    /// Nothing is `applying`, and the saved record is the one in memory.
    pub(crate) fn assert_saved(e: &Env, record: &InstallRecord) {
        assert!(record.applying().is_empty(), "leftover applying entries");
        assert_eq!(e.store.load().unwrap().as_ref(), Some(record));
    }

    /// Record and disk agree, nothing is `applying`, and the saved record is
    /// the one in memory. (Not for a record with a `PATH` entry: the default
    /// probe does not inspect the user's `PATH`.)
    pub(crate) fn assert_record_matches_disk(e: &Env, record: &InstallRecord) {
        for report in detect_drift(record, &Probe::default()) {
            assert_eq!(report.drift, Drift::Unchanged, "{:?}", report.target);
        }
        assert_saved(e, record);
    }

    /// The outcome of `scope` in `report`.
    pub(crate) fn outcome(report: &ApplyReport, scope: Scope) -> &Outcome {
        &report.agent(scope).unwrap().outcome
    }

    /// A `PATH` value of `kind` that holds `text` and `nuls` terminating
    /// NULs.
    pub(crate) fn value(kind: ValueKind, text: &str, nuls: usize) -> PathValue {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.extend(std::iter::repeat_n(0, nuls));
        PathValue {
            kind,
            data: units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        }
    }

    /// The folder of the binary on Windows (criterion 9.4), as a fixture.
    pub(crate) fn folder() -> PathBuf {
        PathBuf::from(r"C:\Users\u\AppData\Local\Programs\ragflow-mcp")
    }

    /// The `PATH` change of the installer: the folder appended to `before`
    /// (`None`: there is no value, so a new one is created).
    pub(crate) fn path_change(before: Option<&PathValue>) -> Change {
        let after = before.map_or_else(
            || PathValue::new_with(&folder()),
            |b| b.with_folder(&folder()),
        );
        Change {
            scope: Scope::Install,
            target: Target::PathEntry { value: folder() },
            file: folder(),
            action: Action::Add,
            before: before.map(PathValue::encode),
            after: Some(after.encode()),
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: "add".to_owned(),
        }
    }

    #[test]
    fn diff_is_unified_and_hides_what_it_must() {
        let file = PathBuf::from("/home/u/guide.md");
        let add = change(CODEX, file_target(&file), None, Some(b"one\ntwo\n"));
        let diff = add.diff();
        assert!(
            diff.contains("(new file)") && diff.contains("+one") && diff.contains("+two"),
            "{diff}"
        );
        let update = change(
            CODEX,
            file_target(&file),
            Some(b"one\ntwo\n"),
            Some(b"one\nthree\n"),
        );
        let diff = update.diff();
        assert!(
            diff.contains("-two") && diff.contains("+three") && diff.contains("@@"),
            "{diff}"
        );
        let same = change(CODEX, file_target(&file), Some(b"x\n"), Some(b"x\n"));
        assert_eq!(same.diff(), NO_DIFF);
        let gone = change(CODEX, file_target(&file), Some(b"x\n"), None);
        let diff = gone.diff();
        assert!(diff.contains("(deleted)") && diff.contains("-x"), "{diff}");
        let not_text = change(CODEX, file_target(&file), None, Some(&[0xff, 0x00, 0xfe]));
        assert_eq!(not_text.diff(), BINARY_DIFF);
        // The program is never shown as text, whatever its bytes.
        let binary = change(
            Scope::Install,
            Target::Binary {
                path: PathBuf::from("/home/u/bin/ragflow-claude-mcp"),
            },
            Some(b"old program"),
            Some(b"new program"),
        );
        assert_eq!(binary.diff(), BINARY_DIFF);
        // An entry is not shown as its whole file: only its value is.
        let file = PathBuf::from("/home/u/claude.json");
        let entry = json_set(
            CLAUDE,
            &file,
            Some(SETTINGS),
            &["mcpServers", "ragflow"],
            &mcp_entry(),
        );
        let diff = entry.diff();
        assert!(
            diff.contains("+  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(
            !diff.contains("theme"),
            "the rest of the file stays out: {diff}"
        );
    }

    /// The token of another server, next to the entry of the installer in
    /// the files of the tests of the diff.
    const TOKEN: &str = "other-server-token-not-a-real-one";

    #[test]
    fn the_diff_of_an_entry_shows_the_entry_alone() {
        let file = PathBuf::from("/home/u/claude_desktop_config.json");
        let keys = ["mcpServers", "ragflow"];
        // Another server sits next to the entry, with its token.
        let before = format!(
            "{{\n  \"mcpServers\": {{\n    \"other\": {{\n      \"command\": \"other\",\n\
             \"env\": {{ \"OTHER_TOKEN\": \"{TOKEN}\" }}\n    }}\n  }}\n}}\n"
        );
        // Added: the side before is empty, and nothing is taken out.
        let add = json_set(DESKTOP, &file, Some(&before), &keys, &mcp_entry());
        let diff = add.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(!diff.contains("(new file)"), "{diff}");
        assert!(
            diff.contains("+  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\""),
            "{diff}"
        );
        // Nothing is taken out: the only line that starts with `-` is the
        // header of the side before.
        assert!(
            diff.lines()
                .all(|line| !line.starts_with('-') || line.starts_with("---")),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN) && !diff.contains("other"), "{diff}");
        // Updated: the lines of the entry that changed, with context.
        let current = String::from_utf8(add.after.clone().unwrap()).unwrap();
        let mut moved = mcp_entry();
        moved["command"] = json!("/home/u/elsewhere/ragflow-claude-mcp");
        let update = json_set(DESKTOP, &file, Some(&current), &keys, &moved);
        let diff = update.diff();
        assert!(
            diff.contains("-  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\"")
                && diff.contains("+  \"command\": \"/home/u/elsewhere/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "{diff}");
        // Removed: the side after is empty.
        let after = edit::json::remove(&current, &keys).unwrap();
        let removed = change(
            DESKTOP,
            json_target(&file, &keys),
            Some(current.as_bytes()),
            Some(after.as_bytes()),
        );
        let diff = removed.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(!diff.contains("(deleted)"), "{diff}");
        assert!(
            diff.contains("-  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "{diff}");
        // Identical bytes: no difference at all, as for a file.
        let same = change(
            DESKTOP,
            json_target(&file, &keys),
            Some(current.as_bytes()),
            Some(current.as_bytes()),
        );
        assert_eq!(same.diff(), NO_DIFF);
    }

    #[test]
    fn the_diff_of_a_toml_table_shows_the_table_alone() {
        let file = PathBuf::from("/home/u/.codex/config.toml");
        // Another server sits next to the table, with its token.
        let before = format!(
            "# mine\n\n[mcp_servers.other]\ncommand = \"other\"\n\n\
             [mcp_servers.other.env]\nOTHER_TOKEN = \"{TOKEN}\"\n"
        );
        let after = format!(
            "{before}\n[mcp_servers.ragflow]\n\
             command = \"/home/u/.local/bin/ragflow-claude-mcp\"\n\n\
             [mcp_servers.ragflow.env]\n\
             RAGFLOW_CONFIG_PATH = \"/home/u/.local/state/ragflow-mcp/config.json\"\n"
        );
        // Added.
        let add = change(
            CODEX,
            toml_target(&file),
            Some(before.as_bytes()),
            Some(after.as_bytes()),
        );
        let diff = add.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(
            diff.contains("+  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(
            diff.contains(
                "+    \"RAGFLOW_CONFIG_PATH\": \"/home/u/.local/state/ragflow-mcp/config.json\""
            ),
            "{diff}"
        );
        assert!(
            !diff.contains(TOKEN) && !diff.contains("mcp_servers.other"),
            "{diff}"
        );
        // Updated: the command alone changes.
        let updated = after.replace(
            "/home/u/.local/bin/ragflow-claude-mcp",
            "/home/u/elsewhere/ragflow-claude-mcp",
        );
        let update = change(
            CODEX,
            toml_target(&file),
            Some(after.as_bytes()),
            Some(updated.as_bytes()),
        );
        let diff = update.diff();
        assert!(
            diff.contains("-  \"command\": \"/home/u/.local/bin/ragflow-claude-mcp\"")
                && diff.contains("+  \"command\": \"/home/u/elsewhere/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "{diff}");
        // Removed.
        let removed = change(
            CODEX,
            toml_target(&file),
            Some(updated.as_bytes()),
            Some(before.as_bytes()),
        );
        let diff = removed.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(
            diff.contains("-  \"command\": \"/home/u/elsewhere/ragflow-claude-mcp\""),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "{diff}");
    }

    #[test]
    fn the_diff_of_an_entry_whose_file_does_not_parse_shows_the_side_that_can() {
        let file = PathBuf::from("/home/u/claude_desktop_config.json");
        let keys = ["mcpServers", "ragflow"];
        let entry = b"{\"mcpServers\":{\"ragflow\":{\"command\":\"c\"}}}\n";
        // A file that does not parse on one side: that side is empty, and
        // nothing of it is shown.
        let added = change(
            DESKTOP,
            json_target(&file, &keys),
            Some(b"{ oops\n"),
            Some(entry),
        );
        let diff = added.diff();
        assert!(
            diff.contains(NO_ENTRY) && diff.contains("+  \"command\": \"c\""),
            "{diff}"
        );
        assert!(!diff.contains("oops"), "{diff}");
        let gone = change(
            DESKTOP,
            json_target(&file, &keys),
            Some(entry),
            Some(b"{ oops\n"),
        );
        let diff = gone.diff();
        assert!(
            diff.contains(NO_ENTRY) && diff.contains("-  \"command\": \"c\""),
            "{diff}"
        );
        assert!(!diff.contains("oops"), "{diff}");
        // Bytes that are not text on the side before.
        let bytes = change(
            DESKTOP,
            json_target(&file, &keys),
            Some(&[0xff, 0x00]),
            Some(entry),
        );
        assert!(
            bytes.diff().contains("+  \"command\": \"c\""),
            "{}",
            bytes.diff()
        );
    }

    #[test]
    fn a_hidden_entry_shows_nothing_not_even_the_entry() {
        let file = PathBuf::from("/home/u/.claude.json");
        let mut entry = json_set(
            CLAUDE,
            &file,
            Some(SETTINGS),
            &["mcpServers", "ragflow"],
            &mcp_entry(),
        );
        assert!(
            entry.diff().contains("+  \"command\""),
            "the entry is not hidden by itself"
        );
        entry.hide_diff = true;
        assert_eq!(entry.diff(), HIDDEN_DIFF);
        // Hidden comes first, before "no change".
        entry.after = entry.before.clone();
        assert_eq!(entry.diff(), HIDDEN_DIFF);
    }

    #[test]
    fn a_hidden_diff_shows_nothing_of_the_file() {
        let file = PathBuf::from("/home/u/settings.json");
        let secret = br#"{"api_key": "sk-test-SECRET"}"#;
        let mut c = change(
            Scope::Install,
            file_target(&file),
            Some(b"{}\n"),
            Some(secret),
        );
        assert!(
            c.diff().contains("SECRET"),
            "a file anyone can read shows its diff"
        );
        c.hide_diff = true;
        assert_eq!(c.diff(), HIDDEN_DIFF);
        // Hidden comes first, before "no change".
        c.after = c.before.clone();
        assert_eq!(c.diff(), HIDDEN_DIFF);
        let shown = format!("{c:?}");
        assert!(shown.contains("hide_diff: true"), "{shown}");
        assert!(!shown.contains("SECRET"), "{shown}");
    }

    #[test]
    fn a_skip_names_the_file_and_says_that_nothing_was_changed() {
        let file = PathBuf::from("/home/u/settings.json");
        let shown = file.display().to_string();
        let stale = Skip::Stale { file: file.clone() };
        assert_eq!(
            stale.to_string(),
            format!("{shown} changed since you reviewed the changes; nothing was changed")
        );
        let invalid = Skip::Invalid {
            file: file.clone(),
            reason: "not valid JSON (line 2, column 1: unexpected end of input)".to_owned(),
        };
        assert_eq!(
            invalid.to_string(),
            format!(
                "the new content for {shown} is not valid (not valid JSON (line 2, column 1: \
                 unexpected end of input)); nothing was changed"
            )
        );
        let unreadable = Skip::Unreadable {
            file,
            reason: "permission denied".to_owned(),
        };
        assert_eq!(
            unreadable.to_string(),
            format!("{shown} could not be read (permission denied); nothing was changed")
        );
        assert_eq!(
            RollbackError::NotApplied.to_string(),
            "there are no applied changes to restore"
        );
        let problems = vec![
            "a could not be restored".to_owned(),
            "b could not be restored".to_owned(),
        ];
        assert_eq!(
            RollbackError::Incomplete { problems }.to_string(),
            "some files could not be restored: a could not be restored; b could not be restored"
        );
    }

    #[test]
    fn a_plan_lists_each_scope_once_and_its_changes_in_plan_order() {
        let e = env();
        let a = e.root.join("claude.json");
        let b = e.root.join("config.toml");
        let c = e.root.join("claude_desktop_config.json");
        let plan = plan(vec![
            change(CLAUDE, file_target(&a), None, Some(b"a")),
            change(CODEX, file_target(&b), None, Some(b"b")),
            change(CLAUDE, file_target(&c), None, Some(b"c")),
        ]);
        assert_eq!(plan.scopes(), vec![CLAUDE, CODEX]);
        let claude: Vec<&Path> = plan
            .changes_for(CLAUDE)
            .map(|change| change.file.as_path())
            .collect();
        assert_eq!(claude, vec![a.as_path(), c.as_path()]);
        assert_eq!(plan.changes_for(DESKTOP).count(), 0);
        let empty = Plan::new(run());
        assert!(empty.scopes().is_empty() && empty.changes.is_empty());
        assert_eq!(empty.changes_for(Scope::Install).count(), 0);
    }
}
