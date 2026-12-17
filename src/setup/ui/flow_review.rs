//! The plan and the review screen (task 7.2 of the spec
//! `.kiro/specs/agent-setup`; design.md §6, §9 "Review"; criteria 4.2, 4.6,
//! 5.4, 6.4 and 10.2). Ported from mmhmem, `src/setup/ui/flow_review.rs` of
//! that project (Apache-2.0), without the adoption of an earlier install and
//! without the removal.
//!
//! Every agent that is chosen or recorded, and still detected, is planned with
//! its own `plan()`; an agent that cannot be planned is listed with its
//! problem and the others go on (criterion 4.2). The review lists every change
//! grouped by file with its one line (criterion 5.4). The difference of a
//! change shows the entry `ragflow` alone, before and after, so the other
//! servers of the file and their secrets never reach the screen (criterion
//! 10.2). The settings file, which holds the keys of the user, is the one line
//! without a difference (criterion 5.4): [`ReviewItem::hidden`] says so, and
//! [`Flow::diff`] gives [`text::HIDDEN_DIFF`] for it.
//!
//! An entry that was changed outside the installer is named above the changes
//! and marked on its item (criterion 6.4): [`ReviewItem::drifted`].

use std::path::PathBuf;

use super::flow::{Flow, shown_file};
use super::flow_install::settings_path;
use super::flow_select::Selection;
use super::text;
use crate::setup::agents::AgentId;
use crate::setup::plan::{Action, Change, Plan, target_file};
use crate::setup::record::Target;

/// A plan and the agents that could not be planned.
pub(super) struct Planned {
    /// Everything this run will change.
    pub(super) plan: Plan,
    /// One agent and why it could not be planned.
    pub(super) problems: Vec<(AgentId, String)>,
    /// A removal (task 8.2): the plan comes from the record only, and `confirm`
    /// ends with the record deleted.
    pub(super) removal: bool,
}

impl Planned {
    /// Whether nothing will change and no agent is skipped.
    pub(super) fn is_empty(&self) -> bool {
        self.plan.changes.is_empty() && self.problems.is_empty()
    }
}

/// One change on the review screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewItem {
    /// The change's position in the plan (for [`Flow::diff`]).
    pub index: usize,
    /// `+` add, `~` change, `-` remove.
    pub mark: &'static str,
    /// The plain-language line.
    pub summary: String,
    /// The difference of this change is never shown: the settings file holds
    /// the keys of the user (criterion 5.4), and so does any file an agent
    /// marks as hidden (criterion 10.2).
    pub hidden: bool,
    /// The file of this change was changed, deleted or made unreadable
    /// outside the installer since the last install (criterion 6.4): a front
    /// end marks the line, and offers its difference when `hidden` is false.
    pub drifted: bool,
}

/// The changes to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGroup {
    /// The file, with the home folder shown as `~`; for the entry of `PATH`,
    /// which is in no file, [`text::PATH_SETTING`].
    pub file: String,
    /// Its changes, in plan order.
    pub items: Vec<ReviewItem>,
}

/// Everything the review screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewView {
    /// Lines above the changes: the result of the test of the model, and one
    /// line per entry of the plan that was changed outside the installer.
    pub intro: Vec<String>,
    /// The changes, grouped by file in the order the files first appear.
    pub groups: Vec<FileGroup>,
    /// One line per agent that will be skipped.
    pub problems: Vec<String>,
    /// Lines below the changes (the backups).
    pub notes: Vec<String>,
}

impl ReviewView {
    /// Nothing will change.
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Every item, in screen order.
    pub fn items(&self) -> Vec<&ReviewItem> {
        self.groups.iter().flat_map(|group| &group.items).collect()
    }
}

impl Flow {
    /// Plans the current choices. Reads only.
    pub fn make_plan(&mut self) {
        let selection = self.selection.clone();
        self.planned = Some(self.plan_for(&selection));
    }

    /// The review screen of the last [`Flow::make_plan`], or an empty one. The review of
    /// a removal (task 8.2) lists the record that goes last.
    pub fn review(&self) -> ReviewView {
        self.planned
            .as_ref()
            .map_or_else(ReviewView::empty, |planned| {
                if planned.removal {
                    self.removal_review(planned)
                } else {
                    self.review_of(planned)
                }
            })
    }

    /// The difference of the change at `index` of the plan, with the home
    /// folder shown as `~` (`""` when there is none). An entry shows alone,
    /// before and after; a change with [`ReviewItem::hidden`] gives
    /// [`text::HIDDEN_DIFF`], never a key (criterion 10.2).
    pub fn diff(&self, index: usize) -> String {
        self.change(index)
            .map(|change| self.shown(&change.diff()))
            .unwrap_or_default()
    }

    /// The file of the change at `index`, for the title of its difference
    /// (`""` when there is none).
    pub fn diff_file(&self, index: usize) -> String {
        self.change(index)
            .map(|change| self.shown(&change.file.display().to_string()))
            .unwrap_or_default()
    }

