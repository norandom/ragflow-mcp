//! Ported from mmhmem, `src/setup/plan_check.rs` and
//! `src/setup/plan_check_tests.rs` of that project (Apache-2.0; task 2.6):
//! the check of one agent's changes before the first write (spec
//! `.kiro/specs/agent-setup`, design.md §6; criteria 4.2, 4.3 and 9.3).
//!
//! Before the first write for an agent, every change of that agent is
//! checked in plan order:
//!
//! - **Shape:** the change's file is its target's file (for a `PATH` entry:
//!   the folder), and only a whole file the installer owns may be deleted
//!   (also a `PATH` value the installer created, once it is empty).
//! - **Stale guard (criterion 9.3):** the first change of each file must find
//!   exactly its `before` bytes on disk; a later change of the same file must
//!   start from the previous change's `after`.
//! - **Re-parse (criterion 4.2):** the new content is parsed with the file's
//!   own parser (JSON and JSONC through `edit::json`, TOML through
//!   `edit::toml`, a `PATH` value through [`PathValue::decode`]; other files
//!   are not parsed), and a strict JSON file must stay strict JSON.
//! - **Entries:** the target's hash before and after comes from the planned
//!   bytes, the action matches it (a removal leaves no entry, anything else
//!   leaves one), and a later change in the same file leaves every earlier
//!   change's entry exactly as planned.
//!
//! A `PATH` entry's "file" is the user's `PATH` value, read through the
//! [`UserPathStore`]; its entry is present when the folder is one of the
//! value's folders.
//!
//! A failed check is a [`Skip`]: the agent is skipped and nothing of it is
//! written; the other agents go on. Reasons are fixed text and positions,
//! never contents.

use std::io;
use std::path::{Path, PathBuf};

use crate::setup::edit;
use crate::setup::plan::{Action, Change, Skip, target_file};
use crate::setup::record::{Observation, Sha256Hex, Target, observe_in, path_entry_hash};
use crate::setup::user_path::{PathValue, UserPathStore};

/// The parser a file's new content is checked with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Json,
    Toml,
    Text,
}

/// Entry hashes of a change: (before, after), `None` for an absent entry.
pub(super) type Hashes = (Option<Sha256Hex>, Option<Sha256Hex>);

/// What the check knows about one file while walking the agent's changes.
struct FileState {
    file: PathBuf,
    bytes: Option<Vec<u8>>,
    entries: Vec<(Target, Option<Sha256Hex>)>,
}

/// Check all of one agent's changes before anything is written.
pub(super) fn check_agent(changes: &[&Change], paths: &dyn UserPathStore) -> Result<(), Skip> {
    let mut files: Vec<FileState> = Vec::new();
    for change in changes {
        let invalid = |reason: &str| Skip::Invalid {
            file: change.file.clone(),
            reason: reason.to_owned(),
        };
        check_shape(change).map_err(invalid)?;
        let index = match files.iter().position(|s| s.file == change.file) {
            Some(i) if files[i].bytes != change.before => {
                return Err(invalid(
                    "the planned changes for this file do not follow each other",
                ));
            }
            Some(i) => i,
            None => {
                if read_current(change, paths)? != change.before {
                    return Err(Skip::Stale {
                        file: change.file.clone(),
                    });
                }
                files.push(FileState {
                    file: change.file.clone(),
                    bytes: change.before.clone(),
                    entries: Vec::new(),
                });
                files.len() - 1
            }
        };
        validate_content(change).map_err(|r| invalid(&r))?;
        let (_, after) = hashes(change).map_err(|r| invalid(&r))?;
        let state = &mut files[index];
        for (target, planned) in &state.entries {
            if &entry_hash(target, change.after.as_deref()).map_err(|r| invalid(&r))? != planned {
                return Err(invalid(
                    "a later change would undo an earlier one in this file",
                ));
            }
        }
        state.bytes = change.after.clone();
        state.entries.push((change.target.clone(), after));
    }
    Ok(())
}

