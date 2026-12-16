//! Ported from mmhmem, `src/setup/record.rs` of that project (Apache-2.0;
//! task 2.7): the install record and its journal API (spec
//! `.kiro/specs/agent-setup`, design.md §6; criteria 6.1 to 6.5).
//!
//! One JSON file per user (`install.json`, schema 1) lists the installed
//! release, the binary, the `PATH` entry, the settings file, and per agent
//! every file or config entry the installer manages, the steps left to the
//! user and the last functional check. The modules next to this file hold the
//! rest: `record_types.rs` (validated values), `record_check.rs` (the stored
//! check result), `record_store.rs` (location, atomic save, load) and
//! `record_drift.rs` (normalization, drift detection, recovery scan). Their
//! public items are re-exported here, so one path names the record:
//! `setup::record`.
//!
//! **Journaling (criterion 6.3).** Each change runs in this order: write the
//! backup; [`InstallRecord::begin_change`] + save (entry `applying`); write
//! the target; [`InstallRecord::finish_change`] + save (entry `done`); after
//! an interruption [`recovery_scan`] tells finished from undone changes.
//!
//! **No secrets (criterion 6.2).** No field holds free-form text: values are
//! only [`Sha256Hex`] hashes, [`ReleaseTag`]s, [`UtcTimestamp`]s, config key
//! names, paths, booleans, counts and closed enums. A config entry is stored
//! only as the hash of its normalized value. The settings file is stored
//! only as its path.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use crate::setup::record_check::{CheckDetail, CheckResult, CheckStep, LastCheck, StepOutcome};
pub use crate::setup::record_drift::{
    Drift, DriftReport, Observation, Probe, Recovery, RecoveryReport, detect_drift, normalize_json,
    normalize_text, observe, observe_in, path_entry_hash, recovery_scan,
};
pub use crate::setup::record_store::{
    BACKUPS_DIR, LocationError, LocationInput, Os, RECORD_FILE, RecordError, RecordStore,
    UnreadableKind, parse_record,
};
pub use crate::setup::record_types::{
    BackupPath, InvalidValue, KeySegment, ReleaseTag, Sha256Hex, UtcTimestamp, key_path,
};

/// The only schema version this build reads and writes.
pub const SCHEMA_VERSION: u32 = 1;

/// The whole install record (`install.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    /// Always [`SCHEMA_VERSION`].
    pub schema: u32,
    /// The installed release, once a binary is installed.
    pub release: Option<ReleaseTag>,
    /// The installed binary.
    pub binary: Option<BinaryInfo>,
    /// The `PATH` entry for the binary's folder.
    pub path_entry: Option<PathEntryInfo>,
    /// Where the installer wrote the settings file; `None` until it did.
    ///
    /// The file is the user's: the record keeps no hash of it, no key and
    /// none of its content.
    #[serde(default)]
    pub settings_file: Option<PathBuf>,
    /// Install-wide managed entries (kinds `binary` and `path_entry`).
    #[serde(default)]
    pub managed: Vec<ManagedEntry>,
    /// Per-agent state.
    #[serde(default)]
    pub agents: BTreeMap<AgentId, AgentRecord>,
}

/// The installed binary's path and hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryInfo {
    /// Absolute path of the binary.
    pub path: PathBuf,
    /// SHA-256 of the binary file.
    pub sha256: Sha256Hex,
}

/// The `PATH` entry for the binary's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathEntryInfo {
    /// True when the installer added the entry (so removal takes it out
    /// again).
    pub added: bool,
    /// The folder on `PATH`.
    pub value: PathBuf,
    /// There was no `PATH` value before; removal deletes it when empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created_value: bool,
    /// The value ended in `;` before; removal keeps that `;`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trailing_separator: bool,
}

/// The agents the installer integrates with (design.md §7), in the order of
/// the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentId {
    /// Claude Code.
    ClaudeCode,
    /// Claude Desktop.
    ClaudeDesktop,
    /// Codex.
    Codex,
    /// OpenCode.
    #[serde(rename = "opencode")]
    OpenCode,
    /// Antigravity (the `agy` CLI and the IDE).
    Antigravity,
}

/// A step only the user can do (criterion 7.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingUserStep {
    /// Restart Claude Desktop, so that it reads its configuration again.
    RestartClaudeDesktop,
    /// Approve the `ragflow` server in Codex.
    ApproveInCodex,
}

