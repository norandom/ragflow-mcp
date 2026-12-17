//! Antigravity, ported from mmhmem (`src/setup/agents/antigravity.rs` of
//! that project, Apache-2.0; task 4.5 of the spec
//! `.kiro/specs/agent-setup`, Requirement 4; design.md §7 "The agents";
//! research.md §9: Antigravity 1.5.9, confirmed on 2026-12-16).
//!
//! - **Detection**: the `agy` CLI on `PATH` or Antigravity's own data
//!   folders under the Gemini home; the version is the first line of
//!   `agy --version`.
//! - **The entry**: the keys `command`, `disabled` and `env.RAGFLOW_CONFIG_PATH`
//!   of `mcpServers.ragflow` in the global server file
//!   `~/.gemini/config/mcp_config.json`, which the CLI and the IDE both
//!   read, as `agy mcp add` writes them. There is no `args`: the server
//!   takes no argument, and an `args` found in the entry is removed. A
//!   missing file is created with only that entry. Other servers, comments,
//!   formatting and keys the user added inside the entry are kept. This
//!   agent registers the server only.
//! - **Removal** takes out only `command`, `args`, `disabled` and
//!   `env.RAGFLOW_CONFIG_PATH`, and then the parent objects this install
//!   created, exactly as for OpenCode; an entry left with only keys of the
//!   user counts as removed.
//!
//! The command of the check is `agy mcp list` ([`Agent::check_command`]);
//! the check itself is in other modules. No step is left to the user.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::{
    Agent, AgentId, AgentProblem, AgentRecord, CheckCommand, Detection, Env, FileChain, Invocation,
};
use crate::setup::edit::json as jedit;
use crate::setup::plan::{Action, Change};
use crate::setup::record::{KeySegment, ManagedEntry, Scope, Target, key_path, observe_in};

/// The agent.
const ID: AgentId = AgentId::Antigravity;

/// Where the changes of this agent belong.
const SCOPE: Scope = Scope::Agent(ID);

/// The Antigravity CLI program (`agy --version` prints `1.5.9`).
const PROGRAM: &str = "agy";

/// Antigravity's CLI, app and IDE data folders under the Gemini home.
const DATA_FOLDERS: [&str; 3] = ["antigravity-cli", "antigravity", "antigravity-ide"];

/// The entry in the server file, `mcpServers.ragflow`.
const ENTRY: [&str; 2] = ["mcpServers", "ragflow"];

/// The keys of the entry the installer owns, as the record names them: a
/// key with a dot names one key inside an object of the entry. `args` is one
/// of them so that an `args` found in the entry is removed: the server takes
/// no argument.
const MANAGED: [&str; 4] = ["command", "args", "disabled", "env.RAGFLOW_CONFIG_PATH"];

/// `mcpServers.ragflow.command`.
const COMMAND: [&str; 3] = ["mcpServers", "ragflow", "command"];

/// `mcpServers.ragflow.args`.
const ARGS: [&str; 3] = ["mcpServers", "ragflow", "args"];

/// `mcpServers.ragflow.disabled`.
const DISABLED: [&str; 3] = ["mcpServers", "ragflow", "disabled"];

/// `mcpServers.ragflow.env.RAGFLOW_CONFIG_PATH`.
const ENVIRONMENT: [&str; 4] = ["mcpServers", "ragflow", "env", "RAGFLOW_CONFIG_PATH"];

/// The Antigravity integration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Antigravity;

impl Antigravity {
    /// The Antigravity integration. The binary and the settings file are
    /// given to [`Agent::plan`] with each plan.
    pub fn new() -> Self {
        Self
    }

    /// The Gemini home of Antigravity (`~/.gemini`).
    fn gemini_dir(env: &Env) -> PathBuf {
        env.home().join(".gemini")
    }

    /// Antigravity's global MCP server file, read by the CLI and the IDE.
    pub fn mcp_file(env: &Env) -> PathBuf {
        Self::gemini_dir(env).join("config").join("mcp_config.json")
    }

    /// The data folders that exist, in `DATA_FOLDERS` order. The Gemini home
    /// alone proves nothing: the Gemini CLI and other tools create it.
    fn data_dirs(env: &Env) -> Vec<PathBuf> {
        let gemini = Self::gemini_dir(env);
        DATA_FOLDERS
            .iter()
            .map(|folder| gemini.join(folder))
            .filter(|dir| dir.is_dir())
            .collect()
    }
}

/// The planned entry in `input`, key by key at its own path, so that every
/// other key of the file stays byte-identical: `command`, then `disabled` and
/// `env.RAGFLOW_CONFIG_PATH`, as `agy mcp add` writes them. An `args` of an
/// older entry is removed: the server takes no argument.
fn planned_entry(
    input: &str,
    binary: &Path,
    settings: &Path,
    file: &Path,
) -> Result<String, AgentProblem> {
    let bad = |error| json_problem(file, error);
    let after = jedit::set(input, &COMMAND, &json!(binary.to_string_lossy())).map_err(bad)?;
    let after = jedit::remove(&after, &ARGS).map_err(bad)?;
    let after = jedit::set(&after, &DISABLED, &json!(false)).map_err(bad)?;
    let after =
        jedit::set(&after, &ENVIRONMENT, &json!(settings.to_string_lossy())).map_err(bad)?;
    Ok(after)
}

