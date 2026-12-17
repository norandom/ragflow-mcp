//! The agents screen (task 7.2 of the spec `.kiro/specs/agent-setup`;
//! design.md §9 "Agents"; criterion 5.3). Ported from mmhmem,
//! `src/setup/ui/flow_select.rs` of that project (Apache-2.0), without its
//! features: an agent is chosen or not.
//!
//! One checkbox per agent, in the order of the display. Every detected agent
//! is ticked by default on a first install, and every agent of the record
//! that is still detected on a change. An agent that was not detected is
//! listed with the reason and cannot be chosen, whether or not the record
//! still lists it. When Claude Desktop has several profiles and is ticked,
//! one line per profile lets the user pick one.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::flow::{Flow, Next};
use super::text;
use crate::setup::agents::{AgentId, DISPLAY_ORDER, Detection};

/// The agents chosen for this install. The record holds no selection of its own
/// (design.md §6): the flow puts an agent in the record when it is chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection(BTreeSet<AgentId>);

impl Selection {
    /// Whether `agent` is chosen.
    pub fn contains(&self, agent: AgentId) -> bool {
        self.0.contains(&agent)
    }

    /// The chosen agents, in the order of the display.
    pub fn agents(&self) -> Vec<AgentId> {
        DISPLAY_ORDER
            .iter()
            .filter(|id| self.0.contains(id))
            .copied()
            .collect()
    }

    /// Whether no agent is chosen.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One line of the agents screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// An agent checkbox.
    Agent {
        /// The agent.
        agent: AgentId,
        /// The line: the agent's name, or `<name>: not found (<reason>)`.
        label: String,
        /// Found on this computer (only then can it be selected).
        available: bool,
        /// Selected.
        checked: bool,
    },
    /// One Claude Desktop profile (shown when there are several).
    Profile {
        /// The profile's config folder.
        path: PathBuf,
        /// "Use the Claude Desktop profile in <path>".
        label: String,
        /// The profile in use.
        chosen: bool,
    },
}

impl Flow {
    /// The agents screen, in display order.
    pub fn agent_choices(&self) -> Vec<Choice> {
        let mut rows = Vec::new();
        for id in DISPLAY_ORDER {
            let checked = self.selection.contains(id);
            let (available, label) = match self.detection(id) {
                Some(Detection::NotFound { reason }) => (
                    false,
                    text::agent_not_found(id.label(), &self.shown(reason)),
                ),
                _ => (true, id.label().to_owned()),
            };
            rows.push(Choice::Agent {
                agent: id,
                label,
                available,
                checked,
            });
            if id == AgentId::ClaudeDesktop && checked && self.loaded.profiles.len() > 1 {
                rows.extend(self.profile_choices());
            }
        }
        rows
    }

    /// One line per profile of Claude Desktop.
    fn profile_choices(&self) -> Vec<Choice> {
        self.loaded
            .profiles
            .iter()
            .map(|path| Choice::Profile {
                path: path.clone(),
                label: text::profile_choice(&self.shown(&path.display().to_string())),
                chosen: self.profile.as_ref() == Some(path),
            })
            .collect()
    }

    /// Space on a line of the agents screen: toggles an agent that can be
    /// chosen (an agent that was not detected stays as it is), or picks a
    /// profile. The toggle goes by what is chosen now, not by the line: a
    /// line read before an earlier toggle would otherwise undo it.
    pub fn toggle_choice(&mut self, choice: &Choice) {
        match choice {
            Choice::Agent {
                agent,
                available: true,
                ..
            } => {
                if self.selection.contains(*agent) {
                    self.selection.0.remove(agent);
                } else {
                    self.selection.0.insert(*agent);
                }
            }
            Choice::Profile { path, .. } => self.profile = Some(path.clone()),
            Choice::Agent { .. } => {}
        }
    }

    /// Whether at least one agent is chosen.
    pub fn has_selection(&self) -> bool {
        !self.selection.is_empty()
    }

    /// Leaves the agents screen: the plan is made and the review comes next.
    /// With no agent ticked the screen stays, and the front end shows
    /// [`text::NOTHING_SELECTED`].
    pub fn leave_agents(&mut self) -> Next {
        if !self.has_selection() {
            return Next::Agents;
        }
        self.make_plan();
        Next::Review
    }

    /// Every detected agent: the selection of a first install (criterion 5.3).
    pub(super) fn default_selection(&self) -> Selection {
        Selection(
            DISPLAY_ORDER
                .iter()
                .filter(|id| self.detected(**id))
                .copied()
                .collect(),
        )
    }

    /// Every agent the record holds that is still detected: the selection of a
    /// change or of an update of the recorded choices. An agent that is no
    /// longer on this computer is listed unticked with its reason and cannot
    /// be ticked (criterion 5.3); its record stays until it is removed.
    pub(super) fn recorded_selection(&self) -> Selection {
        Selection(
            self.loaded
                .record
                .iter()
                .flat_map(|record| record.agents.keys())
                .filter(|id| self.detected(**id))
                .copied()
                .collect(),
        )
    }

    /// Whether the agent was detected on this computer.
    pub(super) fn detected(&self, id: AgentId) -> bool {
        self.detection(id).is_some_and(Detection::is_found)
    }
}
