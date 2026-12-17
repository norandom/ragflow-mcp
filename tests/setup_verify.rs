//! The check of the agents against the built binary (task 5.2; criterion 7.1 to criterion
//! 7.7, criterion 4.4, criterion 6.5 and criterion 5.9). A temporary home gets the entries
//! of the agents through the real plan and apply; the check starts the built server as each
//! entry says, against the fake RAGFlow of `tests/fake_ragflow.rs`: a failed handshake
//! restores the files of the agents and keeps their backups; a RAGFlow that answers 500
//! leaves the agent pending, with the code 0; the lines are those of criterion 7.5; a check
//! that passes keeps the files and gives the record its `last_check`; "check again"
//! changes no file.
//!
//! The doubles of the library (`agents::doubles`) are private to it, so this file builds
//! its own small ones: the temporary home, the programs of the agents on its `PATH`, and a
//! runner that answers their commands as the real programs answer a server that is set up.
//! No real agent runs, and no folder of the real user is read or written.

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fake_ragflow::FakeRagflow;
use ragflow_claude_mcp::setup::agents::agent_of;
use ragflow_claude_mcp::setup::agents::{
    Agent, AgentId, CommandOutput, CommandRunner, DISPLAY_ORDER, Env, Invocation, RunError,
};
use ragflow_claude_mcp::setup::check_agent::{ServerProbe, registration_file};
use ragflow_claude_mcp::setup::check_text::RAGFLOW_DID_NOT_ANSWER;
use ragflow_claude_mcp::setup::dirs::UserDirs;
use ragflow_claude_mcp::setup::plan::{ApplyReport, Outcome, Plan};
use ragflow_claude_mcp::setup::plan_apply;
use ragflow_claude_mcp::setup::record::{
    AgentRecord, BinaryInfo, CheckDetail, CheckResult, CheckStep, InstallRecord, Os,
    PendingUserStep, RecordStore, Scope, Sha256Hex, StepOutcome, UtcTimestamp,
};
use ragflow_claude_mcp::setup::verify::{AgentVerdict, Checker, Rollback, VerifyReport};
use serde_json::{Value, json};

/// The key of RAGFlow in the settings file of a test. The fake does not ask for it; the
/// request of the server shows that the server read the file of the entry.
const KEY: &str = "test-key-0123456789";

/// The request of `ragflow_list_datasets` to RAGFlow.
const DATASETS: (&str, &str) = ("GET", "/api/v1/datasets");

/// The time of the run of a test, which names the folder of its backups.
const RUN: &str = "2026-12-16T12:00:00Z";

/// The built binary: the server.
fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
}

/// A program that is not the server and ends at once, after a line that is not JSON-RPC: a
/// batch file on Windows and a shell script elsewhere, in the scratch directory of the
/// integration tests.
fn program_that_ends_at_once() -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    #[cfg(windows)]
    let (path, bytes) = (
        folder.join("setup-verify-ends-at-once.cmd"),
        &b"@echo off\r\necho not a JSON-RPC message\r\nexit /b 0\r\n"[..],
    );
    #[cfg(not(windows))]
    let (path, bytes) = (
        folder.join("setup-verify-ends-at-once.sh"),
        &b"#!/bin/sh\necho 'not a JSON-RPC message'\nexit 0\n"[..],
    );
    std::fs::write(&path, bytes).expect("the program is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("the program is made runnable");
    }
    path
}

/// The profile folder of Claude Desktop for the system of the test, as
/// `claude_desktop::profiles` finds it.
fn desktop_profile(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Roaming").join("Claude")
    } else if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("Claude")
    } else {
        home.join(".config").join("Claude")
    }
}

/// Puts an empty program called `name` on the `PATH` folder `bin`, with the rules of the
/// host.
fn install_program(bin: &Path, name: &str) {
    let file = if cfg!(windows) {
        bin.join(format!("{name}.exe"))
    } else {
        bin.join(name)
    };
    std::fs::write(&file, b"").expect("the program file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
            .expect("the program is made runnable");
    }
}

/// The bytes of `file`.
fn read(file: &Path) -> Vec<u8> {
    std::fs::read(file).expect("the file is read")
}

