//! The agents: the trait every agent module implements, ported from mmhmem
//! (`src/setup/agents/mod.rs` of that project, Apache-2.0; task 4.1). Spec:
//! `.kiro/specs/agent-setup`, design.md §7 "The agents"; Requirement 4 and
//! criterion 9.5.
//!
//! The installer registers this server, `ragflow-claude-mcp`, in up to five
//! agents, in the order of [`DISPLAY_ORDER`]: Claude Code, Claude Desktop,
//! Codex, OpenCode and Antigravity. Each agent is one module that implements
//! [`Agent`]: it tells whether it is installed ([`Agent::detect`]), plans the
//! changes to its configuration files as whole-file bytes, chained per file
//! with [`FileChain`] ([`Agent::plan`]), names its own command for the check
//! where it has one ([`Agent::check_command`]; the check itself is in other
//! modules), plans the removal of what the install record lists for it
//! ([`Agent::plan_remove`]) and says which steps are left to the user
//! ([`Agent::pending_steps`]). Submodules:
//!
//! - `env.rs`: [`Env`] (the folders, `PATH` and the OS) with the injectable
//!   [`CommandRunner`] and [`Clock`] for the agents' own CLIs, and the real
//!   [`SystemRunner`] and [`SystemClock`].
//! - `problem.rs`: [`AgentProblem`] and [`FileChain`].
//! - `doubles.rs` (tests only): a temporary home, a replaying runner and a
//!   clock that does not wait.
//!
//! [`AgentId`] is the one of the install record ([`crate::setup::record`]),
//! so the agent modules, the trait and the record speak of one type.
//!
//! **Rule for every agent module** (design.md §7; criteria 4.1 and 4.5):
//! edit leaf keys of the installer's own entry, `ragflow` (for example
//! `mcpServers.ragflow.command`), never replace a whole user-visible object;
//! go through the editors of [`crate::setup::edit`]; write the entry exactly
//! as the agent's own command writes it (the binary without an argument, and
//! `RAGFLOW_CONFIG_PATH` in the environment of the entry); keep every other
//! server, key, comment and the whitespace; and record `missing_parents`
//! before a set, so the removal prunes only parents the installer created.

use std::path::{Path, PathBuf};

use crate::setup::plan::Change;
pub use crate::setup::record::AgentId;
pub use crate::setup::record::{AgentRecord, PendingUserStep};

#[cfg(test)]
pub(crate) mod doubles;
mod env;
mod problem;

// One module per agent, in the order of `DISPLAY_ORDER` (tasks 4.2 to 4.5).
pub mod antigravity;
pub mod claude_code;
pub mod claude_desktop;
pub mod codex;
pub mod opencode;

pub use env::{
    Clock, CommandOutput, CommandRunner, DEFAULT_TIMEOUT, Env, Invocation, MAX_OUTPUT, RunError,
    SystemClock, SystemRunner,
};
pub use problem::{AgentProblem, FileChain, read_optional};

/// Every agent in the order the menu and the results list them.
pub const DISPLAY_ORDER: [AgentId; 5] = [
    AgentId::ClaudeCode,
    AgentId::ClaudeDesktop,
    AgentId::Codex,
    AgentId::OpenCode,
    AgentId::Antigravity,
];

impl AgentId {
    /// The stable key used in the install record and on the command line
    /// (the same name as its serde form).
    pub fn key(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::ClaudeDesktop => "claude_desktop",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    /// The agent for an [`AgentId::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        DISPLAY_ORDER.into_iter().find(|id| id.key() == key)
    }

    /// The agent's name as users know it ("Claude Code").
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    /// The position in [`DISPLAY_ORDER`].
    pub fn display_position(self) -> usize {
        DISPLAY_ORDER
            .iter()
            .position(|id| *id == self)
            .unwrap_or(DISPLAY_ORDER.len())
    }
}

/// Whether an agent is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    /// Found.
    Found {
        /// Its version, when the agent reports one.
        version: Option<String>,
        /// The program or folders that showed it is there.
        paths: Vec<PathBuf>,
    },
    /// Not found.
    NotFound {
        /// A plain reason, naming programs and folders only.
        reason: String,
    },
}

