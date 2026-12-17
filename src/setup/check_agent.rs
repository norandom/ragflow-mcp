//! Ported from mmhmem, `src/setup/check_agent.rs` and the checks of
//! `src/setup/agents/claude_code_check.rs`, `codex_check.rs`,
//! `opencode_check.rs`, `antigravity_check.rs` and `claude_desktop.rs` of that
//! project (Apache-2.0; task 5.2): the check of one agent.
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.1 to criterion
//! 7.4, criterion 7.6 and criterion 7.8); design.md §8 "The functional check".
//!
//! [`check_agent`] runs the steps of one agent in their order:
//!
//! 1. The registration is read back from the bytes of the file that holds the
//!    entry (criterion 7.1): the file the install record names, else the one
//!    the agent uses ([`registration_file`]). When the record says what was
//!    put in place, the entry must be that server
//!    ([`Registration::equals`]).
//! 2. The session over MCP (criterion 7.2 and criterion 7.3): [`McpProbe`]
//!    starts the server as the entry says. The real one is [`ServerProbe`],
//!    which runs [`check_session_blocking`] under its deadline of 20 seconds.
//!    A step that fails ends the check, and the steps after it are skipped
//!    (criterion 7.8). A call that is pending (RAGFlow did not answer) goes on.
//! 3. The command of the agent, where it has one (criterion 7.4): run in the
//!    home folder, with 30 seconds. Its answer is read in memory and never
//!    shown; a failure holds a fixed code, the name of the program and a
//!    number ([`AgentFailure`]). OpenCode is polled until the server shows as
//!    connected or [`POLL_LIMIT`] passes, with the clock of the environment.
//!    A program that is not on the `PATH` skips the step, and the line says so.
//! 4. The steps left to the user (criterion 7.6): they make the result
//!    `UserStepsPending`, never a failure. A check of the agent that could not
//!    run changes nothing: the session over MCP stays the proof, and the line
//!    says what was skipped.
//!
//! The result is a [`CheckReport`]: `pass`, `pending` or `fail`, with the
//! outcome of every step and the one line of the agent
//! ([`crate::setup::check_text`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::setup::agents::antigravity::Antigravity;
use crate::setup::agents::claude_desktop::{CONFIG_FILE, profiles};
use crate::setup::agents::opencode::OpenCode;
use crate::setup::agents::{
    Agent, AgentId, AgentRecord, CheckCommand, CommandOutput, DEFAULT_TIMEOUT, Env, Invocation,
    RunError,
};
use crate::setup::check::{SessionReport, check_session_blocking};
use crate::setup::check_registration::{NAME, Registration, RegistrationError, same_program};
use crate::setup::check_session::ServerEntry;
use crate::setup::check_text;
use crate::setup::record::{
    CheckDetail, CheckResult, CheckStep, KeySegment, LastCheck, Os, StepOutcome, Target,
    UtcTimestamp,
};

/// How long the poll of OpenCode waits for the server to show as connected
/// (design.md §8): the first answer can come before its background service
/// started the servers.
pub const POLL_LIMIT: Duration = Duration::from_secs(30);

/// The pause between two calls of the poll.
pub const POLL_EVERY: Duration = Duration::from_secs(1);

/// The session over MCP, the second step of the check. Tests replace it with
/// one that starts no server.
pub trait McpProbe: Send + Sync {
    /// Starts the server as `entry` says and gives the report of the session.
    fn probe(&self, entry: &ServerEntry) -> SessionReport;
}

/// The real session: [`check_session_blocking`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ServerProbe;

impl McpProbe for ServerProbe {
    fn probe(&self, entry: &ServerEntry) -> SessionReport {
        check_session_blocking(entry)
    }
}

/// Why the command of an agent could not be run to the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandProblem {
    /// It did not finish within this many seconds.
    TimedOut {
        /// The limit in whole seconds.
        seconds: u64,
    },
    /// It could not be started, or the system failed while it ran.
    CouldNotRun,
}

impl CommandProblem {
    /// The problem behind `error`.
    pub fn of(error: &RunError) -> Self {
        match error {
            RunError::TimedOut { after, .. } => Self::TimedOut {
                seconds: after.as_secs(),
            },
            _ => Self::CouldNotRun,
        }
    }
}

/// Why the step of the command of an agent failed. Fixed codes, the name of
/// the program and numbers only: never what the program printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentFailure {
    /// The agent's own command could not be run to the end.
    CommandFailed {
        /// The program's name (`claude`), as the installer gave it.
        program: String,
        /// What went wrong.
        problem: CommandProblem,
    },
    /// The agent could not load its settings after the change.
    ConfigNotLoaded,
    /// The agent does not list the server.
    NotListed,
    /// Claude Code uses an entry of another scope.
    WrongScope,
    /// The agent lists the server but is not connected to it.
    NotConnected,
    /// The server is switched off in the agent.
    Disabled,
    /// The agent starts another program, or with an argument, for the server.
    WrongCommand,
    /// The agent's answer could not be understood.
    UnexpectedAnswer,
    /// OpenCode did not report the server connected in time.
    NotConnectedInTime {
        /// Whether the server was listed at all.
        listed: bool,
        /// The limit in whole seconds.
        seconds: u64,
    },
}

/// The result of the check of one agent: `pass` ([`CheckResult::Pass]),
/// `pending` ([`CheckResult::UserStepsPending`]) or `fail`
/// ([`CheckResult::Fail`]), with its details and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    /// The agent.
    pub agent: AgentId,
    /// The overall result.
    pub result: CheckResult,
    /// The outcome of each step, in the order they ran: the registration, the
    /// handshake, `tools/list`, `ragflow_list_datasets` and the command of the
    /// agent.
    pub details: Vec<CheckDetail>,
    /// Why the check failed, in one plain sentence (`None` when it did not
    /// fail).
    pub reason: Option<String>,
    /// What is still open although nothing failed: the note of a pending
    /// call, the steps left to the user, a check of the agent that was
    /// skipped.
    pub pending: Vec<String>,
}

impl CheckReport {
    /// The check did not fail (it passed, or steps are pending).
    pub fn passed(&self) -> bool {
        self.result != CheckResult::Fail
    }

    /// The one line of the agent (criterion 7.5).
    pub fn line(&self) -> String {
        match self.result {
            CheckResult::Fail => {
                check_text::failed(self.agent, self.reason.as_deref().unwrap_or_default())
            }
            CheckResult::Pass => match self.pending.first() {
                Some(note) => check_text::ok_with_note(self.agent, note),
                None => check_text::ok(self.agent),
            },
            CheckResult::UserStepsPending => check_text::set_up(self.agent, &self.pending),
        }
    }

    /// What the install record keeps of this check (criterion 6.5): the time,
    /// the result and the details.
    pub fn last_check(&self, at: UtcTimestamp) -> LastCheck {
        LastCheck {
            at,
            result: self.result,
            details: self.details.clone(),
        }
    }
}

