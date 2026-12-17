//! Ported from mmhmem, `src/setup/check_text.rs` of that project
//! (Apache-2.0; task 5.2): every sentence the functional check shows.
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.4, criterion 7.5
//! and criterion 7.6; design.md §8 and its section "Error handling").
//!
//! One line per agent, in the plain words of criterion 7.5: `Claude Code: OK`,
//! `Claude Desktop: set up, restart Claude Desktop`,
//! `Codex: set up, RAGFlow did not answer: …` and
//! `OpenCode: failed, your settings were restored: <reason>`. A line names the
//! agent, the step and the reason: a path, the name of a program, of a tool, or a
//! number. The answer of a command of an agent is read in memory and never shown
//! (criterion 7.4), and no value of an environment reaches a line. Only the note
//! of the pending call carries what RAGFlow said, redacted and cut
//! ([`crate::setup::check`]).
//!
//! Every sentence comes without a full stop, so that a line can be made of
//! several of them.

use crate::setup::agents::AgentId;
use crate::setup::check_agent::{AgentFailure, CommandProblem};
use crate::setup::check_registration::RegistrationError;
use crate::setup::record::PendingUserStep;

/// The start of the note when the server works but RAGFlow did not answer
/// (criterion 7.3). What comes after is the reason, on one line.
pub const RAGFLOW_DID_NOT_ANSWER: &str = "RAGFlow did not answer: ";

/// The line of an agent whose check passed with nothing left to do:
/// `Claude Code: OK`.
pub fn ok(agent: AgentId) -> String {
    format!("{}: OK", agent.label())
}

/// The line of an agent whose check passed, with one thing to know:
/// `Claude Code: OK, but <note>`. An empty note gives [`ok`].
pub fn ok_with_note(agent: AgentId, note: &str) -> String {
    if note.is_empty() {
        ok(agent)
    } else {
        format!("{}: OK, but {note}", agent.label())
    }
}

/// The line of an agent that is set up with steps still open, joined by `; `:
/// `Claude Desktop: set up, restart Claude Desktop`. No step gives [`ok`].
pub fn set_up(agent: AgentId, notes: &[String]) -> String {
    if notes.is_empty() {
        return ok(agent);
    }
    format!("{}: set up, {}", agent.label(), notes.join("; "))
}

/// The line of an agent whose check failed: `OpenCode: failed, <reason>`.
pub fn failed(agent: AgentId, reason: &str) -> String {
    format!("{}: failed, {reason}", agent.label())
}

/// The line of an agent whose check failed after its files were put back:
/// `OpenCode: failed, your settings were restored: <reason>` (criterion 4.4).
pub fn failed_and_restored(agent: AgentId, reason: &str) -> String {
    format!(
        "{}: failed, your settings were restored: {reason}",
        agent.label()
    )
}

/// The line of an agent whose check failed and whose files could not all be put
/// back: the files that could not are named, one line each, without their
/// contents.
pub fn failed_and_not_restored(agent: AgentId, reason: &str, problems: &[String]) -> String {
    format!(
        "{}: failed, your settings could not be restored ({}): {reason}",
        agent.label(),
        problems.join("; ")
    )
}

/// A step only the user can do, as a line shows it (criterion 7.6): reported as
/// still to do, never as a failure.
pub fn pending_step(step: PendingUserStep) -> &'static str {
    match step {
        PendingUserStep::RestartClaudeDesktop => "restart Claude Desktop",
        PendingUserStep::ApproveInCodex => "approve the server in Codex",
    }
}

/// Why the files of `agent` were put back, as the report of the apply keeps it
/// ([`crate::setup::plan::Outcome::RolledBack`]): a failed check.
pub fn rollback_reason(agent: AgentId) -> String {
    format!(
        "the check of {} failed, so your settings were restored",
        agent.label()
    )
}

/// The line when the last check of an agent could not be saved in the install
/// record. `reason` names the file and the error, never a content.
pub fn record_not_saved(reason: &str) -> String {
    format!("The last check could not be saved in the install record: {reason}")
}

