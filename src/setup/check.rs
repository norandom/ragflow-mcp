//! The functional check over MCP, ported from mmhmem
//! (`src/setup/check.rs` of that project, Apache-2.0; task 5.1).
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.2, criterion 7.3
//! and criterion 7.8; design.md §8, steps 2, 3 and 5).
//!
//! [`check_session_blocking`] proves that the server works as the agent will start
//! it. It starts the program of the entry with the environment of the entry and
//! speaks MCP with it: `initialize`, then `tools/list`, which must hold the eight
//! names of [`TOOL_NAMES`], then `ragflow_list_datasets` with no argument. The
//! steps run under one deadline of [`STEP_TIMEOUT`]. A step that fails ends the
//! session, and the steps after it are skipped: a server that does not answer is a
//! failed step, never a hang (criterion 7.8).
//!
//! The outcome of the call is read from the start of the text of the answer, which
//! is never kept, as it may hold data (criterion 7.3): an answer is `pass`; a text
//! that starts with `Configuration Error:` is `fail`; a text that starts with
//! `API Error:` says that the server works but RAGFlow did not answer, which is
//! `pending`, with a note.
//!
//! The result, a [`SessionReport`], holds the outcome of the three steps and one
//! note, for the first failure or for the pending step. A note is made of fixed
//! words with a path, tool names or a number. Only the note of the pending step
//! carries what RAGFlow said: on one line, redacted and cut.
//!
//! `check_session.rs` is the session itself: [`ServerEntry`], how an agent starts
//! the server, and [`check_session`], the client of `rmcp` under one deadline.

use std::cmp::Ordering;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::setup::check_session::{ServerEntry, check_session};
use crate::setup::record_check::{CheckDetail, CheckStep, StepOutcome};
use crate::validation::redact;

/// The eight tools of this server, in the order of `tools/list` (criterion 1.1).
/// The module of the tools keeps its own array for the server only; this one is
/// the copy the check requires in the list of the server, and `tests/setup_check.rs`
/// compares the two through the list the built server gives.
pub const TOOL_NAMES: [&str; 8] = [
    "ragflow_list_datasets",
    "ragflow_list_documents",
    "ragflow_get_chunks",
    "ragflow_list_sessions",
    "ragflow_reset_session",
    "ragflow_retrieval",
    "ragflow_retrieval_by_name",
    "ragflow_list_documents_by_name",
];

/// How long the steps of one session may take together (criterion 7.8), the
/// deadline [`check_session_blocking`] gives them. A server that has not answered
/// when it passes is a failed step, never a hang.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(20);

/// The steps of the session, in the order they run.
pub(super) const SESSION_STEPS: [CheckStep; 3] = [
    CheckStep::Handshake,
    CheckStep::ToolsList,
    CheckStep::ListDatasets,
];

/// The start of the answer of the server when its settings are missing or invalid.
const CONFIGURATION_ERROR_PREFIX: &str = "Configuration Error:";
/// The start of the answer of the server when RAGFlow answered with an error or
/// could not be reached.
const API_ERROR_PREFIX: &str = "API Error:";
/// The start of the note of the pending step.
const PENDING_NOTE_PREFIX: &str = "RAGFlow did not answer: ";
/// How many characters of what RAGFlow said the note keeps.
const REASON_CHARS: usize = 200;

/// What the text of the answer to `ragflow_list_datasets` means (criterion 7.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Called {
    /// RAGFlow answered: the step passes.
    Answered,
    /// The server has no usable settings: the step fails.
    ConfigurationError,
    /// The server works, but RAGFlow did not answer: the step is pending, and the
    /// note says why.
    Pending(String),
}

/// Reads the outcome of the call from the text of the answer: only its start is
/// looked at, and nothing of an answer is kept.
pub(super) fn called(text: &str) -> Called {
    if text.starts_with(CONFIGURATION_ERROR_PREFIX) {
        Called::ConfigurationError
    } else if let Some(reason) = text.strip_prefix(API_ERROR_PREFIX) {
        Called::Pending(pending_note(reason))
    } else {
        Called::Answered
    }
}

/// The note of the pending step: what comes after the prefix of the API error, on
/// one line, redacted and cut to `REASON_CHARS` characters.
fn pending_note(reason: &str) -> String {
    let reason = redact(&one_line(reason));
    format!(
        "{PENDING_NOTE_PREFIX}{}",
        reason.chars().take(REASON_CHARS).collect::<String>()
    )
}