/// The commands of the agents, answered as their real programs answer a server that is set
/// up: every answer names the program of the test. OpenCode answers `No MCP servers
/// configured` once, as a new instance does before its background service started the
/// servers. A program that is not one of them is not found.
struct AgentsCli {
    program: PathBuf,
    lists: AtomicUsize,
    calls: Mutex<Vec<Invocation>>,
}

impl CommandRunner for AgentsCli {
    fn run(&self, invocation: &Invocation) -> Result<CommandOutput, RunError> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(invocation.clone());
        let args: Vec<&str> = invocation.args.iter().map(String::as_str).collect();
        let shown = self.program.to_string_lossy().into_owned();
        let ok = |stdout: String| {
            Ok(CommandOutput {
                code: Some(0),
                stdout,
                stderr: String::new(),
            })
        };
        match (invocation.program_name().as_str(), args.as_slice()) {
            ("claude", ["mcp", "get", "ragflow"]) => ok(format!(
                "ragflow:\n  Scope: User config (available in all your projects)\n  Status: ✔ Connected\n  Type: stdio\n  Command: {shown}\n  Environment:\n"
            )),
            ("codex", ["mcp", "list", "--json"]) => {
                // The real command prints valid JSON, whatever the path holds.
                let list = json!([{
                    "name": "ragflow",
                    "enabled": true,
                    "transport": {"type": "stdio", "command": shown, "args": []}
                }]);
                ok(format!("{list}\n"))
            }
            ("agy", ["mcp", "list"]) => ok(format!(
                "NAME    TYPE   STATUS   COMMAND/URL\nragflow  stdio  enabled  {shown}\n"
            )),
            ("opencode", ["mcp", "list"]) => {
                if self.lists.fetch_add(1, Ordering::SeqCst) == 0 {
                    ok("No MCP servers configured\n".to_owned())
                } else {
                    ok("✓ ragflow        connected\n".to_owned())
                }
            }
            _ => Err(RunError::NotFound {
                program: invocation.program.clone(),
            }),
        }
    }
}

/// A temporary home: the folder of a user with the files of the agents, a `bin` folder
/// that is its whole `PATH`, the install record and the settings file of the server.
struct Home {
    /// The temporary folder, removed when this is dropped.
    dir: tempfile::TempDir,
    /// The folders of the user, for the rules of the system of the test.
    dirs: UserDirs,
    /// The install record.
    store: RecordStore,
}