/// Everything recorded for one agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRecord {
    /// Files and entries the installer manages for this agent.
    #[serde(default)]
    pub managed: Vec<ManagedEntry>,
    /// Steps only the user can do.
    #[serde(default)]
    pub pending_user_steps: Vec<PendingUserStep>,
    /// The last functional check.
    #[serde(default)]
    pub last_check: Option<LastCheck>,
}

/// What a managed entry points at. Equal targets mean the same entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// A whole file the installer owns.
    File {
        /// Absolute path.
        file: PathBuf,
    },
    /// One entry in a shared JSON/JSONC file, by object keys.
    JsonEntry {
        /// Absolute path.
        file: PathBuf,
        /// Object keys from the root, e.g. `["mcpServers", "ragflow"]`.
        pointer: Vec<KeySegment>,
        /// When set, only these top-level keys of the entry are hashed, so
        /// keys the user adds inside the installer's entry are not drift.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        managed_keys: Option<Vec<KeySegment>>,
    },
    /// One table in a shared TOML file, by key path.
    TomlTable {
        /// Absolute path.
        file: PathBuf,
        /// Keys from the root, e.g. `["mcp_servers", "ragflow"]`.
        key: Vec<KeySegment>,
        /// As for [`Target::JsonEntry`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        managed_keys: Option<Vec<KeySegment>>,
    },
    /// The binary's folder on the user's `PATH`.
    PathEntry {
        /// The folder.
        value: PathBuf,
    },
    /// The installed binary.
    Binary {
        /// Absolute path.
        path: PathBuf,
    },
}

/// Journal state of a managed entry (criterion 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryState {
    /// Saved before the target write; the write may not have happened.
    Applying,
    /// The target was written and matches `sha256`.
    Done,
}

/// One file or entry the installer added or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedEntry {
    /// What it points at.
    #[serde(flatten)]
    pub target: Target,
    /// Hash of the entry's normalized value after the change. `None` only
    /// while a removal is `applying` (the entry will be gone afterwards).
    pub sha256: Option<Sha256Hex>,
    /// While `applying`: the hash on disk before the change (`None` when the
    /// entry did not exist), so recovery can tell "not written" from drift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_sha256: Option<Sha256Hex>,
    /// While `applying`: whether the record managed the entry before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_managed: bool,
    /// Backup path relative to the record folder, or `None`.
    pub backup: Option<BackupPath>,
    /// JSON/TOML: the parent keys the installer created; the binary: the
    /// folders created for it. Removal prunes only those (folders only while
    /// empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_parents: Option<u32>,
    /// The installer created the file; a removal leaving it empty deletes
    /// it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created_file: bool,
    /// Journal state.
    pub state: EntryState,
}

/// Whose entry list a change belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Install-wide entries ([`InstallRecord::managed`]).
    Install,
    /// One agent's entries.
    Agent(AgentId),
}

/// A change about to be applied, for [`InstallRecord::begin_change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChange {
    /// The entry.
    pub target: Target,
    /// Hash on disk before the change (`None`: absent).
    pub before: Option<Sha256Hex>,
    /// Hash after the change (`None`: the change removes the entry).
    pub after: Option<Sha256Hex>,
    /// The backup taken before the change.
    pub backup: Option<BackupPath>,
    /// JSON/TOML: the parent keys, or the binary: the folders, that the
    /// change creates.
    pub missing_parents: Option<u32>,
    /// The installer created the file (kept from the entry's first change).
    pub created_file: bool,
}

/// A journaling call that names an entry the record does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotApplying;

impl std::fmt::Display for NotApplying {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the install record has no change in progress for this entry")
    }
}

impl std::error::Error for NotApplying {}