/// The steps of the check, in their order, as far as they got. The first
/// failure is kept for the line; nothing after it runs.
#[derive(Debug)]
struct Steps {
    details: Vec<CheckDetail>,
    failure: Option<String>,
}

impl Steps {
    /// Nothing has run yet.
    fn new() -> Self {
        Self {
            details: Vec::new(),
            failure: None,
        }
    }

    /// No step failed so far.
    fn ok(&self) -> bool {
        self.failure.is_none()
    }

    /// `step` passed.
    fn pass(&mut self, step: CheckStep) {
        self.details.push(CheckDetail {
            step,
            outcome: StepOutcome::Pass,
        });
    }

    /// `step` did not run.
    fn skip(&mut self, step: CheckStep) {
        self.details.push(CheckDetail {
            step,
            outcome: StepOutcome::Skipped,
        });
    }

    /// `step` failed for `reason`; the first failure is the one kept.
    fn fail(&mut self, step: CheckStep, reason: String) {
        self.failure.get_or_insert(reason);
        self.details.push(CheckDetail {
            step,
            outcome: StepOutcome::Fail,
        });
    }

    /// The three steps of the session as they went; a session that failed
    /// gives its note as the failure.
    fn session(&mut self, report: &SessionReport) {
        self.details.extend(report.details());
        if let Some(note) = &report.note
            && report.failed()
        {
            self.failure.get_or_insert(note.clone());
        }
    }
}

/// Checks one agent (the module comment). `rec` is the agent's install record,
/// with the steps left to the user; `planned` is the registration the installer
/// wrote (the binary and the settings file), when the record knows them: an
/// entry that is another server fails the first step. Reading only: nothing is
/// written.
pub fn check_agent(
    env: &Env,
    probe: &dyn McpProbe,
    agent: &dyn Agent,
    rec: &AgentRecord,
    planned: Option<&Registration>,
) -> CheckReport {
    let id = agent.id();
    let mut steps = Steps::new();
    let mut open = Vec::new();
    let mut skipped = None;
    let registration = registration_of(env, agent, rec).and_then(|found| match planned {
        Some(want) if !found.equals(want, env.os()) => Err(RegistrationError::OtherEntry),
        _ => Ok(found),
    });
    match registration {
        Err(error) => {
            steps.fail(
                CheckStep::Registration,
                check_text::registration_reason(&error),
            );
            // Nothing else runs; the details still say so for every step.
            for step in [
                CheckStep::Handshake,
                CheckStep::ToolsList,
                CheckStep::ListDatasets,
                CheckStep::AgentCommand,
            ] {
                steps.skip(step);
            }
        }
        Ok(found) => {
            steps.pass(CheckStep::Registration);
            let session = probe.probe(&found.entry());
            let failed = session.failed();
            steps.session(&session);
            if let Some(note) = session.note
                && !failed
            {
                open.push(note);
            }
            if failed {
                steps.skip(CheckStep::AgentCommand);
            } else if let Some(command) = agent.check_command() {
                match agent_command(env, id, &command, &found.program) {
                    Checked::Pass => steps.pass(CheckStep::AgentCommand),
                    Checked::Skipped { note } => {
                        steps.skip(CheckStep::AgentCommand);
                        skipped = Some(note);
                    }
                    Checked::Fail(failure) => steps.fail(
                        CheckStep::AgentCommand,
                        check_text::agent_reason(id, &failure),
                    ),
                }
            } else {
                steps.skip(CheckStep::AgentCommand);
            }
        }
    }
    // A step left to the user or a call that is pending makes the result
    // pending; a check of the agent that could not run does not: the session
    // over MCP stays the proof, and the line says what was skipped.
    if steps.ok() {
        open.extend(
            rec.pending_user_steps
                .iter()
                .map(|step| check_text::pending_step(*step).to_owned()),
        );
    }
    let (result, reason) = match steps.failure {
        Some(reason) => (CheckResult::Fail, Some(reason)),
        None if open.is_empty() => (CheckResult::Pass, None),
        None => (CheckResult::UserStepsPending, None),
    };
    open.extend(skipped);
    CheckReport {
        agent: id,
        result,
        details: steps.details,
        reason,
        pending: open,
    }
}

/// The file that holds the entry of `agent`, as the check reads it: the one
/// the install record names, else the one the agent uses. `None` when nothing
/// names one (Claude Desktop with several profiles and none recorded): the
/// entry is then missing.
pub fn registration_file(env: &Env, agent: AgentId, rec: &AgentRecord) -> Option<PathBuf> {
    match agent {
        AgentId::ClaudeCode => Some(env.home().join(".claude.json")),
        AgentId::ClaudeDesktop => match recorded_json_file(rec, &["mcpServers", NAME]) {
            Some(file) => Some(file),
            None => match profiles(&env.dirs).as_slice() {
                [only] => Some(only.join(CONFIG_FILE)),
                _ => None,
            },
        },
        AgentId::Codex => Some(env.codex_home().join("config.toml")),
        AgentId::OpenCode => recorded_json_file(rec, &["mcp", "servers", NAME]).or_else(|| {
            let dir = OpenCode::config_dir(env);
            let jsonc = dir.join("opencode.jsonc");
            Some(if jsonc.is_file() {
                jsonc
            } else {
                dir.join("opencode.json")
            })
        }),
        AgentId::Antigravity => Some(Antigravity::mcp_file(env)),
    }
}

/// The registration in `file`, read with `parse` from the bytes on disk. A
/// missing file has no entry; any other read error is unreadable.
pub fn read_registration(
    file: &Path,
    parse: impl FnOnce(&[u8]) -> Result<Registration, RegistrationError>,
) -> Result<Registration, RegistrationError> {
    match std::fs::read(file) {
        Ok(bytes) => parse(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(RegistrationError::Missing),
        Err(_) => Err(RegistrationError::Unreadable),
    }
}

/// What one `opencode mcp list` said about the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// A line shows it connected (`✓ ragflow   connected`).
    Connected,
    /// A line names it, but not as connected.
    Listed,
    /// No line names it.
    Missing,
}

/// Finds the line of the server in the answer of `opencode mcp list`: the
/// mark `✓`, the name, then `connected`. A line that names the server without
/// that counts as listed; a path that merely contains the name does not count.
pub fn shown(text: &str) -> Shown {
    let mut result = Shown::Missing;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (mark, name) = (words.next(), words.next());
        if name != Some(NAME) {
            continue;
        }
        if mark == Some("\u{2713}") && words.any(|word| word == "connected") {
            return Shown::Connected;
        }
        result = Shown::Listed;
    }
    result
}

/// What the step of the command of an agent gave.
enum Checked {
    /// The agent sees the server as it should.
    Pass,
    /// The program of the agent is not there: the step did not run.
    Skipped {
        /// What the line says about it.
        note: String,
    },
    /// The agent does not see the server as it should.
    Fail(AgentFailure),
}