impl Home {
    /// An empty home with the programs of the agents on its `PATH`.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&home).expect("the home folder");
        std::fs::create_dir_all(&bin).expect("the bin folder");
        let mut dirs = UserDirs::new(Os::current(), &home);
        if dirs.os == Os::Windows {
            dirs.appdata = Some(home.join("AppData").join("Roaming"));
            dirs.local_app_data = Some(home.join("AppData").join("Local"));
        }
        dirs.user_path = vec![bin.clone()];
        for name in ["claude", "codex", "opencode", "agy"] {
            install_program(&bin, name);
        }
        let store = RecordStore::new(dir.path().join("state"));
        Self { dir, dirs, store }
    }

    /// The home folder of the user.
    fn root(&self) -> &Path {
        &self.dirs.home
    }

    /// The settings file of the server.
    fn settings(&self) -> PathBuf {
        self.dir.path().join("settings").join("config.json")
    }

    /// Writes the settings file of the server: the RAGFlow at `base_url` and the key of
    /// the tests.
    fn write_settings(&self, base_url: &str) {
        let file = self.settings();
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the folder");
        let settings = json!({"RAGFLOW_BASE_URL": base_url, "RAGFLOW_API_KEY": KEY});
        std::fs::write(
            &file,
            serde_json::to_vec(&settings).expect("the settings serialize"),
        )
        .expect("the settings file is written");
    }

    /// Writes `text` to `home/<rel>`, creating the folders.
    fn write(&self, rel: &[&str], text: impl AsRef<[u8]>) {
        let file = rel.iter().fold(self.root().to_path_buf(), |p, s| p.join(s));
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the folders");
        std::fs::write(&file, text).expect("the file is written");
    }

    /// Seeds every file of the agents with a server of the user, and the entry of the
    /// installer with the variables the server of a test needs in its environment: no
    /// lookup of a release, and the two settings of RAGFlow when the machine that runs the
    /// test has them in its own environment (the server reads them before the file).
    fn seed(&self, base_url: &str) {
        let mut env = json!({"RAGFLOW_NO_UPDATE_CHECK": "1"});
        if std::env::var_os("RAGFLOW_BASE_URL").is_some() {
            env["RAGFLOW_BASE_URL"] = json!(base_url);
        }
        if std::env::var_os("RAGFLOW_API_KEY").is_some() {
            env["RAGFLOW_API_KEY"] = json!(KEY);
        }
        std::fs::create_dir_all(desktop_profile(self.root())).expect("the profile of Desktop");
        let pretty =
            |value: &Value| format!("{}\n", serde_json::to_string_pretty(value).expect("JSON"));
        self.write(
            &[".claude.json"],
            pretty(&json!({
                "numStartups": 7,
                "mcpServers": {
                    "other": {"type": "stdio", "command": "other-server", "args": []},
                    "ragflow": {"env": env}
                }
            })),
        );
        let config = desktop_profile(self.root()).join("claude_desktop_config.json");
        std::fs::create_dir_all(config.parent().expect("a folder")).expect("the profile");
        std::fs::write(
            &config,
            pretty(&json!({
                "mcpServers": {
                    "other": {"command": "other-server", "args": []},
                    "ragflow": {"env": env}
                }
            })),
        )
        .expect("the file of Desktop is written");
        let mut codex = String::from(
            "model = \"o3\"\n\n[mcp_servers.other]\ncommand = \"other-server\"\n\n[mcp_servers.ragflow]\nstartup_timeout_sec = 20\n\n[mcp_servers.ragflow.env]\n",
        );
        for (name, value) in env.as_object().expect("an object") {
            codex.push_str(&format!(
                "{} = {}\n",
                name,
                serde_json::to_string(value.as_str().expect("text")).expect("TOML string")
            ));
        }
        self.write(&[".codex", "config.toml"], codex);
        self.write(
            &[".config", "opencode", "opencode.json"],
            pretty(&json!({
                "$schema": "https://opencode.ai/config.json",
                "mcp": {
                    "servers": {
                        "other": {"type": "local", "command": ["other-server"]},
                        "ragflow": {"environment": env}
                    }
                }
            })),
        );
        self.write(
            &[".gemini", "config", "mcp_config.json"],
            pretty(&json!({
                "mcpServers": {
                    "other": {"command": "other-server", "disabled": false},
                    "ragflow": {"env": env}
                }
            })),
        );
    }
}

/// The home with its environment, the install record in memory and the doubles of the
/// commands of the agents.
struct Rig {
    home: Home,
    env: Env,
    cli: Arc<AgentsCli>,
    record: InstallRecord,
}

/// A rig whose commands of the agents name `program` in their answers.
fn rig(program: &Path) -> Rig {
    let home = Home::new();
    let cli = Arc::new(AgentsCli {
        program: program.to_path_buf(),
        lists: AtomicUsize::new(0),
        calls: Mutex::new(Vec::new()),
    });
    let env = Env::new(home.dirs.clone(), cli.clone());
    Rig {
        home,
        env,
        cli,
        record: InstallRecord::new(),
    }
}

impl Rig {
    /// The file that holds the entry of `id`.
    fn file(&self, id: AgentId) -> PathBuf {
        registration_file(&self.env, id, &AgentRecord::default()).expect("a file for the entry")
    }

    /// Plans every agent of `ids` with `program` as the server, applies it, and records
    /// what a run records of what it put in place.
    fn install(&mut self, ids: &[AgentId], program: &Path) -> ApplyReport {
        let mut changes = Vec::new();
        for id in ids {
            changes.extend(
                agent_of(*id)
                    .plan(&self.env, program, &self.home.settings(), None)
                    .expect("planned"),
            );
        }
        let run = UtcTimestamp::try_from(RUN.to_owned()).expect("a valid time");
        let report = plan_apply::apply(&Plan { run, changes }, &self.home.store, &mut self.record);
        for agent in &report.agents {
            assert_eq!(agent.outcome, Outcome::Applied, "{:?}", agent.scope);
        }
        self.record.binary = Some(BinaryInfo {
            path: program.to_path_buf(),
            sha256: Sha256Hex::of(&read(program)),
        });
        self.record.settings_file = Some(self.home.settings());
        self.home
            .store
            .save(&self.record)
            .expect("the record is saved");
        report
    }

