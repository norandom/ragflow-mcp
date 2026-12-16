//! Ported from mmhmem, `src/setup/plan_apply.rs` and the tests of the apply
//! and the rollback in `src/setup/plan_tests.rs` and
//! `src/setup/user_path_tests.rs` of that project (Apache-2.0; task 2.6):
//! the journaled apply of a plan and the rollback of an agent (spec
//! `.kiro/specs/agent-setup`, design.md §6; criteria 4.3, 4.4 and 6.3).
//!
//! Each change runs `begin` (stale re-check, backup, record saved with the
//! entry `applying`), `write_change` (atomic write, owner-only write or
//! delete) and the journal finish (record saved with the entry `done`).
//!
//! A rollback undoes applied changes newest first. Each undo is journaled
//! too: the entry is saved `applying` from the written state back to the
//! state before the run, the file is restored from this run's backup (or
//! deleted when it did not exist), and the entry is then put back exactly as
//! the record held it before the run. A change whose write failed is undone
//! in the record only; the atomic write left the file as it was.
//!
//! A `PATH` entry change (install-wide) reads and writes the user's `PATH`
//! value through the [`UserPathStore`] given to [`apply_with`]; it has no
//! backup file, and its rollback writes back the exact value read before
//! the change. The program ([`Target::Binary`]) is written executable; a
//! removal that deletes the running program defers the delete to the end
//! of the process on Windows (`delete_program`).
//!
//! A write, a delete or a restore that fails is an [`ApplyError`]: its text
//! names the file and the reason, never the content of a file. The outcome
//! of the agent keeps that text as its `reason`.

use std::io;
use std::path::{Path, PathBuf};

use crate::setup::fsx::{self, FsError};
use crate::setup::plan::{AgentReport, Applied, ApplyReport, Change, Outcome, Plan, RollbackError};
use crate::setup::plan_check::{check_agent, hashes, read_current};
use crate::setup::record::{
    InstallRecord, ManagedEntry, PendingChange, RecordStore, Scope, Target, UtcTimestamp,
};
use crate::setup::user_path::{NoUserPath, PathValue, UserPathError, UserPathStore};

