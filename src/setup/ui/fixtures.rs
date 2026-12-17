//! Test fixtures of the flows (task 7.2): a temporary home with the agent
//! doubles, the dependencies of the flow with a scripted session over MCP and a
//! scripted test of the model, records in given states and a digest of the
//! whole temporary folder. Ported after mmhmem, `src/setup/ui/fixtures.rs` of
//! that project (Apache-2.0).
//!
//! Nothing here reads the real user folders, starts a server, calls a model or
//! touches the registry: the session and the test of the model are doubles, and
//! there is no store for `PATH` unless a test gives one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::Deps;
use super::Releases;
use super::flow::{Flow, HomeAction, ModelTester, Newest, Next};
use super::flow_settings::Field;
use crate::setup::agents::doubles::{Reply, TestHome};
use crate::setup::check::{SessionFailure, SessionReport};
use crate::setup::check_agent::McpProbe;
use crate::setup::check_session::ServerEntry;
use crate::setup::model_check::{ModelInput, ModelOutcome};
use crate::setup::record::{
    AgentId, AgentRecord, CheckResult, InstallRecord, LastCheck, Os, PendingUserStep, RecordStore,
    ReleaseTag, Sha256Hex, UtcTimestamp,
};
use crate::setup::user_path::NoUserPath;

/// The bytes of the program at its permanent place.
pub(crate) const PROGRAM: &[u8] = b"the program the agents launch";

/// The address of RAGFlow the tests enter.
pub(crate) const RAGFLOW_ADDRESS: &str = "https://ragflow.example";

/// The key of RAGFlow the tests enter; not a key of anything.
pub(crate) const RAGFLOW_KEY: &str = "ragflow-key-not-a-real-one-0123456789";

/// The key of the model the tests enter; not a key of anything.
pub(crate) const MODEL_KEY: &str = "model-key-not-a-real-one-0123456789";

/// The name of the model the tests enter.
pub(crate) const MODEL_NAME: &str = "gpt-4.1-mini";

/// The token of another server in the settings files of the agents; not a key
/// of anything. It sits next to the entry of `ragflow`, where the difference
/// of the file would show it (criterion 10.2).
pub(crate) const FOREIGN_TOKEN: &str = "other-token-not-a-real-one";

/// The time every run of a test starts at: it names the folder of the backups.
pub(crate) const RUN: &str = "2026-12-17T10:00:00Z";

/// `~/.claude.json` with a setting of Claude Code and another server.
pub(crate) const CLAUDE_SEED: &str = "{\n  \"numStartups\": 7,\n  \"mcpServers\": {\n\
     \"other\": {\n      \"command\": \"other\",\n\
     \"env\": { \"OTHER_TOKEN\": \"other-token-not-a-real-one\" }\n    }\n  }\n}\n";

/// `~/.codex/config.toml` with a setting of the user and another server.
pub(crate) const CODEX_SEED: &str = "# mine\nmodel = \"o3\"\n\n\
     [mcp_servers.other]\ncommand = \"other\"\n\n\
     [mcp_servers.other.env]\nOTHER_TOKEN = \"other-token-not-a-real-one\"\n";

/// `~/.config/opencode/opencode.jsonc` with a comment, a theme and another
/// server.
pub(crate) const OPENCODE_SEED: &str = "{\n  // keep me\n  \"theme\": \"dark\",\n\
     \"mcp\": {\n    \"servers\": {\n      \"other\": {\n\
     \"type\": \"local\",\n\
     \"command\": [\"other\"],\n\
     \"environment\": { \"OTHER_TOKEN\": \"other-token-not-a-real-one\" }\n\
     }\n    }\n  }\n}\n";

/// `claude_desktop_config.json` with another server.
pub(crate) const DESKTOP_SEED: &str = "{\n  \"mcpServers\": {\n\
     \"other\": {\n      \"command\": \"other\",\n\
     \"env\": { \"OTHER_TOKEN\": \"other-token-not-a-real-one\" }\n    }\n  }\n}\n";

/// `~/.gemini/config/mcp_config.json` with another server.
pub(crate) const GEMINI_SEED: &str = "{\n  \"mcpServers\": {\n    \"other\": {\n\
     \"command\": \"other\",\n      \"disabled\": false,\n\
     \"env\": { \"OTHER_TOKEN\": \"other-token-not-a-real-one\" }\n    }\n  }\n}\n";

/// Every agent, in the order of the display.
pub(crate) const ALL: [AgentId; 5] = [
    AgentId::ClaudeCode,
    AgentId::ClaudeDesktop,
    AgentId::Codex,
    AgentId::OpenCode,
    AgentId::Antigravity,
];

