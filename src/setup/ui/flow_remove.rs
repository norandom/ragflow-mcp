//! The action Remove of the home screen (task 8.2 of the spec
//! `.kiro/specs/agent-setup`; design.md §12 "Removal"; criteria 8.5 to 8.8).
//! Ported from mmhmem, `src/setup/ui/flow_remove.rs` of that project (Apache-2.0), with
//! the question about the settings file in place of the option about saved memories.
//!
//! **The plan is made from the record only** (criterion 8.5), and the review lists every
//! change, in apply order:
//!
//! 1. per recorded agent, its own `plan_remove`: only the entries the record lists, taken
//!    out of shared files with the same editors that added them, so every other setting
//!    (also ones the user changed after the install) stays byte-identical, and a parent
//!    key the installer created goes only when nothing else is in it;
//! 2. the program's folder out of the user's `PATH`, only when this install added it, with
//!    every other byte of the value kept;
//! 3. the program at its permanent place (deleted as soon as the installer exits when the
//!    removal runs from it, see `plan_apply.rs`), then the folders the install created for
//!    it, only while they are empty;
//! 4. the settings file, only when the user answers yes to the question of criterion 8.6
//!    ([`Flow::answer_removal`]);
//! 5. the install record itself (not a planned change: deleted after everything above
//!    succeeded).
//!
//! **A program still in use** (criterion 8.7; Windows only, see `setup::running`): the
//! agents are cleaned up, but the program, its `PATH` entry, the settings file and the
//! record stay, and the results say which agent has the server running and what to do,
//! with the exit code 1. The deferred delete of `self-replace` only waits for this
//! installer and cannot report a failure, so it is not relied on for the server of
//! another program: Remove again, once that agent is closed, deletes the program.
//!
//! **An agent that cannot be cleaned up** (a file it uses no longer parses) is listed as
//! skipped and left as it is. The other agents are cleaned up, but the program, its `PATH`
//! entry, the settings file and the record stay, so the agent keeps working and the user
//! can fix the file and remove again.
//!
//! Backups of every changed file stay in the record folder's `backups/`; the results say
//! where. A cancel at the question or at the review changes nothing (criterion 8.8).

#[cfg(test)]
#[path = "flow_remove_tests.rs"]
mod tests;

use std::io;

use super::flow::{Flow, Next, shown_file};
use super::flow_apply::Progress;
use super::flow_review::{FileGroup, Planned, ReviewItem, ReviewView};
use super::{EXIT_ERROR, EXIT_OK, same_file, text};
use crate::setup::agents::AgentId;
use crate::setup::plan::{Action, ApplyReport, Change, Outcome, Plan};
use crate::setup::plan_apply::apply_with;
use crate::setup::record::{Drift, InstallRecord, Probe, Scope, Target, detect_drift};
use crate::setup::ui::text_remove as say;

/// The screen of the removal: what will be taken out and the question about the settings
/// file (criterion 8.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalView {
    /// What the removal takes out (criterion 8.5).
    pub intro: Vec<String>,
    /// The question about the settings file (criterion 8.6), word for word. `None` when
    /// there is no settings file: there is nothing to ask then.
    pub question: Option<&'static str>,
    /// Whether the settings file is deleted too.
    pub delete_settings: bool,
    /// The agent that still has the server running (criterion 8.7), when one does: the
    /// program, its `PATH` entry, the settings file and the record are kept then, and the
    /// removal ends with the exit code 1.
    pub in_use_by: Option<String>,
}

