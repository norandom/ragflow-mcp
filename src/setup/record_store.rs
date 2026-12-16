//! Ported from mmhmem, `src/setup/record_store.rs` of that project
//! (Apache-2.0; task 2.7): where the install record lives and how it is
//! loaded and saved (spec `.kiro/specs/agent-setup`, design.md §3 and §6;
//! criteria 6.1 and 6.6).
//!
//! - Linux: `$XDG_STATE_HOME/ragflow-mcp` (default
//!   `~/.local/state/ragflow-mcp`); macOS:
//!   `~/Library/Application Support/ragflow-mcp`; Windows:
//!   `%LOCALAPPDATA%\ragflow-mcp`: the folder of the settings file. The file
//!   is `install.json`; backups go in `backups/<UTC timestamp>/` next to it.
//! - The folder is injectable ([`RecordStore::new`], [`LocationInput`]) so
//!   tests never touch the real user folders. The process environment is
//!   read in [`LocationInput::from_process`] only.
//! - Saving is atomic ([`crate::setup::fsx::write_atomic`]): an interrupted
//!   or failed save leaves the previous record intact. The record holds no
//!   secrets, so it is not owner-only; backups are (fsx makes them
//!   owner-only).
//! - Load errors carry positions and fixed messages, never file contents: a
//!   record that cannot be used is reported as a whole, and the installer
//!   rebuilds what it can from the files on disk (criterion 6.6).

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::setup::fsx;
use crate::setup::record::{
    BackupPath, InstallRecord, NotApplying, PendingChange, SCHEMA_VERSION, Scope, Target,
    UtcTimestamp,
};

/// The record file name inside the record folder.
pub const RECORD_FILE: &str = "install.json";
/// The backups folder name inside the record folder.
pub const BACKUPS_DIR: &str = "backups";
/// The folder of the installer inside the base folder of the operating
/// system: it holds the settings file, the record and the backups.
const STATE_DIR: &str = "ragflow-mcp";

/// The operating system whose location rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// Linux and other Unix systems (XDG rules).
    Linux,
    /// macOS.
    MacOs,
    /// Windows.
    Windows,
}

impl Os {
    /// The OS this binary runs on.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// The inputs of the location rules, injectable for tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationInput {
    /// Which rules apply.
    pub os: Os,
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// `XDG_STATE_HOME` (used on Linux only).
    pub xdg_state_home: Option<OsString>,
    /// `LOCALAPPDATA` (used on Windows only).
    pub local_app_data: Option<OsString>,
}

/// The record folder could not be determined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationError {
    /// No home folder is known and no override applies.
    NoHome,
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome => f.write_str("could not find your home folder"),
        }
    }
}

impl std::error::Error for LocationError {}

impl LocationInput {
    /// The real inputs of this process (home folder via `etcetera`). The
    /// only place that reads the environment for the location.
    pub fn from_process() -> Self {
        Self {
            os: Os::current(),
            home: etcetera::home_dir().ok(),
            xdg_state_home: std::env::var_os("XDG_STATE_HOME"),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
        }
    }

    /// The record folder for these inputs. An override variable that is
    /// empty or not an absolute path for the OS is ignored (XDG spec).
    pub fn resolve(&self) -> Result<PathBuf, LocationError> {
        let home = || self.home.clone().ok_or(LocationError::NoHome);
        let base = match self.os {
            Os::Linux => match usable(self.os, self.xdg_state_home.as_ref()) {
                Some(dir) => dir,
                None => home()?.join(".local").join("state"),
            },
            Os::MacOs => home()?.join("Library").join("Application Support"),
            Os::Windows => match usable(self.os, self.local_app_data.as_ref()) {
                Some(dir) => dir,
                None => home()?.join("AppData").join("Local"),
            },
        };
        Ok(base.join(STATE_DIR))
    }
}

