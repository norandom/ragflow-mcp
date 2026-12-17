//! The Codex integration, ported from mmhmem (`src/setup/agents/codex.rs` of
//! that project, Apache-2.0; task 4.4). Spec: `.kiro/specs/agent-setup`,
//! design.md §7 "The agents"; Requirement 4.
//!
//! Plans, in `<CODEX_HOME or ~/.codex>`:
//!
//! - `config.toml`: `[mcp_servers.ragflow]` with `command` (the installed
//!   `ragflow-claude-mcp`, run without an argument) and
//!   `[mcp_servers.ragflow.env]` with `RAGFLOW_CONFIG_PATH` (the settings
//!   file), through [`set_table`](crate::setup::edit::toml::set_table), which
//!   keeps every other key of the table (`enabled`, `cwd`, another variable in
//!   `env`, ...) and the rest of the file as it is. It is the entry `codex mcp
//!   add` writes (research.md §9), so there is no `args`: a key that is there
//!   is removed. The record hashes only `command`, `args` and
//!   `env.RAGFLOW_CONFIG_PATH`. An entry that is already the planned one is
//!   kept and recorded, and no byte of the file changes (criterion 4.6).
//!
//! The user approves the server in Codex once the entry is written:
//! [`Agent::pending_steps`] names that step. `codex mcp list --json` prints
//! env values unmasked, so only the check (task 5.2) runs it, parsing it in
//! memory.
//!
//! **Removal** takes out only what the record lists. `RAGFLOW_CONFIG_PATH`
//! leaves the `env` table, then `command` and `args` leave the `ragflow`
//! table; keys and variables the user added stay byte-identical, and a table
//! left with nothing goes whole. A `config.toml` the installer created that
//! held nothing else is deleted.

use std::path::{Path, PathBuf};

use super::{
    Agent, AgentId, AgentProblem, AgentRecord, CheckCommand, Detection, Env, FileChain, Invocation,
    PendingUserStep,
};
use crate::setup::edit::toml::{self as etoml, McpServerEntry, TomlEditError};
use crate::setup::plan::{Action, Change};
use crate::setup::record::{KeySegment, ManagedEntry, Scope, Target};

/// The agent of this module.
const ID: AgentId = AgentId::Codex;
/// The scope of its changes.
const SCOPE: Scope = Scope::Agent(ID);
/// `[mcp_servers.ragflow]`: the table of the entry.
const TABLE: [&str; 2] = ["mcp_servers", "ragflow"];
/// The keys of that table the installer owns.
const TABLE_KEYS: [&str; 2] = ["command", "args"];
/// `[mcp_servers.ragflow.env]`: the environment of the entry.
const ENV_TABLE: [&str; 3] = ["mcp_servers", "ragflow", "env"];
/// The one variable of that environment the installer owns.
const ENV_KEY: &str = "RAGFLOW_CONFIG_PATH";
/// What the record hashes of the entry: the keys of the table and, through
/// the dot, the one variable of `env`.
const MANAGED_KEYS: [&str; 3] = ["command", "args", "env.RAGFLOW_CONFIG_PATH"];

/// The Codex integration.
#[derive(Debug, Clone, Copy, Default)]
pub struct Codex;

impl Codex {
    /// A Codex integration. The server and its settings file are given to
    /// [`Agent::plan`] with each plan.
    pub fn new() -> Self {
        Self
    }

    /// The changes that take out one recorded entry of `config.toml`: none
    /// when its file is gone or when the entry is not the installer's table.
    ///
    /// The variable leaves the `env` table first, so that an `env` left with
    /// nothing goes whole and the table above it is then left with only the
    /// keys of the installer. A file the installer created that is empty
    /// without the entry is deleted after the table, by a change of its own:
    /// only a whole file can be deleted, never a table.
    fn removal(chain: &mut FileChain, entry: &ManagedEntry) -> Result<Vec<Change>, AgentProblem> {
        let Target::TomlTable { file, .. } = &entry.target else {
            return Ok(Vec::new());
        };
        let Some(text) = chain.text(file)? else {
            return Ok(Vec::new());
        };
        let problem = toml_problem(file);
        let without_env = etoml::remove_keys(&text, &ENV_TABLE, &[ENV_KEY]).map_err(&problem)?;
        let after = etoml::remove_keys(&without_env, &TABLE, &TABLE_KEYS)
            .map_err(&problem)?
            .into_bytes();
        let delete = after.is_empty() && entry.created_file;
        let mut changes = vec![Change {
            action: Action::Remove,
            ..change(
                entry.target.clone(),
                file,
                Some(text.into_bytes()),
                Some(after),
                remove_summary(file),
            )
        }];
        if delete {
            changes.push(change(
                Target::File { file: file.clone() },
                file,
                Some(Vec::new()),
                None,
                delete_summary(file),
            ));
        }
        Ok(changes)
    }
}

impl Agent for Codex {
    fn id(&self) -> AgentId {
        ID
    }