/// Takes out one recorded entry, never anything else: its owned keys, then
/// the entry, then the parents the installer created for them. A target that
/// is not a JSON entry (nothing this module records) is skipped.
fn remove_entry(chain: &mut FileChain, entry: &ManagedEntry) -> Result<(), AgentProblem> {
    let Target::JsonEntry {
        file,
        pointer,
        managed_keys,
        ..
    } = &entry.target
    else {
        return Ok(());
    };
    let Some(before) = chain.bytes(file)? else {
        return Ok(());
    };
    let text = std::str::from_utf8(&before).map_err(|_| bad_text(file))?;
    let after = without_owned(
        text,
        pointer,
        managed_keys.as_deref(),
        entry.missing_parents,
    )
    .map_err(|error| json_problem(file, error))?;
    if after.as_bytes() == before {
        return Ok(());
    }
    chain.push(Change {
        scope: SCOPE,
        target: entry.target.clone(),
        file: file.clone(),
        action: Action::Remove,
        before: Some(before),
        after: Some(after.into_bytes()),
        // The difference of the entry shows the entry alone
        // (`Change::diff`): criterion 10.2. The file keeps its own
        // permissions.
        owner_only: false,
        hide_diff: false,
        missing_parents: entry.missing_parents,
        summary: removed(file),
    });
    Ok(())
}

/// The text without the owned keys of the entry at `pointer`, and without the
/// parents the installer created for them. The shallow keys go first; the
/// deepest one goes last with `created`, the number of parents it lacked
/// before the install, so the entry, then its parents, are taken out only
/// when they are left without properties or comments. An entry left with keys
/// of the user stays as it is.
fn without_owned(
    text: &str,
    pointer: &[KeySegment],
    managed: Option<&[KeySegment]>,
    created: Option<u32>,
) -> Result<String, jedit::JsonEditError> {
    let mut paths = managed
        .map(|keys| owned_paths(pointer, keys))
        .unwrap_or_default();
    let deepest = paths.pop().unwrap_or_else(|| path_of(pointer));
    let mut out = text.to_owned();
    for path in &paths {
        out = jedit::remove(&out, &parts(path))?;
    }
    jedit::remove_and_prune(&out, &parts(&deepest), created.unwrap_or(0) as usize)
}

/// The paths of the owned keys of the entry at `pointer`: the pointer, then
/// the parts of the key (a key with a dot is a path into an object of the
/// entry), shortest first, so the deepest one is last and the keys of one
/// depth keep the order of the record.
fn owned_paths(pointer: &[KeySegment], managed: &[KeySegment]) -> Vec<Vec<String>> {
    let mut paths: Vec<Vec<String>> = managed
        .iter()
        .map(|key| {
            pointer
                .iter()
                .map(KeySegment::as_str)
                .chain(key.as_str().split('.'))
                .map(str::to_owned)
                .collect()
        })
        .collect();
    paths.sort_by_key(Vec::len);
    paths
}

/// The path of the owned key that lies deepest in the file
/// (`env.RAGFLOW_CONFIG_PATH` under the entry), or the entry itself when it
/// has none: the parents this path lacked before the install are the ones the
/// installer created.
fn deepest_path(pointer: &[KeySegment], managed: &[KeySegment]) -> Vec<String> {
    owned_paths(pointer, managed)
        .pop()
        .unwrap_or_else(|| path_of(pointer))
}

/// `segments` as the JSON editor takes a path.
fn path_of(segments: &[KeySegment]) -> Vec<String> {
    segments.iter().map(|key| key.as_str().to_owned()).collect()
}

/// `path` as the JSON editor takes it.
fn parts(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// The record's form of a path of this module, whose literals are valid key
/// names.
fn keys(segments: &[&str]) -> Vec<KeySegment> {
    key_path(segments).unwrap_or_default()
}

/// A file that is not UTF-8 text.
fn bad_text(file: &Path) -> AgentProblem {
    AgentProblem::Unreadable {
        file: file.to_path_buf(),
        kind: io::ErrorKind::InvalidData,
    }
}

/// A JSON file that does not parse or cannot take the edit.
fn json_problem(file: &Path, error: jedit::JsonEditError) -> AgentProblem {
    AgentProblem::Json {
        file: file.to_path_buf(),
        error,
    }
}

/// The first line of `agy --version` (`1.5.9`); `None` when the call fails,
/// exits non-zero or prints nothing.
fn version(env: &Env, program: &Path) -> Option<String> {
    let out = env.run(&Invocation::new(program, &["--version"])).ok()?;
    if !out.success() {
        return None;
    }
    let line = out.stdout.lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_owned())
    }
}