pub(crate) fn tag(text: &str) -> ReleaseTag {
    ReleaseTag::try_from(text.to_owned()).expect("a release tag")
}

pub(crate) fn at(text: &str) -> UtcTimestamp {
    UtcTimestamp::try_from(text.to_owned()).expect("a UTC time")
}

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
pub(crate) struct FakeProbe {
    answer: Mutex<Answer>,
    seen: Mutex<Vec<ServerEntry>>,
}

impl McpProbe for FakeProbe {
    fn probe(&self, entry: &ServerEntry) -> SessionReport {
        self.seen.lock().expect("probe lock").push(entry.clone());
        match self.answer.lock().expect("probe lock").clone() {
            Answer::Pass => SessionReport::passed_with(None),
            Answer::Pending => SessionReport::passed_with(Some(
                crate::setup::check_text::RAGFLOW_DID_NOT_ANSWER.to_owned() + "HTTP 500",
            )),
            Answer::Fail(failure) => SessionReport::failed_with(failure),
        }
    }
}

impl FakeProbe {
    /// Every later session fails with `failure`.
    pub(crate) fn fail_with(&self, failure: SessionFailure) {
        *self.answer.lock().expect("probe lock") = Answer::Fail(failure);
    }

    /// Every later session has RAGFlow not answering.
    pub(crate) fn pend(&self) {
        *self.answer.lock().expect("probe lock") = Answer::Pending;
    }

    /// The entries the sessions were given, in order.
    pub(crate) fn seen(&self) -> Vec<ServerEntry> {
        self.seen.lock().expect("probe lock").clone()
    }
}

/// The test of the model without a call; it answers `Ok` until a test says
/// otherwise.
pub(crate) struct FakeModel {
    outcome: Mutex<ModelOutcome>,
    asked: Mutex<Vec<ModelInput>>,
}