/// Why the registration could not be read back, in one plain sentence. It
/// never repeats the text of a file.
pub fn registration_reason(error: &RegistrationError) -> String {
    match error {
        RegistrationError::Unreadable => "the agent's settings file could not be read".to_owned(),
        RegistrationError::Missing => "the agent's settings have no entry for ragflow".to_owned(),
        RegistrationError::NoCommand => {
            "ragflow's entry in the agent's settings does not say which program to start".to_owned()
        }
        RegistrationError::NotLocal => {
            "ragflow's entry in the agent's settings does not start a program on this computer"
                .to_owned()
        }
        RegistrationError::Disabled => "ragflow is switched off in the agent's settings".to_owned(),
        RegistrationError::HasArgs => {
            "ragflow's entry in the agent's settings gives the server an argument, and the server takes none"
                .to_owned()
        }
        RegistrationError::OtherEntry => {
            "ragflow's entry in the agent's settings does not start the program and the settings file this installer put in place"
                .to_owned()
        }
        RegistrationError::BadField(field) => {
            format!("the setting \"{field}\" in ragflow's entry is not in the expected form")
        }
    }
}

/// The note when the program of an agent's own command is not on the `PATH`:
/// its step was skipped, and the session over MCP stays the proof.
pub fn program_not_found(program: &str) -> String {
    format!("{program} was not found, so the check of the agent itself was skipped")
}

/// Why the step of the command of an agent failed, in one plain sentence. It is
/// made of a fixed code, the name of the program and a number: never of what
/// the program printed.
pub fn agent_reason(agent: AgentId, failure: &AgentFailure) -> String {
    let label = agent.label();
    match failure {
        AgentFailure::CommandFailed { program, problem } => match problem {
            CommandProblem::TimedOut { seconds } => {
                format!("the {program} program did not answer within {seconds} seconds")
            }
            CommandProblem::CouldNotRun => format!("the {program} program could not be run"),
        },
        AgentFailure::ConfigNotLoaded => {
            format!("{label} could not load its settings after the change")
        }
        AgentFailure::NotListed => format!("{label} does not list ragflow among its MCP servers"),
        AgentFailure::WrongScope => format!(
            "{label} uses a ragflow entry from a project or local setting instead of your user settings"
        ),
        AgentFailure::NotConnected => format!("{label} lists ragflow but could not connect to it"),
        AgentFailure::Disabled => format!("ragflow is switched off in {label}"),
        AgentFailure::WrongCommand => format!(
            "{label} starts a different program for ragflow than the one this installer put in place"
        ),
        AgentFailure::UnexpectedAnswer => {
            format!("{label} answered in a form this installer does not understand")
        }
        AgentFailure::NotConnectedInTime {
            listed: true,
            seconds,
        } => format!("{label} lists ragflow but did not connect to it within {seconds} seconds"),
        AgentFailure::NotConnectedInTime {
            listed: false,
            seconds,
        } => format!("{label} did not show ragflow within {seconds} seconds"),
    }
}