impl Default for InstallRecord {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallRecord {
    /// An empty schema-1 record.
    pub fn new() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            release: None,
            binary: None,
            path_entry: None,
            settings_file: None,
            managed: Vec::new(),
            agents: BTreeMap::new(),
        }
    }

    /// The entries of `scope` (empty for an unknown agent).
    pub fn entries(&self, scope: Scope) -> &[ManagedEntry] {
        match scope {
            Scope::Install => &self.managed,
            Scope::Agent(id) => self.agents.get(&id).map_or(&[], |a| a.managed.as_slice()),
        }
    }

    fn entries_mut(&mut self, scope: Scope) -> &mut Vec<ManagedEntry> {
        match scope {
            Scope::Install => &mut self.managed,
            Scope::Agent(id) => &mut self.agents.entry(id).or_default().managed,
        }
    }

    /// The entry for `target` in `scope`.
    pub fn find(&self, scope: Scope, target: &Target) -> Option<&ManagedEntry> {
        self.entries(scope).iter().find(|e| &e.target == target)
    }

    /// Journal step 2: record `change` as `applying`, replacing any entry for
    /// the same target. Save the record before writing the target.
    pub fn begin_change(&mut self, scope: Scope, change: PendingChange) {
        let list = self.entries_mut(scope);
        let old = list.iter().position(|e| e.target == change.target);
        let entry = ManagedEntry {
            target: change.target,
            sha256: change.after,
            before_sha256: change.before,
            was_managed: old.is_some(),
            backup: change.backup,
            missing_parents: change.missing_parents,
            created_file: change.created_file,
            state: EntryState::Applying,
        };
        match old {
            Some(i) => list[i] = entry,
            None => list.push(entry),
        }
    }

    /// Journal step 4: the target was written. The entry becomes `done`, or
    /// is dropped when the change removed it. Save the record afterwards.
    pub fn finish_change(&mut self, scope: Scope, target: &Target) -> Result<(), NotApplying> {
        let list = self.entries_mut(scope);
        let i = applying_index(list, target)?;
        if list[i].sha256.is_none() {
            list.remove(i);
        } else {
            let e = &mut list[i];
            e.state = EntryState::Done;
            e.before_sha256 = None;
            e.was_managed = false;
        }
        Ok(())
    }

    /// Undo an `applying` entry whose target was not written: the record goes
    /// back to describing the disk as it was before the change.
    pub fn undo_change(&mut self, scope: Scope, target: &Target) -> Result<(), NotApplying> {
        let list = self.entries_mut(scope);
        let i = applying_index(list, target)?;
        match (list[i].was_managed, list[i].before_sha256.take()) {
            (true, Some(before)) => {
                let e = &mut list[i];
                e.sha256 = Some(before);
                e.state = EntryState::Done;
                e.was_managed = false;
            }
            _ => {
                list.remove(i);
            }
        }
        Ok(())
    }

    /// Every `applying` entry, in record order (install-wide first).
    pub fn applying(&self) -> Vec<(Scope, &ManagedEntry)> {
        self.in_state(EntryState::Applying)
    }

    /// Every `done` entry, in record order (install-wide first).
    pub fn done(&self) -> Vec<(Scope, &ManagedEntry)> {
        self.in_state(EntryState::Done)
    }

    fn in_state(&self, state: EntryState) -> Vec<(Scope, &ManagedEntry)> {
        let install = self.managed.iter().map(|e| (Scope::Install, e));
        let agents = self
            .agents
            .iter()
            .flat_map(|(id, a)| a.managed.iter().map(move |e| (Scope::Agent(*id), e)));
        install
            .chain(agents)
            .filter(|(_, e)| e.state == state)
            .collect()
    }

    /// Check the invariants a loaded record must hold: schema 1 and every
    /// `done` entry has a hash.
    pub fn is_consistent(&self) -> bool {
        self.schema == SCHEMA_VERSION && self.done().iter().all(|(_, e)| e.sha256.is_some())
    }
}

fn applying_index(list: &[ManagedEntry], target: &Target) -> Result<usize, NotApplying> {
    list.iter()
        .position(|e| &e.target == target && e.state == EntryState::Applying)
        .ok_or(NotApplying)
}