/// "Let Antigravity use ragflow (adds ragflow to Antigravity's server list
/// in <file>)".
fn added(file: &Path) -> String {
    let agent = ID.label();
    format!(
        "Let {agent} use ragflow (adds ragflow to {agent}'s server list in {})",
        file.display()
    )
}

/// "Update ragflow in Antigravity's server list (<file>)".
fn updated(file: &Path) -> String {
    format!(
        "Update ragflow in {}'s server list ({})",
        ID.label(),
        file.display()
    )
}

/// "Keep ragflow in Antigravity's server list as it is and track it
/// (<file>)".
fn kept(file: &Path) -> String {
    format!(
        "Keep ragflow in {}'s server list as it is and track it ({})",
        ID.label(),
        file.display()
    )
}

/// "Remove ragflow from Antigravity (changes <file>)".
fn removed(file: &Path) -> String {
    format!(
        "Remove ragflow from {} (changes {})",
        ID.label(),
        file.display()
    )
}

/// "Antigravity is not installed".
fn not_installed() -> String {
    format!("{} is not installed", ID.label())
}

impl Agent for Antigravity {
    fn id(&self) -> AgentId {
        ID
    }

    /// Found when `agy` is on `PATH` or a data folder exists; the program
    /// comes first in `paths`, and only the program gives a version.
    fn detect(&self, env: &Env) -> Detection {
        let program = env.find_program(PROGRAM);
        let mut paths: Vec<PathBuf> = program.iter().cloned().collect();
        paths.extend(Self::data_dirs(env));
        if paths.is_empty() {
            return Detection::NotFound {
                reason: not_installed(),
            };
        }
        let version = program.and_then(|path| version(env, &path));
        Detection::Found { version, paths }
    }

    /// The entry in [`Antigravity::mcp_file`], as one change.
    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        let mut chain = FileChain::new();
        let file = Self::mcp_file(env);
        let pointer = keys(&ENTRY);
        let managed = keys(&MANAGED);
        let target = Target::JsonEntry {
            file: file.clone(),
            pointer: pointer.clone(),
            managed_keys: Some(managed.clone()),
        };
        let recorded = rec.and_then(|r| r.managed.iter().find(|e| e.target == target));
        let before = chain.bytes(&file)?;
        let input = chain.text(&file)?.unwrap_or_else(|| "{}\n".to_owned());
        let after = planned_entry(&input, binary, settings, &file)?;
        // An entry that already holds exactly the owned keys, with no
        // `args`, in whatever format, is identical to the planned one.
        let same = before.as_deref().is_some_and(|bytes| {
            observe_in(&target, bytes) == observe_in(&target, after.as_bytes())
        });
        if same && recorded.is_some() {
            return Ok(Vec::new());
        }
        // The parents the installer creates, counted before the first set on
        // its deepest path; an entry already recorded keeps its count.
        let deepest = deepest_path(&pointer, &managed);
        let missing = match recorded.and_then(|e| e.missing_parents) {
            Some(count) => count,
            None => u32::try_from(
                jedit::missing_parents(&input, &parts(&deepest))
                    .map_err(|error| json_problem(&file, error))?,
            )
            .unwrap_or(0),
        };
        // An existing file without the entry gets the entry added ("Let
        // Antigravity use ragflow ..."), not "Update ...".
        let present = jedit::get(&input, &ENTRY)
            .map_err(|error| json_problem(&file, error))?
            .is_some();
        let (action, after, summary) = match (&before, same, present) {
            (Some(bytes), true, _) => (Action::Update, bytes.clone(), kept(&file)),
            (Some(_), false, true) => (Action::Update, after.into_bytes(), updated(&file)),
            _ => (Action::Add, after.into_bytes(), added(&file)),
        };
        chain.push(Change {
            scope: SCOPE,
            target,
            file,
            action,
            before,
            after: Some(after),
            // The difference of the entry shows the entry alone
            // (`Change::diff`): the other servers of the file and their
            // secrets never reach the screen (criterion 10.2). The file keeps
            // its own permissions.
            owner_only: false,
            hide_diff: false,
            missing_parents: Some(missing),
            summary,
        });
        Ok(chain.into_changes())
    }

    /// `agy mcp list`.
    fn check_command(&self) -> Option<CheckCommand> {
        Some(CheckCommand::new(PROGRAM, &["mcp", "list"]))
    }

    /// Takes out what the record lists for Antigravity, from the record
    /// alone.
    fn plan_remove(&self, _env: &Env, rec: &AgentRecord) -> Vec<Change> {
        let mut chain = FileChain::new();
        for entry in &rec.managed {
            // An entry that cannot be read or parsed is left alone.
            let _ = remove_entry(&mut chain, entry);
        }
        chain.into_changes()
    }
}

#[cfg(test)]
mod tests {
    //! Tests of the Antigravity integration (task 4.5): the detection and
    //! the entry in Antigravity's global server file. Temporary homes only;
    //! no real program runs.

    use serde_json::{Value, json};

    use super::*;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::plan::{NO_DIFF, NO_ENTRY, Outcome, Plan};
    use crate::setup::plan_apply::apply;
    use crate::setup::record::{
        Drift, InstallRecord, Os, Probe, RecordStore, UtcTimestamp, detect_drift, key_path,
    };

