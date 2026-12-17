//! The controller of the screens of `ragflow-claude-mcp setup`, shared by its
//! front ends: the full-screen menu (task 7.3), the numbered prompts and the
//! run without a terminal (task 7.4). Ported from mmhmem,
//! `src/setup/ui/flow.rs` of that project (Apache-2.0), without its features
//! and its adoption of an earlier install, and without its removal (task 8.2;
//! the update is task 8.1, `flow_update.rs`). Spec:
//! `.kiro/specs/agent-setup`, design.md §9 "The menu"; criteria 2.6, 2.8, 3.7,
//! 5.2 to 5.5, 6.4, 6.6 and 10.2.
//!
//! [`Flow::load`] writes nothing: it loads the record, resolves an interrupted
//! change in memory, compares the record with the files on disk, hashes the
//! program (criterion 3.7), reads the settings file and detects every agent.
//! The newest release is not looked up here: the front end asks for it off its
//! own thread and hands the answer to [`Flow::set_newest`], so an offline
//! machine never blocks the menu.
//!
//! The screens drive the flow in this order: [`Flow::home`] and
//! [`Flow::begin`]; the settings ([`Flow::settings`],
//! [`Flow::answer_settings`], [`Flow::test_model`], [`Flow::leave_settings`]);
//! the agents ([`Flow::agent_choices`], [`Flow::toggle_choice`],
//! [`Flow::leave_agents`]); [`Flow::review`] with [`Flow::diff`]; and
//! [`Flow::confirm`] and the action Update (`flow_update.rs`), the only
//! calls that write: a confirm applies the plan, runs the functional check,
//! stores the record and fills [`Flow::progress`].
//! Quitting before `confirm` changes nothing ([`super::EXIT_CANCELLED`],
//! criterion 5.5).
//!
//! The screen models are the modules next to this one: `flow_settings.rs` (the
//! questions and the test of the model), `flow_select.rs` (the agents),
//! `flow_review.rs` (the plan and the review), `flow_install.rs` (the settings
//! file, the program and `PATH`), `flow_apply.rs` (confirm, check, progress),
//! `flow_home.rs` (the home screen and its actions) and `flow_update.rs` (the
//! update of the program).
//!
//! Everything outside comes in through [`super::Deps`], so tests run on
//! temporary homes with the agent doubles, a fake `PATH`, a session that starts
//! no server and a scripted test of the model.

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "flow_install_tests.rs"]
mod install_tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::flow_install::{forget_settings, keep_installed_program, settings_path, user_path_dirs};
use super::flow_review::Planned;
use super::flow_settings::keep_current;
use super::text;
use crate::setup::agents::claude_desktop;
use crate::setup::agents::{Agent, AgentId, DISPLAY_ORDER, Detection, agent_of};
use crate::setup::model_check::ModelInput;
use crate::setup::plan::{Change, target_file};
use crate::setup::record::{
    Drift, DriftReport, InstallRecord, Probe, Recovery, ReleaseTag, Target, detect_drift,
    recovery_scan,
};
use crate::setup::release::{BinaryStatus, ReleaseSource, status_hash};
use crate::setup::settings::{self, Current};

pub use super::flow_apply::Progress;
pub use super::flow_home::{AgentRow, AgentState, HomeAction, HomeView};
pub use super::flow_remove::RemovalView;
pub use super::flow_review::{FileGroup, ReviewItem, ReviewView};
pub use super::flow_select::{Choice, Selection};
pub use super::flow_settings::{
    Field, ModelKind, ModelTester, Question, ServerModelTester, SettingsView,
};

/// Where the flow goes after a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// The settings screen: nothing is complete yet (a refusal is shown), or
    /// the action asks for the settings.
    Settings,
    /// The agents screen.
    Agents,
    /// The review screen: the plan is made.
    Review,
    /// The screen of the removal: the question about the settings file (task 8.2).
    Removal,
    /// The progress screen: the results are in [`Flow::progress`].
    Progress,
}

/// The newest published release, as far as the menu knows (criterion 3.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Newest {
    /// The lookup has not answered yet.
    Checking,
    /// The newest stable release.
    Known(ReleaseTag),
    /// The lookup did not answer (offline, rate limit); the menu goes on
    /// without it.
    Unknown,
}

/// What [`Flow::load`] found.
pub(super) struct Loaded {
    /// The record as stored, after its interrupted changes were resolved in
    /// memory.
    pub(super) record: Option<InstallRecord>,
    /// The notes of the home screen.
    pub(super) notes: Vec<String>,
    /// The note that the program the install command brought is not planned,
    /// when it is not newer than the recorded release (task 8.1).
    pub(super) brought: Option<String>,
    /// Every managed entry that differs from the disk (criterion 6.4).
    pub(super) drift: Vec<DriftReport>,
    /// Whether each agent is installed.
    pub(super) detections: BTreeMap<AgentId, Detection>,
    /// The profile folders of Claude Desktop that exist.
    pub(super) profiles: Vec<PathBuf>,
    /// The keys of the settings file as they are now, or why they could not be
    /// read.
    pub(super) settings: Result<Current, String>,
    /// Whether the recorded choices plan no change.
    pub(super) current: bool,
}