impl Flow {
    /// Plans the removal from the record (the module docs). Reads only. Goes to the
    /// question about the settings file when there is one, else to the review. Without a
    /// record there is nothing to remove: the progress says that nothing was changed.
    pub(super) fn plan_removal(&mut self) -> Next {
        let Some(record) = self.loaded.record.clone() else {
            self.progress = Some(Progress {
                lines: vec![text::NOTHING_CHANGED.to_owned()],
                steps_left: Vec::new(),
                code: EXIT_OK,
            });
            return Next::Progress;
        };
        let unreadable = self.unreadable_agents(&record);
        let mut plan = Plan::new((self.deps.now)());
        let mut problems = Vec::new();
        for agent in self.registry() {
            let id = agent.id();
            let Some(rec) = record.agents.get(&id) else {
                continue;
            };
            match unreadable.iter().find(|(a, _)| *a == id) {
                Some((_, line)) => problems.push((id, line.clone())),
                None => plan.changes.extend(agent.plan_remove(&self.deps.env, rec)),
            }
        }
        if problems.is_empty() {
            plan.changes.extend(self.path_removal(&record));
            plan.changes.extend(self.program_removal(&record));
        }
        self.delete_settings = false;
        self.planned = Some(Planned {
            plan,
            problems,
            removal: true,
        });
        if self.settings_removal().is_some() {
            Next::Removal
        } else {
            Next::Review
        }
    }

    /// The screen of the removal: what will be taken out and the question about the
    /// settings file.
    pub fn removal(&self) -> RemovalView {
        RemovalView {
            intro: vec![say::INTRO.to_owned()],
            question: self.settings_removal().map(|_| say::ASK_SETTINGS),
            delete_settings: self.delete_settings,
            in_use_by: self
                .planned
                .as_ref()
                .filter(|planned| planned.removal)
                .and_then(|planned| self.holders(&planned.plan)),
        }
    }

    /// The answer to the question about the settings file (criterion 8.6): `yes` deletes
    /// it with the removal, `no` (the answer of Enter) keeps it. A removal only; it
    /// changes nothing until the review is confirmed.
    pub fn answer_removal(&mut self, yes: bool) {
        if !self.planned.as_ref().is_some_and(|planned| planned.removal) {
            return;
        }
        let Some(change) = self.settings_removal() else {
            return;
        };
        self.delete_settings = yes;
        let Some(planned) = self.planned.as_mut() else {
            return;
        };
        planned
            .plan
            .changes
            .retain(|kept| !(kept.action == Action::Remove && kept.file == change.file));
        if yes {
            planned.plan.changes.push(change);
        }
    }

    /// Leaves the question about the settings file: the review of the removal follows.
    pub fn leave_removal(&mut self) -> Next {
        Next::Review
    }

    /// One line per recorded agent with a managed file that cannot be read or parsed (it
    /// is skipped and left as it is).
    fn unreadable_agents(&self, record: &InstallRecord) -> Vec<(AgentId, String)> {
        let dirs = super::flow_install::user_path_dirs(&self.deps);
        let probe = Probe {
            user_path: Some(&dirs),
        };
        let mut found: Vec<(AgentId, String)> = Vec::new();
        for report in detect_drift(record, &probe) {
            let Drift::Unreadable { reason } = &report.drift else {
                continue;
            };
            let Scope::Agent(id) = &report.scope else {
                continue;
            };
            if found.iter().all(|(agent, _)| agent != id) {
                let file = shown_file(self.deps.env.home(), &report.target);
                found.push((*id, say::file_unreadable(&file, &self.shown(reason))));
            }
        }
        found
    }

    /// The program's folder out of the user's `PATH`, when this install put it there and
    /// it is still there. Every other byte of the value is kept; a value the installer
    /// created goes again when nothing else is left in it.
    fn path_removal(&self, record: &InstallRecord) -> Option<Change> {
        let entry = record.path_entry.as_ref().filter(|entry| entry.added)?;
        let paths = self.deps.paths.as_ref();
        if !paths.supported() {
            return None;
        }
        let current = paths.read().ok()??;
        if !current.contains(&entry.value) {
            return None;
        }
        let after = current.without_folder(&entry.value, entry.trailing_separator);
        // A value the installer created goes again when nothing else is in it.
        let after = (!(entry.created_value && after.is_blank())).then(|| after.encode());
        let shown = self.shown(&entry.value.display().to_string());
        Some(Change {
            scope: Scope::Install,
            target: Target::PathEntry {
                value: entry.value.clone(),
            },
            file: entry.value.clone(),
            action: Action::Remove,
            before: Some(current.encode()),
            after,
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: say::change_path(&shown),
        })
    }