/// The bytes of the change's file now (`None` when it does not exist); for
/// a `PATH` entry the encoded user `PATH` value.
pub(super) fn read_current(
    change: &Change,
    paths: &dyn UserPathStore,
) -> Result<Option<Vec<u8>>, Skip> {
    if let Target::PathEntry { .. } = change.target {
        return paths
            .read()
            .map(|v| v.map(|v| v.encode()))
            .map_err(|reason| Skip::Unreadable {
                file: change.file.clone(),
                reason: reason.to_string(),
            });
    }
    read_file(&change.file)
}

/// The file's bytes now (`None` when it does not exist).
fn read_file(file: &Path) -> Result<Option<Vec<u8>>, Skip> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(Skip::Unreadable {
            file: file.to_path_buf(),
            reason: e.kind().to_string(),
        }),
    }
}

/// The entry hashes before and after `change`, from the planned bytes, with
/// the action checked against them.
pub(super) fn hashes(change: &Change) -> Result<Hashes, String> {
    let before = entry_hash(&change.target, change.before.as_deref())?;
    let after = entry_hash(&change.target, change.after.as_deref())?;
    match (change.action, &after) {
        (Action::Remove, Some(_)) => {
            Err("the removal leaves the installer's entry in place".to_owned())
        }
        (Action::Add | Action::Update, None) => {
            Err("the change would leave no entry of the installer but is not a removal".to_owned())
        }
        _ => Ok((before, after)),
    }
}

/// The hash of `target` in `bytes` (`None`: no file or no entry).
fn entry_hash(target: &Target, bytes: Option<&[u8]>) -> Result<Option<Sha256Hex>, String> {
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    if let Target::PathEntry { value } = target {
        let path = PathValue::decode(bytes).map_err(|e| e.to_string())?;
        return Ok(path.contains(value).then(|| path_entry_hash(value)));
    }
    match observe_in(target, bytes) {
        Observation::Present(hash) => Ok(Some(hash)),
        Observation::Missing => Ok(None),
        Observation::Unreadable(reason) => Err(reason),
    }
}

fn check_shape(change: &Change) -> Result<(), &'static str> {
    let file = match &change.target {
        Target::PathEntry { value } => Some(value.as_path()),
        other => target_file(other),
    };
    match file {
        None => return Err("the change names no file"),
        Some(file) if file != change.file => {
            return Err("the change names a different file than its entry");
        }
        Some(_) => {}
    }
    // A whole file the installer owns, or a `PATH` value the installer
    // created.
    let deletable = matches!(
        change.target,
        Target::File { .. } | Target::Binary { .. } | Target::PathEntry { .. }
    );
    if change.after.is_none() && !deletable {
        return Err("only a whole file the installer owns can be deleted");
    }
    Ok(())
}

fn kind(change: &Change) -> FileKind {
    match &change.target {
        Target::JsonEntry { .. } => FileKind::Json,
        Target::TomlTable { .. } => FileKind::Toml,
        Target::PathEntry { .. } => FileKind::Text,
        Target::File { file } | Target::Binary { path: file } => {
            match file.extension().and_then(|e| e.to_str()) {
                Some(e) if e.eq_ignore_ascii_case("json") || e.eq_ignore_ascii_case("jsonc") => {
                    FileKind::Json
                }
                Some(e) if e.eq_ignore_ascii_case("toml") => FileKind::Toml,
                _ => FileKind::Text,
            }
        }
    }
}