    fn detect(&self, env: &Env) -> Detection {
        let program = env.find_program("codex");
        let home = env.codex_home();
        let mut paths: Vec<PathBuf> = program.iter().cloned().collect();
        if home.exists() {
            paths.push(home.clone());
        }
        if paths.is_empty() {
            tracing::debug!("codex is not on PATH and {} does not exist", home.display());
            return Detection::NotFound {
                reason: not_installed(),
            };
        }
        let version = program
            .and_then(|p| env.run(&Invocation::new(p, &["--version"])).ok())
            .filter(|out| out.success())
            .and_then(|out| out.stdout.lines().next().map(str::trim).map(str::to_owned))
            .map(|line| line.strip_prefix("codex-cli ").unwrap_or(&line).to_owned())
            .filter(|v| !v.is_empty());
        Detection::Found { version, paths }
    }

    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        let file = config_file(env);
        let mut chain = FileChain::new();
        let before = chain.bytes(&file)?;
        let text = chain.text(&file)?.unwrap_or_default();
        let problem = toml_problem(&file);
        let existed = etoml::get_table(&text, &TABLE).map_err(&problem)?.is_some();
        let entry = McpServerEntry {
            command: binary.to_string_lossy().into_owned(),
            args: None,
            env: vec![(ENV_KEY.to_owned(), settings.to_string_lossy().into_owned())],
        };
        let after = etoml::set_table(&text, &TABLE, &entry).map_err(&problem)?;
        let same = before.as_deref() == Some(after.as_bytes());
        let summary = match (existed, same) {
            (false, _) => add_summary(&file),
            (true, true) => keep_summary(&file),
            (true, false) => update_summary(&file),
        };
        let mut planned = change(
            mcp_target(&file),
            &file,
            before,
            Some(after.into_bytes()),
            summary,
        );
        planned.action = if existed { Action::Update } else { Action::Add };
        push_unless_noop(&mut chain, rec, planned);
        Ok(chain.into_changes())
    }

    fn check_command(&self) -> Option<CheckCommand> {
        Some(CheckCommand::new("codex", &["mcp", "list", "--json"]))
    }

    fn plan_remove(&self, _env: &Env, rec: &AgentRecord) -> Vec<Change> {
        let mut chain = FileChain::new();
        for entry in &rec.managed {
            match Self::removal(&mut chain, entry) {
                Ok(changes) => changes.into_iter().for_each(|c| chain.push(c)),
                Err(problem) => {
                    tracing::warn!("{problem}; the entry stays and its file is left as it is")
                }
            }
        }
        chain.into_changes()
    }

    fn pending_steps(&self) -> Vec<PendingUserStep> {
        vec![PendingUserStep::ApproveInCodex]
    }
}

/// `config.toml` in `<CODEX_HOME or ~/.codex>`.
fn config_file(env: &Env) -> PathBuf {
    env.codex_home().join("config.toml")
}

/// The key path of a few names that are all literals
/// ([`key_path`](crate::setup::record::key_path)). Such a name is never
/// empty, long or a control character, so nothing is dropped; one that is
/// would be left out rather than stop the planning.
fn keys(parts: &[&str]) -> Vec<KeySegment> {
    parts
        .iter()
        .filter_map(|part| KeySegment::try_from(*part).ok())
        .collect()
}

/// The record target of the entry in `file`: the table, with the keys the
/// installer owns as its managed keys.
fn mcp_target(file: &Path) -> Target {
    Target::TomlTable {
        file: file.to_path_buf(),
        key: keys(&TABLE),
        managed_keys: Some(keys(&MANAGED_KEYS)),
    }
}

fn toml_problem(file: &Path) -> impl Fn(TomlEditError) -> AgentProblem + '_ {
    |error| AgentProblem::Toml {
        file: file.to_path_buf(),
        error,
    }
}

/// "Let Codex use ragflow (adds ragflow to Codex's server list in <file>)".
fn add_summary(file: &Path) -> String {
    let label = ID.label();
    format!(
        "Let {label} use ragflow (adds ragflow to {label}'s server list in {})",
        file.display()
    )
}

/// "Update ragflow in Codex's server list (<file>)".
fn update_summary(file: &Path) -> String {
    format!(
        "Update ragflow in {}'s server list ({})",
        ID.label(),
        file.display()
    )
}

/// "Keep ragflow in Codex's server list as it is and record it (<file>)".
fn keep_summary(file: &Path) -> String {
    format!(
        "Keep ragflow in {}'s server list as it is and record it ({})",
        ID.label(),
        file.display()
    )
}

/// "Remove ragflow from Codex (changes <file>)".
fn remove_summary(file: &Path) -> String {
    format!(
        "Remove ragflow from {} (changes {})",
        ID.label(),
        file.display()
    )
}

/// "Delete <file>: the installer created it and it is empty without the
/// entry".
fn delete_summary(file: &Path) -> String {
    format!(
        "Delete {}: the installer created it and it is empty without the entry",
        file.display()
    )
}

