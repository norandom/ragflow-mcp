//! Confirm: apply, check, store and report (task 7.2 of the spec
//! `.kiro/specs/agent-setup`; design.md §6, §8 "The functional check" and §9
//! "Progress"; criteria 2.7, 4.4, 5.9, 6.1, 6.2, 7.7 and 10.3). Ported from
//! mmhmem, `src/setup/ui/flow_apply.rs` of that project (Apache-2.0), without
//! the guidance of its worker model.
//!
//! [`Flow::confirm`] applies the reviewed plan unchanged ([`apply_with`]),
//! names the program and the settings file in the record, runs the check for
//! the agents that were chosen and planned (which rolls back an agent whose
//! check fails and keeps each `last_check`), ends the record, saves it and
//! builds the progress: one line per agent for what was changed, skipped or
//! restored, then the lines of the check, the line of the test of the model and
//! the steps left to the user.
//!
//! [`Flow::begin`] with Check again runs `Flow::run_check`: the same check, and
//! no file of an agent changes (criterion 7.7).

use super::EXIT_ERROR;
use super::EXIT_OK;
use super::flow::Flow;
use super::flow_install::{forget_settings, settings_path};
use super::flow_review::Planned;
use super::text;
use crate::setup::agents::Agent;
use crate::setup::plan::{ApplyReport, Outcome, Plan};
use crate::setup::plan_apply::apply_with;
use crate::setup::record::{CheckResult, InstallRecord, Scope};
use crate::setup::settings::permissions_note;
use crate::setup::verify::{Checker, VerifyReport};

/// The progress screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// What was changed, skipped or restored, then the lines of the check, then
    /// the result of the test of the model.
    pub lines: Vec<String>,
    /// The steps only the user can do (criterion 7.6), and how to put the
    /// folder of the program on `PATH` where the installer cannot.
    pub steps_left: Vec<String>,
    /// The exit code (criterion 5.9): 0 when every agent passed its check or
    /// has only steps left to the user, 1 otherwise.
    pub code: u8,
}

impl Progress {
    /// Every line, with the steps left to the user under [`text::DONE`] and
    /// [`text::STEPS_LEFT`].
    pub fn all_lines(&self) -> Vec<String> {
        let mut lines = self.lines.clone();
        if !self.steps_left.is_empty() {
            lines.push(String::new());
            lines.push(text::DONE.to_owned());
            lines.push(text::STEPS_LEFT.to_owned());
            lines.extend(self.steps_left.iter().cloned());
        }
        lines
    }
}

impl Flow {
    /// Applies the reviewed plan (the only call besides the check that writes),
    /// runs the check of every chosen agent, stores the record and fills
    /// [`Flow::progress`]. Without a plan it does nothing.
    pub fn confirm(&mut self) {
        let Some(planned) = self.planned.take() else {
            return;
        };
        if planned.removal {
            // A removal ends with the record deleted (task 8.2).
            self.confirm_removal(&planned);
            return;
        }
        let settings = settings_path(&self.deps);
        // Asked before the change is applied and shown after the write
        // (criterion 10.3).
        let narrowed = permissions_note(&settings);
        let mut record = self.loaded.record.clone().unwrap_or_default();
        let mut applied = apply_with(
            &planned.plan,
            &self.deps.store,
            &mut record,
            self.deps.paths.as_ref(),
        );
        // The check compares the entry of every agent with the program and
        // the settings file the record names (criterion 7.1).
        self.name_binary(&mut record);
        forget_settings(&mut record, &settings);
        let checked = self.checked_agents(&planned);
        let checker = Checker {
            env: &self.deps.env,
            store: &self.deps.store,
            probe: self.deps.probe.as_ref(),
        };
        let verify = checker.run(&checked, &mut applied, &mut record);
        self.finish_record(&mut record, &planned.plan);
        let mut progress = self.progress_after(&record, &applied, &verify, &planned);
        // How to put the folder on `PATH` is a step only once an agent has the
        // server: after a run that rolled everything back it would be noise.
        if record
            .agents
            .values()
            .any(|agent| !agent.managed.is_empty())
        {
            progress.steps_left.extend(self.path_next_step());
        }
        if let Some(note) = narrowed
            && permissions_note(&settings).is_none()
        {
            progress.lines.push(note.to_owned());
        }
        if let Err(error) = self.deps.store.save(&record) {
            progress.lines.push(self.shown(&error.to_string()));
            progress.code = EXIT_ERROR;
        }
        if planned
            .plan
            .changes
            .iter()
            .any(|change| change.before.is_some())
        {
            let dir = self.deps.store.backup_dir(&planned.plan.run);
            if dir.is_dir() {
                let dir = self.shown(&dir.display().to_string());
                progress.lines.insert(0, text::backups_in(&dir));
            }
        }
        // The home screen shows the state as it is now, not as it was before
        // the confirm.
        self.loaded.record = Some(record);
        self.refresh();
        self.progress = Some(progress);
    }