    /// Whether the recorded choices plan no change: the home screen then says
    /// so and offers no install.
    pub(super) fn is_current(&self) -> bool {
        let selection = self.recorded_selection();
        self.is_installed() && self.plan_for(&selection).is_empty()
    }

    fn change(&self, index: usize) -> Option<&Change> {
        self.planned
            .as_ref()
            .and_then(|planned| planned.plan.changes.get(index))
    }

    fn review_of(&self, planned: &Planned) -> ReviewView {
        let home = self.deps.env.home();
        let mut intro: Vec<String> = self
            .model_test_line()
            .map(str::to_owned)
            .into_iter()
            .collect();
        intro.extend(
            self.loaded
                .drift
                .iter()
                .filter(|report| {
                    planned
                        .plan
                        .changes
                        .iter()
                        .any(|change| is_of(change, &report.target))
                })
                .map(|report| text::drift_review(&shown_file(home, &report.target))),
        );
        let notes = if planned.plan.changes.is_empty() {
            vec![text::REVIEW_NOTHING.to_owned()]
        } else {
            vec![text::REVIEW_BACKUP.to_owned()]
        };
        ReviewView {
            intro,
            groups: self.groups(&planned.plan),
            problems: self.problem_lines(&planned.problems),
            notes,
        }
    }

    /// Plans `want` for every agent that is chosen or recorded, after the
    /// install-wide changes (design.md §6). The plan is stamped with the time
    /// of the run, which names its backup folder. An agent that is no longer
    /// detected is not planned, whatever the record says: its entry would go
    /// into the settings of a program the user no longer has, and its
    /// planning would fail the run. Its record stays until it is removed.
    pub(super) fn plan_for(&self, want: &Selection) -> Planned {
        let settings = settings_path(&self.deps);
        let record = self.loaded.record.as_ref();
        let mut plan = Plan::new((self.deps.now)());
        let mut problems = Vec::new();
        let installed = record.is_some_and(|record| {
            record
                .agents
                .values()
                .any(|agent| !agent.managed.is_empty())
        });
        if !want.is_empty() || installed {
            plan.changes.extend(self.install_changes());
        }
        for agent in self.registry() {
            let id = agent.id();
            if !self.detected(id) {
                continue;
            }
            let rec = record.and_then(|record| record.agents.get(&id));
            if !want.contains(id) && rec.is_none() {
                continue;
            }
            match agent.plan(&self.deps.env, &self.deps.binary, &settings, rec) {
                Ok(changes) => plan.changes.extend(changes),
                Err(problem) => problems.push((id, problem.to_string())),
            }
        }
        Planned {
            plan,
            problems,
            removal: false,
        }
    }

    /// One line per agent that could not be planned.
    pub(super) fn problem_lines(&self, problems: &[(AgentId, String)]) -> Vec<String> {
        problems
            .iter()
            .map(|(id, problem)| text::agent_skipped(id.label(), &self.shown(problem)))
            .collect()
    }

    /// The changes grouped by file, in the order the files first appear. The
    /// settings file is one line without its contents
    /// ([`text::review_hidden`]).
    pub(super) fn groups(&self, plan: &Plan) -> Vec<FileGroup> {
        let settings = settings_path(&self.deps);
        let mut files: Vec<PathBuf> = Vec::new();
        let mut groups: Vec<FileGroup> = Vec::new();
        for (index, change) in plan.changes.iter().enumerate() {
            let at = files.iter().position(|file| file == &change.file);
            let group = match at {
                Some(at) => at,
                None => {
                    files.push(change.file.clone());
                    groups.push(FileGroup {
                        file: shown_file(self.deps.env.home(), &change.target),
                        items: Vec::new(),
                    });
                    groups.len() - 1
                }
            };
            let owner_only = change.owner_only;
            // A removal names the settings file it deletes (task 8.2); an install
            // shows the file as one line without its contents.
            let summary =
                if owner_only && change.file == settings && change.action != Action::Remove {
                    text::review_hidden(&self.shown(&change.file.display().to_string()))
                } else {
                    self.shown(&change.summary)
                };
            let drifted = self
                .loaded
                .drift
                .iter()
                .any(|report| is_of(change, &report.target));
            groups[group].items.push(ReviewItem {
                index,
                mark: text::mark(change.action),
                summary,
                hidden: owner_only || change.hide_diff,
                drifted,
            });
        }
        groups
    }
}

/// Whether `change` touches the entry of a drift report: the same file.
fn is_of(change: &Change, target: &Target) -> bool {
    Some(change.file.as_path()) == target_file(target)
}

impl ReviewView {
    fn empty() -> Self {
        Self {
            intro: Vec::new(),
            groups: Vec::new(),
            problems: Vec::new(),
            notes: Vec::new(),
        }
    }
}
