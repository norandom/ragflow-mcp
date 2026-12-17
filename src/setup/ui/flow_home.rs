//! The home screen model and its actions (task 7.2 of the spec
//! `.kiro/specs/agent-setup`; design.md §9 "Home"; criteria 3.7, 5.2, 6.4 and
//! 6.6). Ported from mmhmem, `src/setup/ui/flow_home.rs` of that project
//! (Apache-2.0), without its features. The action Update is task 8.1
//! (`flow_update.rs`); the action Remove comes with task 8.2.
//!
//! The screen shows the installed and the newest version, the RAGFlow address,
//! the model, one row per agent with its state and its last check, the notes of
//! [`Flow::load`] and only the actions that apply: Install on a first install
//! or when the recorded choices are not current, Change and Check again once
//! something is installed, Update once a newer release is known.

use super::flow::{Flow, Newest, Next};
use super::flow_install::settings_path;
use super::flow_settings::{keep_current, non_empty};
use super::text;
use crate::setup::agents::{AgentId, DISPLAY_ORDER, Detection};
use crate::setup::record::{AgentRecord, CheckResult, ReleaseTag};
use crate::setup::settings::Current;

/// One action on the home screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeAction {
    /// Install: a first install, or bringing the recorded choices up to date.
    Install,
    /// Update the program to the newer release (criterion 8.2), then check the agents
    /// again.
    Update(ReleaseTag),
    /// Change the settings and the agents.
    Change,
    /// Run the functional check again (criterion 7.7).
    Check,
    /// Take out what the record says was added (task 8.2; criteria 8.5 to 8.8).
    Remove,
}

impl HomeAction {
    /// The menu line.
    pub fn label(&self) -> String {
        match self {
            Self::Install => text::ACTION_INSTALL.to_owned(),
            Self::Update(tag) => text::update_to(tag.as_str()),
            Self::Change => text::ACTION_CHANGE.to_owned(),
            Self::Check => text::ACTION_CHECK.to_owned(),
            Self::Remove => text::ACTION_REMOVE.to_owned(),
        }
    }
}

/// Whether an agent has the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentState {
    /// The record lists managed entries for it.
    SetUp,
    /// Found on this computer, not set up.
    NotSetUp,
    /// Not found, with the plain reason.
    NotFound(String),
}

/// One agent row of the home screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    /// The agent.
    pub agent: AgentId,
    /// Set up, not set up or not found.
    pub state: AgentState,
    /// The last check, e.g. `OK (2026-12-17 10:00)`, `failed (...)`, `set up,
    /// restart Claude Desktop (...)`, or `not checked yet` (criterion 5.2).
    pub last_check: String,
}

impl AgentRow {
    /// The state as the row shows it: `set up`, `not set up` or `not found`.
    /// The reason is in [`AgentState::NotFound`], and the agents screen shows
    /// it next to the agent.
    pub fn state_text(&self) -> String {
        match &self.state {
            AgentState::SetUp => text::STATE_SET_UP.to_owned(),
            AgentState::NotSetUp => text::STATE_NOT_SET_UP.to_owned(),
            AgentState::NotFound(_) => text::STATE_NOT_FOUND.to_owned(),
        }
    }

    /// Why the agent was not found, when it was not.
    pub fn reason(&self) -> Option<&str> {
        match &self.state {
            AgentState::NotFound(reason) => Some(reason),
            _ => None,
        }
    }
}

/// Everything the home screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeView {
    /// `ragflow-claude-mcp <version> is set up` once installed, else `... is
    /// not set up yet`.
    pub title: String,
    /// `Installed: v0.4.0`, or `Installed: nothing yet`.
    pub installed: String,
    /// `Newest release: checking...`, `...: v0.4.1` or `...: unknown
    /// (offline?)` (criterion 3.7).
    pub newest: String,
    /// The row of the RAGFlow address: `RAGFlow address: <address>`, or `not
    /// set yet`.
    pub ragflow: String,
    /// The row of the model: `Model: <name> (<kind>)`, or `not set yet`.
    pub model: String,
    /// One row per agent, in display order.
    pub rows: Vec<AgentRow>,
    /// The notes of [`Flow::load`]: the record, a recovery, drift, the program,
    /// the settings file; then whether the recorded choices are current.
    pub notes: Vec<String>,
    /// Only the actions that apply.
    pub actions: Vec<HomeAction>,
}

