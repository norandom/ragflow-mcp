//! The session over MCP, ported from mmhmem
//! (`src/setup/check_session.rs` of that project, Apache-2.0; task 5.1).
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.2, criterion 7.8;
//! design.md §8, step 2).
//!
//! [`check_session`] starts the program of a [`ServerEntry`] with the environment
//! of the entry, as an agent starts it, and runs the steps of the check through
//! the client of `rmcp`, all under one deadline: `initialize`, `tools/list` and
//! `ragflow_list_datasets`. What the steps mean is decided in [`super::check`],
//! which also gives the report.
//!
//! **Ending the server.** The command has `kill_on_drop`, so the process is
//! killed whenever the transport is dropped, whoever drops it. On every path the
//! session ends its server before it returns. After the last step, and at the
//! deadline, the client is cancelled, which closes the input of the server and
//! lets it exit on its own; a server that stays is killed by the transport, and
//! the wait for that is bounded. A handshake that failed has dropped the
//! transport already, which kills the process at once, or as soon as the task
//! that held it is dropped. So the runtime of
//! [`super::check::check_session_blocking`] is dropped only after the server
//! has ended or is marked for death: nothing waits for a server that hangs.

use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
};
use rmcp::service::{ClientInitializeError, RunningService, ServiceError};
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};

use super::check::{Called, SESSION_STEPS, SessionFailure, SessionReport, TOOL_NAMES, called};
use crate::setup::record_check::CheckStep;

/// How an agent starts the server: what its entry for the server says.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerEntry {
    /// The program of the entry, as it names it.
    pub command: PathBuf,
    /// The variables the entry adds to the environment of the agent, each with
    /// its value.
    pub env: Vec<(String, String)>,
}