    /// The check after the apply.
    fn run(&mut self, ids: &[AgentId], applied: &mut ApplyReport) -> VerifyReport {
        Checker {
            env: &self.env,
            store: &self.home.store,
            probe: &ServerProbe,
        }
        .run(&agents(ids), applied, &mut self.record)
    }

    /// "Check again".
    fn run_check(&mut self) -> VerifyReport {
        Checker {
            env: &self.env,
            store: &self.home.store,
            probe: &ServerProbe,
        }
        .run_check(&agents(&DISPLAY_ORDER), &mut self.record)
    }
}

/// New agents for `ids`.
fn agents(ids: &[AgentId]) -> Vec<Box<dyn Agent>> {
    ids.iter().map(|id| agent_of(*id)).collect()
}

/// The verdict of `id`.
fn verdict(report: &VerifyReport, id: AgentId) -> &AgentVerdict {
    report
        .agent(Scope::Agent(id))
        .expect("the agent is in the list")
}

/// One step's outcome, as the details of a check hold it.
fn detail(step: CheckStep, outcome: StepOutcome) -> CheckDetail {
    CheckDetail { step, outcome }
}

/// The outcome of `step` in the verdict of `id`.
fn outcome_of(report: &VerifyReport, id: AgentId, step: CheckStep) -> StepOutcome {
    let check = verdict(report, id)
        .report
        .as_ref()
        .expect("the agent was checked");
    check
        .details
        .iter()
        .find(|detail| detail.step == step)
        .map(|detail| detail.outcome)
        .expect("every step is reported")
}

/// The files of `ids` with their bytes, to compare them afterwards.
fn snapshots(rig: &Rig, ids: &[AgentId]) -> Vec<(AgentId, PathBuf, Vec<u8>)> {
    ids.iter()
        .map(|id| {
            let file = rig.file(*id);
            (*id, file.clone(), read(&file))
        })
        .collect()
}

#[test]
fn every_agent_passes_in_the_order_of_the_display_and_gets_its_last_check() {
    let fake = FakeRagflow::start();
    let program = binary();
    let mut rig = rig(&program);
    rig.home.seed(&fake.base_url());
    rig.home.write_settings(&fake.base_url());
    let mut applied = rig.install(&DISPLAY_ORDER, &program);
    let files = snapshots(&rig, &DISPLAY_ORDER);

    let report = rig.run(&DISPLAY_ORDER, &mut applied);

    // The lines are those of criterion 7.5, in the order of the display.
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
    assert_eq!(report.code, 0, "passed or pending is the code 0");
    assert!(report.record_errors.is_empty());
    for (id, file, before) in &files {
        assert_eq!(
            read(file),
            *before,
            "{}: a check that passes keeps its file",
            id.label()
        );
        let scope = Scope::Agent(*id);
        assert_eq!(
            applied.agent(scope).expect("applied").outcome,
            Outcome::Applied
        );
        assert_eq!(verdict(&report, *id).rollback, Rollback::NotNeeded);
    }
    // The record holds the last check of every agent and the steps left to the user.
    let claude = &rig.record.agents[&AgentId::ClaudeCode];
    let last = claude.last_check.as_ref().expect("a last check");
    assert_eq!(last.result, CheckResult::Pass);
    assert_eq!(
        last.details,
        [
            detail(CheckStep::Registration, StepOutcome::Pass),
            detail(CheckStep::Handshake, StepOutcome::Pass),
            detail(CheckStep::ToolsList, StepOutcome::Pass),
            detail(CheckStep::ListDatasets, StepOutcome::Pass),
            detail(CheckStep::AgentCommand, StepOutcome::Pass),
        ]
    );
    let desktop = &rig.record.agents[&AgentId::ClaudeDesktop];
    assert_eq!(
        desktop.pending_user_steps,
        [PendingUserStep::RestartClaudeDesktop]
    );
    assert_eq!(
        desktop.last_check.as_ref().expect("a last check").result,
        CheckResult::UserStepsPending
    );
    assert_eq!(
        outcome_of(&report, AgentId::ClaudeDesktop, CheckStep::AgentCommand),
        StepOutcome::Skipped,
        "Desktop has no command of its own"
    );
    let saved = rig.home.store.load().expect("load").expect("a record");
    assert_eq!(saved, rig.record);
    // Every session started the built server, and it read the file of its entry.
    let requests = fake.requests_to(DATASETS.0, DATASETS.1);
    assert_eq!(requests.len(), DISPLAY_ORDER.len());
    for request in &requests {
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
    }
    // The commands of the agents ran from the home folder; OpenCode was asked twice.
    let calls = rig.cli.calls.lock().expect("calls lock");
    assert_eq!(calls.len(), 5);
    for call in calls.iter() {
        assert_eq!(call.cwd.as_deref(), Some(rig.home.root()));
    }
}