impl Default for FakeModel {
    fn default() -> Self {
        Self {
            outcome: Mutex::new(ModelOutcome::Ok),
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl ModelTester for FakeModel {
    fn test(&self, input: &ModelInput) -> ModelOutcome {
        self.asked.lock().expect("model lock").push(input.clone());
        self.outcome.lock().expect("model lock").clone()
    }
}

impl FakeModel {
    /// What every later test answers.
    pub(crate) fn answer(&self, outcome: ModelOutcome) {
        *self.outcome.lock().expect("model lock") = outcome;
    }

    /// The inputs of the tests so far, in order.
    pub(crate) fn asked(&self) -> Vec<ModelInput> {
        self.asked.lock().expect("model lock").clone()
    }
}

/// A temporary home and the dependencies of the flow on it.
pub(crate) struct Fx {
    pub(crate) home: TestHome,
    pub(crate) deps: Deps,
    pub(crate) probe: Arc<FakeProbe>,
    pub(crate) model: Arc<FakeModel>,
}

/// A fresh Linux-rules home with no agent and no program: the record folder is
/// the one of the record rules, the program belongs in `~/.local/bin`, the
/// session and the test of the model are doubles, no release key is trusted,
/// every run starts at [`RUN`] and no user `PATH` can be changed.
pub(crate) fn bare() -> Fx {
    let home = TestHome::new(Os::Linux);
    let store = RecordStore::locate(&home.env.dirs.location_input()).expect("the record folder");
    let probe = Arc::new(FakeProbe::default());
    let model = Arc::new(FakeModel::default());
    let deps = Deps {
        env: home.env.clone(),
        store,
        binary: home
            .home()
            .join(".local")
            .join("bin")
            .join("ragflow-claude-mcp"),
        install_from: None,
        paths: Arc::new(NoUserPath),
        releases: Releases {
            keys: Vec::new(),
            ..Releases::github()
        },
        version: tag("v0.4.0"),
        // The time of every run is fixed, so that the folder of the backups is
        // known.
        now: Arc::new(|| at(RUN)),
        probe: probe.clone(),
        model: model.clone(),
        in_use: Arc::new(|_| Vec::new()),
    };
    Fx {
        home,
        deps,
        probe,
        model,
    }
}

/// A home with the program in place and no agent.
pub(crate) fn fx() -> Fx {
    let fx = bare();
    fx.put_program(fx.deps.binary.clone(), PROGRAM);
    fx
}

/// A home where every agent is installed, with the program in place.
pub(crate) fn with_clis() -> Fx {
    with_agents(fx())
}

/// The same home without a program at its permanent place: the install command
/// brings one.
pub(crate) fn bare_with_clis() -> Fx {
    with_agents(bare())
}

/// Installs every agent in `fx`, with its own command answering like the real
/// one for this home's program, and a settings file of its own.
fn with_agents(fx: Fx) -> Fx {
    for program in ["claude", "codex", "opencode", "agy"] {
        fx.home.install_program(program);
    }
    fx.write(
        &[".config", "Claude", "claude_desktop_config.json"],
        DESKTOP_SEED,
    );
    fx.write(&[".claude.json"], CLAUDE_SEED);
    fx.write(&[".codex", "config.toml"], CODEX_SEED);
    fx.write(&[".config", "opencode", "opencode.jsonc"], OPENCODE_SEED);
    fx.write(&[".gemini", "config", "mcp_config.json"], GEMINI_SEED);
    fx.script_checks();
    fx
}

impl Fx {
    /// The settings file of this home, in the folder of the record.
    pub(crate) fn settings(&self) -> PathBuf {
        self.deps.store.dir().join("config.json")
    }

    /// Writes `bytes` as the program at `path`, with its folders.
    pub(crate) fn put_program(&self, path: PathBuf, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("program folder");
        std::fs::write(&path, bytes).expect("the program");
    }

    /// Scripts the commands of the agents as connected to this home's program.
    pub(crate) fn script_checks(&self) {
        let binary = &self.deps.binary;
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

    /// The flow as `setup` starts it, with the release answer given.
    pub(crate) fn flow(&self, newest: Newest) -> Flow {
        let mut flow = Flow::load(self.deps.clone());
        flow.set_newest(newest);
        flow
    }

    /// Saves `record` as the install record.
    pub(crate) fn save(&self, record: &InstallRecord) {
        self.deps.store.save(record).expect("save record");
    }

    /// Writes `text` under the home and returns the path.
    pub(crate) fn write(&self, rel: &[&str], text: &str) -> PathBuf {
        self.home.write(rel, text)
    }

    /// A digest of every file and folder in the temporary folder.
    pub(crate) fn digest(&self) -> String {
        let mut entries = Vec::new();
        walk(self.home.dir.path(), self.home.dir.path(), &mut entries);
        entries.sort();
        Sha256Hex::of(entries.join("\n").as_bytes())
            .as_str()
            .to_owned()
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        if path.is_dir() {
            out.push(format!("dir {rel}"));
            walk(root, &path, out);
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            out.push(format!("file {rel} {}", Sha256Hex::of(&bytes).as_str()));
        }
    }
}

/// `claude mcp get ragflow` for a server Claude Code is connected to.
pub(crate) fn claude_get(binary: &Path) -> String {
    format!(
        "ragflow:\n  Scope: User config (available in all your projects)\n  Status: ✔ \
         Connected\n  Type: stdio\n  Command: {}\n  Environment:\n",
        binary.display()
    )
}

/// `codex mcp list --json` with the entry of the server, enabled and without an
/// argument.
pub(crate) fn codex_list(binary: &Path) -> String {
    json!([{
        "name": "ragflow",
        "enabled": true,
        "transport": {"type": "stdio", "command": binary.to_string_lossy(), "args": []}
    }])
    .to_string()
}

/// `agy mcp list` with the row of the server.
pub(crate) fn agy_list(binary: &Path) -> String {
    format!(
        "NAME    TYPE   STATUS   COMMAND/URL\nragflow  stdio  enabled  {}\n",
        binary.display()
    )
}

/// A record entry with a check result and pending steps.
pub(crate) fn agent_record(result: CheckResult, pending: &[PendingUserStep]) -> AgentRecord {
    AgentRecord {
        managed: Vec::new(),
        pending_user_steps: pending.to_vec(),
        last_check: Some(LastCheck {
            at: at("2026-12-16T09:31:12Z"),
            result,
            details: Vec::new(),
        }),
    }
}

/// A record of release `release` with `agents`.
pub(crate) fn record(release: &str, agents: Vec<(AgentId, AgentRecord)>) -> InstallRecord {
    let mut record = InstallRecord::new();
    record.release = Some(tag(release));
    record.agents = agents.into_iter().collect();
    record
}

/// Enters the settings of a first install: everything is answered.
pub(crate) fn answer_settings(flow: &mut Flow) {
    for (field, answer) in [
        (Field::RagflowAddress, RAGFLOW_ADDRESS),
        (Field::RagflowKey, RAGFLOW_KEY),
        (Field::ModelKind, "openai"),
        (Field::ModelName, MODEL_NAME),
        (Field::ModelKey, MODEL_KEY),
    ] {
        flow.answer_settings(field, answer)
            .expect("the answer is taken");
    }
}

/// Installs the default choices on `fx` through the flow, asserting that each
/// screen leads to the next and that the install passes its check.
pub(crate) fn install(fx: &Fx) -> Flow {
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    assert!(!flow.review().is_empty());
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    flow
}