/// `value` as a folder when it is an absolute path under the rules of `os`.
fn usable(os: Os, value: Option<&OsString>) -> Option<PathBuf> {
    let text = value?.to_str()?;
    let b = text.as_bytes();
    let absolute = match os {
        Os::Windows => {
            text.starts_with("\\\\")
                || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':')
                    && matches!(b[2], b'\\' | b'/')
        }
        Os::Linux | Os::MacOs => text.starts_with('/'),
    };
    absolute.then(|| PathBuf::from(text))
}

/// Why a stored record cannot be used. Never contains file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadableKind {
    /// The file exists but could not be read.
    Io(io::ErrorKind),
    /// The file is not valid JSON.
    NotJson {
        /// 1-based line.
        line: usize,
        /// 1-based column.
        column: usize,
    },
    /// The file has no or another schema version.
    UnknownSchema {
        /// The schema number found, if it is a number.
        found: Option<u64>,
    },
    /// The JSON does not have the record's shape or breaks its invariants.
    /// No key and no value of the file is repeated: a value may be a secret.
    InvalidShape,
}

impl fmt::Display for UnreadableKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "it could not be read ({kind})"),
            Self::NotJson { line, column } => {
                write!(f, "it is not valid JSON (line {line}, column {column})")
            }
            Self::UnknownSchema { found: Some(n) } => {
                write!(
                    f,
                    "it has schema version {n}, this installer reads {SCHEMA_VERSION}"
                )
            }
            Self::UnknownSchema { found: None } => f.write_str("it has no schema version"),
            Self::InvalidShape => f.write_str("it does not have the expected fields"),
        }
    }
}

/// Install record errors. Messages hold paths and fixed text only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// The record exists but cannot be used; the installer rebuilds it from
    /// disk (criterion 6.6).
    Unreadable {
        /// The record file.
        path: PathBuf,
        /// What is wrong.
        kind: UnreadableKind,
    },
    /// The record could not be saved; the previous record is intact.
    Save {
        /// The record file.
        path: PathBuf,
        /// The underlying failure (OS error text, no contents).
        reason: String,
    },
    /// A backup could not be written.
    Backup {
        /// The file being backed up.
        source: PathBuf,
        /// The underlying failure (OS error text, no contents).
        reason: String,
    },
    /// A journaling call named an entry that is not `applying`.
    NotApplying,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, kind } => {
                write!(
                    f,
                    "the install record {} is unusable: {kind}",
                    path.display()
                )
            }
            Self::Save { path, reason } => {
                write!(
                    f,
                    "could not save the install record {}: {reason}",
                    path.display()
                )
            }
            Self::Backup { source, reason } => {
                write!(f, "could not back up {}: {reason}", source.display())
            }
            Self::NotApplying => NotApplying.fmt(f),
        }
    }
}

impl std::error::Error for RecordError {}

/// Parse record bytes, checking the schema before the shape.
pub fn parse_record(bytes: &[u8]) -> Result<InstallRecord, UnreadableKind> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| UnreadableKind::NotJson {
        line: e.line(),
        column: e.column(),
    })?;
    let found = value.get("schema").and_then(Value::as_u64);
    if found != Some(u64::from(SCHEMA_VERSION)) {
        return Err(UnreadableKind::UnknownSchema { found });
    }
    let record: InstallRecord =
        serde_json::from_value(value).map_err(|_| UnreadableKind::InvalidShape)?;
    if record.is_consistent() {
        Ok(record)
    } else {
        Err(UnreadableKind::InvalidShape)
    }
}

/// The record folder: `install.json` plus `backups/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordStore {
    dir: PathBuf,
}

impl RecordStore {
    /// A store in `dir` (tests pass a temporary folder).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The store at the per-OS location for `input`.
    pub fn locate(input: &LocationInput) -> Result<Self, LocationError> {
        input.resolve().map(Self::new)
    }

    /// The record folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The record file.
    pub fn record_path(&self) -> PathBuf {
        self.dir.join(RECORD_FILE)
    }

