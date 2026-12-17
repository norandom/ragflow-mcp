//! Ported from mmhmem, `src/setup/verify.rs` of that project (Apache-2.0; task
//! 5.2): the check of every agent after an apply, and the rollback.
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.5 and
//! criterion 7.7), criterion 4.4 (the rollback), criterion 6.5 (the last check
//! in the record) and criterion 5.9 (the code); design.md §8.
//!
//! [`Checker::run`] checks the agents of a run, in the order of
//! [`DISPLAY_ORDER`]: each agent given whose part of the plan was applied, or
//! had nothing to change. An agent the apply skipped, or rolled back already, is
//! not checked: nothing of theirs changed. Per agent, the check runs on the
//! record entry as it will be stored, with the agent's steps left to the user.
//! Then:
//!
//! - **Passed, or passed with steps pending:** the entry is stored with its
//!   `last_check` (the time, the result and the details of every step) and the
//!   record is saved. A pending step never rolls anything back. The time is
//!   the wall clock ([`UtcTimestamp::now`]): the clock of `Env` gives an
//!   `Instant`, for waiting (the poll of OpenCode), which cannot name a UTC
//!   time.
//! - **Failed after this run changed files of the agent:**
//!   [`rollback_agent`] restores every file of the agent from the backups of
//!   the run, newest first, and puts its record entries back as they were (a
//!   new agent leaves no entry), because what is installed again is the old
//!   setup this check did not test (criterion 4.4). The line says
//!   `your settings were restored`.
//! - **Failed with no file changed in this run:** the entry is stored with the
//!   failed `last_check`, and nothing is restored.
//!
//! [`Checker::run_check`] is "check again" (criterion 7.7): the same check for
//! the agents the record holds, no rollback, and no file of an agent changes;
//! only the record receives the last check.
//!
//! [`VerifyReport`] holds one line per checked agent (criterion 7.5) and the
//! code of the run: 0 when every agent passed or is pending, else 1
//! (criterion 5.9). A record that could not be saved is a line and an error
//! of its own: the files of the agents are as the check left them.

use crate::setup::agents::{Agent, AgentId, DISPLAY_ORDER, Env, find_agent};
use crate::setup::check_agent::{CheckReport, McpProbe, check_agent};
use crate::setup::check_registration::Registration;
use crate::setup::check_text;
use crate::setup::plan::{ApplyReport, Outcome, RollbackError};
use crate::setup::plan_apply::rollback_agent;
use crate::setup::record::{
    AgentRecord, CheckResult, InstallRecord, RecordStore, Scope, UtcTimestamp,
};

/// What happened to the files of an agent after its check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rollback {
    /// The check did not fail; nothing was restored.
    NotNeeded,
    /// The check failed, but no file of the agent had changed: nothing to
    /// restore.
    NothingToRestore,
    /// Every file of the agent was restored and its record entry put back.
    Restored,
    /// Some files could not be restored (one line per file, no contents).
    Incomplete {
        /// The files that could not be restored.
        problems: Vec<String>,
    },
}

/// The check of one agent and what followed from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentVerdict {
    /// Whose.
    pub scope: Scope,
    /// The check, when the agent was checked in this run (`None` for an agent
    /// of the list that was not: the apply skipped it, or the record does not
    /// hold it).
    pub report: Option<CheckReport>,
    /// Whether the files of the agent were restored.
    pub rollback: Rollback,
}

impl AgentVerdict {
    /// The agent, when the verdict is one of an agent (every verdict of a
    /// run is).
    pub fn id(&self) -> Option<AgentId> {
        match self.scope {
            Scope::Agent(id) => Some(id),
            Scope::Install => None,
        }
    }

    /// The lines to show: the line of the check, or, for a failed check, the
    /// line that says whether the settings were restored. Nothing for an agent
    /// that was not checked.
    pub fn lines(&self) -> Vec<String> {
        let Some(report) = &self.report else {
            return Vec::new();
        };
        let Some(id) = self.id() else {
            return vec![report.line()];
        };
        let reason = report.reason.as_deref().unwrap_or_default();
        match &self.rollback {
            Rollback::Restored if report.result == CheckResult::Fail => {
                vec![check_text::failed_and_restored(id, reason)]
            }
            Rollback::Incomplete { problems } if report.result == CheckResult::Fail => {
                vec![check_text::failed_and_not_restored(id, reason, problems)]
            }
            _ => vec![report.line()],
        }
    }
}

/// The result of [`Checker::run`] and [`Checker::run_check`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyReport {
    /// One line per checked agent, in the order of [`DISPLAY_ORDER`], then a
    /// line for each record that could not be saved.
    pub lines: Vec<String>,
    /// One verdict per agent of the list, in the order of [`DISPLAY_ORDER`].
    pub agents: Vec<AgentVerdict>,
    /// 0 when every checked agent passed or is pending, else 1 (criterion 5.9).
    pub code: u8,
    /// Why the record could not be saved, once per attempt (the text of the
    /// error: a path and fixed words, no contents).
    pub record_errors: Vec<String>,
}