/// The controller of the screens (the module docs).
pub struct Flow {
    pub(super) deps: super::Deps,
    pub(super) loaded: Loaded,
    pub(super) newest: Newest,
    pub(super) selection: Selection,
    /// The Claude Desktop profile the user picked.
    pub(super) profile: Option<PathBuf>,
    /// The answers of the settings screen so far.
    pub(super) answers: BTreeMap<Field, String>,
    /// The change of the settings file, or `None` when nothing would be
    /// written.
    pub(super) settings_change: Option<Change>,
    /// The line of the test of the model, for the input in `tested`.
    pub(super) model_line: Option<String>,
    /// The input of the test whose line is kept ([`ModelInput`]). The outcome
    /// counts only while the settings still make that model: an answer, or a
    /// change of the file, that makes another one leaves the line, and the
    /// test is pending again.
    pub(super) tested: Option<ModelInput>,
    /// Why the settings screen refused the last answer.
    pub(super) problem: Option<String>,
    pub(super) planned: Option<Planned>,
    pub(super) progress: Option<Progress>,
    /// Whether a removal deletes the settings file too: the answer to the question of
    /// criterion 8.6 (task 8.2).
    pub(super) delete_settings: bool,
}

impl Flow {
    /// Reads the state for the home screen. Writes nothing. A program the
    /// install command brought that is not newer than the recorded release is
    /// not planned, and the notes say so.
    pub fn load(deps: super::Deps) -> Self {
        let mut deps = deps;
        let (record, notes) = match deps.store.load() {
            Ok(record) => (record, Vec::new()),
            Err(_) => (None, vec![text::RECORD_UNREADABLE.to_owned()]),
        };
        // The program the install command brought is planned only when it is
        // newer than the recorded release (task 8.1); its note stays through
        // [Flow::refresh].
        let brought = keep_installed_program(&mut deps, record.as_ref());
        let detections = registry(None)
            .into_iter()
            .map(|agent| (agent.id(), agent.detect(&deps.env)))
            .collect();
        let profiles = claude_desktop::profiles(&deps.env.dirs);
        let mut flow = Self {
            deps,
            loaded: Loaded {
                record,
                notes,
                brought,
                drift: Vec::new(),
                detections,
                profiles,
                settings: Ok(Current::default()),
                current: false,
            },
            newest: Newest::Checking,
            selection: Selection::default(),
            profile: None,
            answers: BTreeMap::new(),
            settings_change: None,
            model_line: None,
            tested: None,
            problem: None,
            planned: None,
            progress: None,
            delete_settings: false,
        };
        flow.refresh();
        flow
    }

    /// Computes what the home screen shows from the record in memory and the
    /// files as they are now: an interrupted change is resolved in memory
    /// (criterion 6.3), every managed entry is compared with the disk
    /// (criterion 6.4), the program is hashed again (criterion 3.7), the
    /// settings file is read, and the recorded choices are planned to know
    /// whether they are current. [`Flow::load`] calls it, and so does every
    /// change of the record, so that the home screen never shows a state that
    /// was true before a confirm. Writes nothing.
    pub(super) fn refresh(&mut self) {
        let dirs = user_path_dirs(&self.deps);
        let settings_file = settings_path(&self.deps);
        // The record is not read again: only its note of being unreadable
        // stays.
        let mut notes = std::mem::take(&mut self.loaded.notes);
        notes.retain(|note| note == text::RECORD_UNREADABLE);
        notes.extend(self.loaded.brought.clone());
        if let Some(record) = self.loaded.record.as_mut() {
            notes.extend(recover(record, self.deps.env.home(), &dirs));
            forget_settings(record, &settings_file);
        }
        // The program has a note of its own (criterion 3.7): it is not
        // reported twice.
        let drift: Vec<DriftReport> = drift_reports(self.loaded.record.as_ref(), &dirs)
            .into_iter()
            .filter(|report| !matches!(report.target, Target::Binary { .. }))
            .collect();
        notes.extend(drift_lines(&drift, self.deps.env.home()));
        if let Some(record) = &self.loaded.record {
            notes.extend(binary_note(record));
        }
        self.loaded.settings = read_settings(&settings_file);
        if let Err(problem) = &self.loaded.settings {
            notes.push(problem.clone());
        }
        self.loaded.drift = drift;
        self.loaded.notes = notes;
        self.settings_change = self.settings_change_for(&keep_current()).ok().flatten();
        self.loaded.current = self.is_current();
    }

    /// Hands over the answer of the newest-release lookup.
    pub fn set_newest(&mut self, newest: Newest) {
        self.newest = newest;
    }

    /// The newest release as far as known.
    pub fn newest(&self) -> &Newest {
        &self.newest
    }

    /// Where releases are looked up.
    pub fn release_source(&self) -> ReleaseSource {
        self.deps.releases.source.clone()
    }