impl Detection {
    /// The agent was found.
    pub fn is_found(&self) -> bool {
        matches!(self, Self::Found { .. })
    }
}

/// The agent's own command that tells whether the agent sees the `ragflow`
/// server (design.md §7), for example `codex mcp list --json`. It says
/// nothing about the answer: the check reads it, in memory, and never shows
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCommand {
    /// The program: the agent's own command, as the bare name that `PATH`
    /// resolves (`codex`) or as its full path.
    pub program: PathBuf,
    /// The arguments after the program (`mcp list --json`).
    pub args: Vec<String>,
}

impl CheckCommand {
    /// The command `program` with `args`.
    pub fn new(program: impl Into<PathBuf>, args: &[&str]) -> Self {
        Self {
            program: program.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    /// The command as an [`Invocation`] for [`Env::run`], with the default
    /// time limit.
    pub fn invocation(&self) -> Invocation {
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        Invocation::new(&self.program, &args)
    }
}

/// One agent integration (design.md §7).
pub trait Agent: Send + Sync {
    /// Which agent.
    fn id(&self) -> AgentId;

    /// Whether the agent is installed: never writes anything. Found when its
    /// program is on the `PATH` of the environment or one of its folders
    /// exists; the version is what the agent's own `--version` says, when it
    /// says one. When it is not found, the reason names programs and folders
    /// only.
    fn detect(&self, env: &Env) -> Detection;

    /// The changes that register the server for this agent, chained per
    /// file. `binary` is the installed `ragflow-claude-mcp`, which the entry
    /// runs without an argument; `settings` is the settings file the entry
    /// names in `RAGFLOW_CONFIG_PATH`. `rec` is the agent's install record,
    /// if any, so a re-plan of an unchanged install gives no changes. A file
    /// that does not parse is an [`AgentProblem`]: the agent is skipped and
    /// named, the other agents go on (criterion 4.2). Reading only; nothing
    /// is written.
    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem>;

    /// The agent's own command of the check, where it has one; `None` for
    /// an agent without one (Claude Desktop).
    fn check_command(&self) -> Option<CheckCommand>;

    /// The changes that take out everything `rec` lists for this agent.
    fn plan_remove(&self, env: &Env, rec: &AgentRecord) -> Vec<Change>;

    /// The steps only the user can do once the entry is written (approve the
    /// server in Codex, restart Claude Desktop); the caller stores them in
    /// the agent's record. None by default.
    fn pending_steps(&self) -> Vec<PendingUserStep> {
        Vec::new()
    }
}

/// Every agent of this release, in the order of `DISPLAY_ORDER`. Each call gives
/// independent agents, so a test or a run can build its own.
pub fn registry() -> Vec<Box<dyn Agent>> {
    DISPLAY_ORDER.iter().map(|id| agent_of(*id)).collect()
}

/// A new agent of `id`.
pub fn agent_of(id: AgentId) -> Box<dyn Agent> {
    match id {
        AgentId::ClaudeCode => Box::new(claude_code::ClaudeCode::new()),
        AgentId::ClaudeDesktop => Box::new(claude_desktop::ClaudeDesktop::new()),
        AgentId::Codex => Box::new(codex::Codex::new()),
        AgentId::OpenCode => Box::new(opencode::OpenCode::new()),
        AgentId::Antigravity => Box::new(antigravity::Antigravity::new()),
    }
}

/// The agent of `id` among `agents`, when it is there.
pub fn find_agent(agents: &[Box<dyn Agent>], id: AgentId) -> Option<&dyn Agent> {
    agents
        .iter()
        .find(|agent| agent.id() == id)
        .map(|agent| &**agent)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::setup::agents::doubles::TestHome;
    use crate::setup::plan::Action;
    use crate::setup::record::{Os, Scope, Target};

    /// A tiny agent that writes the two paths `plan` is given into one owned
    /// file, in two changes, to exercise the chain.
    struct FakeAgent(AgentId);

    impl FakeAgent {
        fn file(env: &Env) -> PathBuf {
            env.home().join("fake").join("notes.txt")
        }

        /// A change that appends `line` to the file as the chain sees it.
        fn append(chain: &mut FileChain, id: AgentId, file: &Path, line: &str) -> Change {
            let before = chain.bytes(file).expect("readable");
            let mut after = before.clone().unwrap_or_default();
            after.extend_from_slice(line.as_bytes());
            Change {
                scope: Scope::Agent(id),
                target: Target::File {
                    file: file.to_path_buf(),
                },
                file: file.to_path_buf(),
                action: if before.is_some() {
                    Action::Update
                } else {
                    Action::Add
                },
                before,
                after: Some(after),
                owner_only: false,
                hide_diff: false,
                missing_parents: None,
                summary: format!("append {line}"),
            }
        }
    }

    impl Agent for FakeAgent {
        fn id(&self) -> AgentId {
            self.0
        }

        fn detect(&self, env: &Env) -> Detection {
            match env.find_program("fake") {
                Some(path) => Detection::Found {
                    version: None,
                    paths: vec![path],
                },
                None => Detection::NotFound {
                    reason: "fake is not on PATH".to_owned(),
                },
            }
        }

        fn plan(
            &self,
            env: &Env,
            binary: &Path,
            settings: &Path,
            _rec: Option<&AgentRecord>,
        ) -> Result<Vec<Change>, AgentProblem> {
            let file = Self::file(env);
            let mut chain = FileChain::new();
            for path in [binary, settings] {
                let line = path.to_string_lossy().into_owned();
                let change = Self::append(&mut chain, self.0, &file, &format!("{line}\n"));
                chain.push(change);
            }
            Ok(chain.into_changes())
        }

        fn check_command(&self) -> Option<CheckCommand> {
            None
        }

        fn plan_remove(&self, _env: &Env, _rec: &AgentRecord) -> Vec<Change> {
            Vec::new()
        }
    }

    #[test]
    fn display_order_lists_the_five_agents_in_the_order_of_the_display() {
        assert_eq!(
            DISPLAY_ORDER,
            [
                AgentId::ClaudeCode,
                AgentId::ClaudeDesktop,
                AgentId::Codex,
                AgentId::OpenCode,
                AgentId::Antigravity,
            ]
        );
        for (position, id) in DISPLAY_ORDER.into_iter().enumerate() {
            assert_eq!(id.display_position(), position);
        }
        assert_eq!(
            DISPLAY_ORDER
                .iter()
                .map(|id| id.label())
                .collect::<Vec<_>>(),
            [
                "Claude Code",
                "Claude Desktop",
                "Codex",
                "OpenCode",
                "Antigravity"
            ]
        );
    }

    #[test]
    fn agent_ids_round_trip_through_key_and_serde() {
        for id in DISPLAY_ORDER {
            assert_eq!(AgentId::from_key(id.key()), Some(id));
            let json = serde_json::to_string(&id).unwrap();
            assert_eq!(json, format!("\"{}\"", id.key()));
            assert_eq!(serde_json::from_str::<AgentId>(&json).unwrap(), id);
        }
        assert_eq!(AgentId::from_key("vim"), None);
        // The keys are the names of the install record.
        assert_eq!(AgentId::ClaudeCode.key(), "claude_code");
        assert_eq!(AgentId::ClaudeDesktop.key(), "claude_desktop");
        assert_eq!(AgentId::OpenCode.key(), "opencode");
    }

    #[test]
    fn a_fake_agent_chains_changes_per_file_and_gets_the_binary_and_the_settings() {
        let home = TestHome::new(Os::Linux);
        let agent = FakeAgent(AgentId::Codex);
        let file = FakeAgent::file(&home.env);
        home.write(&["fake", "notes.txt"], "start\n");
        let binary = Path::new("/opt/ragflow-claude-mcp");
        let settings = Path::new("/state/ragflow-mcp/config.json");
        let changes = agent
            .plan(&home.env, binary, settings, None)
            .expect("planned");
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|c| c.file == file));
        assert!(
            changes
                .iter()
                .all(|c| c.scope == Scope::Agent(AgentId::Codex))
        );
        assert_eq!(changes[0].before.as_deref(), Some(&b"start\n"[..]));
        assert_eq!(
            changes[0].after.as_deref(),
            Some(&b"start\n/opt/ragflow-claude-mcp\n"[..])
        );
        // The second change starts where the first ended.
        assert_eq!(changes[1].before, changes[0].after);
        assert_eq!(
            changes[1].after.as_deref(),
            Some(&b"start\n/opt/ragflow-claude-mcp\n/state/ragflow-mcp/config.json\n"[..])
        );
        // Reading only: the file is as it was.
        assert_eq!(std::fs::read(&file).unwrap(), b"start\n");
        assert_eq!(agent.check_command(), None);
        assert!(
            agent
                .plan_remove(&home.env, &AgentRecord::default())
                .is_empty()
        );
    }