impl VerifyReport {
    /// The verdict of `scope`, if the list holds it.
    pub fn agent(&self, scope: Scope) -> Option<&AgentVerdict> {
        self.agents.iter().find(|verdict| verdict.scope == scope)
    }

    /// Every checked agent passed or is pending.
    pub fn passed(&self) -> bool {
        self.agents
            .iter()
            .filter_map(|verdict| verdict.report.as_ref())
            .all(|report| report.result != CheckResult::Fail)
    }
}

/// Runs the checks of one run of the installer.
pub struct Checker<'a> {
    /// The environment of the agents: their folders, their own commands and
    /// the clock of the poll.
    pub env: &'a Env,
    /// Where the record is saved.
    pub store: &'a RecordStore,
    /// The session over MCP of the check:
    /// [`ServerProbe`](crate::setup::check_agent::ServerProbe), or a double in
    /// tests.
    pub probe: &'a dyn McpProbe,
}

impl Checker<'_> {
    /// Checks every agent of `agents` whose part of the plan `applied` did not
    /// skip or roll back, stores the results in `record` (saved through the
    /// store), and rolls back each agent whose check failed after this run
    /// changed its files (the module comment). `agents` are the agents the user
    /// chose; `applied` is updated with the rollbacks. The entry of an agent
    /// must start the binary and the settings file the record names
    /// (`binary` and `settings_file`); nothing runs for one that does not.
    pub fn run(
        &self,
        agents: &[Box<dyn Agent>],
        applied: &mut ApplyReport,
        record: &mut InstallRecord,
    ) -> VerifyReport {
        let mut report = VerifyReport::default();
        for id in DISPLAY_ORDER {
            let scope = Scope::Agent(id);
            let Some(agent) = find_agent(agents, id) else {
                continue;
            };
            let skipped = applied
                .agent(scope)
                .is_some_and(|part| part.outcome != Outcome::Applied);
            if skipped {
                report.agents.push(unchecked(scope));
                continue;
            }
            let changed = applied
                .agent(scope)
                .is_some_and(|part| !part.files().is_empty());
            let verdict = self.check_one(agent, changed, Some(applied), record, &mut report);
            report.agents.push(verdict);
        }
        self.finish(&mut report);
        report
    }

    /// "Check again" (criterion 7.7): the same check for every agent of
    /// `agents` the record holds. No file of an agent changes and nothing is
    /// rolled back; each agent's record entry receives its last check.
    pub fn run_check(&self, agents: &[Box<dyn Agent>], record: &mut InstallRecord) -> VerifyReport {
        let mut report = VerifyReport::default();
        for id in DISPLAY_ORDER {
            let scope = Scope::Agent(id);
            let Some(agent) = find_agent(agents, id) else {
                continue;
            };
            if !record.agents.contains_key(&id) {
                report.agents.push(unchecked(scope));
                continue;
            }
            let verdict = self.check_one(agent, false, None, record, &mut report);
            report.agents.push(verdict);
        }
        self.finish(&mut report);
        report
    }

    /// The check of one agent on the entry as it will be stored: its steps
    /// left to the user, then the result, the rollback when `changed`, and the
    /// record.
    fn check_one(
        &self,
        agent: &dyn Agent,
        changed: bool,
        applied: Option<&mut ApplyReport>,
        record: &mut InstallRecord,
        report: &mut VerifyReport,
    ) -> AgentVerdict {
        let id = agent.id();
        let scope = Scope::Agent(id);
        let planned = planned(record);
        let mut entry: AgentRecord = record.agents.get(&id).cloned().unwrap_or_default();
        entry.pending_user_steps = agent.pending_steps();
        let check = check_agent(self.env, self.probe, agent, &entry, planned.as_ref());
        let failed = check.result == CheckResult::Fail;
        let rollback = match (failed && changed, applied) {
            (true, Some(applied)) => self.roll_back(id, applied, record),
            _ => {
                entry.last_check = Some(check.last_check(UtcTimestamp::now()));
                record.agents.insert(id, entry);
                self.save(record, report);
                if failed {
                    Rollback::NothingToRestore
                } else {
                    Rollback::NotNeeded
                }
            }
        };
        AgentVerdict {
            scope,
            report: Some(check),
            rollback,
        }
    }

    /// Rolls the agent `id` back by hand (criterion 4.4): [`rollback_agent`]
    /// restores every file it changed in this run, newest first, and puts its
    /// record entries back, with the reason of
    /// [`check_text::rollback_reason`]. [`Rollback::Restored`] when every file
    /// is back, [`Rollback::Incomplete`] when some could not be, and
    /// [`Rollback::NothingToRestore`] when the report holds no applied change
    /// of the agent (nothing was written for it, or it is rolled back
    /// already). [`Checker::run`] does it on its own for an agent whose check
    /// failed after its files changed.
    pub fn roll_back(
        &self,
        id: AgentId,
        applied: &mut ApplyReport,
        record: &mut InstallRecord,
    ) -> Rollback {
        let reason = check_text::rollback_reason(id);
        match rollback_agent(applied, Scope::Agent(id), self.store, record, &reason) {
            Ok(()) => Rollback::Restored,
            Err(RollbackError::Incomplete { problems }) => Rollback::Incomplete { problems },
            Err(RollbackError::NotApplied) => Rollback::NothingToRestore,
        }
    }

    /// The lines and the code, once every agent is done.
    fn finish(&self, report: &mut VerifyReport) {
        report.lines = report.agents.iter().flat_map(AgentVerdict::lines).collect();
        report.lines.extend(
            report
                .record_errors
                .iter()
                .map(|error| check_text::record_not_saved(error)),
        );
        report.code = u8::from(!report.passed());
    }

    /// A failed save of the record is a line and an error, never a panic: the
    /// files of the agents are as the check left them.
    fn save(&self, record: &InstallRecord, report: &mut VerifyReport) {
        if let Err(error) = self.store.save(record) {
            report.record_errors.push(error.to_string());
        }
    }
}