/// `text` on one line: every run of whitespace and every control character is one
/// space, and nothing of them is left at either end.
fn one_line(text: &str) -> String {
    text.split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why a session did not pass. It holds a path, tool names, a step and a number:
/// never what the server wrote, and never a value of the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SessionFailure {
    /// The program of the entry does not exist.
    ProgramMissing {
        /// The program as the entry names it.
        program: PathBuf,
    },
    /// The system refused to start the program.
    CannotStart {
        /// The program as the entry names it.
        program: PathBuf,
        /// The kind of error the system gave.
        kind: ErrorKind,
    },
    /// The server ended during this step.
    ExitedEarly {
        /// The step that was running.
        step: CheckStep,
    },
    /// The server had not answered when the deadline passed.
    NoAnswer {
        /// The step that was running.
        step: CheckStep,
        /// The deadline, in whole seconds.
        seconds: u64,
    },
    /// The server answered, but not as the server does.
    NotMcp {
        /// The step that was running.
        step: CheckStep,
    },
    /// `tools/list` does not hold every name of `TOOL_NAMES`.
    MissingTools {
        /// The names that are missing, in the order of `TOOL_NAMES`.
        names: Vec<String>,
    },
    /// The server answered the call of `ragflow_list_datasets` with an error of
    /// the protocol, or without text.
    ToolNotAnswered,
    /// The answer starts with `Configuration Error:`.
    ConfigurationError,
    /// The check itself could not run.
    Internal,
}

impl SessionFailure {
    /// The step this failure belongs to.
    pub(super) fn step(&self) -> CheckStep {
        match self {
            Self::ProgramMissing { .. } | Self::CannotStart { .. } | Self::Internal => {
                CheckStep::Handshake
            }
            Self::ExitedEarly { step } | Self::NoAnswer { step, .. } | Self::NotMcp { step } => {
                *step
            }
            Self::MissingTools { .. } => CheckStep::ToolsList,
            Self::ToolNotAnswered | Self::ConfigurationError => CheckStep::ListDatasets,
        }
    }

    /// The note of this failure: fixed words with a path, tool names or a number.
    pub(super) fn note(&self) -> String {
        match self {
            Self::ProgramMissing { program } => {
                format!("the program at {} does not exist", shown(program))
            }
            Self::CannotStart { program, kind } => format!(
                "the program at {} could not be started ({})",
                shown(program),
                start_problem(*kind)
            ),
            Self::ExitedEarly { step } => match step {
                CheckStep::Handshake => "the server stopped right after it started".to_owned(),
                _ => "the server stopped while it was answering".to_owned(),
            },
            Self::NoAnswer { seconds, .. } => {
                format!("the server did not answer in {seconds} seconds")
            }
            Self::NotMcp { .. } => "the program did not answer the way the server does".to_owned(),
            Self::MissingTools { names } => format!(
                "the server does not offer {}, so it is probably a different version than this installer",
                names.join(", ")
            ),
            Self::ToolNotAnswered => {
                "the server did not answer the call of ragflow_list_datasets".to_owned()
            }
            Self::ConfigurationError => {
                "the settings of the server are missing or invalid".to_owned()
            }
            Self::Internal => "the check itself could not run".to_owned(),
        }
    }
}

/// `path` in double quotes.
fn shown(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// What is wrong when the system will not start a program.
fn start_problem(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::PermissionDenied => "it is not allowed to run",
        ErrorKind::IsADirectory => "it is a folder, not a program",
        _ => "the system refused to start it",
    }
}

/// The result of one session over MCP: the outcome of its three steps and the
/// note that explains the first failure or the pending step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionReport {
    /// `initialize`, the handshake.
    pub handshake: StepOutcome,
    /// `tools/list` against [`TOOL_NAMES`].
    pub tools_list: StepOutcome,
    /// `ragflow_list_datasets` with no argument.
    pub list_datasets: StepOutcome,
    /// Why the session failed, or why the call is pending; `None` when it passed.
    pub note: Option<String>,
}

impl SessionReport {
    /// A session whose every step passed; `note` is set when the call is pending.
    pub(super) fn passed_with(note: Option<String>) -> Self {
        Self {
            handshake: StepOutcome::Pass,
            tools_list: StepOutcome::Pass,
            list_datasets: StepOutcome::Pass,
            note,
        }
    }