/// Step 3 for every agent but OpenCode: the command of the agent once, in the
/// home folder, with the program found on the `PATH` of the environment. The
/// program of the entry, `program`, is what the answer must name.
fn agent_command(env: &Env, id: AgentId, command: &CheckCommand, program: &Path) -> Checked {
    if id == AgentId::OpenCode {
        return poll(env, command);
    }
    let Some(invocation) = invocation_of(env, command) else {
        return Checked::Skipped {
            note: check_text::program_not_found(&command.invocation().program_name()),
        };
    };
    let name = invocation.program_name();
    match env.run(&invocation) {
        Err(RunError::NotFound { .. }) => Checked::Skipped {
            note: check_text::program_not_found(&name),
        },
        Err(error) => Checked::Fail(AgentFailure::CommandFailed {
            program: name,
            problem: CommandProblem::of(&error),
        }),
        Ok(out) => match reader(id)(&out, program, env.os()) {
            Ok(()) => Checked::Pass,
            Err(failure) => Checked::Fail(failure),
        },
    }
}

/// The call of `command` in the home folder, with the program as the `PATH`
/// of the environment resolves it (the rules of the host: `PATHEXT` on
/// Windows). `None` when the program is not there.
fn invocation_of(env: &Env, command: &CheckCommand) -> Option<Invocation> {
    let bare = command.invocation();
    let program = env.find_program(&bare.program_name()).or_else(|| {
        command
            .program
            .is_absolute()
            .then(|| command.program.clone())
    })?;
    Some(Invocation {
        program,
        ..bare.in_dir(env.home())
    })
}

/// Step 3 for OpenCode: `opencode mcp list` until the server shows as
/// connected or [`POLL_LIMIT`] passes. A missing entry counts as a failure only
/// after the limit, because the first answer of a new instance comes before its
/// background service started the servers. The clock is the environment's.
fn poll(env: &Env, command: &CheckCommand) -> Checked {
    let Some(mut invocation) = invocation_of(env, command) else {
        return Checked::Skipped {
            note: check_text::program_not_found(&command.invocation().program_name()),
        };
    };
    let clock = env.clock();
    let deadline = clock.now() + POLL_LIMIT;
    let mut listed = false;
    loop {
        let left = deadline.saturating_duration_since(clock.now());
        invocation.timeout = left.clamp(POLL_EVERY, DEFAULT_TIMEOUT);
        match env.run(&invocation) {
            Ok(out) => match shown(&out.stdout) {
                Shown::Connected => return Checked::Pass,
                Shown::Listed => listed = true,
                Shown::Missing => {}
            },
            Err(RunError::NotFound { program }) => {
                return Checked::Skipped {
                    note: check_text::program_not_found(&program.to_string_lossy()),
                };
            }
            // A call that failed or ran out of time is asked again.
            Err(_) => {}
        }
        if clock.now() >= deadline {
            return Checked::Fail(AgentFailure::NotConnectedInTime {
                listed,
                seconds: POLL_LIMIT.as_secs(),
            });
        }
        clock.sleep(POLL_EVERY);
    }
}

/// How the answer of the command of each agent is read. Desktop has no
/// command, and OpenCode is polled before a single answer is read.
fn reader(id: AgentId) -> fn(&CommandOutput, &Path, Os) -> Result<(), AgentFailure> {
    match id {
        AgentId::ClaudeCode => claude_code_get,
        AgentId::Codex => codex_list,
        AgentId::Antigravity => |out, _, _| agy_list(out),
        AgentId::ClaudeDesktop | AgentId::OpenCode => |_, _, _| Err(AgentFailure::UnexpectedAnswer),
    }
}

/// `claude mcp get ragflow`: exit 0 means Claude Code loaded its settings;
/// the answer must show the user scope, `Connected` and the program of the
/// entry with no argument. A non-zero exit with "No MCP server found" means
/// the settings loaded but the entry is not listed; any other non-zero exit
/// means the settings did not load.
fn claude_code_get(out: &CommandOutput, program: &Path, os: Os) -> Result<(), AgentFailure> {
    if !out.success() {
        let both = format!("{}\n{}", out.stdout, out.stderr).to_lowercase();
        return Err(if both.contains("no mcp server found") {
            AgentFailure::NotListed
        } else {
            AgentFailure::ConfigNotLoaded
        });
    }
    let (Some(scope), Some(status)) = (field(&out.stdout, "Scope"), field(&out.stdout, "Status"))
    else {
        return Err(AgentFailure::UnexpectedAnswer);
    };
    if !scope.starts_with("User config") {
        return Err(AgentFailure::WrongScope);
    }
    if !shows_connected(status) {
        return Err(AgentFailure::NotConnected);
    }
    let command = field(&out.stdout, "Command").unwrap_or("");
    let no_argument =
        field(&out.stdout, "Args").is_none_or(|args| args.is_empty() || args == "(none)");
    if same_program(command, program, os) && no_argument {
        Ok(())
    } else {
        Err(AgentFailure::WrongCommand)
    }
}

/// The value after `key:` on its own line of `claude mcp get`.
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

/// The tick Claude Code puts before `Connected`: `✔` (U+2714) where it trusts
/// the terminal with Unicode, the fallback `√` (U+221A) in other Windows
/// consoles and pipes, and `✓` (U+2713) as the same mark.
const CONNECTED_TICKS: [char; 3] = ['\u{2714}', '\u{221A}', '\u{2713}'];

/// Whether `status` is `✔ Connected` (or a fallback tick).
fn shows_connected(status: &str) -> bool {
    let mut chars = status.chars();
    chars
        .next()
        .is_some_and(|tick| CONNECTED_TICKS.contains(&tick))
        && chars.as_str().trim_start().starts_with("Connected")
}

/// `codex mcp list --json`: an array whose entry for the server must be
/// enabled and start, over stdio, the program of the entry with no argument.
/// The answer prints environment values unmasked: it is parsed in memory and
/// dropped. Any other exit means Codex did not load its settings.
fn codex_list(out: &CommandOutput, program: &Path, os: Os) -> Result<(), AgentFailure> {
    if !out.success() {
        return Err(AgentFailure::ConfigNotLoaded);
    }
    let Ok(Value::Array(servers)) = serde_json::from_str::<Value>(&out.stdout) else {
        return Err(AgentFailure::UnexpectedAnswer);
    };
    let Some(entry) = servers.iter().find(|server| server["name"] == NAME) else {
        return Err(AgentFailure::NotListed);
    };
    if entry["enabled"] != Value::Bool(true) {
        return Err(AgentFailure::Disabled);
    }
    let transport = &entry["transport"];
    let command = transport["command"].as_str().unwrap_or("");
    let no_argument = transport["args"]
        .as_array()
        .is_none_or(|args| args.is_empty());
    if same_program(command, program, os) && no_argument {
        Ok(())
    } else {
        Err(AgentFailure::WrongCommand)
    }
}