/// The verdict of an agent that was not checked in this run.
fn unchecked(scope: Scope) -> AgentVerdict {
    AgentVerdict {
        scope,
        report: None,
        rollback: Rollback::NotNeeded,
    }
}

/// What the installer put in place, as the record knows it: the binary with
/// the settings file. `None` when the record holds neither, and then the entry
/// is not compared with it.
fn planned(record: &InstallRecord) -> Option<Registration> {
    let binary = record.binary.as_ref()?;
    let settings = record.settings_file.as_ref()?;
    Some(Registration::planned(&binary.path, settings))
}

/// Tests of the coordinator (ported from `verify_tests.rs` of mmhmem): the
/// lines and the code, the results stored with the steps left to the user, a
/// failed check that restores the files of the agent byte for byte and puts
/// its record back, no rollback for a pending call or a re-check, the agents
/// the apply skipped, "check again", and a record that cannot be saved.
/// Temporary homes, the scripted runner and a session that starts no server
/// only.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::setup::agents::agent_of;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::check::{SessionFailure, SessionReport};
    use crate::setup::check_session::ServerEntry;
    use crate::setup::check_text::RAGFLOW_DID_NOT_ANSWER;
    use crate::setup::edit::json as jedit;
    use crate::setup::plan::{Change, Plan};
    use crate::setup::plan_apply;
    use crate::setup::record::{
        AgentRecord, BinaryInfo, CheckDetail, CheckStep, InstallRecord, Os, PendingUserStep,
        RecordStore, Sha256Hex, StepOutcome,
    };

    /// `~/.claude.json` with settings of Claude Code and no server.
    const CLAUDE_SEED: &str = "{\n  \"numStartups\": 7,\n  \"mcpServers\": {}\n}\n";

    /// `~/.codex/config.toml` with a setting of the user.
    const CODEX_SEED: &str = "# mine\nmodel = \"o3\"\n";

    /// `~/.config/opencode/opencode.json` with a comment and a theme.
    const OPENCODE_SEED: &str = "{\n  // keep me\n  \"theme\": \"dark\"\n}\n";

    /// Every agent, in the order of the display.
    const ALL: [AgentId; 5] = [
        AgentId::ClaudeCode,
        AgentId::ClaudeDesktop,
        AgentId::Codex,
        AgentId::OpenCode,
        AgentId::Antigravity,
    ];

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

    /// The session over MCP without a server.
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
        /// The time of the last apply, which names its backup folder.
        last_run: Option<UtcTimestamp>,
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
            last_run: None,
        }
    }

    impl Rig {
        /// The record entry of `id`, if any.
        fn rec(&self, id: AgentId) -> Option<&AgentRecord> {
            self.record.agents.get(&id)
        }

        /// Applies `changes`; every part must apply.
        fn apply(&mut self, changes: Vec<Change>) -> ApplyReport {
            self.runs += 1;
            let run = UtcTimestamp::try_from(format!("2026-12-16T10:{:02}:00Z", self.runs))
                .expect("a valid time");
            self.last_run = Some(run.clone());
            let report = plan_apply::apply(&Plan { run, changes }, &self.store, &mut self.record);
            for agent in &report.agents {
                assert_eq!(agent.outcome, Outcome::Applied, "{:?}", agent.scope);
            }
            report
        }

        /// Plans the part of `ids` for the run and applies it.
        fn install(&mut self, ids: &[AgentId]) -> ApplyReport {
            let mut changes = Vec::new();
            for id in ids {
                changes.extend(
                    agent_of(*id)
                        .plan(&self.home.env, &self.binary, &self.settings, self.rec(*id))
                        .expect("planned"),
                );
            }
            self.apply(changes)
        }

        /// The one profile of Claude Desktop, created.
        fn desktop_profile(&self) -> PathBuf {
            let profile = self.home.home().join(".config").join("Claude");
            std::fs::create_dir_all(&profile).expect("the profile of Desktop");
            profile
        }

        /// Puts the four programs of the agents on the `PATH` and scripts
        /// every command of an agent as connected to the binary.
        fn agents_connected(&self) {
            for program in ["claude", "codex", "opencode", "agy"] {
                self.home.install_program(program);
            }
            let binary = &self.binary;
            let runner = &self.home.runner;
            runner.on(
                "claude",
                &["mcp", "get", "ragflow"],
                vec![Reply::ok(&claude_get(binary))],
            );
            runner.on(
                "codex",
                &["mcp", "list", "--json"],
                vec![Reply::ok(&codex_list(binary))],
            );
            runner.on(
                "opencode",
                &["mcp", "list"],
                vec![Reply::ok("✓ ragflow        connected\n")],
            );
            runner.on("agy", &["mcp", "list"], vec![Reply::ok(&agy_list(binary))]);
        }
    }

    /// The checker of a rig.
    fn checker<'a>(env: &'a Env, store: &'a RecordStore, probe: &'a FakeProbe) -> Checker<'a> {
        Checker { env, store, probe }
    }

    /// The agents of `ids`, each a new one.
    fn agents(ids: &[AgentId]) -> Vec<Box<dyn Agent>> {
        ids.iter().map(|id| agent_of(*id)).collect()
    }

    /// `claude mcp get ragflow` for a server Claude Code is connected to.
    fn claude_get(binary: &Path) -> String {
        format!(
            "ragflow:\n  Scope: User config (available in all your projects)\n  Status: ✔ Connected\n  Type: stdio\n  Command: {}\n  Environment:\n",
            binary.display()
        )
    }

    /// `codex mcp list --json` with the entry of the server, enabled and
    /// without an argument.
    fn codex_list(binary: &Path) -> String {
        json!([{
            "name": "ragflow",
            "enabled": true,
            "transport": {"type": "stdio", "command": binary.to_string_lossy(), "args": []}
        }])
        .to_string()
    }

    /// `agy mcp list` with the row of the server.
    fn agy_list(binary: &Path) -> String {
        format!(
            "NAME    TYPE   STATUS   COMMAND/URL\nragflow  stdio  enabled  {}\n",
            binary.display()
        )
    }

    /// The bytes of `file` (`None` when it cannot be read).
    fn read(file: &Path) -> Option<Vec<u8>> {
        std::fs::read(file).ok()
    }

    /// The outcome of `step` in the last check of an agent.
    fn last_outcome(record: &InstallRecord, id: AgentId, step: CheckStep) -> StepOutcome {
        let last = record.agents[&id]
            .last_check
            .as_ref()
            .expect("a last check");
        last.details
            .iter()
            .find(|detail| detail.step == step)
            .map(|detail| detail.outcome)
            .expect("every step is reported")
    }

    /// One step's outcome, as the details of a check hold it.
    fn detail(step: CheckStep, outcome: StepOutcome) -> CheckDetail {
        CheckDetail { step, outcome }
    }

    #[test]
    fn passing_and_pending_checks_are_stored_without_rollback() {
        let mut rig = rig();
        rig.desktop_profile();
        rig.agents_connected();
        let mut applied = rig.install(&ALL);
        // The list comes in any order: the verdicts follow the display order.
        let list = agents(&[
            AgentId::OpenCode,
            AgentId::ClaudeDesktop,
            AgentId::Antigravity,
            AgentId::ClaudeCode,
            AgentId::Codex,
        ]);
        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &list,
            &mut applied,
            &mut rig.record,
        );

        assert!(report.passed());
        assert_eq!(report.code, 0);
        assert!(report.record_errors.is_empty());
        assert_eq!(
            report.lines,
            [
                "Claude Code: OK",
                "Claude Desktop: set up, restart Claude Desktop",
                "Codex: set up, approve the server in Codex",
                "OpenCode: OK",
                "Antigravity: OK",
            ]
        );
        assert_eq!(
            report.agents.iter().map(|v| v.id()).collect::<Vec<_>>(),
            ALL.iter().copied().map(Some).collect::<Vec<_>>()
        );
        for verdict in &report.agents {
            assert_eq!(verdict.rollback, Rollback::NotNeeded);
            assert_eq!(verdict.lines().len(), 1);
            let scope = verdict.scope;
            assert_eq!(
                applied.agent(scope).expect("applied").outcome,
                Outcome::Applied
            );
        }
        // The saved record is the one in memory, and it holds the last check
        // of every agent and the steps left to the user.
        let saved = rig.store.load().expect("load").expect("record");
        assert_eq!(saved, rig.record);
        let desktop = &saved.agents[&AgentId::ClaudeDesktop];
        assert_eq!(
            desktop.pending_user_steps,
            [PendingUserStep::RestartClaudeDesktop]
        );
        let last = desktop.last_check.as_ref().expect("a last check");
        assert_eq!(last.result, CheckResult::UserStepsPending);
        assert_eq!(
            last.details,
            [
                detail(CheckStep::Registration, StepOutcome::Pass),
                detail(CheckStep::Handshake, StepOutcome::Pass),
                detail(CheckStep::ToolsList, StepOutcome::Pass),
                detail(CheckStep::ListDatasets, StepOutcome::Pass),
                detail(CheckStep::AgentCommand, StepOutcome::Skipped),
            ]
        );
        let claude = &saved.agents[&AgentId::ClaudeCode];
        assert_eq!(
            claude.last_check.as_ref().expect("a last check").result,
            CheckResult::Pass
        );
        assert!(claude.pending_user_steps.is_empty());
        let codex = &saved.agents[&AgentId::Codex];
        assert_eq!(codex.pending_user_steps, [PendingUserStep::ApproveInCodex]);
        assert_eq!(
            codex.last_check.as_ref().expect("a last check").result,
            CheckResult::UserStepsPending
        );
        assert_eq!(
            last_outcome(&saved, AgentId::Codex, CheckStep::AgentCommand),
            StepOutcome::Pass
        );
        assert_eq!(rig.probe.seen().len(), 5, "one session per agent");
    }

    #[test]
    fn a_failed_check_restores_every_file_and_the_record() {
        let mut rig = rig();
        for program in ["claude", "codex", "opencode"] {
            rig.home.install_program(program);
        }
        let claude_json = rig.home.write(&[".claude.json"], CLAUDE_SEED);
        let codex_toml = rig.home.write(&[".codex", "config.toml"], CODEX_SEED);
        let opencode = rig
            .home
            .write(&[".config", "opencode", "opencode.json"], OPENCODE_SEED);
        let runner = &rig.home.runner;
        let not_connected = claude_get(&rig.binary).replace("✔ Connected", "✘ Failed to connect");
        runner.on(
            "claude",
            &["mcp", "get", "ragflow"],
            vec![Reply::ok(&not_connected)],
        );
        runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::exit(1, "", "Error loading config.toml")],
        );
        let ids = [AgentId::ClaudeCode, AgentId::Codex, AgentId::OpenCode];
        let before = rig.record.clone();
        let mut applied = rig.install(&ids);
        // OpenCode's file no longer parses after the write.
        std::fs::write(&opencode, "{ broken").expect("broken");
        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&ids),
            &mut applied,
            &mut rig.record,
        );

        assert!(!report.passed());
        assert_eq!(report.code, 1);
        let cases = [
            (
                AgentId::ClaudeCode,
                &claude_json,
                CLAUDE_SEED,
                "Claude Code lists ragflow but could not connect to it",
            ),
            (
                AgentId::Codex,
                &codex_toml,
                CODEX_SEED,
                "Codex could not load its settings after the change",
            ),
            (
                AgentId::OpenCode,
                &opencode,
                OPENCODE_SEED,
                "the agent's settings file could not be read",
            ),
        ];
        for (id, file, seed, reason) in cases {
            let label = id.label();
            let verdict = report.agent(Scope::Agent(id)).expect("checked");
            assert_eq!(
                verdict.report.as_ref().expect("checked").result,
                CheckResult::Fail
            );
            assert_eq!(verdict.rollback, Rollback::Restored);
            assert_eq!(
                verdict.lines(),
                [format!(
                    "{label}: failed, your settings were restored: {reason}"
                )]
            );
            let outcome = &applied.agent(Scope::Agent(id)).expect("applied").outcome;
            assert_eq!(
                outcome,
                &Outcome::RolledBack {
                    reason: format!("the check of {label} failed, so your settings were restored")
                }
            );
            assert_eq!(read(file).as_deref(), Some(seed.as_bytes()), "{label}");
        }
        assert_eq!(report.lines.len(), 3);
        // The record is as it was before the run, in memory and on disk: a
        // failed check of a new agent leaves no entry.
        assert_eq!(rig.record, before);
        assert_eq!(rig.store.load().expect("load"), Some(before));
    }

    #[test]
    fn a_failed_session_restores_the_files_and_keeps_their_backup() {
        let mut rig = rig();
        rig.home.write(&[".claude.json"], CLAUDE_SEED);
        rig.probe.fail_with(SessionFailure::NoAnswer {
            step: CheckStep::Handshake,
            seconds: 20,
        });
        let ids = [AgentId::ClaudeCode, AgentId::ClaudeDesktop];
        rig.desktop_profile();
        let before = rig.record.clone();
        let mut applied = rig.install(&ids);
        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&ids),
            &mut applied,
            &mut rig.record,
        );

        assert_eq!(
            report.lines,
            [
                "Claude Code: failed, your settings were restored: the server did not answer in 20 seconds",
                "Claude Desktop: failed, your settings were restored: the server did not answer in 20 seconds",
            ]
        );
        let claude_json = rig.home.home().join(".claude.json");
        assert_eq!(read(&claude_json).as_deref(), Some(CLAUDE_SEED.as_bytes()));
        // The file the installer created is gone again.
        let desktop = rig
            .home
            .home()
            .join(".config")
            .join("Claude")
            .join("claude_desktop_config.json");
        assert!(!desktop.exists());
        // The backups of the run stay.
        let backups = rig.store.backup_dir(rig.last_run.as_ref().expect("a run"));
        assert_eq!(
            read(&backups.join(".claude.json")).as_deref(),
            Some(CLAUDE_SEED.as_bytes())
        );
        assert_eq!(rig.record, before);
    }

    #[test]
    fn a_ragflow_that_does_not_answer_keeps_the_files_and_is_pending() {
        let mut rig = rig();
        rig.home.install_program("codex");
        rig.probe.pend();
        let runner = &rig.home.runner;
        runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::ok(&codex_list(&rig.binary))],
        );
        let mut applied = rig.install(&[AgentId::Codex]);
        let config = rig.home.home().join(".codex").join("config.toml");
        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::Codex]),
            &mut applied,
            &mut rig.record,
        );

        assert!(report.passed());
        assert_eq!(report.code, 0);
        assert_eq!(
            report.lines,
            ["Codex: set up, RAGFlow did not answer: HTTP 500; approve the server in Codex"]
        );
        let scope = Scope::Agent(AgentId::Codex);
        let verdict = report.agent(scope).expect("checked");
        assert_eq!(verdict.rollback, Rollback::NotNeeded);
        assert_eq!(
            verdict.report.as_ref().expect("checked").result,
            CheckResult::UserStepsPending
        );
        assert_eq!(
            applied.agent(scope).expect("applied").outcome,
            Outcome::Applied
        );
        assert!(config.exists(), "the files stay");
        assert_eq!(
            rig.record.agents[&AgentId::Codex]
                .last_check
                .as_ref()
                .expect("a last check")
                .result,
            CheckResult::UserStepsPending
        );
        assert_eq!(
            last_outcome(&rig.record, AgentId::Codex, CheckStep::ListDatasets),
            StepOutcome::Pass
        );
    }

    #[test]
    fn a_failed_check_after_no_change_stores_the_failure_and_restores_nothing() {
        let mut rig = rig();
        rig.home.install_program("codex");
        let runner = &rig.home.runner;
        runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::ok(&codex_list(&rig.binary))],
        );
        let mut applied = rig.install(&[AgentId::Codex]);
        let first = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::Codex]),
            &mut applied,
            &mut rig.record,
        );
        assert!(first.passed());

        // The second run has nothing to change, and the agent no longer
        // lists the server.
        rig.home
            .runner
            .on("codex", &["mcp", "list", "--json"], vec![Reply::ok("[]")]);
        let config = rig.home.home().join(".codex").join("config.toml");
        let installed = read(&config);
        let mut applied = rig.install(&[AgentId::Codex]);
        assert!(applied.agents.is_empty(), "nothing to change");
        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::Codex]),
            &mut applied,
            &mut rig.record,
        );

        assert_eq!(report.code, 1);
        assert_eq!(
            report.lines,
            ["Codex: failed, Codex does not list ragflow among its MCP servers"]
        );
        let verdict = report.agent(Scope::Agent(AgentId::Codex)).expect("checked");
        assert_eq!(verdict.rollback, Rollback::NothingToRestore);
        assert_eq!(read(&config), installed);
        assert_eq!(
            rig.record.agents[&AgentId::Codex]
                .last_check
                .as_ref()
                .expect("a last check")
                .result,
            CheckResult::Fail
        );
        assert_eq!(
            last_outcome(&rig.record, AgentId::Codex, CheckStep::AgentCommand),
            StepOutcome::Fail
        );
    }

    #[test]
    fn check_again_changes_no_file_and_rolls_nothing_back() {
        let mut rig = rig();
        rig.home.install_program("codex");
        let runner = &rig.home.runner;
        runner.on(
            "codex",
            &["mcp", "list", "--json"],
            vec![Reply::ok(&codex_list(&rig.binary))],
        );
        let mut applied = rig.install(&[AgentId::Codex]);
        let config = rig.home.home().join(".codex").join("config.toml");
        let installed = read(&config);
        let first = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::Codex]),
            &mut applied,
            &mut rig.record,
        );
        assert!(first.passed());

        // Later the server does not answer any more.
        rig.probe.fail_with(SessionFailure::ExitedEarly {
            step: CheckStep::Handshake,
        });
        let before = rig.record.clone();
        let calls = rig.home.runner.calls().len();
        let report = checker(&rig.home.env, &rig.store, &rig.probe)
            .run_check(&agents(&ALL), &mut rig.record);

        assert_eq!(report.code, 1);
        assert_eq!(
            report.lines,
            ["Codex: failed, the server stopped right after it started"]
        );
        let verdict = report
            .agent(Scope::Agent(AgentId::Codex))
            .expect("in the list");
        assert_eq!(verdict.rollback, Rollback::NothingToRestore);
        assert_eq!(
            verdict.report.as_ref().expect("checked").result,
            CheckResult::Fail
        );
        assert!(
            report
                .agent(Scope::Agent(AgentId::ClaudeCode))
                .expect("in the list")
                .report
                .is_none(),
            "the record does not hold it: not checked"
        );
        assert_eq!(read(&config), installed, "check again changes no file");
        assert_eq!(
            rig.home.runner.calls().len(),
            calls,
            "the session failed, so no command of an agent ran"
        );
        // Only the last check changed in the record, and it was saved.
        let mut expected = before.clone();
        expected
            .agents
            .get_mut(&AgentId::Codex)
            .expect("recorded")
            .last_check = rig.record.agents[&AgentId::Codex].last_check.clone();
        assert_eq!(
            rig.record.agents[&AgentId::Codex]
                .last_check
                .as_ref()
                .expect("a last check")
                .result,
            CheckResult::Fail
        );
        assert_eq!(rig.record, expected);
        assert_eq!(rig.store.load().expect("load"), Some(rig.record.clone()));
    }

    #[test]
    fn agents_the_apply_skipped_are_not_checked() {
        let mut rig = rig();
        let changes = agent_of(AgentId::Codex)
            .plan(&rig.home.env, &rig.binary, &rig.settings, None)
            .expect("planned");
        // The file changes after the plan: the apply skips the agent.
        rig.home
            .write(&[".codex", "config.toml"], "changed = true\n");
        let run = UtcTimestamp::try_from("2026-12-16T10:00:00Z".to_owned()).expect("a time");
        let mut applied = plan_apply::apply(&Plan { run, changes }, &rig.store, &mut rig.record);
        assert!(matches!(
            applied
                .agent(Scope::Agent(AgentId::Codex))
                .expect("in the report")
                .outcome,
            Outcome::Skipped(_)
        ));

        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::Codex]),
            &mut applied,
            &mut rig.record,
        );
        let verdict = report
            .agent(Scope::Agent(AgentId::Codex))
            .expect("in the list");
        assert!(verdict.report.is_none());
        assert!(report.lines.is_empty());
        assert_eq!(report.code, 0);
        assert!(rig.probe.seen().is_empty());
    }

    #[test]
    fn an_entry_changed_after_the_apply_fails_and_is_restored() {
        let mut rig = rig();
        rig.home.install_program("claude");
        let runner = &rig.home.runner;
        runner.on(
            "claude",
            &["mcp", "get", "ragflow"],
            vec![Reply::ok(&claude_get(&rig.binary))],
        );
        rig.home.write(&[".claude.json"], CLAUDE_SEED);
        let mut applied = rig.install(&[AgentId::ClaudeCode]);
        // The record knows what was put in place; the file says another program.
        rig.record.binary = Some(BinaryInfo {
            path: rig.binary.clone(),
            sha256: Sha256Hex::of(b"the binary"),
        });
        rig.record.settings_file = Some(rig.settings.clone());
        let file = rig.home.home().join(".claude.json");
        let text = String::from_utf8(read(&file).expect("file")).expect("UTF-8");
        let rewritten = jedit::set(
            &text,
            &["mcpServers", "ragflow", "command"],
            &json!("other.exe"),
        )
        .expect("edited");
        std::fs::write(&file, rewritten).expect("written");

        let report = checker(&rig.home.env, &rig.store, &rig.probe).run(
            &agents(&[AgentId::ClaudeCode]),
            &mut applied,
            &mut rig.record,
        );
        assert_eq!(
            report.lines,
            [
                "Claude Code: failed, your settings were restored: ragflow's entry in the agent's settings does not start the program and the settings file this installer put in place"
            ]
        );
        assert_eq!(report.code, 1);
        assert_eq!(
            report
                .agent(Scope::Agent(AgentId::ClaudeCode))
                .expect("checked")
                .rollback,
            Rollback::Restored
        );
        assert_eq!(read(&file).as_deref(), Some(CLAUDE_SEED.as_bytes()));
        assert!(
            rig.probe.seen().is_empty(),
            "the entry was refused before any session"
        );
        assert!(!rig.record.agents.contains_key(&AgentId::ClaudeCode));
    }

    #[test]
    fn a_record_that_cannot_be_saved_is_a_line_and_an_error() {
        let mut rig = rig();
        rig.home.install_program("claude");
        let runner = &rig.home.runner;
        runner.on(
            "claude",
            &["mcp", "get", "ragflow"],
            vec![Reply::ok(&claude_get(&rig.binary))],
        );
        let mut applied = rig.install(&[AgentId::ClaudeCode]);
        // A store whose folder is a file: nothing can be saved in it.
        let blocked = rig.home.dir.path().join("blocked");
        std::fs::write(&blocked, b"").expect("a file where a folder should be");
        let store = RecordStore::new(blocked);
        let report = Checker {
            env: &rig.home.env,
            store: &store,
            probe: rig.probe.as_ref(),
        }
        .run(
            &agents(&[AgentId::ClaudeCode]),
            &mut applied,
            &mut rig.record,
        );

        assert_eq!(report.code, 0, "the agent passed");
        assert_eq!(report.record_errors.len(), 1);
        assert_eq!(report.lines.len(), 2);
        assert_eq!(report.lines[0], "Claude Code: OK");
        assert!(
            report.lines[1]
                .starts_with("The last check could not be saved in the install record: ")
        );
        assert!(report.record_errors[0].contains("install.json"));
    }

    #[test]
    fn the_lines_of_a_verdict_follow_its_rollback() {
        let scope = Scope::Agent(AgentId::OpenCode);
        let unchecked = AgentVerdict {
            scope,
            report: None,
            rollback: Rollback::NotNeeded,
        };
        assert!(unchecked.lines().is_empty());
        let failed = CheckReport {
            agent: AgentId::OpenCode,
            result: CheckResult::Fail,
            details: Vec::new(),
            reason: Some("the server stopped right after it started".to_owned()),
            pending: Vec::new(),
        };
        let problem = "C:\\Users\\Ann Lee\\opencode.json could not be restored";
        let incomplete = AgentVerdict {
            scope,
            report: Some(failed.clone()),
            rollback: Rollback::Incomplete {
                problems: vec![problem.to_owned()],
            },
        };
        assert_eq!(
            incomplete.lines(),
            [format!(
                "OpenCode: failed, your settings could not be restored ({problem}): the server stopped right after it started"
            )]
        );
        let nothing = AgentVerdict {
            scope,
            report: Some(failed.clone()),
            rollback: Rollback::NothingToRestore,
        };
        assert_eq!(
            nothing.lines(),
            ["OpenCode: failed, the server stopped right after it started"]
        );
        // Without a failure, the flag changes nothing: the line of the check.
        let passed = AgentVerdict {
            scope,
            report: Some(CheckReport {
                result: CheckResult::Pass,
                ..failed
            }),
            rollback: Rollback::Restored,
        };
        assert_eq!(passed.lines(), ["OpenCode: OK"]);
    }

    #[test]
    fn an_agent_is_rolled_back_by_hand_with_the_sentence_of_the_reason() {
        let mut rig = rig();
        let claude_json = rig.home.write(&[".claude.json"], CLAUDE_SEED);
        let mut applied = rig.install(&[AgentId::ClaudeCode, AgentId::Codex]);
        assert_ne!(
            read(&claude_json).as_deref(),
            Some(CLAUDE_SEED.as_bytes()),
            "the installer wrote its entry"
        );

        let rollback = checker(&rig.home.env, &rig.store, &rig.probe).roll_back(
            AgentId::ClaudeCode,
            &mut applied,
            &mut rig.record,
        );

        assert_eq!(rollback, Rollback::Restored);
        assert_eq!(read(&claude_json).as_deref(), Some(CLAUDE_SEED.as_bytes()));
        assert_eq!(
            applied
                .agent(Scope::Agent(AgentId::ClaudeCode))
                .expect("applied")
                .outcome,
            Outcome::RolledBack {
                reason: "the check of Claude Code failed, so your settings were restored"
                    .to_owned()
            }
        );
        // The other agent is not touched: its files and its entry stay.
        assert_eq!(
            applied
                .agent(Scope::Agent(AgentId::Codex))
                .expect("applied")
                .outcome,
            Outcome::Applied
        );
        assert!(rig.record.agents.contains_key(&AgentId::Codex));
        assert!(!rig.record.agents.contains_key(&AgentId::ClaudeCode));
        // Nothing is left to restore for the agent.
        assert_eq!(
            checker(&rig.home.env, &rig.store, &rig.probe).roll_back(
                AgentId::ClaudeCode,
                &mut applied,
                &mut rig.record
            ),
            Rollback::NothingToRestore
        );
        assert_eq!(read(&claude_json).as_deref(), Some(CLAUDE_SEED.as_bytes()));
    }
}
