//! The install-wide part of a plan (task 7.2 of the spec
//! `.kiro/specs/agent-setup`; design.md §3 "The folders of the user", §4 "The
//! settings file" and §9 "Review"; criteria 5.4, 6.1, 6.2, 9.4 and 10.3): the
//! settings file, the program at its permanent place and its folder on the
//! user's `PATH`. Ported from mmhmem, `src/setup/ui/flow_install.rs` of that
//! project (Apache-2.0); the settings file is new in this crate.
//!
//! **The settings file** comes first, as the change [`super::flow_settings`]
//! planned: nothing when no key changes and the rights of the file are right.
//! After the apply the record keeps only its path ([`forget_settings`]): the
//! file is the user's to edit, so it is never compared with a hash (criterion
//! 6.2).
//!
//! **The program.** The agents always launch `Deps::binary`, the permanent
//! place (Windows `%LOCALAPPDATA%\Programs\ragflow-mcp\ragflow-claude-mcp.exe`,
//! elsewhere `~/.local/bin/ragflow-claude-mcp`), never the temporary copy the
//! install command started. When `Deps::install_from` names that copy, the plan
//! starts with a reviewed `Target::Binary` change that copies it there (no
//! diff: the review shows its SHA-256). Identical bytes plan nothing, so a
//! second run of the same release has no change. A copy the install command
//! brought is planned only when its release is newer than the recorded one
//! (`keep_installed_program`): an older or the same one leaves the installed
//! program as it is, and the home screen says so.
//!
//! **`PATH`.** Where the user's `PATH` can be changed (Windows) and the record
//! has not settled it yet, the folder is added once as a reviewed
//! `Target::PathEntry` change. On Linux and macOS nothing is edited: the record
//! says `added: false` and, when the folder is not on `PATH`, the results tell
//! the user how to add it.
//!
//! [`Deps::binary`]: super::Deps::binary
//! [`Deps::install_from`]: super::Deps::install_from

use std::path::{Path, PathBuf};

use super::Deps;
use super::flow::Flow;
use super::flow_update::is_newer;
use super::text;
use crate::setup::plan::{Action, Change, Plan};
use crate::setup::record::{
    BinaryInfo, EntryState, InstallRecord, PathEntryInfo, Scope, Sha256Hex, Target,
};
use crate::setup::user_path::{PathValue, on_path, path_hint, same_folder};

/// The name of the settings file, in the folder of the record (design.md §3).
pub(super) const SETTINGS_FILE: &str = "config.json";

impl Flow {
    /// The install-wide changes, in apply order: the settings file, the
    /// program, then `PATH`.
    pub(super) fn install_changes(&self) -> Vec<Change> {
        let mut changes = Vec::new();
        changes.extend(self.settings_change.iter().cloned());
        changes.extend(self.binary_change());
        changes.extend(self.path_change());
        changes
    }

    /// Copy the running program to its permanent place, when asked to and the
    /// bytes differ.
    fn binary_change(&self) -> Option<Change> {
        let from = self.deps.install_from.as_ref()?;
        let after = std::fs::read(from).ok()?;
        let path = self.deps.binary.clone();
        let before = std::fs::read(&path).ok();
        if before.as_ref() == Some(&after) {
            return None;
        }
        let sha = Sha256Hex::of(&after);
        let update = before.is_some();
        // The folders the first copy created, so removal deletes only those.
        let folders = if update {
            self.recorded_folders(&path)
        } else {
            missing_folders(&path)
        };
        Some(Change {
            scope: Scope::Install,
            target: Target::Binary { path: path.clone() },
            file: path,
            action: if update { Action::Update } else { Action::Add },
            before,
            after: Some(after),
            owner_only: false,
            hide_diff: false,
            missing_parents: Some(folders),
            summary: text::change_binary(update, sha.as_str()),
        })
    }

    /// Add the program's folder to the user's `PATH` (Windows), once.
    fn path_change(&self) -> Option<Change> {
        let paths = &self.deps.paths;
        let settled = self
            .loaded
            .record
            .as_ref()
            .is_some_and(|record| record.path_entry.is_some());
        if !paths.supported() || settled {
            return None;
        }
        let folder = self.deps.binary.parent()?.to_path_buf();
        let current = paths.read().ok()?;
        if current
            .as_ref()
            .is_some_and(|value| value.contains(&folder))
        {
            return None;
        }
        let after = current.as_ref().map_or_else(
            || PathValue::new_with(&folder),
            |value| value.with_folder(&folder),
        );
        let shown = self.shown(&folder.display().to_string());
        Some(Change {
            scope: Scope::Install,
            target: Target::PathEntry {
                value: folder.clone(),
            },
            file: folder,
            action: Action::Add,
            before: current.map(|value| value.encode()),
            after: Some(after.encode()),
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: text::change_path(&shown),
        })
    }

    /// How many folders the recorded copy of the program created.
    pub(super) fn recorded_folders(&self, program: &Path) -> u32 {
        let target = Target::Binary {
            path: program.to_path_buf(),
        };
        self.loaded
            .record
            .as_ref()
            .and_then(|record| record.find(Scope::Install, &target))
            .and_then(|entry| entry.missing_parents)
            .unwrap_or(0)
    }