/// `agy mcp list`: a table (`NAME TYPE STATUS COMMAND/URL`) whose row for the
/// server must be `ragflow  stdio  enabled`, as the design says. A row of the
/// server with another type or status is not the entry as planned, and a path
/// that merely contains the name does not count. Any other exit means
/// Antigravity did not load its settings.
fn agy_list(out: &CommandOutput) -> Result<(), AgentFailure> {
    if !out.success() {
        return Err(AgentFailure::ConfigNotLoaded);
    }
    let row = out
        .stdout
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|words| words.first() == Some(&NAME));
    match row.as_deref() {
        None => Err(AgentFailure::NotListed),
        Some([_, kind, status, ..]) => match (*kind, *status) {
            ("stdio", "enabled") => Ok(()),
            ("stdio", "disabled") => Err(AgentFailure::Disabled),
            ("stdio", _) => Err(AgentFailure::UnexpectedAnswer),
            _ => Err(AgentFailure::WrongCommand),
        },
        Some(_) => Err(AgentFailure::UnexpectedAnswer),
    }
}

/// The registration of `agent` from its file on disk (step 1).
fn registration_of(
    env: &Env,
    agent: &dyn Agent,
    rec: &AgentRecord,
) -> Result<Registration, RegistrationError> {
    let id = agent.id();
    let file = registration_file(env, id, rec).ok_or(RegistrationError::Missing)?;
    read_registration(&file, |bytes| Registration::parse(id, bytes))
}

/// The file of the record's JSON entry at `pointer`, if the record has one.
fn recorded_json_file(rec: &AgentRecord, pointer: &[&str]) -> Option<PathBuf> {
    rec.managed.iter().find_map(|entry| match &entry.target {
        Target::JsonEntry {
            file,
            pointer: found,
            ..
        } if found
            .iter()
            .map(KeySegment::as_str)
            .eq(pointer.iter().copied()) =>
        {
            Some(file.clone())
        }
        _ => None,
    })
}