    /// A server file with other servers, comments and odd formatting (a
    /// golden file of mmhmem; the server of this crate is nowhere in it).
    const OTHER_SERVERS: &str = "{\n\t// Servers the user added in Antigravity; setup must not touch them.\n\t\"mcpServers\" : {\n\t\t\"files\":{\"command\":\"npx\",\"args\":[\"-y\", \"@modelcontextprotocol/server-filesystem\", \"C:/work\"]},\n\t\t\"github\": {\n\t\t\t\"command\": \"docker\",\n\t\t\t\"args\": [ \"run\", \"-i\", \"--rm\", \"ghcr.io/github/github-mcp-server\" ],\n\t\t\t\"env\": { \"GITHUB_PERSONAL_ACCESS_TOKEN\": \"<redacted>\" },\n\t\t\t/* off for now */ \"disabled\": true\n\t\t}\n\t}\n}\n";

    /// A home with nothing of Antigravity in it and the program not on `PATH`.
    struct Fx {
        home: TestHome,
        store: RecordStore,
        record: InstallRecord,
        binary: PathBuf,
        settings: PathBuf,
    }

    fn fx(os: Os) -> Fx {
        let home = TestHome::new(os);
        let store = RecordStore::new(home.dir.path().join("state"));
        Fx {
            binary: home.bin().join("ragflow-claude-mcp"),
            settings: home
                .home()
                .join(".local")
                .join("state")
                .join("ragflow-mcp")
                .join("config.json"),
            record: InstallRecord::new(),
            home,
            store,
        }
    }

    impl Fx {
        /// `~/.gemini/config/mcp_config.json` in the home of the test.
        fn server_file(&self) -> PathBuf {
            Antigravity::mcp_file(&self.home.env)
        }

        /// Writes `text` as the server file; returns its path.
        fn seed(&self, text: &str) -> PathBuf {
            self.home
                .write(&[".gemini", "config", "mcp_config.json"], text)
        }

        /// The bytes of the server file.
        fn bytes(&self) -> Vec<u8> {
            std::fs::read(self.server_file()).unwrap()
        }

        /// The text of the server file.
        fn text(&self) -> String {
            String::from_utf8(self.bytes()).unwrap()
        }

        /// The entry exactly as the installer plans it, as `agy mcp add`
        /// writes it.
        fn entry(&self) -> Value {
            json!({
                "command": self.binary.to_string_lossy(),
                "disabled": false,
                "env": {"RAGFLOW_CONFIG_PATH": self.settings.to_string_lossy()},
            })
        }

        /// The server file as `agy mcp add` leaves it (two-space indents).
        fn agy_wrote(&self) -> String {
            format!(
                "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"command\": {},\n      \"disabled\": false,\n      \"env\": {{\n        \"RAGFLOW_CONFIG_PATH\": {}\n      }}\n    }}\n  }}\n}}\n",
                Value::String(self.binary.to_string_lossy().into_owned()),
                Value::String(self.settings.to_string_lossy().into_owned()),
            )
        }

        /// The record target of the entry.
        fn target(file: PathBuf) -> Target {
            Target::JsonEntry {
                file,
                pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
                managed_keys: Some(
                    key_path(&["command", "args", "disabled", "env.RAGFLOW_CONFIG_PATH"]).unwrap(),
                ),
            }
        }

        /// Plans with the record of the test.
        fn plan(&self) -> Result<Vec<Change>, AgentProblem> {
            Antigravity::new().plan(
                &self.home.env,
                &self.binary,
                &self.settings,
                self.record.agents.get(&ID),
            )
        }

        /// Applies `changes`; every one of them must be written.
        fn apply(&mut self, changes: Vec<Change>) {
            let run = UtcTimestamp::try_from("2026-12-16T09:30:00Z".to_owned()).unwrap();
            let report = apply(&Plan { run, changes }, &self.store, &mut self.record);
            assert!(
                report.agents.iter().all(|a| a.outcome == Outcome::Applied),
                "{:?}",
                report.agents
            );
        }

        /// Plans and applies; returns the changes.
        fn install(&mut self) -> Vec<Change> {
            let changes = self.plan().expect("plans");
            self.apply(changes.clone());
            changes
        }

        /// The record of Antigravity.
        fn agent_record(&self) -> AgentRecord {
            self.record.agents.get(&ID).cloned().unwrap_or_default()
        }

        /// Removes everything the record lists for Antigravity.
        fn remove_all(&mut self) {
            let changes = Antigravity::new().plan_remove(&self.home.env, &self.agent_record());
            self.apply(changes);
        }

        /// Every recorded entry matches the disk.
        fn assert_no_drift(&self) {
            let reports = detect_drift(&self.record, &Probe::default());
            assert!(!reports.is_empty());
            assert!(
                reports.iter().all(|r| r.drift == Drift::Unchanged),
                "{reports:?}"
            );
        }
    }