/// "Codex is not installed".
fn not_installed() -> String {
    format!("{} is not installed", ID.label())
}

/// The change of `file` for `target`: added, updated or removed by whether
/// `before` and `after` exist.
fn change(
    target: Target,
    file: &Path,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    summary: String,
) -> Change {
    let action = match (&before, &after) {
        (_, None) => Action::Remove,
        (None, _) => Action::Add,
        (Some(_), Some(_)) => Action::Update,
    };
    Change {
        scope: SCOPE,
        target,
        file: file.to_path_buf(),
        action,
        before,
        after,
        // The difference of the entry shows the entry alone (`Change::diff`):
        // the other servers of the file and their secrets never reach the
        // screen (criterion 10.2). The file keeps its own permissions.
        owner_only: false,
        hide_diff: false,
        missing_parents: None,
        summary,
    }
}

/// Adds `change` unless it changes nothing and the record already tracks it:
/// an entry that is already the planned one goes to the record only.
fn push_unless_noop(chain: &mut FileChain, rec: Option<&AgentRecord>, change: Change) {
    let tracked = rec.is_some_and(|r| r.managed.iter().any(|e| e.target == change.target));
    if !(tracked && change.before == change.after) {
        chain.push(change);
    }
}

#[cfg(test)]
mod tests {
    //! Tests of the Codex integration (task 4.4): the install, a re-plan
    //! with a moved binary or settings file, the entry `codex mcp add` wrote,
    //! a duplicate table, the removal, keys and variables of the user, the
    //! detection and files that cannot be edited. Temporary homes only.

    use std::path::{Path, PathBuf};

    use super::*;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::plan::{NO_DIFF, Outcome, Plan};
    use crate::setup::plan_apply::apply;
    use crate::setup::record::{
        AgentRecord, Drift, EntryState, InstallRecord, Os, Probe, RecordStore, UtcTimestamp,
        detect_drift, key_path,
    };

    /// A `config.toml` of a user: comments, a profile, another server and
    /// CRLF line endings.
    const CONFIG_SEED: &str = "# my codex\r\nmodel = \"o3\"\r\n\r\n[profiles.fast]\r\nmodel = \"o4-mini\" # quick\r\n\r\n[mcp_servers.other]\r\ncommand = \"npx\"\r\nargs = [\"-y\", \"other\"]\r\n";

    struct Fx {
        home: TestHome,
        store: RecordStore,
        record: InstallRecord,
        codex: Codex,
        binary: PathBuf,
        settings: PathBuf,
    }

    impl Fx {
        fn new() -> Self {
            let home = TestHome::new(Os::Linux);
            let binary = home.bin().join("ragflow-claude-mcp");
            let state = home.dir.path().join("state");
            let settings = state.join("ragflow-mcp").join("config.json");
            let store = RecordStore::new(state);
            Self {
                home,
                store,
                record: InstallRecord::new(),
                codex: Codex::new(),
                binary,
                settings,
            }
        }

        /// `~/.codex/config.toml`.
        fn config(&self) -> PathBuf {
            self.home.home().join(".codex").join("config.toml")
        }

        fn plan(&self) -> Result<Vec<Change>, AgentProblem> {
            self.codex.plan(
                &self.home.env,
                &self.binary,
                &self.settings,
                self.record.agents.get(&ID),
            )
        }

        fn run(&mut self, changes: Vec<Change>) {
            let run = UtcTimestamp::try_from("2026-12-16T09:30:00Z".to_owned()).unwrap();
            let report = apply(&Plan { run, changes }, &self.store, &mut self.record);
            for agent in &report.agents {
                assert_eq!(agent.outcome, Outcome::Applied);
            }
        }

        fn install(&mut self) {
            let changes = self.plan().expect("plan");
            self.run(changes);
        }

        fn remove_all(&mut self) {
            let rec = self.record.agents.get(&ID).cloned().unwrap_or_default();
            let changes = self.codex.plan_remove(&self.home.env, &rec);
            self.run(changes);
        }

        fn assert_no_drift(&self) {
            let reports = detect_drift(&self.record, &Probe::default());
            assert!(!reports.is_empty());
            for r in reports {
                assert_eq!(r.drift, Drift::Unchanged, "{:?}", r.target);
            }
        }
    }

    fn text(file: &Path) -> String {
        std::fs::read_to_string(file).expect("file")
    }