/// Re-parse the new content with the file's own parser (criterion 4.2).
fn validate_content(change: &Change) -> Result<(), String> {
    let Some(after) = change.after.as_deref() else {
        return Ok(());
    };
    if let Target::PathEntry { .. } = change.target {
        return PathValue::decode(after)
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    let kind = kind(change);
    if kind == FileKind::Text {
        return Ok(());
    }
    let text = std::str::from_utf8(after).map_err(|_| "the file is not UTF-8 text".to_owned())?;
    if kind == FileKind::Toml {
        return edit::toml::validate(text).map_err(|e| e.to_string());
    }
    let dialect = edit::json::dialect(text).map_err(|e| e.to_string())?;
    let was_strict = change
        .before
        .as_deref()
        .and_then(|b| std::str::from_utf8(b).ok())
        .is_some_and(|b| edit::json::dialect(b) == Ok(edit::json::Dialect::Json));
    if was_strict && dialect != edit::json::Dialect::Json {
        return Err("the file would no longer be plain JSON".to_owned());
    }
    Ok(())
}

/// Tests of the check before a write (task 2.6): a stale file, invalid new
/// content, changes of one file that do not follow on, malformed changes, an
/// unreadable file and a `PATH` entry that changed since the plan. Nothing is
/// written. Temporary folders only; never the real registry.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::edit;
    use crate::setup::plan::tests::{
        CLAUDE, CODEX, DESKTOP, SETTINGS, TOML_AFTER, TOML_BEFORE, change, env, file_target,
        folder, json_target, notes_entry, outcome, path_change, plan, read, toml_target,
        two_changes, value,
    };
    use crate::setup::plan::{Action, Outcome};
    use crate::setup::plan_apply::{apply, apply_with};
    use crate::setup::record::{InstallRecord, Scope};
    use crate::setup::user_path::{FakeUserPath, ValueKind};

    #[test]
    fn stale_plan_writes_nothing_and_is_reported() {
        let e = env();
        let config = e.root.join("config.toml");
        std::fs::write(&config, TOML_BEFORE).unwrap();
        let other = e.root.join("guide.md");
        let plan = plan(vec![
            change(
                CODEX,
                toml_target(&config),
                Some(TOML_BEFORE.as_bytes()),
                Some(TOML_AFTER.as_bytes()),
            ),
            change(CLAUDE, file_target(&other), None, Some(b"guide\n")),
        ]);
        let edited = format!("{TOML_BEFORE}theme = \"light\"\n");
        std::fs::write(&config, &edited).unwrap();
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);
        let stale = Skip::Stale {
            file: config.clone(),
        };
        assert_eq!(outcome(&report, CODEX), &Outcome::Skipped(stale.clone()));
        assert!(stale.to_string().contains("changed since you reviewed"));
        assert_eq!(read(&config).unwrap(), edited.as_bytes());
        assert!(record.entries(CODEX).is_empty());
        assert!(report.agent(CODEX).unwrap().backups().is_empty());
        assert_eq!(outcome(&report, CLAUDE), &Outcome::Applied);
    }

    #[test]
    fn invalid_new_content_writes_nothing_for_that_agent() {
        let e = env();
        let guide = e.root.join("guide.md");
        let config = e.root.join("config.toml");
        let claude = e.root.join("claude.json");
        let strict = e.root.join("strict.json");
        std::fs::write(&strict, "{}\n").unwrap();
        let broken_toml = format!("{TOML_AFTER}[mcp_servers.ragflow\n");
        let plan = plan(vec![
            change(CODEX, file_target(&guide), None, Some(b"# guide\n")),
            change(
                CODEX,
                toml_target(&config),
                None,
                Some(broken_toml.as_bytes()),
            ),
            change(
                CLAUDE,
                json_target(&claude, &["mcpServers", "ragflow"]),
                None,
                Some(b"{\"mcpServers\": }"),
            ),
            change(
                DESKTOP,
                json_target(&strict, &["a"]),
                Some(b"{}\n"),
                Some(b"{ // note\n\"a\": 1 }\n"),
            ),
        ]);
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);
        for (scope, file) in [(CODEX, &config), (CLAUDE, &claude), (DESKTOP, &strict)] {
            match outcome(&report, scope) {
                Outcome::Skipped(Skip::Invalid { file: f, .. }) => assert_eq!(f, file),
                other => panic!("{scope:?}: {other:?}"),
            }
        }
        let Outcome::Skipped(jsonc) = outcome(&report, DESKTOP) else {
            panic!("{report:?}")
        };
        assert!(jsonc.to_string().contains("plain JSON"), "{jsonc}");
        assert!(!guide.exists() && !config.exists() && !claude.exists());
        assert_eq!(read(&strict).unwrap(), b"{}\n");
        assert_eq!(record, InstallRecord::new());
        assert!(
            !e.store.dir().exists(),
            "no backup and no record were written"
        );
    }

    #[test]
    fn incoherent_changes_in_one_file_are_refused() {
        let e = env();
        let settings = e.root.join("claude.json");
        std::fs::write(&settings, SETTINGS).unwrap();
        let (first, second) = two_changes(&settings);
        let mut gap = second.clone();
        gap.before = Some(SETTINGS.as_bytes().to_vec());
        let mut undo = second.clone();
        let mid = std::str::from_utf8(first.after.as_deref().unwrap()).unwrap();
        let removed = edit::json::remove(mid, &["mcpServers", "ragflow"]).unwrap();
        undo.after = Some(
            edit::json::set(&removed, &["mcpServers", "notes"], &notes_entry())
                .unwrap()
                .into_bytes(),
        );
        for (bad, words) in [(gap, "follow each other"), (undo, "undo an earlier")] {
            let mut record = InstallRecord::new();
            let report = apply(&plan(vec![first.clone(), bad]), &e.store, &mut record);
            let Outcome::Skipped(skip) = outcome(&report, CLAUDE) else {
                panic!("{report:?}")
            };
            assert!(skip.to_string().contains(words), "{skip}");
            assert_eq!(read(&settings).unwrap(), SETTINGS.as_bytes());
        }
    }

    #[test]
    fn malformed_changes_are_refused() {
        let e = env();
        let settings = e.root.join("settings.json");
        std::fs::write(&settings, "{\"a\": 1}").unwrap();
        let delete_entry = change(
            CLAUDE,
            json_target(&settings, &["a"]),
            Some(b"{\"a\": 1}"),
            None,
        );
        let mut keeps = change(
            CLAUDE,
            json_target(&settings, &["a"]),
            Some(b"{\"a\": 1}"),
            Some(b"{\"a\": 2}"),
        );
        keeps.action = Action::Remove;
        let mut wrong_file = change(
            CLAUDE,
            json_target(&settings, &["a"]),
            Some(b"{\"a\": 1}"),
            Some(b"{\"a\": 2}"),
        );
        wrong_file.file = e.root.join("other.json");
        let mut path_entry = wrong_file.clone();
        path_entry.target = Target::PathEntry {
            value: e.root.clone(),
        };
        for (bad, words) in [
            (delete_entry, "only a whole file"),
            (keeps, "leaves the installer's entry in place"),
            (wrong_file, "a different file"),
            (path_entry, "a different file"),
        ] {
            let mut record = InstallRecord::new();
            let report = apply(&plan(vec![bad.clone()]), &e.store, &mut record);
            let Outcome::Skipped(skip) = outcome(&report, CLAUDE) else {
                panic!("{bad:?}: {report:?}")
            };
            assert!(skip.to_string().contains(words), "{skip}");
        }
        assert_eq!(read(&settings).unwrap(), b"{\"a\": 1}");
    }

    /// A folder sits where the plan expects a file: the file cannot be read,
    /// so the agent is skipped and the folder is named.
    #[test]
    fn an_unreadable_file_skips_the_agent_and_names_it() {
        let e = env();
        let settings = e.root.join("settings.json");
        std::fs::create_dir(&settings).unwrap();
        let other = e.root.join("guide.md");
        let plan = plan(vec![
            change(
                CLAUDE,
                json_target(&settings, &["a"]),
                Some(b"{}\n"),
                Some(b"{\"a\": 1}\n"),
            ),
            change(CLAUDE, file_target(&other), None, Some(b"guide\n")),
        ]);
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);
        let Outcome::Skipped(Skip::Unreadable { file, .. }) = outcome(&report, CLAUDE) else {
            panic!("{report:?}")
        };
        assert_eq!(file, &settings);
        assert!(settings.is_dir() && !other.exists());
        assert_eq!(record, InstallRecord::new());
        assert!(!e.store.dir().exists());
    }

    #[test]
    fn a_path_entry_that_changed_since_the_plan_is_stale() {
        let e = env();
        let planned_on = value(ValueKind::Expand, r"C:\Tools", 1);
        let paths = FakeUserPath::with(Some(value(ValueKind::Plain, r"C:\Other", 1)));
        let change = path_change(Some(&planned_on));
        let mut record = InstallRecord::new();
        let report = apply_with(&plan(vec![change]), &e.store, &mut record, &paths);
        let stale = Skip::Stale { file: folder() };
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Skipped(stale));
        assert_eq!(
            paths.get(),
            Some(value(ValueKind::Plain, r"C:\Other", 1)),
            "nothing was written"
        );
        assert_eq!(record, InstallRecord::new());
        assert!(!e.store.dir().exists());
    }
}