impl Flow {
    /// The home screen.
    pub fn home(&self) -> HomeView {
        let record = self.loaded.record.as_ref();
        let mut notes = self.loaded.notes.clone();
        let installed = self.is_installed();
        if self.loaded.current {
            // "Everything is current" would contradict the action Update under it.
            notes.push(if self.newer_release().is_some() {
                text::HOME_UPDATE_AVAILABLE.to_owned()
            } else {
                text::REVIEW_NOTHING.to_owned()
            });
        }
        if !installed && !self.any_detected() {
            notes.push(text::NO_AGENT.to_owned());
        }
        let current = self.current();
        let version = self.installed_release();
        HomeView {
            title: text::title(version.as_str(), installed),
            installed: text::installed(
                record
                    .and_then(|record| record.release.as_ref())
                    .map(ReleaseTag::as_str),
            ),
            newest: match &self.newest {
                Newest::Checking => text::NEWEST_CHECKING.to_owned(),
                Newest::Known(tag) => text::newest(tag.as_str()),
                Newest::Unknown => text::NEWEST_UNKNOWN.to_owned(),
            },
            ragflow: text::row(
                text::ROW_RAGFLOW,
                non_empty(current.ragflow_base_url.as_deref()).unwrap_or(text::NOT_SET_YET),
            ),
            model: text::row(text::ROW_MODEL, &model_shown(&current)),
            rows: DISPLAY_ORDER.iter().map(|id| self.row(*id)).collect(),
            notes,
            actions: self.actions(),
        }
    }

    /// Starts `action`; only [`Flow::confirm`] and the check write. Install on
    /// a first install goes to the settings (criterion 5.4); Install on an
    /// installed system brings the recorded choices up to date and goes
    /// straight to the review, unless the settings file is gone: it is asked
    /// for again, because without it the server does not start. Change goes
    /// to the settings with the recorded selection; Check runs the check and
    /// goes to the progress. Update replaces the program, checks the agents
    /// again and goes to the progress (task 8.1).
    ///
    /// Before every review the model is tested (criterion 2.7). A front end
    /// that must not block does this before it calls `begin` for the Install
    /// that goes straight to the review: while the home screen is shown, or
    /// when the action is chosen, it takes the input with
    /// [`Flow::model_test_input`], runs the tester on a thread of its own and
    /// hands the outcome back with [`Flow::set_model_test_outcome`]; `begin`
    /// then uses that outcome and returns at once. When no outcome of a test
    /// of that model is at hand, `begin` runs the test itself, which blocks
    /// for up to 30 seconds. The other actions lead to the settings screen,
    /// where [`Flow::leave_settings`] does the same.
    pub fn begin(&mut self, action: &HomeAction) -> Next {
        self.planned = None;
        self.progress = None;
        self.problem = None;
        self.answers.clear();
        // The files may have changed since the screen was drawn.
        self.refresh();
        match action {
            HomeAction::Update(tag) => self.update_from_home(tag),
            HomeAction::Remove => self.plan_removal(),
            HomeAction::Check => {
                self.run_check();
                Next::Progress
            }
            HomeAction::Change => {
                self.selection = self.recorded_selection();
                Next::Settings
            }
            HomeAction::Install if self.is_installed() => {
                self.selection = self.recorded_selection();
                if !settings_path(&self.deps).is_file() {
                    return Next::Settings;
                }
                // The settings are not asked again: only a file that needs its
                // rights narrowed is written again.
                match self.settings_change_for(&keep_current()) {
                    Ok(change) => {
                        self.settings_change = change;
                        self.make_plan();
                        // A front end that ran the test off its thread handed
                        // the outcome over, and it is used; else the test
                        // runs here.
                        if self.model_test_pending() {
                            self.test_model();
                        }
                        Next::Review
                    }
                    // The settings screen names the file that cannot be read.
                    Err(_) => Next::Settings,
                }
            }
            HomeAction::Install => {
                self.selection = if self.is_installed() {
                    self.recorded_selection()
                } else {
                    self.default_selection()
                };
                self.profile = self.loaded.profiles.first().cloned();
                Next::Settings
            }
        }
    }