    /// Creates `~/.gemini/<folder>` and returns it.
    fn data_folder(home: &TestHome, folder: &str) -> PathBuf {
        let dir = home.home().join(".gemini").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The value at `path` in a JSON or JSONC text.
    fn at(text: &str, path: &[&str]) -> Option<Value> {
        jedit::get(text, path).unwrap()
    }

    /// The golden file as written, with CRLF line endings, and with
    /// trailing blanks after commas.
    fn golden_variants() -> [(&'static str, String); 3] {
        let lf = OTHER_SERVERS.to_owned();
        let crlf = lf.replace('\n', "\r\n");
        let blanks = format!("{}\n\n", lf.replace(",\n", ", \t\n"));
        [("lf", lf), ("crlf", crlf), ("trailing blanks", blanks)]
    }

    #[test]
    fn detects_agy_with_its_version_and_lists_the_program_first() {
        let fx = fx(Os::Windows);
        let agent = Antigravity::new();
        assert_eq!(agent.id(), AgentId::Antigravity);
        let folders: Vec<PathBuf> = DATA_FOLDERS
            .iter()
            .map(|folder| data_folder(&fx.home, folder))
            .collect();
        let program = fx.home.install_program("agy");
        fx.home
            .runner
            .on("agy", &["--version"], vec![Reply::ok("1.5.9\n")]);
        let mut paths = vec![program];
        paths.extend(folders);
        assert_eq!(
            agent.detect(&fx.home.env),
            Detection::Found {
                version: Some("1.5.9".to_owned()),
                paths,
            }
        );
        assert_eq!(fx.home.runner.args_of("agy"), [vec!["--version"]]);
    }

    #[test]
    fn agy_whose_version_call_fails_is_still_found() {
        let fx = fx(Os::Windows);
        let agent = Antigravity::new();
        let program = fx.home.install_program("agy");
        let found = Detection::Found {
            version: None,
            paths: vec![program],
        };
        // Unscripted: running `agy --version` fails to start.
        assert_eq!(agent.detect(&fx.home.env), found);
        // A non-zero exit hides even a version-looking line.
        fx.home.runner.on(
            "agy",
            &["--version"],
            vec![Reply::exit(1, "1.5.9\n", "boom")],
        );
        assert_eq!(agent.detect(&fx.home.env), found);
        // Exit 0 with nothing printed: no version to show.
        fx.home
            .runner
            .on("agy", &["--version"], vec![Reply::ok(" \n")]);
        assert_eq!(agent.detect(&fx.home.env), found);
        // Only the first line counts, trimmed.
        fx.home
            .runner
            .on("agy", &["--version"], vec![Reply::ok(" 1.5.9\nmore\n")]);
        let Detection::Found { version, .. } = agent.detect(&fx.home.env) else {
            panic!("found a moment ago");
        };
        assert_eq!(version.as_deref(), Some("1.5.9"));
    }

    #[test]
    fn each_data_folder_alone_is_found_without_a_version() {
        for folder in DATA_FOLDERS {
            let fx = fx(Os::Windows);
            let dir = data_folder(&fx.home, folder);
            assert_eq!(
                Antigravity::new().detect(&fx.home.env),
                Detection::Found {
                    version: None,
                    paths: vec![dir],
                },
                "{folder}"
            );
            assert!(fx.home.runner.calls().is_empty(), "{folder}");
        }
        // All three, in the order of `DATA_FOLDERS`.
        let fx = fx(Os::Windows);
        let folders: Vec<PathBuf> = DATA_FOLDERS
            .iter()
            .map(|folder| data_folder(&fx.home, folder))
            .collect();
        assert_eq!(
            Antigravity::new().detect(&fx.home.env),
            Detection::Found {
                version: None,
                paths: folders,
            }
        );
    }

    #[test]
    fn the_bare_gemini_home_is_not_antigravity() {
        let fx = fx(Os::Windows);
        let agent = Antigravity::new();
        assert!(!agent.detect(&fx.home.env).is_found());
        // What the Gemini CLI (or another tool) leaves behind.
        fx.home.write(&[".gemini", "settings.json"], "{}");
        fx.home.write(&[".gemini", "GEMINI.md"], "# notes");
        // A file, not a folder, with a data folder's name proves nothing.
        fx.home.write(&[".gemini", "antigravity"], "");
        // The server file setup itself creates does not count either.
        fx.seed("{}");
        assert_eq!(
            agent.detect(&fx.home.env),
            Detection::NotFound {
                reason: "Antigravity is not installed".to_owned(),
            }
        );
    }

    #[test]
    fn the_server_file_sits_under_the_gemini_home() {
        let fx = fx(Os::Linux);
        assert_eq!(
            fx.server_file(),
            fx.home
                .home()
                .join(".gemini")
                .join("config")
                .join("mcp_config.json")
        );
    }

    /// The token of another server, next to the entry of the installer in
    /// the file of the test of the difference.
    const TOKEN: &str = "other-server-token-not-a-real-one";

    #[test]
    fn the_difference_shows_the_entry_alone_and_never_the_token_of_another_server() {
        let fx = fx(Os::Windows);
        // Another server sits next to the entry, with its token; the command
        // of the installer was changed outside it.
        let before = json!({
            "mcpServers": {
                "other": {
                    "command": "other",
                    "disabled": false,
                    "env": {"OTHER_TOKEN": TOKEN}
                },
                "ragflow": {
                    "command": "old",
                    "disabled": false,
                    "env": {"RAGFLOW_CONFIG_PATH": fx.settings.to_string_lossy()}
                }
            }
        });
        fx.seed(&serde_json::to_string_pretty(&before).unwrap());
        let changes = fx.plan().expect("plan");
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].hide_diff, "the entry is not hidden");
        let diff = changes[0].diff();
        assert!(diff.contains("-  \"command\": \"old\""), "{diff}");
        let planned = serde_json::to_string(&fx.binary.to_string_lossy()).unwrap();
        assert!(
            diff.contains(&format!("+  \"command\": {planned}")),
            "{diff}"
        );
        assert!(!diff.contains(TOKEN), "the token of another server: {diff}");
        assert!(!diff.contains("\"other\""), "{diff}");
    }

