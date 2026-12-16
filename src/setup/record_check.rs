//! Ported from mmhmem, `src/setup/record_check.rs` of that project
//! (Apache-2.0; task 2.7): the functional check's result as the install
//! record keeps it (design.md §8; criterion 6.5): the overall result, each
//! step's outcome and when the check ran.
//!
//! The steps are those of this crate's check: the registration read back from
//! the agent's file, the session over MCP (`initialize`, `tools/list`, then
//! `ragflow_list_datasets` with no argument) and the command of the agent
//! where it has one. There is no hook sample and no config load here.

use serde::{Deserialize, Serialize};

use crate::setup::record_types::UtcTimestamp;

/// The overall result of a functional check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    /// Everything passed.
    Pass,
    /// Something failed.
    Fail,
    /// Passed, but steps are left to the user.
    UserStepsPending,
}

/// One step of the functional check (design.md §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStep {
    /// Read back the registration.
    Registration,
    /// Start the server and run `initialize`.
    Handshake,
    /// `tools/list`.
    ToolsList,
    /// `ragflow_list_datasets` with no argument.
    ListDatasets,
    /// The agent's own check command.
    AgentCommand,
}

/// The outcome of one check step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    /// The step passed.
    Pass,
    /// The step failed.
    Fail,
    /// The step did not run.
    Skipped,
}

/// One step's outcome in [`LastCheck::details`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckDetail {
    /// Which step.
    pub step: CheckStep,
    /// How it went.
    pub outcome: StepOutcome,
}

/// The last functional check of an agent (criterion 6.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCheck {
    /// When it ran.
    pub at: UtcTimestamp,
    /// The overall result.
    pub result: CheckResult,
    /// Per-step outcomes.
    #[serde(default)]
    pub details: Vec<CheckDetail>,
}

/// Tests of the stored check (task 2.7): its JSON shape, and a record that
/// has no details or a step of another tool.
#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-12-16T09:31:12Z";

    #[test]
    fn last_check_round_trips_through_json() {
        let check = LastCheck {
            at: UtcTimestamp::try_from(AT.to_owned()).unwrap(),
            result: CheckResult::UserStepsPending,
            details: vec![
                CheckDetail {
                    step: CheckStep::Registration,
                    outcome: StepOutcome::Pass,
                },
                CheckDetail {
                    step: CheckStep::ListDatasets,
                    outcome: StepOutcome::Skipped,
                },
            ],
        };
        let json = serde_json::to_string(&check).unwrap();
        assert_eq!(
            json,
            "{\"at\":\"2026-12-16T09:31:12Z\",\"result\":\"user_steps_pending\",\
             \"details\":[{\"step\":\"registration\",\"outcome\":\"pass\"},\
             {\"step\":\"list_datasets\",\"outcome\":\"skipped\"}]}"
        );
        assert_eq!(serde_json::from_str::<LastCheck>(&json).unwrap(), check);
    }

    #[test]
    fn details_are_empty_when_the_record_has_none() {
        let check: LastCheck =
            serde_json::from_str(&format!("{{\"at\":\"{AT}\",\"result\":\"fail\"}}")).unwrap();
        assert_eq!(
            check,
            LastCheck {
                at: UtcTimestamp::try_from(AT.to_owned()).unwrap(),
                result: CheckResult::Fail,
                details: Vec::new(),
            }
        );
    }

    #[test]
    fn every_step_and_outcome_has_a_snake_case_name() {
        for (step, name) in [
            (CheckStep::Registration, "registration"),
            (CheckStep::Handshake, "handshake"),
            (CheckStep::ToolsList, "tools_list"),
            (CheckStep::ListDatasets, "list_datasets"),
            (CheckStep::AgentCommand, "agent_command"),
        ] {
            assert_eq!(serde_json::to_string(&step).unwrap(), format!("\"{name}\""));
            assert_eq!(
                serde_json::from_str::<CheckStep>(&format!("\"{name}\"")).unwrap(),
                step
            );
        }
        assert_eq!(
            serde_json::to_string(&CheckResult::Pass).unwrap(),
            "\"pass\""
        );
        assert_eq!(
            serde_json::to_string(&StepOutcome::Fail).unwrap(),
            "\"fail\""
        );
        assert_eq!(
            serde_json::to_string(&StepOutcome::Skipped).unwrap(),
            "\"skipped\""
        );
    }

    #[test]
    fn a_step_of_another_tool_is_refused() {
        // The check of mmhmem had other steps; a record naming one is not
        // guessed at.
        assert!(serde_json::from_str::<CheckStep>("\"status_tool\"").is_err());
        assert!(serde_json::from_str::<CheckStep>("\"hook_sample\"").is_err());
        assert!(serde_json::from_str::<CheckStep>("\"config_load\"").is_err());
    }
}