#[test]
fn a_ragflow_that_answers_500_leaves_the_agent_pending_with_the_code_0() {
    let fake = FakeRagflow::start();
    fake.fail_with_status(DATASETS.0, DATASETS.1, 500);
    let program = binary();
    let mut rig = rig(&program);
    rig.home.seed(&fake.base_url());
    rig.home.write_settings(&fake.base_url());
    let ids = [AgentId::Codex];
    let mut applied = rig.install(&ids, &program);
    let files = snapshots(&rig, &ids);

    let report = rig.run(&ids, &mut applied);

    assert_eq!(report.code, 0, "a pending step gives the code 0");
    assert_eq!(report.lines.len(), 1);
    let line = &report.lines[0];
    assert!(
        line.starts_with(&format!("Codex: set up, {RAGFLOW_DID_NOT_ANSWER}")),
        "{line}"
    );
    assert!(line.ends_with("; approve the server in Codex"), "{line}");
    assert!(!line.contains(KEY), "no key in a line");
    assert_eq!(
        verdict(&report, AgentId::Codex).rollback,
        Rollback::NotNeeded
    );
    assert_eq!(
        verdict(&report, AgentId::Codex)
            .report
            .as_ref()
            .expect("checked")
            .result,
        CheckResult::UserStepsPending
    );
    assert_eq!(
        outcome_of(&report, AgentId::Codex, CheckStep::ListDatasets),
        StepOutcome::Pass,
        "the server works; RAGFlow alone did not answer"
    );
    assert_eq!(
        outcome_of(&report, AgentId::Codex, CheckStep::AgentCommand),
        StepOutcome::Pass
    );
    let (id, file, before) = &files[0];
    assert_eq!(read(file), *before, "{} keeps its file", id.label());
    assert_eq!(
        applied.agent(Scope::Agent(*id)).expect("applied").outcome,
        Outcome::Applied
    );
    assert_eq!(
        rig.record.agents[id]
            .last_check
            .as_ref()
            .expect("a last check")
            .result,
        CheckResult::UserStepsPending
    );
}