impl fmt::Debug for ServerEntry {
    /// The names of the variables, never their values: a value may hold a key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerEntry")
            .field("command", &self.command)
            .field(
                "env",
                &self.env.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// The client of the check, as `initialize` presents it to the server.
const CLIENT_NAME: &str = "ragflow-claude-mcp-check";
/// The tool the check calls, with no argument.
const LIST_DATASETS: &str = "ragflow_list_datasets";
/// How long the end of a session may take.
const CLEANUP: Duration = Duration::from_secs(5);

type Client = RunningService<RoleClient, ClientConfig>;

/// Runs the steps of the check for `entry`, all under one deadline of `timeout`,
/// and gives the report.
///
/// A step that fails ends the session. A server that has not answered when the
/// deadline passes is a failed step, the one that was running, and so is a
/// process that cannot be started, that ends at once, or that answers with
/// something that is not the protocol: none of them panics. The server is ended
/// before this returns.
pub async fn check_session(entry: &ServerEntry, timeout: Duration) -> SessionReport {
    let reached = Reached::default();
    let mut client = None;
    let outcome = tokio::time::timeout(timeout, steps(entry, &mut client, &reached)).await;
    let report = match outcome {
        Ok(Ok(note)) => SessionReport::passed_with(note),
        Ok(Err(failure)) => SessionReport::failed_with(failure),
        Err(_) => SessionReport::failed_with(SessionFailure::NoAnswer {
            step: reached.get(),
            seconds: timeout.as_secs(),
        }),
    };
    end(client).await;
    report
}

/// Ends the session: the client is cancelled, which closes the input of the
/// server and lets it exit on its own, and a server that stays is killed by the
/// transport. The wait is bounded: past it the client is dropped, which ends the
/// service the same way, and dropping the transport kills the process.
async fn end(client: Option<Client>) {
    if let Some(client) = client {
        let _ = tokio::time::timeout(CLEANUP, client.cancel()).await;
    }
}

/// The steps in their order, as far as they get. The running client is left in
/// `client` as soon as the handshake is done, so that the session can be ended
/// when the deadline cuts the steps short. Gives the note of the pending step, or
/// `None` when the call passed.
async fn steps(
    entry: &ServerEntry,
    client: &mut Option<Client>,
    reached: &Reached,
) -> Result<Option<String>, SessionFailure> {
    handshake(entry, client).await?;
    let Some(running) = client.as_ref() else {
        return Err(SessionFailure::Internal);
    };
    reached.set(CheckStep::ToolsList);
    let listed = running
        .list_all_tools()
        .await
        .map_err(|error| request_failure(error, CheckStep::ToolsList))?;
    let listed: Vec<&str> = listed.iter().map(|tool| tool.name.as_ref()).collect();
    let names = missing_tools(&listed, &TOOL_NAMES);
    if !names.is_empty() {
        return Err(SessionFailure::MissingTools { names });
    }
    reached.set(CheckStep::ListDatasets);
    let answer = running
        .call_tool(CallToolRequestParams::new(LIST_DATASETS))
        .await
        .map_err(call_failure)?;
    let text = text_of(&answer);
    if text.is_empty() {
        return Err(SessionFailure::ToolNotAnswered);
    }
    Ok(match called(&text) {
        Called::Answered => None,
        Called::Pending(note) => Some(note),
        Called::ConfigurationError => return Err(SessionFailure::ConfigurationError),
    })
}

/// Starts the server as the entry says and runs `initialize`; the running client
/// is left in `client`.
async fn handshake(entry: &ServerEntry, client: &mut Option<Client>) -> Result<(), SessionFailure> {
    let transport = spawn(entry).map_err(|error| spawn_failure(entry, &error))?;
    let me = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new(CLIENT_NAME, env!("CARGO_PKG_VERSION")),
    );
    let running = ServiceExt::<RoleClient>::serve(me, transport)
        .await
        .map_err(handshake_failure)?;
    if running.peer_info().is_none() {
        return Err(SessionFailure::NotMcp {
            step: CheckStep::Handshake,
        });
    }
    *client = Some(running);
    Ok(())
}

/// Starts the program of the entry with the environment of the entry, over stdio
/// and without an argument, and kills it when the transport is dropped. The
/// error output of the server goes nowhere: the logs of the server are not the
/// output of the installer.
fn spawn(entry: &ServerEntry) -> std::io::Result<TokioChildProcess> {
    let mut command = tokio::process::Command::new(&entry.command);
    command
        .envs(entry.env.iter().map(|(name, value)| (name, value)))
        .kill_on_drop(true);
    TokioChildProcess::builder(command)
        .stderr(Stdio::null())
        .spawn()
        .map(|(transport, _)| transport)
}

/// The failure of a program that could not be started.
fn spawn_failure(entry: &ServerEntry, error: &std::io::Error) -> SessionFailure {
    match error.kind() {
        std::io::ErrorKind::NotFound => SessionFailure::ProgramMissing {
            program: entry.command.clone(),
        },
        kind => SessionFailure::CannotStart {
            program: entry.command.clone(),
            kind,
        },
    }
}

/// The failure of a request after the handshake: the server ended, or it did not
/// answer the way the server does.
fn request_failure(error: ServiceError, step: CheckStep) -> SessionFailure {
    match error {
        ServiceError::TransportClosed | ServiceError::TransportSend(_) => {
            SessionFailure::ExitedEarly { step }
        }
        _ => SessionFailure::NotMcp { step },
    }
}

/// The failure of the call: an error of the protocol means that the server did
/// not run the tool; anything else is as for any request.
fn call_failure(error: ServiceError) -> SessionFailure {
    match error {
        ServiceError::McpError(_) => SessionFailure::ToolNotAnswered,
        other => request_failure(other, CheckStep::ListDatasets),
    }
}

/// The failure of the handshake: a transport that closed or failed means the
/// server ended; anything else means it is not the server.
fn handshake_failure(error: ClientInitializeError) -> SessionFailure {
    match error {
        ClientInitializeError::ConnectionClosed(_)
        | ClientInitializeError::TransportError { .. } => SessionFailure::ExitedEarly {
            step: CheckStep::Handshake,
        },
        _ => SessionFailure::NotMcp {
            step: CheckStep::Handshake,
        },
    }
}

/// The text items of the answer, joined by newlines. Nothing else of the answer
/// is kept.
fn text_of(answer: &CallToolResult) -> String {
    answer
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The names of `expected` that the server did not list, in the order of
/// `expected`.
fn missing_tools(listed: &[&str], expected: &[&str]) -> Vec<String> {
    expected
        .iter()
        .filter(|name| !listed.contains(name))
        .map(|name| (*name).to_owned())
        .collect()
}

/// The step that is running, for the note when the deadline passes. An atomic,
/// so that the session can run in any task.
#[derive(Debug, Default)]
struct Reached(AtomicUsize);

impl Reached {
    /// Notes that `step` is running; a step outside the session changes nothing.
    fn set(&self, step: CheckStep) {
        if let Some(index) = SESSION_STEPS
            .iter()
            .position(|candidate| *candidate == step)
        {
            self.0.store(index, Ordering::Relaxed);
        }
    }

    /// The step that is running: the first one until another is noted.
    fn get(&self) -> CheckStep {
        let index = self.0.load(Ordering::Relaxed);
        SESSION_STEPS[index.min(SESSION_STEPS.len() - 1)]
    }
}

/// Tests of the session: the entry shows no value, the tools that are missing are
/// named, the step at the deadline, and what every error of the transport means.
#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::ErrorData;
    use rmcp::model::ContentBlock;

    const SECRET: &str = "sk-very-secret-value-0451";

    #[test]
    fn the_entry_shows_the_names_of_its_variables_and_not_their_values() {
        let entry = ServerEntry {
            command: PathBuf::from("/nowhere/ragflow-claude-mcp"),
            env: vec![
                ("RAGFLOW_API_KEY".to_owned(), SECRET.to_owned()),
                ("RAGFLOW_CONFIG_PATH".to_owned(), String::new()),
            ],
        };
        let shown = format!("{entry:?}");
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(shown.contains("RAGFLOW_API_KEY"), "{shown}");
        assert!(shown.contains("RAGFLOW_CONFIG_PATH"), "{shown}");
        assert!(shown.contains("/nowhere/ragflow-claude-mcp"), "{shown}");
    }

    #[test]
    fn every_tool_of_the_server_is_found_and_a_missing_one_is_named() {
        let listed: Vec<&str> = TOOL_NAMES.to_vec();
        assert!(missing_tools(&listed, &TOOL_NAMES).is_empty());
        // A server that offers more is fine.
        let mut more = listed.clone();
        more.push("another_tool");
        assert!(missing_tools(&more, &TOOL_NAMES).is_empty());
        // The missing ones come in the order of the expected names.
        let short: Vec<&str> = listed
            .iter()
            .copied()
            .filter(|name| *name != "ragflow_retrieval" && *name != "ragflow_get_chunks")
            .collect();
        assert_eq!(
            missing_tools(&short, &TOOL_NAMES),
            ["ragflow_get_chunks", "ragflow_retrieval"]
        );
        assert_eq!(
            missing_tools(&[], &TOOL_NAMES).len(),
            TOOL_NAMES.len(),
            "a server that lists nothing misses everything"
        );
    }

    #[test]
    fn the_step_at_the_deadline_is_the_one_that_runs() {
        let reached = Reached::default();
        assert_eq!(reached.get(), CheckStep::Handshake);
        reached.set(CheckStep::ListDatasets);
        assert_eq!(reached.get(), CheckStep::ListDatasets);
        reached.set(CheckStep::AgentCommand);
        assert_eq!(
            reached.get(),
            CheckStep::ListDatasets,
            "a step outside the session changes nothing"
        );
    }

    #[test]
    fn a_transport_that_closed_says_the_server_stopped() {
        for step in SESSION_STEPS {
            assert_eq!(
                request_failure(ServiceError::TransportClosed, step),
                SessionFailure::ExitedEarly { step }
            );
        }
        assert_eq!(
            handshake_failure(ClientInitializeError::ConnectionClosed("eof".to_owned())),
            SessionFailure::ExitedEarly {
                step: CheckStep::Handshake
            }
        );
    }

    #[test]
    fn a_strange_answer_says_it_is_not_the_server() {
        let failure = ErrorData::internal_error("the message of the server", None);
        assert_eq!(
            request_failure(ServiceError::McpError(failure), CheckStep::ToolsList),
            SessionFailure::NotMcp {
                step: CheckStep::ToolsList
            }
        );
        assert_eq!(
            request_failure(ServiceError::UnexpectedResponse, CheckStep::ListDatasets),
            SessionFailure::NotMcp {
                step: CheckStep::ListDatasets
            }
        );
        assert_eq!(
            handshake_failure(ClientInitializeError::Cancelled),
            SessionFailure::NotMcp {
                step: CheckStep::Handshake
            }
        );
    }

    #[test]
    fn an_error_of_the_protocol_on_the_call_says_the_tool_was_not_answered() {
        let failure = ErrorData::invalid_params("the message of the server", None);
        assert_eq!(
            call_failure(ServiceError::McpError(failure)),
            SessionFailure::ToolNotAnswered
        );
        assert_eq!(
            call_failure(ServiceError::TransportClosed),
            SessionFailure::ExitedEarly {
                step: CheckStep::ListDatasets
            }
        );
    }

    #[test]
    fn a_program_that_is_not_there_is_missing_and_one_that_is_refused_cannot_start() {
        let entry = ServerEntry {
            command: PathBuf::from("/nowhere/ragflow-claude-mcp"),
            env: Vec::new(),
        };
        assert_eq!(
            spawn_failure(&entry, &std::io::Error::from(std::io::ErrorKind::NotFound)),
            SessionFailure::ProgramMissing {
                program: entry.command.clone()
            }
        );
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::IsADirectory,
        ] {
            assert_eq!(
                spawn_failure(&entry, &std::io::Error::from(kind)),
                SessionFailure::CannotStart {
                    program: entry.command.clone(),
                    kind,
                }
            );
        }
    }

    #[test]
    fn the_text_of_an_answer_is_its_text_items() {
        let two = CallToolResult::success(vec![
            ContentBlock::text("first"),
            ContentBlock::text("second"),
        ]);
        assert_eq!(text_of(&two), "first\nsecond");
        assert_eq!(text_of(&CallToolResult::success(Vec::new())), "");
    }
}