/// Tests of the check of one agent (ported from `check_tests.rs` and
/// `check_more_tests.rs` of mmhmem): per agent a pass, the agent not seeing
/// the server, settings that no longer load, the poll of OpenCode, the steps
/// left to the user, and what fails the first step. Temporary homes, the
/// scripted runner and a session that starts no server only.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::setup::agents::agent_of;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::check::SessionFailure;
    use crate::setup::check_text::RAGFLOW_DID_NOT_ANSWER;
    use crate::setup::edit::json as jedit;
    use crate::setup::plan::{ApplyReport, Change, Outcome, Plan};
    use crate::setup::plan_apply;
    use crate::setup::record::{InstallRecord, RecordStore};

    /// A key of RAGFlow, as an entry or an answer may hold one.
    const SECRET: &str = "ragflow-sk-check-secret-91c4";

    /// The scope `claude mcp get` prints for the user scope.
    const USER_SCOPE: &str = "User config (available in all your projects)";

    /// `Status:` of a server Claude Code reached.
    const CONNECTED: &str = "✔ Connected";

    /// What the session of a test answers.
    #[derive(Clone, PartialEq, Eq, Default)]
    enum Answer {
        /// Every step passed and RAGFlow answered.
        #[default]
        Pass,
        /// Every step passed, but RAGFlow did not answer.
        Pending,
        /// A step failed.
        Fail(SessionFailure),
    }

    /// The session over MCP without a server: it answers as told and records
    /// every entry it was given.
    #[derive(Default)]
    struct FakeProbe {
        answer: Mutex<Answer>,
        seen: Mutex<Vec<ServerEntry>>,
    }

    impl McpProbe for FakeProbe {
        fn probe(&self, entry: &ServerEntry) -> SessionReport {
            self.seen.lock().expect("probe lock").push(entry.clone());
            match self.answer.lock().expect("probe lock").clone() {
                Answer::Pass => SessionReport::passed_with(None),
                Answer::Pending => {
                    SessionReport::passed_with(Some(format!("{RAGFLOW_DID_NOT_ANSWER}HTTP 500")))
                }
                Answer::Fail(failure) => SessionReport::failed_with(failure),
            }
        }
    }

    impl FakeProbe {
        /// Every later session fails with `failure`.
        fn fail_with(&self, failure: SessionFailure) {
            *self.answer.lock().expect("probe lock") = Answer::Fail(failure);
        }

        /// Every later session has RAGFlow not answering.
        fn pend(&self) {
            *self.answer.lock().expect("probe lock") = Answer::Pending;
        }

        /// The entries the sessions were given, in order.
        fn seen(&self) -> Vec<ServerEntry> {
            self.seen.lock().expect("probe lock").clone()
        }
    }

    /// A temporary home with a record store, the installed binary and the
    /// settings file the agents are planned with.
    struct Rig {
        home: TestHome,
        store: RecordStore,
        record: InstallRecord,
        binary: PathBuf,
        settings: PathBuf,
        probe: Arc<FakeProbe>,
        runs: u32,
    }

    fn rig() -> Rig {
        let home = TestHome::new(Os::Linux);
        let store = RecordStore::new(home.dir.path().join("state"));
        let binary = home.bin().join("ragflow-claude-mcp");
        let settings = home.home().join("ragflow-mcp").join("config.json");
        Rig {
            home,
            store,
            record: InstallRecord::new(),
            binary,
            settings,
            probe: Arc::default(),
            runs: 0,
        }
    }

    impl Rig {
        /// Plans `id` against its record and applies it; every part must apply.
        fn install(&mut self, id: AgentId) {
            let agent = agent_of(id);
            let changes = agent
                .plan(&self.home.env, &self.binary, &self.settings, self.rec(id))
                .expect("planned");
            self.apply(changes);
        }

        /// Applies `changes`; every part must apply.
        fn apply(&mut self, changes: Vec<Change>) -> ApplyReport {
            self.runs += 1;
            let run = UtcTimestamp::try_from(format!("2026-12-16T09:{:02}:00Z", self.runs))
                .expect("a valid time");
            let report = plan_apply::apply(&Plan { run, changes }, &self.store, &mut self.record);
            for agent in &report.agents {
                assert_eq!(agent.outcome, Outcome::Applied, "{:?}", agent.scope);
            }
            report
        }

        /// The record entry of `id`, if any.
        fn rec(&self, id: AgentId) -> Option<&AgentRecord> {
            self.record.agents.get(&id)
        }

        /// The record entry of `id` as the checker stores it: with the steps
        /// left to the user.
        fn entry(&self, id: AgentId) -> AgentRecord {
            let mut rec: AgentRecord = self.rec(id).cloned().unwrap_or_default();
            rec.pending_user_steps = agent_of(id).pending_steps();
            rec
        }

        /// The check of `id` against what the installer put in place.
        fn check(&self, id: AgentId, rec: &AgentRecord) -> CheckReport {
            let agent = agent_of(id);
            let planned = Registration::planned(&self.binary, &self.settings);
            check_agent(
                &self.home.env,
                self.probe.as_ref(),
                agent.as_ref(),
                rec,
                Some(&planned),
            )
        }

        /// The one profile of Claude Desktop, created.
        fn desktop_profile(&self) -> PathBuf {
            let profile = self.home.home().join(".config").join("Claude");
            std::fs::create_dir_all(&profile).expect("the profile of Desktop");
            profile
        }

        /// The file of the entry of `id`, as the check reads it.
        fn file(&self, id: AgentId) -> PathBuf {
            registration_file(&self.home.env, id, &self.entry(id)).expect("a file for the entry")
        }
    }

    /// The outcome of `step` in `report`; every step is reported.
    fn outcome(report: &CheckReport, step: CheckStep) -> StepOutcome {
        report
            .details
            .iter()
            .find(|detail| detail.step == step)
            .map(|detail| detail.outcome)
            .expect("every step is reported")
    }

    /// The captured `claude mcp get ragflow` (Claude Code 2.1.317) for the
    /// program of the test, with `scope` and `status`.
    fn claude_get(binary: &Path, scope: &str, status: &str) -> String {
        format!(
            "ragflow:\n  Scope: {scope}\n  Status: {status}\n  Type: stdio\n  Command: {}\n  Environment:\n\nTo remove this server, run: claude mcp remove ragflow -s user\n",
            binary.display()
        )
    }

    /// The captured `codex mcp list --json` (Codex 0.177.4) for the program
    /// of the test. Its environment holds a key, as the real command prints it.
    fn codex_list(binary: &Path) -> Value {
        json!([{
            "name": "ragflow",
            "enabled": true,
            "disabled_reason": null,
            "transport": {
                "type": "stdio",
                "command": binary.to_string_lossy(),
                "args": [],
                "env": {"RAGFLOW_API_KEY": SECRET},
                "env_vars": [],
                "cwd": null
            },
            "startup_timeout_sec": null,
            "tool_timeout_sec": null,
            "auth_status": "unsupported"
        }])
    }

    /// The captured `agy mcp list` (Antigravity 1.5.9) for the program of the
    /// test.
    fn agy_list(binary: &Path) -> String {
        format!(
            "NAME    TYPE   STATUS   COMMAND/URL\nragflow  stdio  enabled  {}\n",
            binary.display()
        )
    }

    /// The `opencode mcp list` of a warm instance (OpenCode 2.4.4).
    const OPENCODE_CONNECTED: &str = "✓ ragflow        connected\n✓ other         connected";

    /// The first `opencode mcp list` of a new instance.
    const OPENCODE_NONE: &str = "No MCP servers configured";

    #[test]
    fn claude_code_passes_with_the_user_scope_connected_and_the_program_of_the_entry() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        let get = claude_get(&rig.binary, USER_SCOPE, CONNECTED);
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok(&get)]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));

        assert_eq!(report.result, CheckResult::Pass);
        assert_eq!(report.line(), "Claude Code: OK");
        assert!(report.reason.is_none() && report.pending.is_empty());
        for step in [
            CheckStep::Registration,
            CheckStep::Handshake,
            CheckStep::ToolsList,
            CheckStep::ListDatasets,
            CheckStep::AgentCommand,
        ] {
            assert_eq!(outcome(&report, step), StepOutcome::Pass, "{step:?}");
        }
        // The session started the server as the entry of the file says it.
        let seen = rig.probe.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].command, rig.binary);
        assert_eq!(
            seen[0].env,
            [(
                "RAGFLOW_CONFIG_PATH".to_owned(),
                rig.settings.to_string_lossy().into_owned()
            )]
        );
        // The command of the agent ran once, from the home folder, with 30 seconds.
        let calls = rig.home.runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args, ["mcp", "get", "ragflow"]);
        assert_eq!(calls[0].cwd.as_deref(), Some(rig.home.home()));
        assert_eq!(calls[0].timeout, DEFAULT_TIMEOUT);
    }

    /// Claude Code 2.1.302 without Windows Terminal prints `√ Connected`
    /// (U+221A); `✓` is the same mark. Anything else is not connected.
    #[test]
    fn claude_code_accepts_the_console_fallback_tick() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        for (status, passes) in [
            ("√ Connected", true),
            ("✓ Connected", true),
            ("√ Connecting…", false),
            ("× Failed to connect", false),
            ("Connected", false),
        ] {
            let get = claude_get(&rig.binary, USER_SCOPE, status);
            rig.home
                .runner
                .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok(&get)]);
            let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
            assert_eq!(
                report.result == CheckResult::Pass,
                passes,
                "{status}: {}",
                report.line()
            );
        }
    }

    #[test]
    fn claude_code_failures_say_what_is_wrong() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        let other = rig.binary.with_file_name("old-ragflow-claude-mcp");
        let with_argument = claude_get(&rig.binary, USER_SCOPE, CONNECTED)
            .replace("  Environment:", "  Args: serve\n  Environment:");
        let no_argument_line = claude_get(&rig.binary, USER_SCOPE, CONNECTED)
            .replace("  Environment:", "  Args: (none)\n  Environment:");
        let cases = [
            (
                claude_get(&rig.binary, USER_SCOPE, "✘ Failed to connect"),
                "Claude Code: failed, Claude Code lists ragflow but could not connect to it",
            ),
            (
                claude_get(
                    &rig.binary,
                    "Local config (private to you in this project)",
                    CONNECTED,
                ),
                "Claude Code: failed, Claude Code uses a ragflow entry from a project or local setting instead of your user settings",
            ),
            (
                claude_get(&other, USER_SCOPE, CONNECTED),
                "Claude Code: failed, Claude Code starts a different program for ragflow than the one this installer put in place",
            ),
            (
                with_argument,
                "Claude Code: failed, Claude Code starts a different program for ragflow than the one this installer put in place",
            ),
            (
                "something else\n".to_owned(),
                "Claude Code: failed, Claude Code answered in a form this installer does not understand",
            ),
        ];
        for (get, line) in cases {
            rig.home
                .runner
                .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok(&get)]);
            let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
            assert_eq!(report.result, CheckResult::Fail, "{line}");
            assert_eq!(report.line(), line);
            assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Fail);
            assert_eq!(
                outcome(&report, CheckStep::ListDatasets),
                StepOutcome::Pass,
                "the steps before passed"
            );
            assert_eq!(report.pending, Vec::<String>::new());
        }
        // `Args: (none)` is the entry without an argument, as the installer writes it.
        rig.home.runner.on(
            "claude",
            &["mcp", "get", "ragflow"],
            vec![Reply::ok(&no_argument_line)],
        );
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Pass, "{}", report.line());
    }

    #[test]
    fn claude_code_not_listed_and_settings_that_do_not_load() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        let missing = Reply::exit(1, "", "No MCP server found with name: ragflow\n");
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![missing]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(
            report.line(),
            "Claude Code: failed, Claude Code does not list ragflow among its MCP servers"
        );
        let broken = Reply::exit(1, "", "Invalid settings in ~/.claude.json\n");
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![broken]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Claude Code: failed, Claude Code could not load its settings after the change"
        );
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Fail);
    }

    #[test]
    fn a_command_that_did_not_answer_fails_its_step() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![Reply::TimedOut]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Claude Code: failed, the claude program did not answer within 30 seconds"
        );
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Fail);
        assert_eq!(
            outcome(&report, CheckStep::Registration),
            StepOutcome::Pass,
            "the check comes up to the command"
        );
    }

    #[test]
    fn without_its_program_the_step_of_the_agent_is_skipped_and_the_line_says_so() {
        let mut rig = rig();
        rig.install(AgentId::ClaudeCode);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Pass);
        assert_eq!(
            report.line(),
            "Claude Code: OK, but claude was not found, so the check of the agent itself was skipped"
        );
        assert_eq!(
            outcome(&report, CheckStep::AgentCommand),
            StepOutcome::Skipped
        );
        assert!(rig.home.runner.calls().is_empty(), "no command ran");
    }

    #[test]
    fn codex_passes_and_its_env_values_never_appear() {
        let mut rig = rig();
        rig.home.install_program("codex");
        rig.install(AgentId::Codex);
        let listed = codex_list(&rig.binary).to_string();
        rig.home.runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::ok(&listed)],
        );
        let report = rig.check(AgentId::Codex, &rig.entry(AgentId::Codex));
        assert_eq!(report.result, CheckResult::UserStepsPending);
        assert_eq!(report.line(), "Codex: set up, approve the server in Codex");
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Pass);
        let mut approved = rig.entry(AgentId::Codex);
        approved.pending_user_steps.clear();
        assert_eq!(rig.check(AgentId::Codex, &approved).line(), "Codex: OK");

        let other = rig.binary.with_file_name("old-ragflow-claude-mcp");
        let mut disabled = codex_list(&rig.binary);
        disabled[0]["enabled"] = json!(false);
        let mut elsewhere = codex_list(&rig.binary);
        elsewhere[0]["transport"]["command"] = json!(other.to_string_lossy());
        let mut with_argument = codex_list(&rig.binary);
        with_argument[0]["transport"]["args"] = json!(["serve"]);
        let wrong = "Codex: failed, Codex starts a different program for ragflow than the one this installer put in place";
        let cases = [
            (
                disabled.to_string(),
                "Codex: failed, ragflow is switched off in Codex",
            ),
            (
                "[]".to_owned(),
                "Codex: failed, Codex does not list ragflow among its MCP servers",
            ),
            (elsewhere.to_string(), wrong),
            (with_argument.to_string(), wrong),
            (
                "{\"secret\": 1".to_owned(),
                "Codex: failed, Codex answered in a form this installer does not understand",
            ),
        ];
        for (list, line) in cases {
            // The real command prints env values unmasked, also on an error.
            rig.home.runner.on(
                "codex",
                &["mcp", "list", "--json"],
                vec![Reply::exit(0, &list, SECRET)],
            );
            let report = rig.check(AgentId::Codex, &rig.entry(AgentId::Codex));
            assert_eq!(report.result, CheckResult::Fail);
            assert_eq!(report.line(), line);
            for shown in [format!("{report:?}"), report.line()] {
                assert!(!shown.contains(SECRET), "{shown}");
            }
        }
        let calls = format!("{:?}", rig.home.runner.calls());
        assert!(!calls.contains(SECRET));
    }

    #[test]
    fn codex_settings_that_do_not_load_fail_its_step() {
        let mut rig = rig();
        rig.home.install_program("codex");
        rig.install(AgentId::Codex);
        rig.home.runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::exit(1, "", "Error: config.toml line 3")],
        );
        let report = rig.check(AgentId::Codex, &rig.entry(AgentId::Codex));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Codex: failed, Codex could not load its settings after the change"
        );
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Fail);
    }

    #[test]
    fn opencode_is_polled_until_the_server_shows_connected() {
        let mut rig = rig();
        rig.home.install_program("opencode");
        rig.install(AgentId::OpenCode);
        // The race: the first answer comes before the background service
        // started the servers.
        rig.home.runner.on(
            "opencode",
            &["mcp", "list"],
            vec![Reply::ok(OPENCODE_NONE), Reply::ok(OPENCODE_CONNECTED)],
        );
        let report = rig.check(AgentId::OpenCode, &rig.entry(AgentId::OpenCode));
        assert_eq!(report.result, CheckResult::Pass, "{}", report.line());
        assert_eq!(report.line(), "OpenCode: OK");
        let lists: Vec<Invocation> = rig
            .home
            .runner
            .calls()
            .into_iter()
            .filter(|call| call.args == ["mcp", "list"])
            .collect();
        assert_eq!(lists.len(), 2);
        for call in &lists {
            assert_eq!(call.cwd.as_deref(), Some(rig.home.home()));
        }
        assert_eq!(rig.home.clock.slept(), Duration::from_secs(1));
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Pass);
    }

    #[test]
    fn opencode_that_never_shows_the_server_fails_after_thirty_seconds() {
        let mut rig = rig();
        rig.home.install_program("opencode");
        rig.install(AgentId::OpenCode);
        let never = vec![Reply::ok(OPENCODE_NONE)];
        rig.home.runner.on("opencode", &["mcp", "list"], never);
        let report = rig.check(AgentId::OpenCode, &rig.entry(AgentId::OpenCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "OpenCode: failed, OpenCode did not show ragflow within 30 seconds"
        );
        assert_eq!(rig.home.clock.slept(), Duration::from_secs(30));
        assert_eq!(
            rig.home.runner.args_of("opencode").len(),
            31,
            "one call a second, the last one at the limit"
        );

        let listed = vec![Reply::ok("✗ ragflow  failed\n")];
        rig.home.runner.on("opencode", &["mcp", "list"], listed);
        let report = rig.check(AgentId::OpenCode, &rig.entry(AgentId::OpenCode));
        assert_eq!(
            report.line(),
            "OpenCode: failed, OpenCode lists ragflow but did not connect to it within 30 seconds"
        );

        // A call that fails or runs out of time is asked again.
        rig.home.runner.on(
            "opencode",
            &["mcp", "list"],
            vec![Reply::TimedOut, Reply::ok(OPENCODE_CONNECTED)],
        );
        let report = rig.check(AgentId::OpenCode, &rig.entry(AgentId::OpenCode));
        assert_eq!(report.result, CheckResult::Pass, "{}", report.line());
    }

    #[test]
    fn the_line_of_opencode_is_read_by_its_words() {
        assert_eq!(shown(OPENCODE_CONNECTED), Shown::Connected);
        assert_eq!(shown(OPENCODE_NONE), Shown::Missing);
        assert_eq!(shown("✗ ragflow  failed"), Shown::Listed);
        assert_eq!(shown("✓ ragflowprobe connected"), Shown::Missing);
        assert_eq!(
            shown("✓ other  connected C:\\tools\\ragflow-claude-mcp.exe"),
            Shown::Missing,
            "a path that contains the name does not count"
        );
        assert_eq!(shown(""), Shown::Missing);
    }

    #[test]
    fn antigravity_lists_the_server_or_does_not() {
        let mut rig = rig();
        rig.home.install_program("agy");
        rig.install(AgentId::Antigravity);
        let listed = agy_list(&rig.binary);
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(&listed)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(report.result, CheckResult::Pass);
        assert_eq!(report.line(), "Antigravity: OK");

        let empty = "No MCP servers configured.\n";
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(empty)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            "Antigravity: failed, Antigravity does not list ragflow among its MCP servers"
        );

        let other = "NAME    TYPE   STATUS   COMMAND/URL\nother   stdio  enabled  C:\\tools\\ragflow-claude-mcp.exe\n";
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(other)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            "Antigravity: failed, Antigravity does not list ragflow among its MCP servers",
            "a path that contains the name does not count"
        );

        let broken = Reply::exit(1, "", "could not read the config\n");
        rig.home.runner.on("agy", &["mcp", "list"], vec![broken]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            "Antigravity: failed, Antigravity could not load its settings after the change"
        );
    }

    #[test]
    fn antigravity_refuses_a_row_that_is_disabled_or_of_another_type() {
        let mut rig = rig();
        rig.home.install_program("agy");
        rig.install(AgentId::Antigravity);
        let binary = rig.binary.clone();
        let table = move |kind: &str, status: &str| {
            format!(
                "NAME    TYPE   STATUS   COMMAND/URL\nragflow  {kind}  {status}  {}\n",
                binary.display()
            )
        };

        let disabled = table("stdio", "disabled");
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(&disabled)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            "Antigravity: failed, ragflow is switched off in Antigravity"
        );

        let other_type = table("sse", "enabled");
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(&other_type)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            concat!(
                "Antigravity: failed, Antigravity starts a different program ",
                "for ragflow than the one this installer put in place"
            )
        );

        let unknown = table("stdio", "pending");
        rig.home
            .runner
            .on("agy", &["mcp", "list"], vec![Reply::ok(&unknown)]);
        let report = rig.check(AgentId::Antigravity, &rig.entry(AgentId::Antigravity));
        assert_eq!(
            report.line(),
            concat!(
                "Antigravity: failed, Antigravity answered in a form this ",
                "installer does not understand"
            )
        );
    }

    #[test]
    fn claude_desktop_has_no_command_and_keeps_its_restart_pending() {
        let mut rig = rig();
        rig.desktop_profile();
        rig.install(AgentId::ClaudeDesktop);
        let report = rig.check(AgentId::ClaudeDesktop, &rig.entry(AgentId::ClaudeDesktop));
        assert_eq!(report.result, CheckResult::UserStepsPending);
        assert_eq!(
            report.line(),
            "Claude Desktop: set up, restart Claude Desktop"
        );
        assert_eq!(report.pending, ["restart Claude Desktop"]);
        assert_eq!(
            outcome(&report, CheckStep::AgentCommand),
            StepOutcome::Skipped
        );
        assert!(rig.home.runner.calls().is_empty(), "Desktop has no command");

        // Without the step in the record, nothing is left to do.
        let mut restarted = rig.entry(AgentId::ClaudeDesktop);
        restarted.pending_user_steps.clear();
        let report = rig.check(AgentId::ClaudeDesktop, &restarted);
        assert_eq!(report.result, CheckResult::Pass);
        assert_eq!(report.line(), "Claude Desktop: OK");
    }

    #[test]
    fn an_unreadable_settings_file_fails_the_registration_step_and_runs_no_command() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        std::fs::write(rig.file(AgentId::ClaudeCode), "{ not json").expect("broken file");
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok("")]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Claude Code: failed, the agent's settings file could not be read"
        );
        assert_eq!(outcome(&report, CheckStep::Registration), StepOutcome::Fail);
        for step in [
            CheckStep::Handshake,
            CheckStep::ToolsList,
            CheckStep::ListDatasets,
            CheckStep::AgentCommand,
        ] {
            assert_eq!(outcome(&report, step), StepOutcome::Skipped, "{step:?}");
        }
        assert!(rig.home.runner.calls().is_empty(), "no command ran");
        assert!(rig.probe.seen().is_empty(), "no session ran");
    }

    #[test]
    fn a_missing_entry_fails_the_registration_step() {
        let rig = rig();
        let missing = "Claude Code: failed, the agent's settings have no entry for ragflow";
        // No file at all.
        let report = rig.check(AgentId::ClaudeCode, &AgentRecord::default());
        assert_eq!(report.line(), missing);
        // A file without the entry.
        rig.home.write(&[".claude.json"], "{\"mcpServers\": {}}\n");
        let report = rig.check(AgentId::ClaudeCode, &AgentRecord::default());
        assert_eq!(report.line(), missing);
        // The entry switched off in Codex.
        rig.home.write(
            &[".codex", "config.toml"],
            "[mcp_servers.ragflow]\ncommand = \"x\"\nenabled = false\n",
        );
        let report = rig.check(AgentId::Codex, &AgentRecord::default());
        assert_eq!(
            report.line(),
            "Codex: failed, ragflow is switched off in the agent's settings"
        );
        // An entry that gives the server an argument.
        rig.home.write(
            &[".codex", "config.toml"],
            "[mcp_servers.ragflow]\ncommand = \"x\"\nargs = [\"serve\"]\n",
        );
        let report = rig.check(AgentId::Codex, &AgentRecord::default());
        assert_eq!(
            report.line(),
            "Codex: failed, ragflow's entry in the agent's settings gives the server an argument, and the server takes none"
        );
        // Claude Desktop with two profiles and none recorded.
        rig.desktop_profile();
        let second = rig
            .home
            .home()
            .join("Library")
            .join("Application Support")
            .join("Claude");
        std::fs::create_dir_all(&second).expect("the second profile");
        let report = rig.check(AgentId::ClaudeDesktop, &AgentRecord::default());
        assert_eq!(
            report.line(),
            "Claude Desktop: failed, the agent's settings have no entry for ragflow"
        );
        assert!(rig.probe.seen().is_empty(), "no session ran");
    }

    #[test]
    fn a_session_that_fails_skips_the_command_of_the_agent() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        rig.probe.fail_with(SessionFailure::ExitedEarly {
            step: CheckStep::Handshake,
        });
        let get = claude_get(&rig.binary, USER_SCOPE, CONNECTED);
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok(&get)]);
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Claude Code: failed, the server stopped right after it started"
        );
        assert_eq!(
            report.details,
            [
                detail(CheckStep::Registration, StepOutcome::Pass),
                detail(CheckStep::Handshake, StepOutcome::Fail),
                detail(CheckStep::ToolsList, StepOutcome::Skipped),
                detail(CheckStep::ListDatasets, StepOutcome::Skipped),
                detail(CheckStep::AgentCommand, StepOutcome::Skipped),
            ]
        );
        assert!(
            rig.home.runner.calls().is_empty(),
            "the command did not run"
        );
    }

    #[test]
    fn a_pending_call_goes_on_to_the_command_and_is_pending() {
        let mut rig = rig();
        rig.home.install_program("codex");
        rig.install(AgentId::Codex);
        rig.probe.pend();
        let listed = codex_list(&rig.binary).to_string();
        rig.home.runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::ok(&listed)],
        );
        let report = rig.check(AgentId::Codex, &rig.entry(AgentId::Codex));
        assert_eq!(report.result, CheckResult::UserStepsPending);
        assert_eq!(
            report.line(),
            "Codex: set up, RAGFlow did not answer: HTTP 500; approve the server in Codex"
        );
        assert_eq!(outcome(&report, CheckStep::ListDatasets), StepOutcome::Pass);
        assert_eq!(outcome(&report, CheckStep::AgentCommand), StepOutcome::Pass);

        // A command of the agent that fails then fails the agent.
        rig.home
            .runner
            .on("codex", &["mcp", "list", "--json"], vec![Reply::ok("[]")]);
        let report = rig.check(AgentId::Codex, &rig.entry(AgentId::Codex));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Codex: failed, Codex does not list ragflow among its MCP servers"
        );
    }

    #[test]
    fn an_entry_that_is_another_server_fails_the_registration_step() {
        let mut rig = rig();
        rig.home.install_program("claude");
        rig.install(AgentId::ClaudeCode);
        let get = claude_get(&rig.binary, USER_SCOPE, CONNECTED);
        rig.home
            .runner
            .on("claude", &["mcp", "get", "ragflow"], vec![Reply::ok(&get)]);
        let file = rig.file(AgentId::ClaudeCode);
        let other = "the entry changed outside the installer".to_owned();
        let text = String::from_utf8(std::fs::read(&file).expect("file")).expect("UTF-8");
        let rewritten = jedit::set(&text, &["mcpServers", "ragflow", "command"], &json!(other))
            .expect("edited");
        std::fs::write(&file, rewritten).expect("written");
        let report = rig.check(AgentId::ClaudeCode, &rig.entry(AgentId::ClaudeCode));
        assert_eq!(report.result, CheckResult::Fail);
        assert_eq!(
            report.line(),
            "Claude Code: failed, ragflow's entry in the agent's settings does not start the program and the settings file this installer put in place"
        );
        assert_eq!(outcome(&report, CheckStep::Registration), StepOutcome::Fail);
        assert!(rig.probe.seen().is_empty(), "no session ran");
        assert!(rig.home.runner.calls().is_empty(), "no command ran");

        // Without a planned registration (the record holds neither the binary
        // nor the settings file), the session runs on what the file says, and
        // the answer of the agent must name the program of the file.
        let agent = agent_of(AgentId::ClaudeCode);
        let of_the_file = claude_get(Path::new(&other), USER_SCOPE, CONNECTED);
        rig.home.runner.on(
            "claude",
            &["mcp", "get", "ragflow"],
            vec![Reply::ok(&of_the_file)],
        );
        let report = check_agent(
            &rig.home.env,
            rig.probe.as_ref(),
            agent.as_ref(),
            &rig.entry(AgentId::ClaudeCode),
            None,
        );
        assert_eq!(report.result, CheckResult::Pass, "{}", report.line());
        assert_eq!(rig.probe.seen()[0].command, PathBuf::from(other));
    }

    #[test]
    fn the_registration_file_comes_from_the_record_else_from_the_agent() {
        let mut rig = rig();
        let env = rig.home.env.clone();
        let home = rig.home.home().to_path_buf();
        let none = AgentRecord::default();
        // The fixed places of three agents.
        assert_eq!(
            registration_file(&env, AgentId::ClaudeCode, &none),
            Some(home.join(".claude.json"))
        );
        assert_eq!(
            registration_file(&env, AgentId::Codex, &none),
            Some(home.join(".codex").join("config.toml"))
        );
        assert_eq!(
            registration_file(&env, AgentId::Antigravity, &none),
            Some(home.join(".gemini").join("config").join("mcp_config.json"))
        );
        // OpenCode: `opencode.jsonc` when it exists, else `opencode.json`;
        // with a record, the file the record names.
        let config = home.join(".config").join("opencode");
        rig.home
            .write(&[".config", "opencode", "opencode.jsonc"], "{}\n");
        assert_eq!(
            registration_file(&env, AgentId::OpenCode, &none),
            Some(config.join("opencode.jsonc"))
        );
        std::fs::remove_file(config.join("opencode.jsonc")).expect("removed");
        assert_eq!(
            registration_file(&env, AgentId::OpenCode, &none),
            Some(config.join("opencode.json"))
        );
        rig.home
            .write(&[".config", "opencode", "opencode.jsonc"], "{}\n");
        rig.install(AgentId::OpenCode);
        assert_eq!(
            registration_file(&env, AgentId::OpenCode, &rig.entry(AgentId::OpenCode)),
            Some(config.join("opencode.jsonc"))
        );
        // Claude Desktop: the recorded profile, else the only one, else none.
        let profile = rig.desktop_profile();
        assert_eq!(
            registration_file(&env, AgentId::ClaudeDesktop, &none),
            Some(profile.join(CONFIG_FILE))
        );
        rig.install(AgentId::ClaudeDesktop);
        let second = home
            .join("Library")
            .join("Application Support")
            .join("Claude");
        std::fs::create_dir_all(&second).expect("the second profile");
        assert!(registration_file(&env, AgentId::ClaudeDesktop, &none).is_none());
        assert_eq!(
            registration_file(
                &env,
                AgentId::ClaudeDesktop,
                &rig.entry(AgentId::ClaudeDesktop)
            ),
            Some(profile.join(CONFIG_FILE))
        );
    }

    /// One step's outcome, as the details of a report hold it.
    fn detail(step: CheckStep, outcome: StepOutcome) -> CheckDetail {
        CheckDetail { step, outcome }
    }

    #[test]
    fn last_check_holds_the_time_the_result_and_the_details() {
        let at = UtcTimestamp::try_from("2026-12-16T10:00:00Z".to_owned()).expect("time");
        let report = CheckReport {
            agent: AgentId::Codex,
            result: CheckResult::Pass,
            details: vec![detail(CheckStep::Registration, StepOutcome::Pass)],
            reason: None,
            pending: Vec::new(),
        };
        assert!(report.passed());
        assert_eq!(
            report.last_check(at.clone()),
            LastCheck {
                at,
                result: CheckResult::Pass,
                details: report.details.clone()
            }
        );
        assert_eq!(report.line(), "Codex: OK");
        let failed = CheckReport {
            reason: Some("the server did not answer in 20 seconds".to_owned()),
            result: CheckResult::Fail,
            ..report
        };
        assert!(!failed.passed());
        assert_eq!(
            failed.line(),
            "Codex: failed, the server did not answer in 20 seconds"
        );
    }
}