    /// "Check again" (criterion 7.7): the check of every agent the record
    /// holds that is still detected, and nothing else; no file of an agent
    /// changes, only the record receives the last check. Without a record
    /// there is nothing to check.
    pub(super) fn run_check(&mut self) {
        let Some(mut record) = self.loaded.record.clone() else {
            return;
        };
        // An agent that is no longer on this computer has nothing to reach.
        let registry: Vec<Box<dyn Agent>> = self
            .registry()
            .into_iter()
            .filter(|agent| self.detected(agent.id()))
            .collect();
        let checker = Checker {
            env: &self.deps.env,
            store: &self.deps.store,
            probe: self.deps.probe.as_ref(),
        };
        let verify = checker.run_check(&registry, &mut record);
        let ok = verify.code == EXIT_OK && verify.record_errors.is_empty();
        let progress = Progress {
            lines: self.check_lines(&verify),
            steps_left: steps_left(&record, &verify),
            code: u8::from(!ok),
        };
        self.loaded.record = Some(record);
        self.refresh();
        self.progress = Some(progress);
    }

    /// The agents the check runs for: those chosen whose planning did not fail.
    /// An agent skipped at planning changed nothing: it is not checked.
    fn checked_agents(&self, planned: &Planned) -> Vec<Box<dyn Agent>> {
        self.registry()
            .into_iter()
            .filter(|agent| {
                self.selection.contains(agent.id())
                    && !planned.problems.iter().any(|(id, _)| *id == agent.id())
            })
            .collect()
    }

    /// Ends the record of this install: every chosen agent is in it (the record
    /// holds no selection of its own, and "check again" and the next run need
    /// the choice); an agent that is no longer chosen and manages nothing
    /// leaves it; then the release, the program and the `PATH` entry are named.
    fn finish_record(&self, record: &mut InstallRecord, plan: &Plan) {
        for id in self.selection.agents() {
            record.agents.entry(id).or_default();
        }
        let selected = &self.selection;
        record
            .agents
            .retain(|id, agent| selected.contains(*id) || !agent.managed.is_empty());
        if record.agents.is_empty() {
            return;
        }
        record.release = Some(self.deps.version.clone());
        self.finish_install(record, plan);
    }

    /// The progress after a confirm: the lines of what became of every part of
    /// the plan, the lines of the check, the result of the test of the model,
    /// and the code.
    fn progress_after(
        &self,
        record: &InstallRecord,
        applied: &ApplyReport,
        verify: &VerifyReport,
        planned: &Planned,
    ) -> Progress {
        let mut lines = self.problem_lines(&planned.problems);
        let mut failed = !planned.problems.is_empty();
        for report in &applied.agents {
            let scope = report.scope;
            let checked = verify.agent(scope).is_some();
            let line =
                self.outcome_line(scope, &report.outcome, changed_count(&planned.plan, scope));
            failed |= !checked && report.outcome != Outcome::Applied;
            // The lines of the check say what became of a checked agent.
            lines.extend(line.filter(|_| !checked || report.outcome == Outcome::Applied));
        }
        lines.extend(self.check_lines(verify));
        if let Some(line) = self.model_test_line() {
            lines.push(line.to_owned());
        }
        let ok = !failed && verify.code == EXIT_OK && verify.record_errors.is_empty();
        Progress {
            lines,
            steps_left: steps_left(record, verify),
            code: u8::from(!ok),
        }
    }

    /// The lines of the check: [`text::CHECKING`], one line per agent, then a
    /// line per record that could not be saved.
    fn check_lines(&self, verify: &VerifyReport) -> Vec<String> {
        let mut lines = Vec::new();
        if !verify.agents.is_empty() {
            lines.push(String::new());
            lines.push(text::CHECKING.to_owned());
            lines.extend(verify.lines.iter().map(|line| self.shown(line)));
        }
        lines.extend(verify.record_errors.iter().map(|error| self.shown(error)));
        lines
    }

    /// What became of one part of the plan, in one line: nothing for a part
    /// that changed no byte.
    pub(super) fn outcome_line(
        &self,
        scope: Scope,
        outcome: &Outcome,
        changed: usize,
    ) -> Option<String> {
        let label = match scope {
            Scope::Agent(id) => id.label(),
            Scope::Install => text::THE_INSTALL,
        };
        match outcome {
            Outcome::Applied if changed == 0 => None,
            Outcome::Applied => Some(text::changes_made(label, changed)),
            Outcome::Skipped(skip) => Some(text::agent_skipped(label, &skip.to_string())),
            Outcome::RolledBack { reason } => Some(self.shown(reason)),
            Outcome::RollbackIncomplete { reason, problems } => {
                let problems: Vec<String> = problems.iter().map(|p| self.shown(p)).collect();
                Some(text::rollback_incomplete(&self.shown(reason), &problems))
            }
        }
    }
}

/// How many changes of `scope` change a byte: a file whose contents stay, which
/// only makes the installer track the entry, counts for nothing.
fn changed_count(plan: &Plan, scope: Scope) -> usize {
    plan.changes_for(scope)
        .filter(|change| change.before.as_deref() != change.after.as_deref())
        .count()
}

/// The steps only the user can do, of every agent whose check did not fail.
fn steps_left(record: &InstallRecord, verify: &VerifyReport) -> Vec<String> {
    let mut steps = Vec::new();
    for (id, agent) in &record.agents {
        let passing = verify.agent(Scope::Agent(*id)).is_some_and(|verdict| {
            verdict
                .report
                .as_ref()
                .is_some_and(|report| report.result != CheckResult::Fail)
        });
        if !passing {
            continue;
        }
        for step in &agent.pending_user_steps {
            let line = text::pending_step(*step).to_owned();
            if !steps.contains(&line) {
                steps.push(line);
            }
        }
    }
    steps
}