    /// Whether the record lists a managed entry for an agent.
    pub fn is_installed(&self) -> bool {
        self.loaded
            .record
            .as_ref()
            .is_some_and(|record| record.agents.values().any(installed))
    }

    /// The recorded release, else this program's.
    pub fn installed_release(&self) -> ReleaseTag {
        self.loaded
            .record
            .as_ref()
            .and_then(|record| record.release.clone())
            .unwrap_or_else(|| self.deps.version.clone())
    }

    fn any_detected(&self) -> bool {
        self.loaded.detections.values().any(Detection::is_found)
    }

    /// Only the actions that apply (criterion 5.2): Update when the newest release
    /// is newer than the installed one, something is installed, and this program
    /// has a key and a release to update from; Install when nothing is installed
    /// and an agent was found, or when the recorded choices are not current;
    /// Change and Check again when something is installed; Remove when a record
    /// exists, whatever it holds (task 8.2).
    fn actions(&self) -> Vec<HomeAction> {
        let installed = self.is_installed();
        let install = if installed {
            !self.loaded.current
        } else {
            self.any_detected()
        };
        let mut actions = Vec::new();
        let updatable = installed && self.update_refusal().is_none();
        if let Some(tag) = self.newer_release().filter(|_| updatable) {
            actions.push(HomeAction::Update(tag));
        }
        if install {
            actions.push(HomeAction::Install);
        }
        if installed {
            actions.extend([HomeAction::Change, HomeAction::Check]);
        }
        if self.loaded.record.is_some() {
            actions.push(HomeAction::Remove);
        }
        actions
    }

    fn row(&self, id: AgentId) -> AgentRow {
        let rec = self
            .loaded
            .record
            .as_ref()
            .and_then(|record| record.agents.get(&id));
        let state = match (self.detection(id), rec.filter(|rec| installed(rec))) {
            // An agent that is no longer on this computer is not found,
            // whatever the record says.
            (Some(Detection::NotFound { reason }), _) => AgentState::NotFound(self.shown(reason)),
            (_, Some(_)) => AgentState::SetUp,
            _ => AgentState::NotSetUp,
        };
        // The last check is shown even for an agent that manages nothing now: a
        // check that failed says so on this screen.
        AgentRow {
            agent: id,
            state,
            last_check: rec.map_or_else(|| text::CHECK_NEVER.to_owned(), last_check),
        }
    }
}

fn installed(rec: &AgentRecord) -> bool {
    !rec.managed.is_empty()
}

/// The model as the home screen shows it: its name and its kind, or `not set
/// yet`.
fn model_shown(current: &Current) -> String {
    let kind = current
        .provider
        .as_deref()
        .filter(|provider| !provider.is_empty())
        .unwrap_or(text::KIND_OPENAI);
    match non_empty(current.model.as_deref()) {
        Some(name) => text::model_value(name, kind),
        None => text::NOT_SET_YET.to_owned(),
    }
}

/// `OK (2026-12-17 10:00)`, `failed (...)`, or `set up, <step> (...)` for the
/// last check of an agent.
fn last_check(rec: &AgentRecord) -> String {
    let Some(check) = &rec.last_check else {
        return text::CHECK_NEVER.to_owned();
    };
    let result = match check.result {
        CheckResult::Pass => text::CHECK_OK.to_owned(),
        CheckResult::Fail => text::CHECK_FAILED.to_owned(),
        CheckResult::UserStepsPending => rec.pending_user_steps.first().map_or_else(
            || text::CHECK_OK.to_owned(),
            |step| text::set_up_with(text::pending_step(*step)),
        ),
    };
    text::checked_at(&result, &clock(check.at.as_str()))
}

/// `2026-12-17 10:00` from the timestamp of the record
/// (`2026-12-17T10:00:00Z`).
fn clock(at: &str) -> String {
    let day = at.get(..10).unwrap_or(at);
    let time = at.get(11..16).unwrap_or_default();
    format!("{day} {time}")
}