    #[test]
    fn an_agent_is_found_by_its_program_or_not_found_with_a_reason() {
        let mut home = TestHome::new(Os::current());
        let agent = FakeAgent(AgentId::ClaudeCode);
        let Detection::NotFound { reason } = agent.detect(&home.env) else {
            unreachable!("nothing is installed in a fresh home");
        };
        assert_eq!(reason, "fake is not on PATH");
        assert!(!agent.detect(&home.env).is_found());
        home.install_program("fake");
        let found = agent.detect(&home.env);
        assert!(found.is_found());
        let Detection::Found { version, paths } = found else {
            unreachable!("found a moment ago");
        };
        assert_eq!(version, None);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].starts_with(home.bin()));
        // Without a PATH nothing is found.
        home.env.dirs.user_path.clear();
        assert!(!agent.detect(&home.env).is_found());
    }

    #[test]
    fn a_check_command_is_the_program_and_its_arguments() {
        let command = CheckCommand::new("codex", &["mcp", "list", "--json"]);
        assert_eq!(command.program, PathBuf::from("codex"));
        assert_eq!(command.args, ["mcp", "list", "--json"]);
        let invocation = command.invocation();
        assert_eq!(invocation.program, PathBuf::from("codex"));
        assert_eq!(invocation.args, ["mcp", "list", "--json"]);
        assert_eq!(invocation.cwd, None);
        assert!(invocation.envs.is_empty());
        assert_eq!(invocation.timeout, DEFAULT_TIMEOUT);
        // A full path and no arguments work too.
        let bare = CheckCommand::new("/usr/local/bin/agy", &[]);
        assert_eq!(bare.invocation().program_name(), "agy");
        assert!(bare.invocation().args.is_empty());
        assert_eq!(bare, CheckCommand::new("/usr/local/bin/agy", &[]));
    }

    #[test]
    fn the_default_pending_steps_are_empty_and_an_agent_is_a_trait_object() {
        let home = TestHome::new(Os::Windows);
        // The trait method has a default that an agent may leave out; the
        // agents are held as trait objects.
        let agent: Box<dyn Agent> = Box::new(FakeAgent(AgentId::Antigravity));
        assert_eq!(agent.id(), AgentId::Antigravity);
        assert!(agent.pending_steps().is_empty());
        assert!(!agent.detect(&home.env).is_found());
    }

    #[test]
    fn the_registry_lists_every_agent_in_display_order() {
        let agents = registry();
        let ids: Vec<AgentId> = agents.iter().map(|agent| agent.id()).collect();
        assert_eq!(ids, DISPLAY_ORDER.to_vec());
        for id in DISPLAY_ORDER {
            let found = find_agent(&agents, id).expect("the agent is in the registry");
            assert_eq!(found.id(), id);
        }
        // A shorter list does not hold every agent.
        assert!(find_agent(&agents[..2], AgentId::Antigravity).is_none());
        // A second registry lists the same agents in the same order.
        let again: Vec<AgentId> = registry().iter().map(|agent| agent.id()).collect();
        assert_eq!(again, ids);
    }
}