    /// The backup folder for a run that started at `at`.
    pub fn backup_dir(&self, at: &UtcTimestamp) -> PathBuf {
        self.dir.join(BACKUPS_DIR).join(at.folder_name())
    }

    /// Load the record: `Ok(None)` when there is none yet.
    pub fn load(&self) -> Result<Option<InstallRecord>, RecordError> {
        let path = self.record_path();
        let bytes = match fs_err::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                let kind = UnreadableKind::Io(e.kind());
                return Err(RecordError::Unreadable { path, kind });
            }
        };
        parse_record(&bytes)
            .map(Some)
            .map_err(|kind| RecordError::Unreadable { path, kind })
    }

    /// Save the record atomically.
    pub fn save(&self, record: &InstallRecord) -> Result<(), RecordError> {
        let path = self.record_path();
        let mut bytes = serde_json::to_vec_pretty(record).map_err(|_| RecordError::Save {
            path: path.clone(),
            reason: "a path in the record is not valid text".to_owned(),
        })?;
        bytes.push(b'\n');
        fsx::write_atomic(&path, &bytes).map_err(|e| RecordError::Save {
            path,
            reason: format!("{e:#}"),
        })
    }

    /// Journal step 1: back up `source` into the run's backup folder.
    /// `Ok(None)` when `source` does not exist.
    pub fn backup(
        &self,
        source: &Path,
        at: &UtcTimestamp,
    ) -> Result<Option<BackupPath>, RecordError> {
        let fail = |reason: String| RecordError::Backup {
            source: source.to_path_buf(),
            reason,
        };
        let Some(abs) =
            fsx::backup(source, &self.backup_dir(at)).map_err(|e| fail(format!("{e:#}")))?
        else {
            return Ok(None);
        };
        BackupPath::from_absolute(&self.dir, &abs)
            .map(Some)
            .map_err(|e| fail(e.to_string()))
    }

    /// Journal step 2: mark the change `applying` and save the record.
    pub fn journal_begin(
        &self,
        record: &mut InstallRecord,
        scope: Scope,
        change: PendingChange,
    ) -> Result<(), RecordError> {
        record.begin_change(scope, change);
        self.save(record)
    }

    /// Journal step 4: mark the change `done` and save the record.
    pub fn journal_finish(
        &self,
        record: &mut InstallRecord,
        scope: Scope,
        target: &Target,
    ) -> Result<(), RecordError> {
        record
            .finish_change(scope, target)
            .map_err(|_| RecordError::NotApplying)?;
        self.save(record)
    }
}