    /// A session that ended with `failure`: the steps before it passed, it failed
    /// and the steps after it were skipped.
    pub(super) fn failed_with(failure: SessionFailure) -> Self {
        let outcome = |index: usize| match index.cmp(&position(failure.step())) {
            Ordering::Less => StepOutcome::Pass,
            Ordering::Equal => StepOutcome::Fail,
            Ordering::Greater => StepOutcome::Skipped,
        };
        Self {
            handshake: outcome(0),
            tools_list: outcome(1),
            list_datasets: outcome(2),
            note: Some(failure.note()),
        }
    }

    /// The three steps and their outcomes, in the order they ran, as the record
    /// keeps them.
    #[must_use]
    pub fn details(&self) -> Vec<CheckDetail> {
        let outcomes = [self.handshake, self.tools_list, self.list_datasets];
        SESSION_STEPS
            .iter()
            .zip(outcomes)
            .map(|(&step, outcome)| CheckDetail { step, outcome })
            .collect()
    }

    /// Every step passed and RAGFlow answered.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.note.is_none() && self.outcomes() == [StepOutcome::Pass; 3]
    }

    /// A step failed.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.outcomes().contains(&StepOutcome::Fail)
    }

    /// Every step passed, but RAGFlow did not answer: the note says why. The
    /// server works, and the settings of the agent stay as they are.
    #[must_use]
    pub fn pending(&self) -> bool {
        self.note.is_some() && self.outcomes() == [StepOutcome::Pass; 3]
    }

    /// The outcome of each step, in the order they ran.
    fn outcomes(&self) -> [StepOutcome; 3] {
        [self.handshake, self.tools_list, self.list_datasets]
    }
}

/// Where `step` comes in the session; a step outside it counts as the first.
fn position(step: CheckStep) -> usize {
    SESSION_STEPS
        .iter()
        .position(|candidate| *candidate == step)
        .unwrap_or(0)
}

/// Runs the session over MCP for `entry` under the deadline of [`STEP_TIMEOUT`] and
/// gives its report. Blocking; safe to call from inside or outside an async runtime,
/// as it runs on a thread of its own. A session that could not run is a failed
/// handshake with its note, never a panic.
pub fn check_session_blocking(entry: &ServerEntry) -> SessionReport {
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        match runtime {
            // The runtime is dropped at the end of this closure, after the session
            // ended its server (`check_session`): nothing is left that could make
            // the drop wait.
            Ok(runtime) => runtime.block_on(check_session(entry, STEP_TIMEOUT)),
            Err(_) => SessionReport::failed_with(SessionFailure::Internal),
        }
    };
    std::thread::scope(|scope| {
        scope
            .spawn(run)
            .join()
            .unwrap_or_else(|_| SessionReport::failed_with(SessionFailure::Internal))
    })
}