    /// The program at its permanent place, when it is there. Its line says so when the
    /// removal runs from the program itself: the file is deleted once the installer has
    /// exited.
    fn program_removal(&self, record: &InstallRecord) -> Option<Change> {
        let path = record
            .binary
            .as_ref()
            .map_or_else(|| self.deps.binary.clone(), |binary| binary.path.clone());
        let before = std::fs::read(&path).ok()?;
        let running = std::env::current_exe()
            .ok()
            .is_some_and(|exe| same_file(&exe, &path));
        let summary = if running {
            say::CHANGE_PROGRAM_RUNNING
        } else {
            say::CHANGE_PROGRAM
        };
        let folders = self.recorded_folders(&path);
        Some(Change {
            scope: Scope::Install,
            target: Target::Binary { path: path.clone() },
            file: path,
            action: Action::Remove,
            before: Some(before),
            after: None,
            owner_only: false,
            hide_diff: false,
            // Empty folders the install created are deleted after it.
            missing_parents: Some(folders),
            summary: summary.to_owned(),
        })
    }

    /// The change that deletes the settings file (criterion 8.6), or `None` when there is
    /// none. Its contents are never shown: the change is for the owner only and hides
    /// its difference (criterion 10.2).
    fn settings_removal(&self) -> Option<Change> {
        let file = super::flow_install::settings_path(&self.deps);
        let before = std::fs::read(&file).ok()?;
        Some(Change {
            scope: Scope::Install,
            target: Target::File { file: file.clone() },
            file,
            action: Action::Remove,
            before: Some(before),
            after: None,
            owner_only: true,
            hide_diff: true,
            missing_parents: None,
            summary: say::CHANGE_SETTINGS.to_owned(),
        })
    }

    /// The agents that still run the program the plan deletes, in other processes
    /// (criterion 8.7). `None` when the plan deletes no program or none does.
    fn holders(&self, plan: &Plan) -> Option<String> {
        let program = plan.changes.iter().find(|change| {
            matches!(change.target, Target::Binary { .. }) && change.after.is_none()
        })?;
        let names: Vec<String> = (self.deps.in_use)(&program.file)
            .iter()
            .map(|name| say::agent_of(name))
            .collect();
        (!names.is_empty()).then(|| names.join(" and "))
    }

    /// The review of a removal: every change, then the record, with whether the settings
    /// file goes too.
    pub(super) fn removal_review(&self, planned: &Planned) -> ReviewView {
        let mut groups = self.groups(&planned.plan);
        let next = planned.plan.changes.len();
        if planned.problems.is_empty() {
            let record = self.deps.store.record_path();
            groups.push(extra_group(
                self.shown(&record.display().to_string()),
                next,
                say::RECORD_FILE,
            ));
        }
        let mut notes = vec![text::REVIEW_BACKUP.to_owned()];
        if planned.problems.is_empty() {
            if self.delete_settings {
                notes.push(say::DELETE_SETTINGS.to_owned());
            } else if self.settings_removal().is_some() {
                notes.push(say::KEEP_SETTINGS.to_owned());
            }
        }
        ReviewView {
            intro: vec![say::INTRO.to_owned()],
            groups,
            problems: self.problem_lines(&planned.problems),
            notes,
        }
    }