#[test]
fn a_failed_handshake_restores_the_files_of_the_agents_and_keeps_their_backups() {
    let program = program_that_ends_at_once();
    let mut rig = rig(&program);
    // No RAGFlow is needed: no session gets as far as a call.
    rig.home.seed("http://127.0.0.1:9");
    let ids = [AgentId::ClaudeDesktop, AgentId::OpenCode];
    let seeds = snapshots(&rig, &ids);
    let mut applied = rig.install(&ids, &program);
    for (_, file, seed) in &seeds {
        assert_ne!(read(file), *seed, "the installer wrote its entry");
    }

    let report = rig.run(&ids, &mut applied);

    assert_eq!(report.code, 1);
    assert_eq!(
        report.lines,
        [
            "Claude Desktop: failed, your settings were restored: the server stopped right after it started",
            "OpenCode: failed, your settings were restored: the server stopped right after it started",
        ]
    );
    for (id, file, seed) in &seeds {
        let scope = Scope::Agent(*id);
        assert_eq!(
            read(file),
            *seed,
            "{} is restored byte for byte",
            id.label()
        );
        assert_eq!(verdict(&report, *id).rollback, Rollback::Restored);
        assert_eq!(
            verdict(&report, *id)
                .report
                .as_ref()
                .expect("checked")
                .details,
            [
                // The entry was read back as the installer wrote it.
                detail(CheckStep::Registration, StepOutcome::Pass),
                detail(CheckStep::Handshake, StepOutcome::Fail),
                detail(CheckStep::ToolsList, StepOutcome::Skipped),
                detail(CheckStep::ListDatasets, StepOutcome::Skipped),
                detail(CheckStep::AgentCommand, StepOutcome::Skipped),
            ]
        );
        let outcome = &applied.agent(scope).expect("applied").outcome;
        let Outcome::RolledBack { reason } = outcome else {
            panic!("the agent was rolled back: {outcome:?}");
        };
        assert!(reason.contains("your settings were restored"), "{reason}");
        // The backup of the run stays and holds the file as it was.
        let run = UtcTimestamp::try_from(RUN.to_owned()).expect("a valid time");
        let backup = rig
            .home
            .store
            .backup_dir(&run)
            .join(file.file_name().expect("a file name"));
        assert_eq!(read(&backup), *seed);
        // A failed check of a new agent leaves no entry in the record.
        assert!(!rig.record.agents.contains_key(id));
    }
    let saved = rig.home.store.load().expect("load").expect("a record");
    assert_eq!(saved, rig.record);
    assert!(
        rig.cli.calls.lock().expect("calls lock").is_empty(),
        "no command of an agent ran"
    );
}

#[test]
fn check_again_changes_no_file_and_gives_the_code_of_the_check() {
    let fake = FakeRagflow::start();
    let program = binary();
    let mut rig = rig(&program);
    rig.home.seed(&fake.base_url());
    rig.home.write_settings(&fake.base_url());
    let ids = [AgentId::ClaudeDesktop];
    let mut applied = rig.install(&ids, &program);
    let first = rig.run(&ids, &mut applied);
    assert_eq!(first.code, 0);
    assert_eq!(
        first.lines,
        ["Claude Desktop: set up, restart Claude Desktop"]
    );
    let config = rig.file(AgentId::ClaudeDesktop);
    let installed = read(&config);

    // Later the settings file of the server is gone: the server answers with a
    // configuration error, which is a failure.
    std::fs::remove_file(rig.home.settings()).expect("the settings file is removed");
    let report = rig.run_check();

    assert_eq!(report.code, 1);
    assert_eq!(
        report.lines,
        ["Claude Desktop: failed, the settings of the server are missing or invalid"]
    );
    assert_eq!(
        verdict(&report, AgentId::ClaudeDesktop).rollback,
        Rollback::NothingToRestore,
        "check again rolls nothing back"
    );
    assert_eq!(
        verdict(&report, AgentId::ClaudeDesktop)
            .report
            .as_ref()
            .expect("checked")
            .details,
        [
            detail(CheckStep::Registration, StepOutcome::Pass),
            detail(CheckStep::Handshake, StepOutcome::Pass),
            detail(CheckStep::ToolsList, StepOutcome::Pass),
            detail(CheckStep::ListDatasets, StepOutcome::Fail),
            detail(CheckStep::AgentCommand, StepOutcome::Skipped),
        ]
    );
    // The agents the record does not hold are not checked.
    for id in DISPLAY_ORDER
        .into_iter()
        .filter(|id| *id != AgentId::ClaudeDesktop)
    {
        assert!(verdict(&report, id).report.is_none(), "{}", id.label());
    }
    assert_eq!(read(&config), installed, "check again changes no file");
    assert_eq!(
        applied
            .agent(Scope::Agent(AgentId::ClaudeDesktop))
            .expect("applied")
            .outcome,
        Outcome::Applied
    );
    assert_eq!(
        rig.record.agents[&AgentId::ClaudeDesktop]
            .last_check
            .as_ref()
            .expect("a last check")
            .result,
        CheckResult::Fail
    );
    let saved = rig.home.store.load().expect("load").expect("a record");
    assert_eq!(saved, rig.record);
}