    /// The install record as loaded (after in-memory recovery) or as stored by
    /// the last confirm or check.
    pub fn record(&self) -> Option<&InstallRecord> {
        self.loaded.record.as_ref()
    }

    /// The agents being chosen.
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The results of the last confirm or check.
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    /// The exit code (criterion 5.9): that of the results, or
    /// [`super::EXIT_CANCELLED`] when nothing was confirmed.
    pub fn exit_code(&self) -> u8 {
        self.progress
            .as_ref()
            .map_or(super::EXIT_CANCELLED, |progress| progress.code)
    }

    /// Every agent, with the Claude Desktop profile the user picked.
    pub(super) fn registry(&self) -> Vec<Box<dyn Agent>> {
        registry(self.profile.as_deref())
    }

    /// What the detection of `id` found.
    pub(super) fn detection(&self, id: AgentId) -> Option<&Detection> {
        self.loaded.detections.get(&id)
    }

    /// `text` with the home folder shown as `~`.
    pub(super) fn shown(&self, text: &str) -> String {
        tidy(self.deps.env.home(), text)
    }

    /// The keys of the settings file as they were read, or none when the file
    /// could not be read (its problem is a note of the home screen).
    pub(super) fn current(&self) -> Current {
        self.loaded.settings.clone().unwrap_or_default()
    }
}

/// Every agent, with the Claude Desktop profile the user picked.
fn registry(profile: Option<&Path>) -> Vec<Box<dyn Agent>> {
    DISPLAY_ORDER
        .iter()
        .map(|id| match id {
            AgentId::ClaudeDesktop => {
                let mut desktop = claude_desktop::ClaudeDesktop::new();
                if let Some(dir) = profile {
                    desktop = desktop.with_profile(dir);
                }
                Box::new(desktop) as Box<dyn Agent>
            }
            id => agent_of(*id),
        })
        .collect()
}

/// `text` with the home folder shown as `~`.
pub(super) fn tidy(home: &Path, text: &str) -> String {
    let home = home.display().to_string();
    if home.is_empty() {
        text.to_owned()
    } else {
        text.replace(&home, "~")
    }
}

/// The file a target lives in, for the user ([`text::PATH_SETTING`] for the
/// entry of `PATH`, which is in no file).
pub(super) fn shown_file(home: &Path, target: &Target) -> String {
    target_file(target).map_or_else(
        || text::PATH_SETTING.to_owned(),
        |file| tidy(home, &file.display().to_string()),
    )
}

/// The keys of the settings file, or why they could not be read.
fn read_settings(path: &Path) -> Result<Current, String> {
    settings::read(path).map_err(|problem| problem.to_string())
}

/// Resolves the `applying` entries of an interrupted run in memory: written
/// ones are finished, unwritten ones undone, the rest reported (criterion 6.3).
fn recover(record: &mut InstallRecord, home: &Path, dirs: &[PathBuf]) -> Vec<String> {
    let probe = Probe {
        user_path: Some(dirs),
    };
    let mut notes = Vec::new();
    let mut resolved = false;
    for report in recovery_scan(record, &probe) {
        let done = match report.recovery {
            Recovery::Applied => record.finish_change(report.scope, &report.target),
            Recovery::NotApplied => record.undo_change(report.scope, &report.target),
            Recovery::Diverged { .. } | Recovery::Unreadable { .. } => {
                notes.push(text::recovery_unclear(&shown_file(home, &report.target)));
                continue;
            }
        };
        resolved |= done.is_ok();
    }
    if resolved {
        notes.insert(0, text::RECOVERED.to_owned());
    }
    notes
}

/// Every managed entry that differs from the disk (criterion 6.4).
fn drift_reports(record: Option<&InstallRecord>, dirs: &[PathBuf]) -> Vec<DriftReport> {
    let probe = Probe {
        user_path: Some(dirs),
    };
    record.map_or_else(Vec::new, |record| detect_drift(record, &probe))
}

/// One line per managed entry changed, deleted or unreadable outside the
/// installer.
fn drift_lines(drift: &[DriftReport], home: &Path) -> Vec<String> {
    drift
        .iter()
        .filter_map(|report| {
            let file = shown_file(home, &report.target);
            match &report.drift {
                Drift::Unchanged => None,
                Drift::Changed { .. } => Some(text::drift_changed(&file)),
                Drift::Missing => Some(text::drift_missing(&file)),
                Drift::Unreadable { reason } => Some(text::drift_unreadable(&file, reason)),
            }
        })
        .collect()
}

/// Whether the installed program still matches the record (criterion 3.7).
fn binary_note(record: &InstallRecord) -> Option<String> {
    let binary = record.binary.as_ref()?;
    match status_hash(&binary.path, &binary.sha256).ok()? {
        BinaryStatus::Match => None,
        BinaryStatus::Mismatch { .. } => Some(text::BINARY_CHANGED.to_owned()),
        BinaryStatus::Missing => Some(text::BINARY_MISSING.to_owned()),
    }
}