/// Why a change could not be written or deleted, or a file could not be put
/// back. The text names the file and the reason, never its content.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The file could not be written atomically, or for the owner only.
    #[error(transparent)]
    Write(#[from] FsError),
    /// The user's `PATH` value could not be read, understood or written.
    #[error(transparent)]
    UserPath(#[from] UserPathError),
    /// The file could not be deleted.
    #[error("Could not delete '{path}': {source}")]
    Delete {
        /// The file.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The running program could not be marked for deletion at the end of
    /// the process (Windows).
    #[error("Could not delete the running program '{path}': {source}")]
    DeleteRunning {
        /// The program.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// Unix: the mode of the installed program could not be set.
    #[error("Could not make '{path}' executable: {source}")]
    Executable {
        /// The program.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// The backup of a file could not be read for the restore.
    #[error("Could not read the backup '{backup}' for '{file}': {source}")]
    ReadBackup {
        /// The file to put back.
        file: PathBuf,
        /// Its backup, under the record folder.
        backup: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
}

/// A failed change: why, and the applied change when the file was written.
struct Failure {
    reason: String,
    written: Option<Box<Applied>>,
}

impl Failure {
    fn new(reason: String) -> Self {
        Self {
            reason,
            written: None,
        }
    }
}

impl From<ApplyError> for Failure {
    fn from(error: ApplyError) -> Self {
        Self::new(error.to_string())
    }
}

/// Apply `plan` agent by agent, in plan order, journaling every change in
/// `record` (saved through `store`). One agent's failure never stops the
/// others; the report says per agent what happened. A plan with a `PATH`
/// entry needs [`apply_with`].
pub fn apply(plan: &Plan, store: &RecordStore, record: &mut InstallRecord) -> ApplyReport {
    apply_with(plan, store, record, &NoUserPath)
}

/// [`apply`] with the user's `PATH` value reached through `paths`.
pub fn apply_with(
    plan: &Plan,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> ApplyReport {
    let agents = plan
        .scopes()
        .into_iter()
        .map(|scope| apply_agent(plan, scope, store, record, paths))
        .collect();
    ApplyReport { agents }
}

/// Restore every file `scope` changed in this run from its backup, newest
/// first, and put its record entries back as they were (for a failed
/// functional check, criterion 4.4). `reason` is the plain line kept in the
/// report. (Agents never change the `PATH`; a `PATH` entry is restored only
/// by the rollback of [`apply_with`] itself.)
pub fn rollback_agent(
    report: &mut ApplyReport,
    scope: Scope,
    store: &RecordStore,
    record: &mut InstallRecord,
    reason: &str,
) -> Result<(), RollbackError> {
    let agent = report
        .agents
        .iter_mut()
        .find(|a| a.scope == scope && a.outcome == Outcome::Applied)
        .ok_or(RollbackError::NotApplied)?;
    let problems = undo_all(agent, store, record, &NoUserPath);
    agent.outcome = rolled_back(reason.to_owned(), problems.clone());
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RollbackError::Incomplete { problems })
    }
}

fn apply_agent(
    plan: &Plan,
    scope: Scope,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> AgentReport {
    let changes: Vec<&Change> = plan.changes_for(scope).collect();
    let created_agent = match scope {
        Scope::Agent(id) => !record.agents.contains_key(&id),
        Scope::Install => false,
    };
    let mut report = AgentReport {
        scope,
        outcome: Outcome::Applied,
        applied: Vec::new(),
        created_agent,
    };
    if let Err(skip) = check_agent(&changes, paths) {
        report.outcome = Outcome::Skipped(skip);
        return report;
    }
    for change in changes {
        match apply_one(change, &plan.run, store, record, paths) {
            Ok(applied) => report.applied.push(applied),
            Err(failure) => {
                report.applied.extend(failure.written.map(|a| *a));
                let problems = undo_all(&mut report, store, record, paths);
                report.outcome = rolled_back(failure.reason, problems);
                return report;
            }
        }
    }
    report
}

fn rolled_back(reason: String, problems: Vec<String>) -> Outcome {
    if problems.is_empty() {
        Outcome::RolledBack { reason }
    } else {
        Outcome::RollbackIncomplete { reason, problems }
    }
}

fn apply_one(
    change: &Change,
    run: &UtcTimestamp,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> Result<Applied, Failure> {
    let applied = begin(change, run, store, record, paths)?;
    if let Err(error) = write_change(change, paths) {
        // The atomic write left the file as it was: undo the record only.
        set_entry(record, change.scope, &change.target, applied.prior.clone());
        let _ = store.save(record);
        return Err(Failure::from(error));
    }
    if let Err(error) = make_executable_if_program(change) {
        // The file was written: it is undone like any applied change.
        return Err(Failure {
            reason: error.to_string(),
            written: Some(Box::new(applied)),
        });
    }
    if let Err(e) = store.journal_finish(record, change.scope, &change.target) {
        return Err(Failure {
            reason: e.to_string(),
            written: Some(Box::new(applied)),
        });
    }
    Ok(applied)
}

/// Journal steps 1–2 for `change`: re-check the file, back it up and save
/// the record with the entry `applying`. Nothing is written to the file.
fn begin(
    change: &Change,
    run: &UtcTimestamp,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> Result<Applied, Failure> {
    let current = read_current(change, paths).map_err(|s| Failure::new(s.to_string()))?;
    if current != change.before {
        let file = change.file.display();
        return Err(Failure::new(format!(
            "{file} changed while the installer was running"
        )));
    }
    let (before_hash, after_hash) = hashes(change).map_err(Failure::new)?;
    let path_restore = match change.target {
        Target::PathEntry { .. } => Some(decode_value(change.before.as_deref())?),
        _ => None,
    };
    let backup = match path_restore {
        Some(_) => None,
        None => store
            .backup(&change.file, run)
            .map_err(|e| Failure::new(e.to_string()))?,
    };
    let prior = record.find(change.scope, &change.target).cloned();
    let new_file = change.before.is_none() && path_restore.is_none();
    let pending = PendingChange {
        target: change.target.clone(),
        before: before_hash.clone(),
        after: after_hash.clone(),
        backup: backup.clone(),
        missing_parents: change.missing_parents,
        created_file: new_file || prior.as_ref().is_some_and(|p| p.created_file),
    };
    if let Err(e) = store.journal_begin(record, change.scope, pending) {
        set_entry(record, change.scope, &change.target, prior);
        return Err(Failure::new(e.to_string()));
    }
    Ok(Applied {
        target: change.target.clone(),
        file: change.file.clone(),
        backup,
        prior,
        before_hash,
        after_hash,
        owner_only: change.owner_only,
        path_restore,
    })
}

/// A planned `PATH` value from its change bytes.
fn decode_value(bytes: Option<&[u8]>) -> Result<Option<PathValue>, ApplyError> {
    bytes
        .map(PathValue::decode)
        .transpose()
        .map_err(ApplyError::from)
}

/// Journal step 3: write exactly the planned bytes, or delete the file.
/// Identical bytes of a normal file are not rewritten; a file for the owner
/// only is written again, so that wider permissions are restricted.
fn write_change(change: &Change, paths: &dyn UserPathStore) -> Result<(), ApplyError> {
    if let Target::PathEntry { .. } = change.target {
        let value = decode_value(change.after.as_deref())?;
        return paths.write(value.as_ref()).map_err(ApplyError::from);
    }
    match (&change.after, change.owner_only) {
        (Some(bytes), false) if change.before.as_ref() == Some(bytes) => Ok(()),
        (Some(bytes), true) => Ok(fsx::write_owner_only(&change.file, bytes)?),
        (Some(bytes), false) => Ok(fsx::write_atomic(&change.file, bytes)?),
        (None, _) if matches!(change.target, Target::Binary { .. }) => delete_program(&change.file)
            .map(|()| prune_folders(&change.file, change.missing_parents.unwrap_or(0))),
        (None, _) => remove_file(&change.file),
    }
}

/// After the write: a program that was written gets the mode `0755` on Unix.
fn make_executable_if_program(change: &Change) -> Result<(), ApplyError> {
    match (&change.target, &change.after) {
        (Target::Binary { path }, Some(_)) => make_executable(path),
        _ => Ok(()),
    }
}

/// Unix: mode `0755` for the installed program. Windows: nothing to do.
fn make_executable(path: &Path) -> Result<(), ApplyError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(
            |source| ApplyError::Executable {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Delete the installed program. When it is the program running now (a
/// removal started from it), `self_replace::self_delete_outside_path` does
/// it: Unix removes the file at once; Windows cannot delete a running
/// program, so the file is deleted as soon as the installer exits (by a
/// short-lived helper copy placed outside the program's folder).
fn delete_program(path: &Path) -> Result<(), ApplyError> {
    let running = std::env::current_exe()
        .ok()
        .is_some_and(|exe| same_file(&exe, path));
    if !running {
        return remove_file(path);
    }
    let folder = path.parent().unwrap_or(path);
    self_replace::self_delete_outside_path(folder).map_err(|source| ApplyError::DeleteRunning {
        path: path.to_path_buf(),
        source,
    })
}

/// After the program was deleted: delete up to `count` folders above it
/// that the install created, innermost first, stopping at the first one
/// that is not empty (or not deletable). A folder with anything in it is
/// never deleted.
fn prune_folders(program: &Path, count: u32) {
    let mut dir = program.parent();
    for _ in 0..count {
        let Some(folder) = dir else { return };
        if std::fs::remove_dir(folder).is_err() {
            return;
        }
        dir = folder.parent();
    }
}

/// Whether two paths name the same existing file (also through links).
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Delete `file`; one that is already gone is no error.
fn remove_file(file: &Path) -> Result<(), ApplyError> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(ApplyError::Delete {
            path: file.to_path_buf(),
            source: e,
        }),
        _ => Ok(()),
    }
}

/// Undo `report`'s applied changes newest first; one problem line per file
/// that could not be restored. Drops an agent record this run created when
/// it is empty again.
fn undo_all(
    report: &mut AgentReport,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> Vec<String> {
    let mut problems = Vec::new();
    while let Some(applied) = report.applied.pop() {
        if let Err(problem) = undo_one(&applied, report.scope, store, record, paths) {
            problems.push(problem);
        }
    }
    if let (true, Scope::Agent(id)) = (report.created_agent, report.scope)
        && record
            .agents
            .get(&id)
            .is_some_and(|a| *a == Default::default())
    {
        record.agents.remove(&id);
        if let Err(e) = store.save(record) {
            problems.push(e.to_string());
        }
    }
    problems
}

fn undo_one(
    applied: &Applied,
    scope: Scope,
    store: &RecordStore,
    record: &mut InstallRecord,
    paths: &dyn UserPathStore,
) -> Result<(), String> {
    let file = applied.file.display();
    let pending = PendingChange {
        target: applied.target.clone(),
        before: applied.after_hash.clone(),
        after: applied.before_hash.clone(),
        backup: applied.backup.clone(),
        missing_parents: applied.prior.as_ref().and_then(|p| p.missing_parents),
        created_file: applied.prior.as_ref().is_some_and(|p| p.created_file),
    };
    store
        .journal_begin(record, scope, pending)
        .map_err(|e| format!("{file}: {e}"))?;
    if let Err(e) = restore_file(applied, store, paths) {
        // The file still holds what this run wrote; say so in the record.
        let _ = record.undo_change(scope, &applied.target);
        let _ = store.save(record);
        return Err(format!("{file} could not be restored: {e}"));
    }
    set_entry(record, scope, &applied.target, applied.prior.clone());
    store.save(record).map_err(|e| format!("{file}: {e}"))
}

/// Put the file back from its backup, or delete it when it did not exist;
/// a `PATH` value is written back exactly as it was read.
fn restore_file(
    applied: &Applied,
    store: &RecordStore,
    paths: &dyn UserPathStore,
) -> Result<(), ApplyError> {
    if let Some(value) = &applied.path_restore {
        return paths.write(value.as_ref()).map_err(ApplyError::from);
    }
    let Some(backup) = &applied.backup else {
        return remove_file(&applied.file);
    };
    let at = backup.resolve(store.dir());
    let bytes = std::fs::read(&at).map_err(|source| ApplyError::ReadBackup {
        file: applied.file.clone(),
        backup: at.clone(),
        source,
    })?;
    if applied.owner_only {
        Ok(fsx::write_owner_only(&applied.file, &bytes)?)
    } else {
        Ok(fsx::write_atomic(&applied.file, &bytes)?)
    }
}

/// Make the record hold exactly `entry` for `target` (or no entry).
fn set_entry(
    record: &mut InstallRecord,
    scope: Scope,
    target: &Target,
    entry: Option<ManagedEntry>,
) {
    let list = match scope {
        Scope::Install => &mut record.managed,
        Scope::Agent(id) => &mut record.agents.entry(id).or_default().managed,
    };
    let at = list.iter().position(|e| &e.target == target);
    match (at, entry) {
        (Some(i), Some(e)) => list[i] = e,
        (Some(i), None) => {
            list.remove(i);
        }
        (None, Some(e)) => list.push(e),
        (None, None) => {}
    }
}

/// Tests of the apply and the rollback (task 2.6): the written bytes are the
/// planned bytes and the record matches the disk; a failure in the middle
/// restores every file of the agent; a new agent that fails leaves nothing;
/// an owner-only file; the deletion of a managed file and its rollback; two
/// changes in one file; the journal during a change; the program; and a
/// `PATH` change through the fake store. Temporary folders only; never the
/// real registry.
#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::setup::plan::tests::{
        CLAUDE, CODEX, OPENCODE, SETTINGS, TOML_AFTER, TOML_BEFORE, assert_record_matches_disk,
        assert_saved, change, env, file_target, folder, json_set, managed, mcp_entry, outcome,
        path_change, plan, present, read, run, toml_target, two_changes, value,
    };
    use crate::setup::plan::{BINARY_DIFF, HIDDEN_DIFF, NO_DIFF};
    use crate::setup::record::{EntryState, Probe, Recovery, recovery_scan};
    use crate::setup::user_path::{FakeUserPath, ValueKind};

    /// The journal on disk at the moment of a write to the user's `PATH`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct JournalAtWrite {
        /// The targets `applying` then.
        applying: Vec<Target>,
        /// The targets `done` then.
        done: Vec<Target>,
    }

    /// A user `PATH` store over the fake that, at each write, reads the
    /// record from disk and keeps its journal of that moment.
    #[derive(Debug)]
    struct JournalSpy {
        /// The fake store that holds the value.
        inner: FakeUserPath,
        /// The record store to read the journal from.
        store: RecordStore,
        /// What the journal showed at each write.
        seen: Mutex<Vec<JournalAtWrite>>,
    }

    impl JournalSpy {
        fn new(inner: FakeUserPath, store: RecordStore) -> Self {
            Self {
                inner,
                store,
                seen: Mutex::new(Vec::new()),
            }
        }

        fn seen(&self) -> Vec<JournalAtWrite> {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn get(&self) -> Option<PathValue> {
            self.inner.get()
        }
    }

    impl UserPathStore for JournalSpy {
        fn supported(&self) -> bool {
            self.inner.supported()
        }

        fn read(&self) -> Result<Option<PathValue>, UserPathError> {
            self.inner.read()
        }

        fn write(&self, value: Option<&PathValue>) -> Result<(), UserPathError> {
            let record = self
                .store
                .load()
                .expect("the record is saved")
                .expect("a record");
            let applying = record
                .applying()
                .into_iter()
                .map(|(_, e)| e.target.clone())
                .collect();
            let done = record
                .done()
                .into_iter()
                .map(|(_, e)| e.target.clone())
                .collect();
            self.seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(JournalAtWrite { applying, done });
            self.inner.write(value)
        }
    }

    #[test]
    fn applied_bytes_equal_planned_bytes_and_record_matches_disk() {
        let e = env();
        let claude = e.root.join("claude.json");
        let config = e.root.join("config.toml");
        let guide = e.root.join("guide.md");
        let claude_before = "{\n  \"theme\": \"dark\"\n}\n";
        std::fs::write(&claude, claude_before).unwrap();
        std::fs::write(&config, TOML_BEFORE).unwrap();
        let plan = plan(vec![
            json_set(
                CLAUDE,
                &claude,
                Some(claude_before),
                &["mcpServers", "ragflow"],
                &mcp_entry(),
            ),
            change(
                CODEX,
                toml_target(&config),
                Some(TOML_BEFORE.as_bytes()),
                Some(TOML_AFTER.as_bytes()),
            ),
            change(CODEX, file_target(&guide), None, Some(b"# guide\n")),
        ]);
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);

        assert_eq!(report.agents.len(), 2);
        assert_eq!(outcome(&report, CLAUDE), &Outcome::Applied);
        assert_eq!(outcome(&report, CODEX), &Outcome::Applied);
        for c in &plan.changes {
            assert_eq!(read(&c.file), c.after, "{}", c.file.display());
            let entry = record.find(c.scope, &c.target).unwrap();
            assert_eq!(entry.state, EntryState::Done);
            let after = c.after.as_deref().unwrap();
            assert_eq!(entry.sha256, Some(present(&c.target, after)));
        }
        assert_eq!(
            record
                .find(CLAUDE, &plan.changes[0].target)
                .unwrap()
                .missing_parents,
            Some(1),
            "the parent object the installer created is recorded"
        );
        assert_record_matches_disk(&e, &record);
        let claude_report = report.agent(CLAUDE).unwrap();
        let backups = claude_report.backups();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            read(&backups[0].resolve(e.store.dir())).unwrap(),
            claude_before.as_bytes()
        );
        assert_eq!(claude_report.files(), vec![claude.as_path()]);
        let codex = report.agent(CODEX).unwrap();
        assert_eq!(codex.files(), vec![config.as_path(), guide.as_path()]);
        assert_eq!(codex.backups().len(), 1, "a new file has no backup");
    }

    #[test]
    fn failure_mid_agent_restores_its_files_and_keeps_other_agents() {
        let e = env();
        let config = e.root.join("config.toml");
        let v2 = TOML_AFTER.replace("/home/u/.local/bin/", "/opt/");
        std::fs::write(&config, TOML_AFTER).unwrap();
        let mut record = InstallRecord::new();
        managed(
            &mut record,
            CODEX,
            &toml_target(&config),
            TOML_AFTER.as_bytes(),
        );
        e.store.save(&record).unwrap();
        let prior = record.find(CODEX, &toml_target(&config)).cloned();
        // The third Codex file sits below a regular file, so it cannot be
        // written; the two before it were written.
        let blocker = e.root.join("blocker");
        std::fs::write(&blocker, b"not a folder").unwrap();
        let good = e.root.join("guide.md");
        let bad = blocker.join("guide.md");
        let claude = e.root.join("claude.json");
        let plan = plan(vec![
            change(
                CODEX,
                toml_target(&config),
                Some(TOML_AFTER.as_bytes()),
                Some(v2.as_bytes()),
            ),
            change(CODEX, file_target(&good), None, Some(b"# guide\n")),
            change(CODEX, file_target(&bad), None, Some(b"# guide\n")),
            json_set(
                CLAUDE,
                &claude,
                None,
                &["mcpServers", "ragflow"],
                &mcp_entry(),
            ),
        ]);
        let report = apply(&plan, &e.store, &mut record);

        let Outcome::RolledBack { reason } = outcome(&report, CODEX) else {
            panic!("{report:?}")
        };
        assert!(
            reason.contains(&blocker.display().to_string()),
            "the reason names the folder: {reason}"
        );
        assert_eq!(
            read(&config).unwrap(),
            TOML_AFTER.as_bytes(),
            "restored byte-identically"
        );
        assert!(!good.exists(), "the new file before the failure is gone");
        assert_eq!(read(&blocker).unwrap(), b"not a folder");
        assert!(record.find(CODEX, &file_target(&good)).is_none());
        assert_eq!(record.find(CODEX, &toml_target(&config)).cloned(), prior);
        assert_eq!(outcome(&report, CLAUDE), &Outcome::Applied);
        assert_eq!(read(&claude), plan.changes[3].after);
        let codex = report.agent(CODEX).unwrap();
        assert!(codex.backups().is_empty() && codex.files().is_empty());
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn failed_new_agent_leaves_no_files_and_no_record() {
        let e = env();
        let first = e.root.join("opencode/guide.md");
        let blocker = e.root.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let plan = plan(vec![
            change(OPENCODE, file_target(&first), None, Some(b"guide\n")),
            change(
                OPENCODE,
                file_target(&blocker.join("p.js")),
                None,
                Some(b"//\n"),
            ),
        ]);
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);
        assert!(matches!(
            outcome(&report, OPENCODE),
            Outcome::RolledBack { .. }
        ));
        assert!(!first.exists(), "the new file is removed again");
        assert_eq!(record, InstallRecord::new());
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn owner_only_change_is_private_and_its_contents_never_shown() {
        let e = env();
        let key = e.root.join("settings.json");
        let secret = br#"{"api_key": "sk-test-SECRET"}"#;
        let mut c = change(
            Scope::Install,
            file_target(&key),
            None,
            Some(secret.as_slice()),
        );
        c.owner_only = true;
        c.hide_diff = true;
        assert_eq!(c.diff(), HIDDEN_DIFF);
        assert!(!format!("{c:?}").contains("SECRET"));
        let mut broken = c.clone();
        broken.after = Some(br#"{"api_key": "sk-test-SECRET"#.to_vec());
        let mut record = InstallRecord::new();
        let report = apply(&plan(vec![broken]), &e.store, &mut record);
        let Outcome::Skipped(skip) = outcome(&report, Scope::Install) else {
            panic!("{report:?}")
        };
        assert!(
            !skip.to_string().contains("SECRET") && !format!("{report:?}").contains("SECRET"),
            "{skip}"
        );
        assert!(!key.exists());

        let report = apply(&plan(vec![c.clone()]), &e.store, &mut record);
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Applied);
        assert_eq!(read(&key).unwrap(), secret.as_slice());
        #[cfg(windows)]
        crate::setup::fsx::tests::windows::assert_current_user_only(&key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_record_matches_disk(&e, &record);
    }

    /// Criterion 4.6: an entry that is already the planned one is recorded
    /// without rewriting the file (a rewrite would give it a new time).
    #[test]
    fn identical_bytes_are_recorded_without_rewriting_the_file() {
        let e = env();
        let claude = e.root.join("claude.json");
        std::fs::write(&claude, SETTINGS).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(&claude)
            .unwrap();
        handle.set_modified(old).unwrap();
        drop(handle);
        let content = read(&claude).unwrap();
        let same = change(CLAUDE, file_target(&claude), Some(&content), Some(&content));
        assert_eq!(same.diff(), NO_DIFF);
        let mut record = InstallRecord::new();
        let report = apply(&plan(vec![same]), &e.store, &mut record);
        assert_eq!(outcome(&report, CLAUDE), &Outcome::Applied);
        assert_eq!(read(&claude), Some(content));
        assert_eq!(
            std::fs::metadata(&claude).unwrap().modified().unwrap(),
            old,
            "the file was not replaced"
        );
        assert_eq!(
            record.find(CLAUDE, &file_target(&claude)).unwrap().state,
            EntryState::Done
        );
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn deleting_a_managed_file_backs_it_up_and_rollback_restores_it() {
        let e = env();
        let guide = e.root.join("guides/ragflow/guide.md");
        let notes = e.root.join("notes.md");
        let original = b"old guide\r\n".as_slice();
        std::fs::create_dir_all(guide.parent().unwrap()).unwrap();
        std::fs::write(&guide, original).unwrap();
        let mut record = InstallRecord::new();
        managed(&mut record, CODEX, &file_target(&guide), original);
        e.store.save(&record).unwrap();
        let before_run = record.clone();
        let plan = plan(vec![
            change(CODEX, file_target(&guide), Some(original), None),
            change(CODEX, file_target(&notes), None, Some(b"notes\n")),
        ]);
        let mut report = apply(&plan, &e.store, &mut record);
        assert_eq!(outcome(&report, CODEX), &Outcome::Applied);
        assert!(!guide.exists());
        assert!(record.find(CODEX, &file_target(&guide)).is_none());
        let backups = report.agent(CODEX).unwrap().backups();
        assert_eq!(backups.len(), 1);
        assert_eq!(read(&backups[0].resolve(e.store.dir())).unwrap(), original);
        assert_record_matches_disk(&e, &record);

        rollback_agent(
            &mut report,
            CODEX,
            &e.store,
            &mut record,
            "the check failed",
        )
        .unwrap();
        assert_eq!(read(&guide).unwrap(), original);
        assert!(!notes.exists());
        assert_eq!(record, before_run);
        assert_record_matches_disk(&e, &record);
        let reason = "the check failed".to_owned();
        assert_eq!(outcome(&report, CODEX), &Outcome::RolledBack { reason });
        assert!(report.agent(CODEX).unwrap().backups().is_empty());
        let again = rollback_agent(&mut report, CODEX, &e.store, &mut record, "again");
        assert_eq!(again, Err(RollbackError::NotApplied));
        // A scope the report does not hold cannot be rolled back either.
        let mut empty = ApplyReport { agents: Vec::new() };
        let missing = rollback_agent(&mut empty, CODEX, &e.store, &mut record, "none");
        assert_eq!(missing, Err(RollbackError::NotApplied));
    }

    #[test]
    fn two_changes_in_one_file_apply_and_are_both_recorded() {
        let e = env();
        let settings = e.root.join("claude.json");
        std::fs::write(&settings, SETTINGS).unwrap();
        let (first, second) = two_changes(&settings);
        /// The lines a unified diff adds.
        fn added(diff: &str) -> Vec<&str> {
            diff.lines()
                .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
                .collect()
        }
        let (first_diff, second_diff) = (first.diff(), second.diff());
        let first_added = added(&first_diff);
        assert!(
            first_added.iter().any(|l| l.contains("ragflow"))
                && first_added.iter().all(|l| !l.contains("notes")),
            "{first_diff}"
        );
        let second_added = added(&second_diff);
        assert!(
            second_added.iter().any(|l| l.contains("notes"))
                && second_added.iter().all(|l| !l.contains("ragflow")),
            "only the second entry is new: {second_diff}"
        );
        let plan = plan(vec![first.clone(), second.clone()]);
        let mut record = InstallRecord::new();
        let report = apply(&plan, &e.store, &mut record);
        assert_eq!(outcome(&report, CLAUDE), &Outcome::Applied);
        assert_eq!(read(&settings), second.after);
        let final_bytes = second.after.as_deref().unwrap();
        for target in [&first.target, &second.target] {
            let entry = record.find(CLAUDE, target).unwrap();
            assert_eq!(entry.sha256, Some(present(target, final_bytes)));
        }
        assert_eq!(
            record.find(CLAUDE, &first.target).unwrap().missing_parents,
            Some(1),
            "the parent object the first change created"
        );
        assert_eq!(
            record.find(CLAUDE, &second.target).unwrap().missing_parents,
            Some(0)
        );
        let claude = report.agent(CLAUDE).unwrap();
        let backups = claude.backups();
        assert_eq!(
            backups.len(),
            2,
            "each change backs up the file as it is then"
        );
        assert_eq!(
            read(&backups[0].resolve(e.store.dir())).unwrap(),
            SETTINGS.as_bytes()
        );
        assert_eq!(
            read(&backups[1].resolve(e.store.dir())).unwrap(),
            first.after.as_deref().unwrap(),
            "the second backup holds the bytes between the two changes"
        );
        assert_eq!(claude.files(), vec![settings.as_path(), settings.as_path()]);
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn crash_after_journal_begin_before_write_is_recoverable() {
        let e = env();
        let config = e.root.join("config.toml");
        std::fs::write(&config, TOML_BEFORE).unwrap();
        let c = change(
            CODEX,
            toml_target(&config),
            Some(TOML_BEFORE.as_bytes()),
            Some(TOML_AFTER.as_bytes()),
        );
        let mut record = InstallRecord::new();
        let applied = begin(&c, &run(), &e.store, &mut record, &NoUserPath)
            .unwrap_or_else(|f| panic!("{}", f.reason));
        // "Crash" here: the backup and the applying record are on disk.
        let saved = e.store.load().unwrap().unwrap();
        let scan = recovery_scan(&saved, &Probe::default());
        assert_eq!(scan.len(), 1);
        assert_eq!(scan[0].recovery, Recovery::NotApplied);
        let backup = saved
            .find(CODEX, &c.target)
            .unwrap()
            .backup
            .clone()
            .unwrap();
        assert_eq!(
            read(&backup.resolve(e.store.dir())).unwrap(),
            TOML_BEFORE.as_bytes()
        );
        assert_eq!(applied.backup, Some(backup));
        // A crash after the write but before `done` is classified as applied.
        write_change(&c, &NoUserPath).unwrap();
        let scan = recovery_scan(&e.store.load().unwrap().unwrap(), &Probe::default());
        assert_eq!(scan[0].recovery, Recovery::Applied);
        // The journal finish then makes the entry `done`, in memory and on
        // disk.
        e.store
            .journal_finish(&mut record, CODEX, &c.target)
            .unwrap();
        assert_eq!(
            record.find(CODEX, &c.target).unwrap().state,
            EntryState::Done
        );
        assert_record_matches_disk(&e, &record);
    }

    /// The journal while a change runs: the entry is `applying` on disk when
    /// the value is written, and `done` in memory and on disk afterwards.
    #[test]
    fn the_journal_shows_applying_during_the_change_and_done_after_it() {
        let e = env();
        let original = value(ValueKind::Expand, r"C:\Tools", 1);
        let paths = JournalSpy::new(FakeUserPath::with(Some(original.clone())), e.store.clone());
        let change = path_change(Some(&original));
        let mut record = InstallRecord::new();
        let report = apply_with(&plan(vec![change.clone()]), &e.store, &mut record, &paths);
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Applied);
        let seen = paths.seen();
        assert_eq!(seen.len(), 1, "one write");
        assert_eq!(
            seen[0].applying,
            vec![change.target.clone()],
            "applying while the value is written"
        );
        assert!(seen[0].done.is_empty(), "not done before the write");
        assert_eq!(paths.get(), Some(original.with_folder(&folder())));
        assert!(record.applying().is_empty());
        let done = record.done();
        assert_eq!(done.len(), 1);
        assert_eq!(
            (done[0].0, &done[0].1.target),
            (Scope::Install, &change.target)
        );
        assert_saved(&e, &record);
    }

    #[test]
    fn a_program_is_written_executable_and_taken_out_with_its_folder() {
        let e = env();
        let bin = e.root.join("bin");
        let program = bin.join("ragflow-claude-mcp");
        let binary = Target::Binary {
            path: program.clone(),
        };
        let mut record = InstallRecord::new();
        let install = change(Scope::Install, binary.clone(), None, Some(b"program"));
        assert_eq!(install.diff(), BINARY_DIFF);
        let report = apply(&plan(vec![install]), &e.store, &mut record);
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Applied);
        assert_eq!(read(&program).unwrap(), b"program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&program).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert_record_matches_disk(&e, &record);

        // The removal deletes the program, then the folder created for it.
        let mut removal = change(Scope::Install, binary.clone(), Some(b"program"), None);
        removal.missing_parents = Some(1);
        let report = apply(&plan(vec![removal]), &e.store, &mut record);
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Applied);
        assert!(!program.exists() && !bin.exists());
        assert!(record.managed.is_empty());
        assert_record_matches_disk(&e, &record);

        // Taking out a program that is already gone succeeds and records
        // nothing.
        let gone = change(Scope::Install, binary, None, None);
        let report = apply(&plan(vec![gone]), &e.store, &mut record);
        assert_eq!(outcome(&report, Scope::Install), &Outcome::Applied);
        assert!(record.managed.is_empty());
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn a_path_change_is_applied_recorded_and_shown_as_folders() {
        let e = env();
        let original = value(ValueKind::Expand, r"C:\Tools", 1);
        let paths = FakeUserPath::with(Some(original.clone()));
        let change = path_change(Some(&original));
        assert!(
            change.diff().contains(&format!("+{}", folder().display())),
            "{}",
            change.diff()
        );
        let mut record = InstallRecord::new();
        let report = apply_with(&plan(vec![change.clone()]), &e.store, &mut record, &paths);
        assert_eq!(report.agents[0].outcome, Outcome::Applied);
        assert_eq!(paths.get(), Some(original.with_folder(&folder())));
        let entry = record
            .find(Scope::Install, &change.target)
            .expect("recorded");
        assert!(entry.backup.is_none(), "a PATH value has no backup file");
        assert_saved(&e, &record);
        // Planned again from the new value: the stale guard sees no change.
        let again = apply_with(&plan(vec![change]), &e.store, &mut record, &paths);
        assert!(matches!(again.agents[0].outcome, Outcome::Skipped(_)));
        assert_saved(&e, &record);
    }

    #[test]
    fn a_failing_install_step_restores_the_path_value_byte_for_byte() {
        let e = env();
        let original = value(ValueKind::Plain, r"C:\Tools;;%X%", 3);
        let paths = FakeUserPath::with(Some(original.clone()));
        // A program copy into a folder that is a file: its write fails after
        // the PATH change was written.
        let blocker = e.root.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let binary = blocker.join("ragflow-claude-mcp.exe");
        let mut copy = path_change(None);
        copy.target = Target::Binary {
            path: binary.clone(),
        };
        copy.file = binary;
        copy.after = Some(b"program".to_vec());
        let mut record = InstallRecord::new();
        let changes = vec![path_change(Some(&original)), copy];
        let report = apply_with(&plan(changes), &e.store, &mut record, &paths);
        assert!(
            matches!(report.agents[0].outcome, Outcome::RolledBack { .. }),
            "{:?}",
            report.agents[0].outcome
        );
        assert_eq!(paths.get(), Some(original), "byte-identical after rollback");
        assert!(record.managed.is_empty());
        assert_saved(&e, &record);
    }

    #[test]
    fn a_missing_path_value_is_deleted_again_on_rollback() {
        let e = env();
        let paths = FakeUserPath::with(None);
        let blocker = e.root.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let binary = blocker.join("ragflow-claude-mcp");
        let mut copy = path_change(None);
        copy.target = Target::Binary {
            path: binary.clone(),
        };
        copy.file = binary;
        copy.after = Some(b"program".to_vec());
        let mut record = InstallRecord::new();
        let changes = vec![path_change(None), copy];
        let report = apply_with(&plan(changes), &e.store, &mut record, &paths);
        assert!(matches!(
            report.agents[0].outcome,
            Outcome::RolledBack { .. }
        ));
        assert_eq!(paths.get(), None);
        assert!(record.managed.is_empty());
        assert_saved(&e, &record);
    }

    #[test]
    fn a_refused_path_write_changes_nothing() {
        let e = env();
        let original = value(ValueKind::Expand, r"C:\Tools", 1);
        let paths = FakeUserPath::with(Some(original.clone()));
        paths
            .fail_writes
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut record = InstallRecord::new();
        let report = apply_with(
            &plan(vec![path_change(Some(&original))]),
            &e.store,
            &mut record,
            &paths,
        );
        let Outcome::RolledBack { reason } = &report.agents[0].outcome else {
            panic!("{:?}", report.agents[0].outcome)
        };
        assert!(
            reason.contains("PATH") && !reason.contains("Tools"),
            "{reason}"
        );
        assert_eq!(paths.get(), Some(original), "the value is as it was");
        assert!(record.managed.is_empty());
        assert_saved(&e, &record);
    }
}