    fn seed(file: &Path, content: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    fn plain(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// The planned bytes as text.
    fn utf8(bytes: Option<&[u8]>) -> String {
        std::str::from_utf8(bytes.expect("planned bytes"))
            .expect("UTF-8")
            .to_owned()
    }

    /// How the TOML editor writes `value` as a string.
    fn quoted(value: &str) -> String {
        let one = etoml::set_table(
            "",
            &["t"],
            &McpServerEntry {
                command: value.to_owned(),
                ..Default::default()
            },
        )
        .unwrap();
        one.trim_end()
            .rsplit_once("command = ")
            .unwrap()
            .1
            .to_owned()
    }

    /// The entry the installer plans for `binary` and `settings`.
    fn entry(binary: &Path, settings: &Path) -> McpServerEntry {
        McpServerEntry {
            command: plain(binary),
            args: None,
            env: vec![("RAGFLOW_CONFIG_PATH".into(), plain(settings))],
        }
    }

    #[test]
    fn install_applies_with_no_drift_and_a_replan_has_zero_changes() {
        let mut fx = Fx::new();
        fx.install();
        fx.assert_no_drift();
        let rec = fx.record.agents.get(&ID).expect("Codex is recorded");
        assert_eq!(rec.managed.len(), 1);
        assert_eq!(rec.managed[0].state, EntryState::Done);
        assert_eq!(rec.managed[0].target, mcp_target(&fx.config()));
        let config = text(&fx.config());
        assert!(config.contains("[mcp_servers.ragflow]"));
        assert!(config.contains("[mcp_servers.ragflow.env]"));
        assert!(!config.contains("args"));
        assert_eq!(
            etoml::get_table(&config, &TABLE).unwrap(),
            Some(entry(&fx.binary, &fx.settings))
        );
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn replan_with_a_moved_binary_or_settings_file_changes_only_its_line() {
        let mut fx = Fx::new();
        fx.install();
        let first = text(&fx.config());
        let old_binary = plain(&fx.binary);
        let old_settings = plain(&fx.settings);
        fx.binary = fx.home.bin().join("moved").join("ragflow-claude-mcp");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].summary, update_summary(&fx.config()));
        fx.run(changes);
        fx.assert_no_drift();
        let second = text(&fx.config());
        assert_eq!(
            second,
            first.replace(&quoted(&old_binary), &quoted(&plain(&fx.binary)))
        );
        fx.settings = fx.home.dir.path().join("elsewhere").join("config.json");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1, "only the variable differs");
        fx.run(changes);
        fx.assert_no_drift();
        assert_eq!(
            text(&fx.config()),
            second.replace(&quoted(&old_settings), &quoted(&plain(&fx.settings)))
        );
    }