/// Tests of the sentences: the examples of criterion 7.5 come out as they are,
/// and no sentence carries jargon or a full stop.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::check::{Called, called};
    use crate::setup::check_registration::NAME;

    #[test]
    fn the_examples_of_criterion_7_5_come_out_as_they_are() {
        assert_eq!(ok(AgentId::ClaudeCode), "Claude Code: OK");
        assert_eq!(
            set_up(
                AgentId::ClaudeDesktop,
                &[pending_step(PendingUserStep::RestartClaudeDesktop).to_owned()]
            ),
            "Claude Desktop: set up, restart Claude Desktop"
        );
        assert_eq!(
            set_up(
                AgentId::Codex,
                &[format!("{RAGFLOW_DID_NOT_ANSWER}HTTP 500")]
            ),
            "Codex: set up, RAGFlow did not answer: HTTP 500"
        );
        assert_eq!(
            failed_and_restored(
                AgentId::OpenCode,
                "the server stopped right after it started"
            ),
            "OpenCode: failed, your settings were restored: the server stopped right after it started"
        );
    }

    #[test]
    fn a_line_names_its_agent_and_what_is_left() {
        assert_eq!(
            set_up(AgentId::Codex, &[]),
            "Codex: OK",
            "nothing left is a pass"
        );
        assert_eq!(ok_with_note(AgentId::Codex, ""), "Codex: OK");
        assert_eq!(
            ok_with_note(AgentId::ClaudeCode, &program_not_found("claude")),
            "Claude Code: OK, but claude was not found, so the check of the agent itself was skipped"
        );
        assert_eq!(
            failed(AgentId::Antigravity, "the agy program could not be run"),
            "Antigravity: failed, the agy program could not be run"
        );
        let problems =
            vec!["C:\\Users\\Ann Lee\\.codex\\config.toml could not be restored".to_owned()];
        assert_eq!(
            failed_and_not_restored(
                AgentId::Codex,
                "Codex could not load its settings after the change",
                &problems
            ),
            "Codex: failed, your settings could not be restored (C:\\Users\\Ann Lee\\.codex\\config.toml could not be restored): Codex could not load its settings after the change"
        );
        assert_eq!(
            rollback_reason(AgentId::OpenCode),
            "the check of OpenCode failed, so your settings were restored"
        );
        assert_eq!(
            record_not_saved("could not save the install record C:\\state\\install.json: refused"),
            "The last check could not be saved in the install record: could not save the install record C:\\state\\install.json: refused"
        );
    }

    #[test]
    fn the_steps_left_to_the_user_are_two_sentences() {
        assert_eq!(
            pending_step(PendingUserStep::RestartClaudeDesktop),
            "restart Claude Desktop"
        );
        assert_eq!(
            pending_step(PendingUserStep::ApproveInCodex),
            "approve the server in Codex"
        );
    }

    #[test]
    fn the_note_of_a_pending_call_starts_with_the_sentence() {
        for answer in [
            "API Error: 500 Internal Server Error",
            "API Error: connection refused",
        ] {
            let Called::Pending(note) = called(answer) else {
                unreachable!("an API error is pending")
            };
            assert!(note.starts_with(RAGFLOW_DID_NOT_ANSWER), "{note}");
        }
    }

    #[test]
    fn a_command_that_did_not_answer_or_whose_answer_could_not_be_read_is_named() {
        let cases: [(AgentId, AgentFailure, &str); 5] = [
            (
                AgentId::ClaudeCode,
                AgentFailure::CommandFailed {
                    program: "claude".to_owned(),
                    problem: CommandProblem::TimedOut { seconds: 30 },
                },
                "Claude Code: failed, the claude program did not answer within 30 seconds",
            ),
            (
                AgentId::Codex,
                AgentFailure::CommandFailed {
                    program: "codex".to_owned(),
                    problem: CommandProblem::CouldNotRun,
                },
                "Codex: failed, the codex program could not be run",
            ),
            (
                AgentId::Codex,
                AgentFailure::UnexpectedAnswer,
                "Codex: failed, Codex answered in a form this installer does not understand",
            ),
            (
                AgentId::ClaudeCode,
                AgentFailure::NotConnected,
                "Claude Code: failed, Claude Code lists ragflow but could not connect to it",
            ),
            (
                AgentId::OpenCode,
                AgentFailure::NotConnectedInTime {
                    listed: false,
                    seconds: 30,
                },
                "OpenCode: failed, OpenCode did not show ragflow within 30 seconds",
            ),
        ];
        for (agent, failure, line) in cases {
            assert_eq!(failed(agent, &agent_reason(agent, &failure)), line);
        }
    }

    #[test]
    fn every_registration_error_and_agent_failure_has_plain_words() {
        let errors = [
            RegistrationError::Unreadable,
            RegistrationError::Missing,
            RegistrationError::NoCommand,
            RegistrationError::NotLocal,
            RegistrationError::Disabled,
            RegistrationError::HasArgs,
            RegistrationError::OtherEntry,
            RegistrationError::BadField("args"),
        ];
        let failures = [
            AgentFailure::ConfigNotLoaded,
            AgentFailure::NotListed,
            AgentFailure::WrongScope,
            AgentFailure::NotConnected,
            AgentFailure::Disabled,
            AgentFailure::WrongCommand,
            AgentFailure::UnexpectedAnswer,
            AgentFailure::NotConnectedInTime {
                listed: true,
                seconds: 30,
            },
        ];
        for error in &errors {
            let sentence = registration_reason(error);
            assert!(!sentence.is_empty());
            assert_eq!(
                sentence,
                error.to_string(),
                "Display shows the same sentence"
            );
            assert!(sentence.is_ascii(), "{sentence}");
        }
        for failure in &failures {
            let sentence = agent_reason(AgentId::ClaudeCode, failure);
            assert!(sentence.starts_with("Claude Code") || sentence.starts_with("ragflow"));
            assert!(
                sentence.contains(NAME) || sentence.contains("Claude Code"),
                "{sentence}"
            );
        }
        for sentence in errors.iter().map(registration_reason).chain(
            failures
                .iter()
                .map(|failure| agent_reason(AgentId::Codex, failure)),
        ) {
            assert!(!sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains('\n'), "{sentence}");
            for jargon in ["rmcp", "JSON-RPC", "tools/list", "initialize", "stderr"] {
                assert!(
                    !sentence.to_lowercase().contains(&jargon.to_lowercase()),
                    "{jargon} in {sentence}"
                );
            }
        }
    }
}