/// Tests of the record and its journal (task 2.7): the state machine of a
/// change, the JSON names of the kinds and the agents, and the guarantee
/// that nothing is stored but hashes, paths, tags and enums.
///
/// The module is visible in the crate because the tests of the store need
/// the same full record.
#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use super::*;

    pub(crate) fn sha(seed: &str) -> Sha256Hex {
        Sha256Hex::of(seed.as_bytes())
    }

    /// Claude Desktop's entry in its configuration file.
    pub(crate) fn json_target(file: &Path) -> Target {
        Target::JsonEntry {
            file: file.to_path_buf(),
            pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
            managed_keys: None,
        }
    }

    fn done(target: Target, seed: &str) -> ManagedEntry {
        ManagedEntry {
            target,
            sha256: Some(sha(seed)),
            before_sha256: None,
            was_managed: false,
            backup: None,
            missing_parents: None,
            created_file: false,
            state: EntryState::Done,
        }
    }

    /// A `done` entry with every optional field set: a backup and a parent
    /// the installer created.
    fn backed_up(target: Target, seed: &str) -> ManagedEntry {
        ManagedEntry {
            backup: Some(
                BackupPath::try_from("backups/2026-12-16T09-30-00Z/config.toml".to_owned())
                    .unwrap(),
            ),
            missing_parents: Some(1),
            ..done(target, seed)
        }
    }

    /// An agent record that uses every field and every kind of entry an
    /// agent can hold.
    pub(crate) fn sample_agent(root: &Path) -> AgentRecord {
        AgentRecord {
            managed: vec![
                backed_up(
                    Target::TomlTable {
                        file: root.join("config.toml"),
                        key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
                        managed_keys: Some(key_path(&["command", "env"]).unwrap()),
                    },
                    "toml",
                ),
                done(
                    json_target(&root.join("claude_desktop_config.json")),
                    "json",
                ),
                done(
                    Target::JsonEntry {
                        file: root.join("opencode.jsonc"),
                        pointer: key_path(&["mcp", "servers", "ragflow"]).unwrap(),
                        managed_keys: Some(key_path(&["type", "command"]).unwrap()),
                    },
                    "opencode",
                ),
            ],
            pending_user_steps: vec![
                PendingUserStep::RestartClaudeDesktop,
                PendingUserStep::ApproveInCodex,
            ],
            last_check: Some(LastCheck {
                at: UtcTimestamp::try_from("2026-12-16T09:31:12Z".to_owned()).unwrap(),
                result: CheckResult::UserStepsPending,
                details: vec![
                    CheckDetail {
                        step: CheckStep::Handshake,
                        outcome: StepOutcome::Pass,
                    },
                    CheckDetail {
                        step: CheckStep::AgentCommand,
                        outcome: StepOutcome::Fail,
                    },
                ],
            }),
        }
    }

    /// A record that uses every field and every kind of entry.
    pub(crate) fn sample_record(root: &Path) -> InstallRecord {
        let bin = root.join("bin").join("ragflow-claude-mcp.exe");
        let mut record = InstallRecord::new();
        record.release = Some(ReleaseTag::try_from("v0.4.0".to_owned()).unwrap());
        record.binary = Some(BinaryInfo {
            path: bin.clone(),
            sha256: sha("bin"),
        });
        record.path_entry = Some(PathEntryInfo {
            added: true,
            value: root.join("bin"),
            created_value: true,
            trailing_separator: true,
        });
        record.settings_file = Some(root.join("config.json"));
        record.managed = vec![
            done(Target::Binary { path: bin }, "bin"),
            done(
                Target::PathEntry {
                    value: root.join("bin"),
                },
                "path",
            ),
        ];
        record.agents.insert(AgentId::Codex, sample_agent(root));
        record
    }

    fn change(target: Target, before: Option<&str>, after: Option<&str>) -> PendingChange {
        PendingChange {
            target,
            before: before.map(sha),
            after: after.map(sha),
            backup: None,
            created_file: false,
            missing_parents: Some(0),
        }
    }

    #[test]
    fn journal_marks_applying_then_done() {
        let target = json_target(Path::new("/h/claude_desktop_config.json"));
        let scope = Scope::Agent(AgentId::ClaudeCode);
        let mut record = InstallRecord::new();
        record.begin_change(scope, change(target.clone(), None, Some("v1")));
        assert_eq!(record.applying().len(), 1);
        assert_eq!(
            record.find(scope, &target).unwrap().state,
            EntryState::Applying
        );
        record.finish_change(scope, &target).unwrap();
        let entry = record.find(scope, &target).unwrap();
        assert_eq!(
            (entry.state, entry.sha256.clone()),
            (EntryState::Done, Some(sha("v1")))
        );
        assert_eq!(entry.before_sha256, None);
        assert!(record.applying().is_empty());
        assert_eq!(record.finish_change(scope, &target), Err(NotApplying));
        assert_eq!(record.undo_change(scope, &target), Err(NotApplying));
        assert_eq!(record.done().len(), 1);
    }

    #[test]
    fn journal_removal_drops_the_entry_when_done() {
        let target = Target::File {
            file: PathBuf::from("/h/server.log"),
        };
        let mut record = InstallRecord::new();
        record.begin_change(Scope::Install, change(target.clone(), None, Some("v1")));
        record.finish_change(Scope::Install, &target).unwrap();
        record.begin_change(Scope::Install, change(target.clone(), Some("v1"), None));
        assert_eq!(
            record.entries(Scope::Install).len(),
            1,
            "same target is replaced"
        );
        assert!(record.find(Scope::Install, &target).unwrap().was_managed);
        record.finish_change(Scope::Install, &target).unwrap();
        assert!(record.entries(Scope::Install).is_empty());
    }

    #[test]
    fn journal_undo_restores_the_previous_state() {
        let target = json_target(Path::new("/h/.claude.json"));
        let scope = Scope::Agent(AgentId::Codex);
        let mut record = InstallRecord::new();
        record.begin_change(scope, change(target.clone(), None, Some("v1")));
        record.undo_change(scope, &target).unwrap();
        assert!(
            record.entries(scope).is_empty(),
            "a new entry is forgotten; the agent's record stays, empty"
        );
        assert!(
            record
                .agents
                .get(&AgentId::Codex)
                .is_some_and(|agent| agent.managed.is_empty())
        );
        record.begin_change(scope, change(target.clone(), None, Some("v1")));
        record.finish_change(scope, &target).unwrap();
        record.begin_change(scope, change(target.clone(), Some("v1"), Some("v2")));
        record.undo_change(scope, &target).unwrap();
        let entry = record.find(scope, &target).unwrap();
        assert_eq!(
            (entry.state, entry.sha256.clone()),
            (EntryState::Done, Some(sha("v1")))
        );
        assert!(!entry.was_managed);
        assert_eq!(entry.before_sha256, None);
    }

    #[test]
    fn an_unknown_agent_has_no_entries() {
        let record = InstallRecord::new();
        assert!(record.entries(Scope::Agent(AgentId::OpenCode)).is_empty());
        assert!(
            record
                .find(Scope::Agent(AgentId::Codex), &json_target(Path::new("/h")))
                .is_none()
        );
        assert!(record.applying().is_empty() && record.done().is_empty());
        assert!(record.is_consistent());
        assert_eq!(InstallRecord::default(), InstallRecord::new());
    }

    #[test]
    fn opencode_agent_id_serializes_as_opencode() {
        for (id, name) in [
            (AgentId::ClaudeCode, "claude_code"),
            (AgentId::ClaudeDesktop, "claude_desktop"),
            (AgentId::Codex, "codex"),
            (AgentId::OpenCode, "opencode"),
            (AgentId::Antigravity, "antigravity"),
        ] {
            assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{name}\""));
        }
        assert_eq!(
            serde_json::from_str::<AgentId>("\"opencode\"").unwrap(),
            AgentId::OpenCode
        );
        assert!(serde_json::from_str::<AgentId>("\"open_code\"").is_err());
    }

    #[test]
    fn target_kinds_carry_their_tag() {
        let cases = [
            (
                Target::File {
                    file: PathBuf::from("/h/a"),
                },
                r#"{"kind":"file","file":"/h/a"}"#,
            ),
            (
                json_target(Path::new("/h/b.json")),
                r#"{"kind":"json_entry","file":"/h/b.json","pointer":["mcpServers","ragflow"]}"#,
            ),
            (
                Target::JsonEntry {
                    file: PathBuf::from("/h/c.jsonc"),
                    pointer: key_path(&["mcp", "servers", "ragflow"]).unwrap(),
                    managed_keys: Some(key_path(&["type", "command"]).unwrap()),
                },
                r#"{"kind":"json_entry","file":"/h/c.jsonc","pointer":["mcp","servers","ragflow"],"managed_keys":["type","command"]}"#,
            ),
            (
                Target::TomlTable {
                    file: PathBuf::from("/h/config.toml"),
                    key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
                    managed_keys: None,
                },
                r#"{"kind":"toml_table","file":"/h/config.toml","key":["mcp_servers","ragflow"]}"#,
            ),
            (
                Target::PathEntry {
                    value: PathBuf::from("/h/bin"),
                },
                r#"{"kind":"path_entry","value":"/h/bin"}"#,
            ),
            (
                Target::Binary {
                    path: PathBuf::from("/h/bin/ragflow-claude-mcp"),
                },
                r#"{"kind":"binary","path":"/h/bin/ragflow-claude-mcp"}"#,
            ),
        ];
        for (target, json) in cases {
            assert_eq!(serde_json::to_string(&target).unwrap(), json);
            assert_eq!(serde_json::from_str::<Target>(json).unwrap(), target);
        }
    }

    #[test]
    fn every_field_of_a_managed_entry_round_trips() {
        let entry = json_target(Path::new("/h/b.json"));
        let mut full = ManagedEntry {
            target: entry,
            sha256: Some(sha("after")),
            before_sha256: Some(sha("before")),
            was_managed: true,
            backup: Some(
                BackupPath::try_from("backups/2026-12-16T09-30-00Z/b.json".to_owned()).unwrap(),
            ),
            missing_parents: Some(2),
            created_file: true,
            state: EntryState::Applying,
        };
        let json = serde_json::to_string(&full).unwrap();
        assert_eq!(
            json,
            "{\"kind\":\"json_entry\",\"file\":\"/h/b.json\",\"pointer\":[\"mcpServers\",\"ragflow\"],\
             \"sha256\":\"__after__\",\"before_sha256\":\"__before__\",\"was_managed\":true,\
             \"backup\":\"backups/2026-12-16T09-30-00Z/b.json\",\"missing_parents\":2,\
             \"created_file\":true,\"state\":\"applying\"}"
                .replace("__after__", sha("after").as_str())
                .replace("__before__", sha("before").as_str())
        );
        assert_eq!(serde_json::from_str::<ManagedEntry>(&json).unwrap(), full);
        // The optional fields are not written when they hold nothing.
        full.before_sha256 = None;
        full.was_managed = false;
        full.missing_parents = None;
        full.created_file = false;
        let bare = serde_json::to_string(&full).unwrap();
        for absent in [
            "before_sha256",
            "was_managed",
            "missing_parents",
            "created_file",
        ] {
            assert!(!bare.contains(absent), "{bare}");
        }
        assert_eq!(serde_json::from_str::<ManagedEntry>(&bare).unwrap(), full);
    }

    #[test]
    fn the_settings_file_is_a_path_or_null() {
        let dir = tempfile::tempdir().unwrap();
        let record = sample_record(dir.path());
        let json = serde_json::to_value(&record).unwrap();
        let expected = dir
            .path()
            .join("config.json")
            .to_string_lossy()
            .into_owned();
        assert_eq!(json["settings_file"], serde_json::json!(expected));
        let fresh = serde_json::to_value(InstallRecord::new()).unwrap();
        assert_eq!(fresh["settings_file"], serde_json::Value::Null);
        // A record without the key (written before the field existed) loads
        // it as absent.
        let text = serde_json::to_string(&record).unwrap();
        let needle = format!(
            "\"settings_file\":{},",
            serde_json::to_string(&expected).unwrap()
        );
        let without = text.replace(&needle, "");
        assert_ne!(without, text);
        let loaded: InstallRecord = serde_json::from_str(&without).unwrap();
        assert_eq!(loaded.settings_file, None);
        assert_eq!(loaded.release, record.release);
    }

    fn is_allowed_string(s: &str, root: &str) -> bool {
        Sha256Hex::try_from(s.to_owned()).is_ok()
            || ReleaseTag::try_from(s.to_owned()).is_ok()
            || UtcTimestamp::try_from(s.to_owned()).is_ok()
            || BackupPath::try_from(s.to_owned()).is_ok()
            || s.starts_with(root)
            || ["mcpServers", "ragflow", "mcp_servers", "opencode.jsonc"].contains(&s)
            || s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    }

    fn assert_allowed_shapes(value: &serde_json::Value, root: &str, path: &str) {
        match value {
            serde_json::Value::String(s) => {
                assert!(is_allowed_string(s, root), "{path} holds free text")
            }
            serde_json::Value::Array(items) => items
                .iter()
                .for_each(|v| assert_allowed_shapes(v, root, &format!("{path}[]"))),
            serde_json::Value::Object(map) => map.iter().for_each(|(k, v)| {
                let key_ok = k
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
                assert!(key_ok, "unexpected key {k} at {path}");
                assert_allowed_shapes(v, root, &format!("{path}.{k}"));
            }),
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
        }
    }

    #[test]
    fn serialized_record_holds_only_hashes_paths_tags_and_enums() {
        let dir = tempfile::tempdir().unwrap();
        let value = serde_json::to_value(sample_record(dir.path())).unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        assert_allowed_shapes(&value, &root, "$");
    }
}