    #[test]
    fn a_missing_file_is_created_with_the_two_tables_and_a_blank_line_between_them() {
        let mut fx = Fx::new();
        let changes = fx.plan().expect("plan");
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert_eq!(change.file, fx.config());
        assert_eq!(change.target, mcp_target(&fx.config()));
        assert_eq!(change.scope, SCOPE);
        assert_eq!(change.missing_parents, None);
        assert_eq!(change.summary, add_summary(&fx.config()));
        let after = utf8(change.after.as_deref());
        let lines: Vec<&str> = after.lines().collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0], "[mcp_servers.ragflow]");
        assert_eq!(
            lines[1],
            format!("command = {}", quoted(&plain(&fx.binary)))
        );
        assert_eq!(lines[2], "", "a blank line between the two tables");
        assert_eq!(lines[3], "[mcp_servers.ragflow.env]");
        assert_eq!(
            lines[4],
            format!("RAGFLOW_CONFIG_PATH = {}", quoted(&plain(&fx.settings)))
        );
        assert!(after.ends_with('\n'));
        assert!(!after.contains("args"));
        assert_eq!(
            etoml::get_table(&after, &TABLE).unwrap(),
            Some(entry(&fx.binary, &fx.settings))
        );
        // Planning reads only.
        assert!(!fx.config().exists());
        fx.run(changes);
        assert_eq!(text(&fx.config()), after);
        let rec = fx.record.agents.get(&ID).expect("Codex is recorded");
        assert_eq!(rec.managed.len(), 1);
        assert!(
            rec.managed[0].created_file,
            "the installer created the file"
        );
        assert_eq!(rec.managed[0].missing_parents, None);
        fx.assert_no_drift();
    }

    #[test]
    fn an_existing_file_keeps_its_servers_comments_crlf_and_the_key_of_the_user() {
        let mut fx = Fx::new();
        let seeded = format!(
            "{CONFIG_SEED}# written by hand\r\n[mcp_servers.ragflow]\r\ncommand   =   \"/old/ragflow-claude-mcp\"   # mine\r\nenabled = true\r\n"
        );
        seed(&fx.config(), &seeded);
        let changes = fx.plan().expect("plan");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].before.as_deref(), Some(seeded.as_bytes()));
        // Only the command changes, where it was; the `env` table is added
        // after the keys that were there.
        let expected = format!(
            "{CONFIG_SEED}# written by hand\r\n[mcp_servers.ragflow]\r\ncommand   =   {}   # mine\r\nenabled = true\r\n\r\n[mcp_servers.ragflow.env]\r\nRAGFLOW_CONFIG_PATH = {}\r\n",
            quoted(&plain(&fx.binary)),
            quoted(&plain(&fx.settings))
        );
        assert_eq!(changes[0].after.as_deref(), Some(expected.as_bytes()));
        assert_eq!(text(&fx.config()), seeded, "planning writes nothing");
        fx.run(changes);
        assert_eq!(text(&fx.config()), expected);
        assert!(!expected.replace("\r\n", "").contains('\n'), "still CRLF");
        assert_eq!(
            etoml::get_table(&expected, &TABLE).unwrap(),
            Some(entry(&fx.binary, &fx.settings))
        );
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn an_old_args_is_removed_and_a_variable_of_the_user_in_env_stays() {
        let mut fx = Fx::new();
        let seeded = "model = \"o3\"\n\n[mcp_servers.ragflow]\ncommand = \"/old/ragflow-claude-mcp\"\n# my args\nargs = [\"stdio\"] # old server\n\n[mcp_servers.ragflow.env]\nTOKEN = \"x\" # mine\nRAGFLOW_CONFIG_PATH = \"/old/settings.json\"\n";
        seed(&fx.config(), seeded);
        fx.install();
        // The comment above `args` and the inline comment go with the key.
        let expected = format!(
            "model = \"o3\"\n\n[mcp_servers.ragflow]\ncommand = {}\n\n[mcp_servers.ragflow.env]\nTOKEN = \"x\" # mine\nRAGFLOW_CONFIG_PATH = {}\n",
            quoted(&plain(&fx.binary)),
            quoted(&plain(&fx.settings))
        );
        assert_eq!(text(&fx.config()), expected);
        // The variable of the user is read back with the entry and is not drift.
        let mut want = entry(&fx.binary, &fx.settings);
        want.env.insert(0, ("TOKEN".into(), "x".into()));
        assert_eq!(etoml::get_table(&expected, &TABLE).unwrap(), Some(want));
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
        // The removal takes out the keys of the installer and leaves hers:
        // the table stays because her variable is in its `env`.
        fx.remove_all();
        assert_eq!(
            text(&fx.config()),
            "model = \"o3\"\n\n[mcp_servers.ragflow]\n\n[mcp_servers.ragflow.env]\nTOKEN = \"x\" # mine\n"
        );
        assert!(fx.config().is_file());
        assert!(
            fx.record
                .agents
                .get(&ID)
                .is_none_or(|r| r.managed.is_empty())
        );
    }

    #[test]
    fn an_identical_entry_changes_no_byte() {
        let mut fx = Fx::new();
        // What `codex mcp add ragflow --env RAGFLOW_CONFIG_PATH=<file> --
        // <binary>` writes (research.md §9).
        let added = format!(
            "model = \"o3\"\n\n[mcp_servers.ragflow]\ncommand = {}\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = {}\n",
            quoted(&plain(&fx.binary)),
            quoted(&plain(&fx.settings))
        );
        seed(&fx.config(), &added);
        let changes = fx.plan().expect("plan");
        assert_eq!(
            changes.len(),
            1,
            "the entry goes to the record, though nothing is written"
        );
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].before, changes[0].after);
        assert_eq!(changes[0].before.as_deref(), Some(added.as_bytes()));
        // Nothing changes: there is no difference at all.
        assert_eq!(changes[0].diff(), NO_DIFF);
        assert_eq!(changes[0].summary, keep_summary(&fx.config()));
        assert_eq!(text(&fx.config()), added);
        fx.run(changes);
        assert_eq!(text(&fx.config()), added);
        let rec = &fx.record.agents[&ID];
        assert_eq!(rec.managed.len(), 1);
        assert!(!rec.managed[0].created_file, "the file is the user's");
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
        // The removal takes out the entry and leaves the user their file.
        fx.remove_all();
        assert_eq!(text(&fx.config()), "model = \"o3\"\n");
        assert!(fx.config().is_file());
    }

    /// The token of another server, next to the table of the installer in
    /// the file of the test of the difference.
    const TOKEN: &str = "other-server-token-not-a-real-one";

    #[test]
    fn the_difference_shows_the_table_alone_and_never_the_token_of_another_server() {
        let fx = Fx::new();
        // Another server sits next to the table, with its token; the command
        // of the installer was changed outside it.
        let before = format!(
            "model = \"o3\"\n\n[mcp_servers.other]\ncommand = \"other\"\n\n\
             [mcp_servers.other.env]\nOTHER_TOKEN = \"{TOKEN}\"\n\n\
             [mcp_servers.ragflow]\ncommand = \"old\"\n"
        );
        seed(&fx.config(), &before);
        let changes = fx.plan().expect("plan");
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].hide_diff, "the table is not hidden");
        let diff = changes[0].diff();
        assert!(diff.contains("-  \"command\": \"old\""), "{diff}");
        let planned = serde_json::to_string(&plain(&fx.binary)).unwrap();
        assert!(
            diff.contains(&format!("+  \"command\": {planned}")),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "the token of another server: {diff}");
        assert!(!diff.contains("mcp_servers.other"), "{diff}");
    }

    #[test]
    fn mixed_line_endings_are_refused() {
        let mut fx = Fx::new();
        let mixed = "model = \"o3\"\r\n[mcp_servers.ragflow]\r\ncommand = \"old\"\n";
        seed(&fx.config(), mixed);
        let err = fx.plan().unwrap_err();
        assert!(
            matches!(
                err,
                AgentProblem::Toml {
                    error: TomlEditError::MixedLineEndings,
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!("{}: mixed line endings", fx.config().display())
        );
        assert_eq!(text(&fx.config()), mixed);
        // A new table in a mixed file is refused too.
        let bare = "a = 1\r\nb = 2\n";
        seed(&fx.config(), bare);
        assert!(matches!(
            fx.plan().unwrap_err(),
            AgentProblem::Toml {
                error: TomlEditError::MixedLineEndings,
                ..
            }
        ));
        assert_eq!(text(&fx.config()), bare);
        // A recorded file that became mixed is left alone by a removal.
        std::fs::remove_file(fx.config()).unwrap();
        fx.install();
        let mixed = text(&fx.config()).replacen('\n', "\r\n", 1);
        std::fs::write(fx.config(), mixed.as_bytes()).unwrap();
        let changes = fx.codex.plan_remove(&fx.home.env, &fx.record.agents[&ID]);
        assert!(changes.is_empty());
        assert_eq!(text(&fx.config()), mixed);
    }

    #[test]
    fn a_file_that_does_not_parse_gives_a_toml_problem_and_no_change() {
        let fx = Fx::new();
        let broken = "token = \"sk-secret-1\"\n[broken\n";
        seed(&fx.config(), broken);
        let err = fx.plan().unwrap_err();
        assert!(
            matches!(
                err,
                AgentProblem::Toml {
                    error: TomlEditError::Syntax { line: 2, column: 8 },
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "{}: invalid TOML at line 2, column 8",
                fx.config().display()
            ),
            "the reason names the file and the position only"
        );
        assert!(!format!("{err:?}").contains("sk-secret"));
        assert_eq!(text(&fx.config()), broken);
        assert!(fx.record.agents.is_empty());
    }

    #[test]
    fn a_duplicate_table_skips_codex_and_touches_nothing() {
        let fx = Fx::new();
        let dup =
            "[mcp_servers.ragflow]\ncommand = \"a\"\n\n[mcp_servers.ragflow]\ncommand = \"b\"\n";
        seed(&fx.config(), dup);
        let err = fx.plan().unwrap_err();
        assert!(
            matches!(
                err,
                AgentProblem::Toml {
                    error: TomlEditError::DuplicateTable {
                        is_ragflow: true,
                        ..
                    },
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "{}: duplicate TOML table or key at line 4, column 14",
                fx.config().display()
            )
        );
        assert_eq!(text(&fx.config()), dup);
        assert!(fx.record.agents.is_empty());
    }

    #[test]
    fn a_round_trip_gives_the_original_bytes_of_a_file_with_other_content() {
        let originals = [
            CONFIG_SEED.to_owned(),
            String::new(),
            "model = \"x\"\n".to_owned(),
            "# top comment\n\nmodel = \"x\"\n\n\n# trailing\n".to_owned(),
            "a = 1\r\nb = 2\r\n\r\n[other]\r\nk = \"v\"\r\n".to_owned(),
            "[mcp_servers.alpha]\ncommand = \"a\"\n\n[mcp_servers.zeta]\ncommand = \"z\"\n"
                .to_owned(),
            "[mcp_servers]\n# note\n\n[mcp_servers.alpha]\n\ncommand = \"a\" # c\n\n".to_owned(),
            "\n".to_owned(),
        ];
        for original in originals {
            let mut fx = Fx::new();
            seed(&fx.config(), &original);
            fx.install();
            let installed = text(&fx.config());
            assert_ne!(installed, original, "the entry is added to {original:?}");
            assert!(installed.starts_with(&original), "{original:?}");
            fx.assert_no_drift();
            fx.remove_all();
            assert_eq!(
                text(&fx.config()),
                original,
                "the round trip of {original:?}"
            );
            // A file of the user stays, empty or not.
            assert!(fx.config().is_file(), "{original:?}");
            assert!(
                fx.record
                    .agents
                    .get(&ID)
                    .is_none_or(|r| r.managed.is_empty())
            );
        }
    }

    #[test]
    fn a_round_trip_deletes_a_file_that_held_only_the_entry() {
        let mut fx = Fx::new();
        fx.install();
        assert!(fx.config().is_file());
        assert!(fx.record.agents[&ID].managed[0].created_file);
        let rec = fx.record.agents[&ID].clone();
        let changes = fx.codex.plan_remove(&fx.home.env, &rec);
        assert_eq!(changes.len(), 2, "the table goes, then the empty file");
        assert_eq!(changes[0].target, mcp_target(&fx.config()));
        assert_eq!(changes[0].action, Action::Remove);
        assert_eq!(changes[0].summary, remove_summary(&fx.config()));
        assert_eq!(changes[0].after.as_deref(), Some(&b""[..]));
        assert_eq!(changes[1].target, Target::File { file: fx.config() });
        assert_eq!(changes[1].action, Action::Remove);
        assert_eq!(changes[1].summary, delete_summary(&fx.config()));
        assert_eq!(changes[1].before, changes[0].after);
        assert_eq!(changes[1].after, None);
        assert!(changes.iter().all(|c| c.scope == SCOPE));
        assert!(fx.config().is_file(), "planning deletes nothing");
        fx.run(changes);
        assert!(!fx.config().exists());
        assert!(
            fx.record
                .agents
                .get(&ID)
                .is_none_or(|r| r.managed.is_empty())
        );
    }

    #[test]
    fn a_file_the_installer_created_stays_when_the_user_added_to_it() {
        let mut fx = Fx::new();
        fx.install();
        let added = format!("model = \"o3\"\n{}", text(&fx.config()));
        std::fs::write(fx.config(), added.as_bytes()).unwrap();
        fx.assert_no_drift();
        fx.remove_all();
        assert_eq!(text(&fx.config()), "model = \"o3\"\n");
        assert!(fx.config().is_file());
    }

    #[test]
    fn removal_with_a_key_of_the_user_in_the_table_removes_only_our_keys() {
        let mut fx = Fx::new();
        seed(&fx.config(), CONFIG_SEED);
        fx.install();
        let edited = text(&fx.config()).replacen(
            "\r\n\r\n[mcp_servers.ragflow.env]",
            "\r\ntool_timeout_sec = 60 # long\r\n\r\n[mcp_servers.ragflow.env]",
            1,
        );
        assert!(edited.contains("tool_timeout_sec = 60"));
        std::fs::write(fx.config(), edited.as_bytes()).unwrap();
        fx.assert_no_drift();
        fx.remove_all();
        // Only the command line and the `env` table leave the file; the
        // table stays with the key of the user.
        assert_eq!(
            text(&fx.config()),
            format!("{CONFIG_SEED}\r\n[mcp_servers.ragflow]\r\ntool_timeout_sec = 60 # long\r\n")
        );
        assert!(text(&fx.config()).starts_with(CONFIG_SEED));
        assert!(
            fx.record
                .agents
                .get(&ID)
                .is_none_or(|r| r.managed.is_empty())
        );
    }

    #[test]
    fn a_key_of_the_user_in_the_table_survives_a_replan_and_is_not_drift() {
        let mut fx = Fx::new();
        fx.install();
        let with_user = text(&fx.config()).replacen(
            "\n\n[mcp_servers.ragflow.env]",
            "\nenabled = true\n\n[mcp_servers.ragflow.env]",
            1,
        );
        assert!(with_user.contains("enabled = true"));
        std::fs::write(fx.config(), with_user.as_bytes()).unwrap();
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
        // A moved binary: only the command line changes.
        let old = plain(&fx.binary);
        fx.binary = fx.home.bin().join("moved").join("ragflow-claude-mcp");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1, "only the command differs");
        fx.run(changes);
        let config = text(&fx.config());
        assert_eq!(
            config,
            with_user.replace(&quoted(&old), &quoted(&plain(&fx.binary)))
        );
        fx.assert_no_drift();
    }

    #[test]
    fn plan_remove_without_a_record_changes_nothing() {
        let fx = Fx::new();
        // An entry that is not in the record is the user's.
        let seeded = "[mcp_servers.ragflow]\ncommand = \"/elsewhere/ragflow-claude-mcp\"\n";
        seed(&fx.config(), seeded);
        let changes = fx.codex.plan_remove(&fx.home.env, &AgentRecord::default());
        assert!(changes.is_empty());
        assert_eq!(text(&fx.config()), seeded);
    }

    #[test]
    fn a_recorded_file_that_no_longer_parses_is_left_alone() {
        let mut fx = Fx::new();
        fx.install();
        let broken = "not = toml at all\n";
        std::fs::write(fx.config(), broken.as_bytes()).unwrap();
        let changes = fx.codex.plan_remove(&fx.home.env, &fx.record.agents[&ID]);
        assert!(changes.is_empty(), "the file is skipped");
        assert_eq!(text(&fx.config()), broken);
        assert_eq!(
            fx.record.agents[&ID].managed.len(),
            1,
            "the record still lists it"
        );
        // A file that is gone leaves nothing to take out.
        std::fs::remove_file(fx.config()).unwrap();
        let changes = fx.codex.plan_remove(&fx.home.env, &fx.record.agents[&ID]);
        assert!(changes.is_empty());
        assert!(!fx.config().exists());
    }

    #[test]
    fn pending_steps_is_the_approval_in_codex() {
        assert_eq!(
            Codex::new().pending_steps(),
            [PendingUserStep::ApproveInCodex]
        );
        // The agents are held as trait objects.
        let agent: Box<dyn Agent> = Box::new(Codex::new());
        assert_eq!(agent.id(), AgentId::Codex);
        assert_eq!(agent.pending_steps(), [PendingUserStep::ApproveInCodex]);
    }

    #[test]
    fn the_check_command_is_codex_mcp_list_json() {
        let command = Codex::new().check_command().expect("Codex has a command");
        assert_eq!(command.program, PathBuf::from("codex"));
        assert_eq!(command.args, ["mcp", "list", "--json"]);
    }

    #[test]
    fn the_target_names_the_table_and_the_owned_keys() {
        let file = Path::new("/home/u/.codex/config.toml");
        let expected = Target::TomlTable {
            file: file.to_path_buf(),
            key: key_path(&["mcp_servers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["command", "args", "env.RAGFLOW_CONFIG_PATH"]).unwrap()),
        };
        assert_eq!(mcp_target(file), expected);
        // As the record stores it: names only, no value.
        let json = serde_json::to_value(&expected).unwrap();
        assert_eq!(json["kind"], "toml_table");
        assert_eq!(json["key"], serde_json::json!(["mcp_servers", "ragflow"]));
        assert_eq!(
            json["managed_keys"],
            serde_json::json!(["command", "args", "env.RAGFLOW_CONFIG_PATH"])
        );
    }

    #[test]
    fn detect_finds_codex_on_the_path_and_reads_its_version() {
        let home = TestHome::new(Os::Linux);
        let program = home.install_program("codex");
        home.runner.on(
            "codex",
            &["--version"],
            vec![Reply::ok("codex-cli 0.177.4\n")],
        );
        let Detection::Found { version, paths } = Codex::new().detect(&home.env) else {
            unreachable!("codex is on the PATH");
        };
        assert_eq!(version.as_deref(), Some("0.177.4"));
        assert_eq!(paths, vec![program.clone()]);
        // The program as it was found, with the one argument.
        assert_eq!(home.runner.args_of("codex"), [vec!["--version"]]);
        assert_eq!(home.runner.calls()[0].program, program);
        // With the folder of Codex too, both are named.
        let folder = home.home().join(".codex");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            Codex::new().detect(&home.env),
            Detection::Found {
                version: Some("0.177.4".to_owned()),
                paths: vec![program, folder],
            }
        );
    }

    #[test]
    fn detect_finds_codex_by_its_folder_and_tolerates_a_failing_version() {
        let home = TestHome::new(Os::Linux);
        let codex = Codex::new();
        assert!(!codex.detect(&home.env).is_found());
        let folder = home.home().join(".codex");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            codex.detect(&home.env),
            Detection::Found {
                version: None,
                paths: vec![folder],
            }
        );
        // Nothing was run for a folder alone.
        assert!(home.runner.calls().is_empty());
        let program = home.install_program("codex");
        home.runner
            .on("codex", &["--version"], vec![Reply::exit(1, "", "boom")]);
        assert!(matches!(
            codex.detect(&home.env),
            Detection::Found { version: None, ref paths } if paths[0] == program
        ));
    }

    #[test]
    fn detect_is_not_found_with_a_reason() {
        let home = TestHome::new(Os::Windows);
        let Detection::NotFound { reason } = Codex::new().detect(&home.env) else {
            unreachable!("nothing is installed in a fresh home");
        };
        assert_eq!(reason, "Codex is not installed");
        // A program that says nothing about its version is still found.
        home.install_program("codex");
        assert!(matches!(
            Codex::new().detect(&home.env),
            Detection::Found { version: None, .. }
        ));
    }

    #[test]
    fn codex_home_decides_where_the_config_file_is() {
        let mut fx = Fx::new();
        let codex_home = fx.home.dir.path().join("elsewhere").join("codex");
        fx.home.env.dirs.codex_home = Some(codex_home.clone());
        // The folder alone shows that Codex is installed.
        std::fs::create_dir_all(&codex_home).unwrap();
        assert_eq!(
            Codex::new().detect(&fx.home.env),
            Detection::Found {
                version: None,
                paths: vec![codex_home.clone()],
            }
        );
        fx.install();
        let config = codex_home.join("config.toml");
        assert_eq!(
            etoml::get_table(&text(&config), &TABLE).unwrap(),
            Some(entry(&fx.binary, &fx.settings))
        );
        assert_eq!(fx.record.agents[&ID].managed[0].target, mcp_target(&config));
        assert!(!fx.home.home().join(".codex").exists());
        assert!(fx.plan().unwrap().is_empty());
        fx.remove_all();
        assert!(
            !config.exists(),
            "the installer created it and it held only the entry"
        );
        assert!(
            fx.record
                .agents
                .get(&ID)
                .is_none_or(|r| r.managed.is_empty())
        );
    }
}