    /// Names the installed program in `record` before the check: the hash of
    /// the copy this run wrote, else the hash of the file that is there. The
    /// check compares the entry of every agent with it (criterion 7.1).
    pub(super) fn name_binary(&self, record: &mut InstallRecord) {
        let binary = &self.deps.binary;
        let copied = record
            .managed
            .iter()
            .find_map(|entry| match (&entry.target, &entry.state) {
                (Target::Binary { path }, EntryState::Done) if path == binary => {
                    entry.sha256.clone()
                }
                _ => None,
            });
        if let Some(sha256) = copied {
            record.binary = Some(BinaryInfo {
                path: binary.clone(),
                sha256,
            });
        } else if record.binary.is_none()
            && let Ok(bytes) = std::fs::read(binary)
        {
            record.binary = Some(BinaryInfo {
                path: binary.clone(),
                sha256: Sha256Hex::of(&bytes),
            });
        }
    }

    /// Records the `PATH` entry of this install after a confirm of `plan`.
    pub(super) fn finish_install(&self, record: &mut InstallRecord, plan: &Plan) {
        if record.path_entry.is_none() {
            record.path_entry = self.path_entry_of(record, plan);
        }
    }

    /// `added: true` when this install put the folder on `PATH`; `false` when
    /// it was there already or setup does not change `PATH` here; `None`
    /// (offered again next time) when the change did not happen. With `added`,
    /// how the value looked before (none at all, or ending in `;`), so removal
    /// restores it exactly.
    fn path_entry_of(&self, record: &InstallRecord, plan: &Plan) -> Option<PathEntryInfo> {
        let folder = self.deps.binary.parent()?.to_path_buf();
        let added = record
            .managed
            .iter()
            .any(|entry| entry.state == EntryState::Done && is_path_entry(&entry.target, &folder));
        let known =
            added || !self.deps.paths.supported() || on_path(&user_path_dirs(&self.deps), &folder);
        let before = plan
            .changes
            .iter()
            .find(|change| is_path_entry(&change.target, &folder))
            .map(|change| change.before.as_deref().map(PathValue::decode));
        let (created_value, trailing_separator) = match before.filter(|_| added) {
            Some(None) => (true, false),
            Some(Some(Ok(value))) => (false, value.ends_with_separator()),
            _ => (false, false),
        };
        known.then_some(PathEntryInfo {
            added,
            value: folder,
            created_value,
            trailing_separator,
        })
    }

    /// Linux and macOS: how to put the program's folder on `PATH`, when it is
    /// not there.
    pub(super) fn path_next_step(&self) -> Option<String> {
        if self.deps.paths.supported() {
            return None;
        }
        let folder = self.deps.binary.parent()?;
        path_hint(self.deps.env.path_dirs(), folder, self.deps.env.home())
    }
}

/// The settings file, in the folder of the record (design.md §3, decision 8).
pub(super) fn settings_path(deps: &Deps) -> PathBuf {
    deps.store.dir().join(SETTINGS_FILE)
}

/// Whether `target` is the `PATH` entry of `folder`.
fn is_path_entry(target: &Target, folder: &Path) -> bool {
    matches!(target, Target::PathEntry { value } if same_folder(value, folder))
}

/// Takes the settings file out of the managed entries of `record`, keeping its
/// path (criterion 6.2): the apply records the file it wrote with a hash, and
/// from there on the file is the user's to edit, so it is never compared again.
pub(super) fn forget_settings(record: &mut InstallRecord, settings: &Path) {
    let file = Target::File {
        file: settings.to_path_buf(),
    };
    record.managed.retain(|entry| entry.target != file);
    if record.settings_file.is_none() && settings.is_file() {
        record.settings_file = Some(settings.to_path_buf());
    }
}

/// The rule of the program the install command brought: it is planned only when
/// its release is newer than the recorded one, so that an older or the same
/// install command never replaces the installed program, be it through the
/// review or, without a terminal, without a question. When no program is at the
/// permanent place there is nothing to lose, and the copy restores it whatever
/// the release. Takes the program out of [`Deps::install_from`] when it is not
/// planned and gives the note for the home screen; `None` when nothing changes.
pub(super) fn keep_installed_program(
    deps: &mut Deps,
    record: Option<&InstallRecord>,
) -> Option<String> {
    if deps.install_from.is_none() || !deps.binary.exists() {
        return None;
    }
    let installed = record.and_then(|record| record.release.as_ref())?;
    if is_newer(&deps.version, installed) {
        return None;
    }
    deps.install_from = None;
    Some(text::brought_not_newer(
        deps.version.as_str(),
        installed.as_str(),
    ))
}

/// How many folders above `program` do not exist yet (writing it creates them).
fn missing_folders(program: &Path) -> u32 {
    let mut count = 0;
    let mut dir = program.parent();
    while let Some(folder) = dir.filter(|dir| !dir.as_os_str().is_empty() && !dir.exists()) {
        count += 1;
        dir = folder.parent();
    }
    count
}

/// The folders on the user's `PATH` for drift and recovery: the stored user
/// value where setup can change it (Windows), else the process `PATH`.
pub(super) fn user_path_dirs(deps: &Deps) -> Vec<PathBuf> {
    if deps.paths.supported() {
        return deps
            .paths
            .read()
            .ok()
            .flatten()
            .map(|value| value.entries())
            .unwrap_or_default();
    }
    deps.env.path_dirs().to_vec()
}