/// Tests of the check: the three outcomes, the steps before and after a failure,
/// the note of every failure, the outcome read from the text of an answer, and a
/// program that is not there.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ToolError;

    /// The outcome of the three steps, in their order.
    fn outcomes(report: &SessionReport) -> [StepOutcome; 3] {
        [report.handshake, report.tools_list, report.list_datasets]
    }

    /// An entry whose program is nowhere.
    fn missing_program() -> (ServerEntry, PathBuf) {
        let program = std::env::temp_dir()
            .join("setup-check-no-such-folder")
            .join("ragflow-claude-mcp");
        assert!(!program.exists());
        (
            ServerEntry {
                command: program.clone(),
                env: Vec::new(),
            },
            program,
        )
    }

    #[test]
    fn the_eight_tool_names_are_distinct() {
        let mut names = TOOL_NAMES.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TOOL_NAMES.len());
        assert_eq!(TOOL_NAMES[0], "ragflow_list_datasets");
        for name in TOOL_NAMES {
            assert!(name.starts_with("ragflow_"), "{name}");
        }
    }

    #[test]
    fn a_session_passes_is_pending_or_fails() {
        let passed = SessionReport::passed_with(None);
        assert_eq!(outcomes(&passed), [StepOutcome::Pass; 3]);
        assert!(passed.passed());
        assert!(!passed.failed());
        assert!(!passed.pending());

        let pending = SessionReport::passed_with(Some("RAGFlow did not answer: x".to_owned()));
        assert_eq!(outcomes(&pending), [StepOutcome::Pass; 3]);
        assert!(pending.pending());
        assert!(!pending.passed());
        assert!(!pending.failed());

        let failed = SessionReport::failed_with(SessionFailure::ConfigurationError);
        assert!(failed.failed());
        assert!(!failed.passed());
        assert!(!failed.pending());
    }

    #[test]
    fn details_hold_the_three_steps_in_their_order() {
        let report = SessionReport {
            handshake: StepOutcome::Pass,
            tools_list: StepOutcome::Fail,
            list_datasets: StepOutcome::Skipped,
            note: None,
        };
        assert_eq!(
            report.details(),
            [
                CheckDetail {
                    step: CheckStep::Handshake,
                    outcome: StepOutcome::Pass,
                },
                CheckDetail {
                    step: CheckStep::ToolsList,
                    outcome: StepOutcome::Fail,
                },
                CheckDetail {
                    step: CheckStep::ListDatasets,
                    outcome: StepOutcome::Skipped,
                },
            ]
        );
    }

    #[test]
    fn the_steps_before_a_failure_pass_and_the_ones_after_it_are_skipped() {
        let cases: [(SessionFailure, [StepOutcome; 3], &str); 6] = [
            (
                SessionFailure::ExitedEarly {
                    step: CheckStep::Handshake,
                },
                [
                    StepOutcome::Fail,
                    StepOutcome::Skipped,
                    StepOutcome::Skipped,
                ],
                "the server stopped right after it started",
            ),
            (
                SessionFailure::NoAnswer {
                    step: CheckStep::ToolsList,
                    seconds: 20,
                },
                [StepOutcome::Pass, StepOutcome::Fail, StepOutcome::Skipped],
                "the server did not answer in 20 seconds",
            ),
            (
                SessionFailure::MissingTools {
                    names: vec!["ragflow_retrieval".to_owned()],
                },
                [StepOutcome::Pass, StepOutcome::Fail, StepOutcome::Skipped],
                "the server does not offer ragflow_retrieval, so it is probably a different \
                 version than this installer",
            ),
            (
                SessionFailure::ToolNotAnswered,
                [StepOutcome::Pass, StepOutcome::Pass, StepOutcome::Fail],
                "the server did not answer the call of ragflow_list_datasets",
            ),
            (
                SessionFailure::ConfigurationError,
                [StepOutcome::Pass, StepOutcome::Pass, StepOutcome::Fail],
                "the settings of the server are missing or invalid",
            ),
            (
                SessionFailure::Internal,
                [
                    StepOutcome::Fail,
                    StepOutcome::Skipped,
                    StepOutcome::Skipped,
                ],
                "the check itself could not run",
            ),
        ];
        for (failure, wanted, note) in cases {
            let step = failure.step();
            let report = SessionReport::failed_with(failure);
            assert_eq!(outcomes(&report), wanted, "{note}");
            assert_eq!(
                report.details()[2].outcome,
                wanted[2],
                "details and the fields say the same"
            );
            assert_eq!(report.note.as_deref(), Some(note));
            assert!(report.failed(), "{note}");
            assert!(
                report.details().iter().any(|detail| detail.step == step),
                "{note}: {step:?} is not among the steps"
            );
        }
    }

    #[test]
    fn every_failure_has_a_note_in_plain_words() {
        let program = PathBuf::from("/nowhere/ragflow-claude-mcp");
        let failures = [
            SessionFailure::ProgramMissing {
                program: program.clone(),
            },
            SessionFailure::CannotStart {
                program: program.clone(),
                kind: ErrorKind::PermissionDenied,
            },
            SessionFailure::CannotStart {
                program: program.clone(),
                kind: ErrorKind::IsADirectory,
            },
            SessionFailure::CannotStart {
                program,
                kind: ErrorKind::Other,
            },
            SessionFailure::ExitedEarly {
                step: CheckStep::Handshake,
            },
            SessionFailure::ExitedEarly {
                step: CheckStep::ListDatasets,
            },
            SessionFailure::NoAnswer {
                step: CheckStep::Handshake,
                seconds: 20,
            },
            SessionFailure::NotMcp {
                step: CheckStep::ToolsList,
            },
            SessionFailure::MissingTools {
                names: vec!["ragflow_a".to_owned(), "ragflow_b".to_owned()],
            },
            SessionFailure::ToolNotAnswered,
            SessionFailure::ConfigurationError,
            SessionFailure::Internal,
        ];
        for failure in &failures {
            let text = failure.note();
            assert!(!text.is_empty());
            assert_eq!(text, text.trim());
            for jargon in [
                "rmcp",
                "JSON-RPC",
                "tools/list",
                "initialize",
                "stderr",
                "MCP",
            ] {
                assert!(!text.contains(jargon), "{jargon} in {text}");
            }
        }
        assert_eq!(
            failures[0].note(),
            "the program at \"/nowhere/ragflow-claude-mcp\" does not exist"
        );
        assert_eq!(
            failures[1].note(),
            "the program at \"/nowhere/ragflow-claude-mcp\" could not be started \
             (it is not allowed to run)"
        );
        assert_eq!(
            failures[2].note(),
            "the program at \"/nowhere/ragflow-claude-mcp\" could not be started \
             (it is a folder, not a program)"
        );
        assert_eq!(
            failures[3].note(),
            "the program at \"/nowhere/ragflow-claude-mcp\" could not be started \
             (the system refused to start it)"
        );
        assert_eq!(
            failures[8].note(),
            "the server does not offer ragflow_a, ragflow_b, so it is probably a different \
             version than this installer"
        );
    }

    #[test]
    fn the_start_of_the_text_decides_the_outcome() {
        assert_eq!(called("{\n  \"data\": []\n}"), Called::Answered);
        assert_eq!(called(""), Called::Answered);
        // Case and place matter: only a text that starts with a prefix is an error.
        assert_eq!(called("api error: x"), Called::Answered);
        assert_eq!(called("then API Error: x"), Called::Answered);
        assert_eq!(
            called("Configuration Error: No key"),
            Called::ConfigurationError
        );
        assert_eq!(
            called("API Error: RAGFlow API error: 500"),
            Called::Pending("RAGFlow did not answer: RAGFlow API error: 500".to_owned())
        );
    }

    #[test]
    fn the_note_of_the_pending_step_is_on_one_line_redacted_and_cut() {
        assert_eq!(
            called("API Error:  Failed \n\tto connect \u{7f}"),
            Called::Pending("RAGFlow did not answer: Failed to connect".to_owned())
        );
        let long = "x".repeat(300);
        assert_eq!(
            called(&format!("API Error: {long}")),
            Called::Pending(format!("{PENDING_NOTE_PREFIX}{}", "x".repeat(REASON_CHARS)))
        );
        // Characters, not bytes.
        let wide = "é".repeat(250);
        let Called::Pending(note) = called(&format!("API Error: {wide}")) else {
            unreachable!("an API error is pending")
        };
        assert_eq!(
            note.chars().count(),
            PENDING_NOTE_PREFIX.chars().count() + REASON_CHARS
        );
        // The cut comes after the redaction, so a reason that holds a secret never
        // shows the part of it that is left.
        let secret = format!("{} token abc", "x".repeat(300));
        assert_eq!(
            called(&format!("API Error: {secret}")),
            Called::Pending("RAGFlow did not answer: [REDACTED]".to_owned())
        );
    }

    #[test]
    fn the_prefixes_are_the_ones_the_server_answers_with() {
        let configuration = ToolError::Configuration("No key".to_owned()).tool_text();
        assert!(configuration.starts_with(CONFIGURATION_ERROR_PREFIX));
        for error in [
            ToolError::Api("500".to_owned()),
            ToolError::Connection("refused".to_owned()),
        ] {
            assert!(error.tool_text().starts_with(API_ERROR_PREFIX));
        }
    }

    #[test]
    fn a_program_that_is_not_there_fails_the_handshake() {
        let (entry, program) = missing_program();
        let report = check_session_blocking(&entry);
        assert_eq!(
            report,
            SessionReport::failed_with(SessionFailure::ProgramMissing { program })
        );
        assert_eq!(
            outcomes(&report),
            [
                StepOutcome::Fail,
                StepOutcome::Skipped,
                StepOutcome::Skipped
            ]
        );
        assert!(report.failed());
    }

    #[tokio::test]
    async fn the_blocking_check_runs_inside_a_runtime_too() {
        let (entry, program) = missing_program();
        let report = check_session_blocking(&entry);
        assert_eq!(
            report,
            SessionReport::failed_with(SessionFailure::ProgramMissing { program })
        );
    }
}