/// Tests of the store (task 2.7): the round trip of the record, the atomic
/// save, unreadable records, the location per OS, the backups and the
/// journal helpers that save each step.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::setup::record::tests::{json_target, sample_record};
    use crate::setup::record::{AgentId, EntryState, PendingChange, Sha256Hex};

    fn sha(seed: &str) -> Sha256Hex {
        Sha256Hex::of(seed.as_bytes())
    }

    #[test]
    fn save_load_round_trip_keeps_every_field() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let record = sample_record(dir.path());
        store.save(&record).unwrap();
        assert_eq!(store.load().unwrap(), Some(record));
        let text = std::fs::read_to_string(store.record_path()).unwrap();
        assert!(text.ends_with("}\n"), "one record, one trailing newline");
        assert!(text.contains("\"kind\": \"toml_table\""));
        assert!(text.contains("\"state\": \"done\""));
        // An empty record round trips too, and is what `default` gives.
        store.save(&InstallRecord::new()).unwrap();
        assert_eq!(store.load().unwrap(), Some(InstallRecord::default()));
    }

    #[test]
    fn load_of_missing_record_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            RecordStore::new(dir.path().join("nope")).load().unwrap(),
            None
        );
    }

    #[test]
    fn pending_steps_round_trip_and_a_step_of_another_tool_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let record = sample_record(dir.path());
        store.save(&record).unwrap();
        let text = std::fs::read_to_string(store.record_path()).unwrap();
        assert!(
            text.contains("\"restart_claude_desktop\"") && text.contains("\"approve_in_codex\""),
            "{text}"
        );
        let loaded = store.load().unwrap().unwrap();
        let codex = &record.agents[&AgentId::Codex].pending_user_steps;
        assert_eq!(loaded.agents[&AgentId::Codex].pending_user_steps, *codex);
        // The records of mmhmem have other steps; one is refused as a whole,
        // never guessed at.
        let foreign = text.replace("\"approve_in_codex\"", "\"approve_hook_in_codex\"");
        assert_ne!(foreign, text);
        std::fs::write(store.record_path(), foreign).unwrap();
        assert_eq!(
            store.load(),
            Err(RecordError::Unreadable {
                path: store.record_path(),
                kind: UnreadableKind::InvalidShape,
            })
        );
    }

    #[test]
    fn failed_save_onto_a_directory_reports_save_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        std::fs::create_dir(store.record_path()).unwrap();
        let err = store.save(&InstallRecord::new()).unwrap_err();
        assert!(matches!(err, RecordError::Save { .. }), "{err}");
        assert!(store.record_path().is_dir());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary file may be left behind");
    }

    #[cfg(windows)]
    fn hold_exclusively(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    #[cfg(unix)]
    fn set_folder_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn failed_save_leaves_the_old_record_intact() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let old = sample_record(dir.path());
        store.save(&old).unwrap();
        let before = std::fs::read(store.record_path()).unwrap();
        #[cfg(windows)]
        let guard = hold_exclusively(&store.record_path());
        #[cfg(unix)]
        set_folder_mode(dir.path(), 0o500);
        let result = store.save(&InstallRecord::new());
        #[cfg(windows)]
        drop(guard);
        #[cfg(unix)]
        set_folder_mode(dir.path(), 0o700);
        if result.is_ok() {
            // Running as root on Unix ignores folder permissions; nothing to prove.
            return;
        }
        assert!(matches!(result, Err(RecordError::Save { .. })));
        assert_eq!(std::fs::read(store.record_path()).unwrap(), before);
        assert_eq!(store.load().unwrap(), Some(old));
    }

    fn unreadable_kind(dir: &Path, content: &[u8]) -> (UnreadableKind, String) {
        let store = RecordStore::new(dir);
        std::fs::write(store.record_path(), content).unwrap();
        match store.load() {
            Err(err @ RecordError::Unreadable { kind, .. }) => (kind, err.to_string()),
            other => panic!("expected an unreadable record, got {other:?}"),
        }
    }

    #[test]
    fn unreadable_records_have_distinct_kinds_and_never_echo_contents() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "sk-live-NEVER-PRINT-ME";
        let cases: Vec<(String, UnreadableKind)> = vec![
            (
                format!("{{\"schema\": 1, \"release\": \"{secret}"),
                UnreadableKind::NotJson {
                    line: 1,
                    column: 48,
                },
            ),
            (
                format!("{{\"schema\": 2, \"x\": \"{secret}\"}}"),
                UnreadableKind::UnknownSchema { found: Some(2) },
            ),
            (
                format!("{{\"release\": \"{secret}\"}}"),
                UnreadableKind::UnknownSchema { found: None },
            ),
            (
                format!("{{\"schema\": 1, \"release\": \"{secret}\"}}"),
                UnreadableKind::InvalidShape,
            ),
            (
                "{\"schema\": 1, \"agents\": {\"codex\": \"sk-\"}}".to_owned(),
                UnreadableKind::InvalidShape,
            ),
        ];
        for (content, want) in cases {
            let (kind, message) = unreadable_kind(dir.path(), content.as_bytes());
            assert_eq!(kind, want, "{content}");
            assert!(!message.contains(secret), "{message}");
        }
    }

    #[test]
    fn record_with_a_done_entry_without_hash_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = sample_record(dir.path());
        record.managed[0].sha256 = None;
        let bytes = serde_json::to_vec(&record).unwrap();
        assert_eq!(parse_record(&bytes), Err(UnreadableKind::InvalidShape));
        assert!(!record.is_consistent());
        // An `applying` entry without a hash is a removal in progress: fine.
        record.managed[0].state = EntryState::Applying;
        assert!(record.is_consistent());
    }

    #[test]
    fn record_that_is_a_directory_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        std::fs::create_dir(store.record_path()).unwrap();
        let err = store.load().unwrap_err();
        assert!(
            matches!(
                err,
                RecordError::Unreadable {
                    kind: UnreadableKind::Io(_),
                    ..
                }
            ),
            "{err:?}"
        );
    }

    fn input(os: Os, home: Option<&str>, xdg: Option<&str>, local: Option<&str>) -> LocationInput {
        LocationInput {
            os,
            home: home.map(PathBuf::from),
            xdg_state_home: xdg.map(Into::into),
            local_app_data: local.map(Into::into),
        }
    }

    #[test]
    fn location_follows_each_os_rule() {
        let linux = |xdg| input(Os::Linux, Some("/home/u"), xdg, Some("C:\\ignored")).resolve();
        let home_state = PathBuf::from("/home/u")
            .join(".local")
            .join("state")
            .join("ragflow-mcp");
        assert_eq!(linux(None).unwrap(), home_state);
        assert_eq!(linux(Some("")).unwrap(), home_state);
        assert_eq!(linux(Some("relative/state")).unwrap(), home_state);
        assert_eq!(
            linux(Some("/xdg/state")).unwrap(),
            PathBuf::from("/xdg/state").join("ragflow-mcp")
        );
        let mac = input(Os::MacOs, Some("/Users/u"), Some("/xdg"), None).resolve();
        assert_eq!(
            mac.unwrap(),
            PathBuf::from("/Users/u")
                .join("Library")
                .join("Application Support")
                .join("ragflow-mcp")
        );
        let win = |local| input(Os::Windows, Some("C:\\Users\\u"), Some("/xdg"), local).resolve();
        assert_eq!(
            win(Some("D:\\Local")).unwrap(),
            PathBuf::from("D:\\Local").join("ragflow-mcp")
        );
        assert_eq!(
            win(Some("C:/Local")).unwrap(),
            PathBuf::from("C:/Local").join("ragflow-mcp")
        );
        assert_eq!(
            win(Some("\\\\server\\share")).unwrap(),
            PathBuf::from("\\\\server\\share").join("ragflow-mcp")
        );
        assert_eq!(
            win(Some("not-absolute")).unwrap(),
            PathBuf::from("C:\\Users\\u")
                .join("AppData")
                .join("Local")
                .join("ragflow-mcp")
        );
    }

    #[test]
    fn location_without_home_or_override_fails() {
        let err = input(Os::Linux, None, None, None).resolve().unwrap_err();
        assert_eq!(err, LocationError::NoHome);
        assert_eq!(err.to_string(), "could not find your home folder");
        assert!(input(Os::Linux, None, Some("/s"), None).resolve().is_ok());
        assert!(
            input(Os::Windows, None, None, Some("C:\\L"))
                .resolve()
                .is_ok()
        );
        let store = RecordStore::locate(&input(Os::MacOs, Some("/Users/u"), None, None)).unwrap();
        assert!(store.record_path().ends_with(RECORD_FILE));
        assert_eq!(store.dir().file_name().unwrap(), "ragflow-mcp");
    }

    #[test]
    fn from_process_follows_the_rules_of_this_os() {
        // Nothing here changes the environment of the process.
        let input = LocationInput::from_process();
        let current = if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        };
        assert_eq!(input.os, current);
        assert_eq!(Os::current(), current);
        // Whatever the home folder is, the record lives in a folder of its
        // own: the same one for every call.
        assert_eq!(input.resolve(), LocationInput::from_process().resolve());
        if let Ok(dir) = input.resolve() {
            assert!(dir.ends_with("ragflow-mcp"), "{}", dir.display());
        }
    }

    #[test]
    fn backup_dir_uses_a_portable_timestamp_folder() {
        let store = RecordStore::new("/state");
        let at = UtcTimestamp::try_from("2026-12-16T09:30:00Z".to_owned()).unwrap();
        assert_eq!(
            store.backup_dir(&at),
            PathBuf::from("/state")
                .join("backups")
                .join("2026-12-16T09-30-00Z")
        );
        let now = UtcTimestamp::now();
        assert!(UtcTimestamp::try_from(now.as_str().to_owned()).is_ok());
        assert!(!now.folder_name().contains(':'));
    }

    #[test]
    fn settings_file_round_trips_and_is_absent_when_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let mut record = InstallRecord::new();
        assert_eq!(record.settings_file, None);
        let settings = dir.path().join("config.json");
        let secret = "sk-test-0123456789abcdef";
        std::fs::write(&settings, format!("{{\"RAGFLOW_API_KEY\": \"{secret}\"}}")).unwrap();
        record.settings_file = Some(settings.clone());
        store.save(&record).unwrap();
        assert_eq!(store.load().unwrap(), Some(record));
        let text = std::fs::read_to_string(store.record_path()).unwrap();
        assert!(
            !text.contains(secret) && !text.contains("RAGFLOW_API_KEY"),
            "the record holds no key and no content of the settings file: {text}"
        );
        // Written as a path...
        let mut value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value["settings_file"],
            Value::String(settings.to_string_lossy().into_owned())
        );
        // ... read back as `None` when the key is absent...
        value.as_object_mut().unwrap().shift_remove("settings_file");
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(parse_record(&bytes).unwrap().settings_file, None);
        // ... and when it is null.
        value["settings_file"] = Value::Null;
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(parse_record(&bytes).unwrap().settings_file, None);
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
    fn store_journal_helpers_save_each_step() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let target = json_target(&dir.path().join("claude_desktop_config.json"));
        let scope = Scope::Agent(AgentId::ClaudeDesktop);
        let mut record = InstallRecord::new();
        store
            .journal_begin(&mut record, scope, change(target.clone(), None, Some("v1")))
            .unwrap();
        assert_eq!(store.load().unwrap().unwrap().applying().len(), 1);
        store.journal_finish(&mut record, scope, &target).unwrap();
        assert_eq!(store.load().unwrap(), Some(record.clone()));
        let err = store
            .journal_finish(&mut record, scope, &target)
            .unwrap_err();
        assert_eq!(err, RecordError::NotApplying);
        assert_eq!(
            err.to_string(),
            "the install record has no change in progress for this entry"
        );
    }

    #[test]
    fn backup_paths_round_trip_through_the_record_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = RecordStore::new(dir.path());
        let source = dir.path().join("config.toml");
        std::fs::write(&source, b"x = 1\n").unwrap();
        let at = UtcTimestamp::try_from("2026-12-16T09:30:00Z".to_owned()).unwrap();
        let rel = store.backup(&source, &at).unwrap().unwrap();
        assert_eq!(rel.as_str(), "backups/2026-12-16T09-30-00Z/config.toml");
        assert_eq!(std::fs::read(rel.resolve(store.dir())).unwrap(), b"x = 1\n");
        assert_eq!(store.backup(&dir.path().join("absent"), &at).unwrap(), None);
        let outside = BackupPath::from_absolute(store.dir(), Path::new("/elsewhere/x"));
        assert!(outside.is_err());
        // A second backup of the same file in the same run is numbered, never
        // overwritten.
        let again = store.backup(&source, &at).unwrap().unwrap();
        assert_ne!(again, rel);
        assert!(again.as_str().starts_with("backups/2026-12-16T09-30-00Z/"));
    }
}