    #[test]
    fn a_missing_server_file_is_created_with_the_entry() {
        let mut fx = fx(Os::Windows);
        assert!(!fx.server_file().exists());
        let changes = fx.install();
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.file, fx.server_file());
        assert_eq!(change.target, Fx::target(fx.server_file()));
        assert_eq!(change.scope, SCOPE);
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert!(!change.owner_only);
        // The entry is not hidden: its difference shows the entry alone
        // (criterion 10.2).
        assert!(!change.hide_diff);
        let diff = change.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(diff.contains("+  \"disabled\": false"), "{diff}");
        // `mcpServers`, `ragflow` and `env` are created.
        assert_eq!(change.missing_parents, Some(3));
        assert_eq!(
            change.summary,
            format!(
                "Let Antigravity use ragflow (adds ragflow to Antigravity's server list in {})",
                fx.server_file().display()
            )
        );
        // Exactly what `agy mcp add` writes: no `args`.
        let expected = fx.agy_wrote();
        let after = String::from_utf8(change.after.clone().unwrap()).unwrap();
        assert_eq!(after, expected);
        assert_eq!(fx.text(), expected);
        assert_eq!(at(&expected, &ENTRY), Some(fx.entry()));
        assert_eq!(at(&expected, &ARGS), None);
        // Recorded, and matching the disk.
        let rec = fx.agent_record();
        assert_eq!(rec.managed.len(), 1);
        assert_eq!(rec.managed[0].target, change.target);
        assert_eq!(rec.managed[0].missing_parents, Some(3));
        assert!(rec.managed[0].created_file);
        assert!(rec.pending_user_steps.is_empty());
        fx.assert_no_drift();
    }

    #[test]
    fn other_servers_and_comments_stay_byte_identical() {
        // The golden file of mmhmem, transcribed byte for byte.
        assert_eq!(OTHER_SERVERS.len(), 404);
        for (label, seeded) in golden_variants() {
            let mut fx = fx(Os::Windows);
            fx.seed(&seeded);
            let changes = fx.plan().unwrap();
            assert_eq!(changes.len(), 1, "{label}");
            let change = &changes[0];
            assert_eq!(change.action, Action::Add, "{label}");
            assert_eq!(change.before.as_deref(), Some(seeded.as_bytes()), "{label}");
            // `mcpServers` exists; the `ragflow` object and its `env` are
            // created.
            assert_eq!(change.missing_parents, Some(2), "{label}");
            let after = String::from_utf8(change.after.clone().unwrap()).unwrap();
            // The entry is appended after `github`: everything up to its
            // closing brace, and everything after it, is byte-identical.
            let found = seeded.find(r#""disabled": true"#).unwrap();
            let end = found + seeded[found..].find('}').unwrap() + 1;
            assert!(after.starts_with(&seeded[..end]), "{label}: {after}");
            assert!(after.ends_with(&seeded[end..]), "{label}: {after}");
            assert_eq!(at(&after, &ENTRY), Some(fx.entry()), "{label}");
            for server in ["files", "github"] {
                assert_eq!(
                    at(&after, &["mcpServers", server]),
                    at(&seeded, &["mcpServers", server]),
                    "{label}"
                );
            }
            assert!(after.contains("// Servers the user added"), "{label}");
            assert!(after.contains("/* off for now */"), "{label}");
            // Written as planned, the file matches the record.
            fx.apply(changes);
            assert_eq!(fx.text(), after);
            fx.assert_no_drift();
        }
    }

    #[test]
    fn user_keys_inside_the_entry_are_kept_byte_identical() {
        let mut fx = fx(Os::Windows);
        // An older entry: an `args` the server does not take, another
        // command, a key of the user, and `disabled` as `agy` writes it.
        let seeded = r#"{
  "mcpServers": {
    "ragflow": {
      "args": [
        "stdio"
      ],
      "command": "C:\\old\\ragflow-claude-mcp.exe",
      "timeout": 30,
      "disabled": false
    }
  }
}
"#;
        fx.seed(seeded);
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        // The entry and its keys exist; only `env` is created.
        assert_eq!(changes[0].missing_parents, Some(1));
        fx.apply(changes);
        let installed = fx.text();
        let entry = at(&installed, &ENTRY).unwrap();
        assert_eq!(entry["timeout"], json!(30));
        assert_eq!(entry["disabled"], json!(false));
        assert_eq!(
            entry["env"],
            json!({"RAGFLOW_CONFIG_PATH": fx.settings.to_string_lossy()})
        );
        assert_eq!(entry["command"], json!(fx.binary.to_string_lossy()));
        assert_eq!(at(&installed, &ARGS), None, "the stale args is gone");
        assert!(!installed.contains("stdio"));
        // Byte-identical: the line of the user, and the value of `disabled`.
        let timeout_line = seeded.lines().find(|l| l.contains("\"timeout\"")).unwrap();
        assert!(installed.lines().any(|l| l == timeout_line), "{installed}");
        assert!(installed.contains("\"disabled\": false"), "{installed}");
        fx.assert_no_drift();
        // Only the owned keys go; the key of the user stays, and the `env`
        // the installer created goes with them.
        fx.remove_all();
        let left = fx.text();
        assert_eq!(at(&left, &ENTRY), Some(json!({"timeout": 30})));
        assert_eq!(at(&left, &["mcpServers", "ragflow", "env"]), None);
        assert!(left.contains("\"timeout\": 30"), "{left}");
        assert!(fx.agent_record().managed.is_empty());
    }

    #[test]
    fn a_stale_owned_key_is_removed() {
        let mut fx = fx(Os::Windows);
        // As an older install left it: the planned keys, and an `args`.
        let seeded = format!(
            "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"args\": [\"stdio\"],\n      \"command\": {},\n      \"disabled\": false,\n      \"env\": {{ \"RAGFLOW_CONFIG_PATH\": {} }}\n    }}\n  }}\n}}\n",
            Value::String(fx.binary.to_string_lossy().into_owned()),
            Value::String(fx.settings.to_string_lossy().into_owned()),
        );
        fx.seed(&seeded);
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].missing_parents, Some(0));
        let after = String::from_utf8(changes[0].after.clone().unwrap()).unwrap();
        assert_eq!(at(&after, &ARGS), None);
        assert!(!after.contains("stdio"));
        assert_eq!(at(&after, &ENTRY), Some(fx.entry()));
        // Every other line stays byte-identical.
        for kept in [
            "    \"ragflow\": {\n",
            "      \"disabled\": false,\n",
            "\"env\": { \"RAGFLOW_CONFIG_PATH\": ",
        ] {
            assert!(after.contains(kept), "{kept} lost in {after}");
        }
        assert!(after.contains(&format!(
            "\"command\": {},",
            Value::String(fx.binary.to_string_lossy().into_owned())
        )));
        fx.apply(changes);
        assert_eq!(fx.text(), after);
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn an_identical_entry_changes_no_byte_but_is_recorded() {
        let mut fx = fx(Os::Windows);
        // As `agy mcp add` leaves the file.
        let text = fx.agy_wrote();
        fx.seed(&text);
        let changes = fx.install();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].before, changes[0].after);
        // Nothing changes: there is no difference at all.
        assert_eq!(changes[0].diff(), NO_DIFF);
        assert_eq!(changes[0].missing_parents, Some(0));
        assert_eq!(
            changes[0].summary,
            format!(
                "Keep ragflow in Antigravity's server list as it is and track it ({})",
                fx.server_file().display()
            )
        );
        assert_eq!(fx.text(), text);
        let rec = fx.agent_record();
        assert_eq!(rec.managed.len(), 1);
        assert_eq!(rec.managed[0].target, Fx::target(fx.server_file()));
        assert!(!rec.managed[0].created_file);
        fx.assert_no_drift();
        // Planned again with the record: nothing.
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_json_problem_and_nothing_changes() {
        let fx = fx(Os::Windows);
        let file = fx.seed("{ \"secret-token-123\": ");
        let problem = fx.plan().unwrap_err();
        assert!(matches!(&problem, AgentProblem::Json { file: f, .. } if *f == file));
        let shown = problem.to_string();
        assert!(shown.contains("mcp_config.json"), "{shown}");
        assert!(!shown.contains("secret-token-123"), "{shown}");
        // A top-level array, and an entry that is not an object.
        fx.seed("[1]");
        assert!(matches!(fx.plan(), Err(AgentProblem::Json { .. })));
        fx.seed(r#"{"mcpServers":{"ragflow":"oops"}}"#);
        assert!(matches!(fx.plan(), Err(AgentProblem::Json { .. })));
        assert_eq!(fx.text(), r#"{"mcpServers":{"ragflow":"oops"}}"#);
        // A file that is not UTF-8 text.
        std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        assert!(matches!(
            fx.plan(),
            Err(AgentProblem::Unreadable { kind, .. }) if kind == io::ErrorKind::InvalidData
        ));
        assert_eq!(fx.bytes(), [0xff, 0xfe, 0x00]);
        assert!(fx.record.agents.is_empty());
    }

    #[test]
    fn add_then_remove_is_byte_identical_and_prunes_the_parents_it_created() {
        let mut variants: Vec<(&str, String)> = golden_variants().into_iter().collect();
        variants.extend([
            ("an empty mcpServers", "{\"mcpServers\": {}}\n".to_owned()),
            (
                "CRLF",
                "{\r\n  \"mcpServers\": {\r\n    \"other\": { \"command\": \"x\" }\r\n  }\r\n}\r\n"
                    .to_owned(),
            ),
            ("a BOM", "\u{feff}{\"mcpServers\": {}}\n".to_owned()),
            (
                "a comment in the object",
                "// servers\n{\n  \"mcpServers\": {\n    /* none yet */\n  }\n}\n".to_owned(),
            ),
        ]);
        for (label, seeded) in variants {
            let mut fx = fx(Os::Windows);
            fx.seed(&seeded);
            fx.install();
            assert_eq!(at(&fx.text(), &ENTRY), Some(fx.entry()), "{label}");
            fx.assert_no_drift();
            assert!(fx.plan().unwrap().is_empty(), "{label}");
            fx.remove_all();
            assert_eq!(fx.text(), seeded, "{label}");
            assert!(fx.agent_record().managed.is_empty(), "{label}");
        }
        // A file that did not exist is left as the empty object: the file is
        // Antigravity's, and the parents the installer created are gone, as
        // `agy mcp remove` leaves `{"mcpServers": {}}`.
        let mut fx = fx(Os::Windows);
        fx.install();
        assert_eq!(fx.text(), fx.agy_wrote());
        fx.remove_all();
        assert_eq!(fx.text(), "{}\n");
        assert!(fx.agent_record().managed.is_empty());
    }

    #[test]
    fn a_moved_binary_updates_the_recorded_entry() {
        let mut fx = fx(Os::Windows);
        fx.install();
        assert!(fx.plan().unwrap().is_empty());
        fx.binary = fx.home.bin().join("new").join("ragflow-claude-mcp");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].missing_parents, Some(3), "kept from the record");
        assert_eq!(
            changes[0].summary,
            format!(
                "Update ragflow in Antigravity's server list ({})",
                fx.server_file().display()
            )
        );
        // Only the span of the command changes.
        let before = fx.text();
        let after = String::from_utf8(changes[0].after.clone().unwrap()).unwrap();
        let start = before.find("\"command\": ").unwrap() + "\"command\": ".len();
        let end = start + before[start..].find(',').unwrap();
        assert!(after.starts_with(&before[..start]), "{after}");
        assert!(after.ends_with(&before[end..]), "{after}");
        fx.apply(changes);
        assert_eq!(at(&fx.text(), &ENTRY), Some(fx.entry()));
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn the_check_command_is_agy_mcp_list_and_no_step_is_left() {
        let agent: Box<dyn Agent> = Box::new(Antigravity::new());
        assert_eq!(agent.id(), AgentId::Antigravity);
        assert_eq!(
            agent.check_command(),
            Some(CheckCommand::new("agy", &["mcp", "list"]))
        );
        assert!(agent.pending_steps().is_empty());
        assert_eq!(Antigravity, Antigravity::new());
    }

    #[test]
    fn removal_works_from_the_record_and_leaves_a_file_that_no_longer_parses() {
        let mut fx = fx(Os::Windows);
        let seeded = golden_variants()[0].1.clone();
        fx.seed(&seeded);
        fx.install();
        let rec = fx.agent_record();
        // From the record alone: the environment changes nothing.
        let other = TestHome::new(Os::Linux);
        let changes = Antigravity::new().plan_remove(&other.env, &rec);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].file, fx.server_file());
        assert_eq!(changes[0].target, rec.managed[0].target);
        assert_eq!(changes[0].scope, SCOPE);
        assert_eq!(changes[0].action, Action::Remove);
        assert_eq!(changes[0].before, Some(fx.bytes()));
        assert_eq!(changes[0].after.as_deref(), Some(seeded.as_bytes()));
        assert_eq!(
            changes[0].summary,
            format!(
                "Remove ragflow from Antigravity (changes {})",
                fx.server_file().display()
            )
        );
        // The file broke afterwards: it is left alone and nothing is planned.
        fx.seed("{ oops");
        assert!(
            Antigravity::new()
                .plan_remove(&fx.home.env, &rec)
                .is_empty()
        );
        assert_eq!(fx.text(), "{ oops");
        // A file that is gone, or a record without entries: nothing either.
        std::fs::remove_file(fx.server_file()).unwrap();
        assert!(
            Antigravity::new()
                .plan_remove(&fx.home.env, &rec)
                .is_empty()
        );
        assert!(
            Antigravity::new()
                .plan_remove(&fx.home.env, &AgentRecord::default())
                .is_empty()
        );
    }
}