    /// Applies a confirmed removal: the agents first; the program, `PATH`, the settings
    /// file and the record only when every agent was cleaned up and no other process
    /// runs the program.
    pub(super) fn confirm_removal(&mut self, planned: &Planned) {
        let mut record = self.loaded.record.clone().unwrap_or_default();
        let (agents, install) = split(&planned.plan);
        let applied = apply_with(
            &agents,
            &self.deps.store,
            &mut record,
            self.deps.paths.as_ref(),
        );
        let mut lines = self.problem_lines(&planned.problems);
        lines.extend(self.report_lines(&applied));
        let code = if !planned.problems.is_empty() || !all_applied(&applied) {
            self.keep_install(&mut record, &applied, &mut lines, say::KEPT_FOR_SKIPPED)
        } else if let Some(agent) = self.holders(&planned.plan) {
            let why = say::kept_in_use(&agent);
            self.keep_install(&mut record, &applied, &mut lines, &why)
        } else {
            let done = apply_with(
                &install,
                &self.deps.store,
                &mut record,
                self.deps.paths.as_ref(),
            );
            lines.extend(self.report_lines(&done));
            if all_applied(&done) {
                self.finish_removal(&planned.plan, &mut lines)
            } else {
                EXIT_ERROR
            }
        };
        self.loaded.record = self.deps.store.load().ok().flatten();
        // The home screen shows the state as it is now, not as it was before.
        self.refresh();
        self.progress = Some(Progress {
            lines,
            steps_left: Vec::new(),
            code,
        });
    }

    /// After a removal that could not finish: the cleaned-up agents leave the record,
    /// the program, `PATH`, the settings file and the record stay; `why` says so. Exit
    /// code 1.
    fn keep_install(
        &self,
        record: &mut InstallRecord,
        applied: &ApplyReport,
        lines: &mut Vec<String>,
        why: &str,
    ) -> u8 {
        drop_cleaned_agents(record, applied);
        if let Err(error) = self.deps.store.save(record) {
            lines.push(self.shown(&error.to_string()));
        }
        lines.push(why.to_owned());
        EXIT_ERROR
    }

    fn report_lines(&self, applied: &ApplyReport) -> Vec<String> {
        applied
            .agents
            .iter()
            .filter_map(|report| {
                self.outcome_line(report.scope, &report.outcome, report.files().len())
            })
            .collect()
    }

    /// Deletes the record once everything else was taken out; the result lines, with the
    /// exit code.
    fn finish_removal(&mut self, plan: &Plan, lines: &mut Vec<String>) -> u8 {
        if let Err(reason) = gone(std::fs::remove_file(self.deps.store.record_path())) {
            lines.push(say::record_failed(&reason));
            return EXIT_ERROR;
        }
        lines.push(say::RECORD_DELETED.to_owned());
        let backups = self.deps.store.backup_dir(&plan.run);
        if backups.is_dir() {
            lines.push(say::backups_kept(
                &self.shown(&backups.display().to_string()),
            ));
        }
        if plan
            .changes
            .iter()
            .any(|change| change.summary == say::CHANGE_PROGRAM_RUNNING)
        {
            lines.push(say::PROGRAM_LATER.to_owned());
        }
        lines.push(String::new());
        lines.push(say::REMOVED.to_owned());
        EXIT_OK
    }
}

/// A review group for a step that is not a planned change (no details).
fn extra_group(file: String, index: usize, summary: &str) -> FileGroup {
    FileGroup {
        file,
        items: vec![ReviewItem {
            index,
            mark: "-",
            summary: summary.to_owned(),
            hidden: false,
            drifted: false,
        }],
    }
}

/// The agents' changes and the install-wide changes, as two plans of the same run (one
/// backup folder).
fn split(plan: &Plan) -> (Plan, Plan) {
    let (install, agents): (Vec<Change>, Vec<Change>) = plan
        .changes
        .iter()
        .cloned()
        .partition(|change| change.scope == Scope::Install);
    let of = |changes| Plan {
        run: plan.run.clone(),
        changes,
    };
    (of(agents), of(install))
}

fn all_applied(report: &ApplyReport) -> bool {
    report
        .agents
        .iter()
        .all(|agent| agent.outcome == Outcome::Applied)
}

/// After a removal that could not finish: agents whose removal was applied leave the
/// record, the skipped ones stay.
fn drop_cleaned_agents(record: &mut InstallRecord, applied: &ApplyReport) {
    for report in &applied.agents {
        if let (Scope::Agent(id), Outcome::Applied) = (&report.scope, &report.outcome) {
            record.agents.remove(id);
        }
    }
}

/// `Ok` when the delete worked or there was nothing to delete.
fn gone(result: io::Result<()>) -> Result<(), String> {
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.kind().to_string()),
        _ => Ok(()),
    }
}
