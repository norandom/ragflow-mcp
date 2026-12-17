//! OpenCode, ported from mmhmem (`src/setup/agents/opencode.rs` of that
//! project, Apache-2.0; task 4.5 of the spec `.kiro/specs/agent-setup`,
//! Requirement 4; design.md §7 "The agents"; research.md §9: OpenCode 2.4.4,
//! confirmed on 2026-12-16).
//!
//! OpenCode is one of the agents the installer registers the server,
//! `ragflow-claude-mcp`, in; this agent registers the server only. Plans, as
//! whole-file bytes chained per file:
//!
//! - the MCP entry `mcp.servers.ragflow` (`type: "local"`, `command:
//!   [<binary>]`, `environment.RAGFLOW_CONFIG_PATH`), as `opencode mcp add`
//!   writes it, edited leaf key by leaf key, so keys the user adds inside
//!   the entry (`enabled`, another variable in `environment`) stay.
//!   **File choice**: OpenCode loads both `opencode.json` and
//!   `opencode.jsonc`, so the file that already holds a `ragflow` entry is
//!   edited; with none, `opencode.jsonc` when it exists, else
//!   `opencode.json`. An entry in both is an
//!   [`AgentProblem::DuplicateEntry`] (the user keeps one).
//!
//! The command of the check is `opencode mcp list` ([`Agent::check_command`]);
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

/// Where the changes of this agent belong.
const SCOPE: Scope = Scope::Agent(AgentId::OpenCode);

/// The entry in the server list of OpenCode, `mcp.servers.ragflow`.
const ENTRY: [&str; 3] = ["mcp", "servers", "ragflow"];

/// The keys of the entry the installer owns, in the order `opencode mcp add`
/// writes them and as the record names them: a key with a dot names one key
/// inside an object of the entry.
const MANAGED: [&str; 3] = ["type", "command", "environment.RAGFLOW_CONFIG_PATH"];

/// The OpenCode integration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenCode;

impl OpenCode {
    /// The OpenCode integration. The binary and the settings file are given
    /// to [`Agent::plan`] with each plan.
    pub fn new() -> Self {
        Self
    }

    /// OpenCode's config folder: `$XDG_CONFIG_HOME/opencode`, else
    /// `~/.config/opencode`.
    pub fn config_dir(env: &Env) -> PathBuf {
        env.config_home().join("opencode")
    }
}

/// The config file for the entry (see the module comment): the one that
/// holds a `ragflow` entry, else `opencode.jsonc` when it exists, else
/// `opencode.json`. An entry in both is a duplicate.
fn entry_file(chain: &mut FileChain, dir: &Path) -> Result<PathBuf, AgentProblem> {
    let json = dir.join("opencode.json");
    let jsonc = dir.join("opencode.jsonc");
    let mut holders = Vec::new();
    let mut existing = Vec::new();
    for file in [&json, &jsonc] {
        let Some(text) = chain.text(file)? else {
            continue;
        };
        existing.push(file.clone());
        if jedit::get(&text, &ENTRY)
            .map_err(|error| json_problem(file, error))?
            .is_some()
        {
            holders.push(file.clone());
        }
    }
    if holders.len() > 1 {
        return Err(AgentProblem::DuplicateEntry { files: holders });
    }
    Ok(holders.pop().unwrap_or(if existing.contains(&jsonc) {
        jsonc
    } else {
        json
    }))
}

/// The planned entry in `input`, key by key at its own path, so that every
/// other key of the file stays byte-identical: each owned key of `MANAGED`
/// with its value, in that order, the one `opencode mcp add` writes.
fn planned_entry(
    input: &str,
    binary: &Path,
    settings: &Path,
    file: &Path,
) -> Result<String, AgentProblem> {
    let values = [
        json!("local"),
        json!([binary.to_string_lossy()]),
        json!(settings.to_string_lossy()),
    ];
    let mut after = input.to_owned();
    for (key, value) in MANAGED.iter().zip(&values) {
        let path: Vec<&str> = ENTRY.iter().copied().chain(key.split('.')).collect();
        after = jedit::set(&after, &path, value).map_err(|error| json_problem(file, error))?;
    }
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
/// (`environment.RAGFLOW_CONFIG_PATH` under the entry), or the entry itself
/// when it has none: the parents this path lacked before the install are the
/// ones the installer created.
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

/// The first line of `opencode --version` (`2.4.4`); `None` when the call
/// fails, exits non-zero or prints nothing.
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

/// "Let OpenCode use ragflow (adds ragflow to OpenCode's server list in
/// <file>)".
fn added(file: &Path) -> String {
    let agent = AgentId::OpenCode.label();
    format!(
        "Let {agent} use ragflow (adds ragflow to {agent}'s server list in {})",
        file.display()
    )
}

/// "Update ragflow in OpenCode's server list (<file>)".
fn updated(file: &Path) -> String {
    format!(
        "Update ragflow in {}'s server list ({})",
        AgentId::OpenCode.label(),
        file.display()
    )
}

/// "Keep ragflow in OpenCode's server list as it is and track it (<file>)".
fn kept(file: &Path) -> String {
    format!(
        "Keep ragflow in {}'s server list as it is and track it ({})",
        AgentId::OpenCode.label(),
        file.display()
    )
}

/// "Remove ragflow from OpenCode (changes <file>)".
fn removed(file: &Path) -> String {
    format!(
        "Remove ragflow from {} (changes {})",
        AgentId::OpenCode.label(),
        file.display()
    )
}

/// "OpenCode is not installed".
fn not_installed() -> String {
    format!("{} is not installed", AgentId::OpenCode.label())
}

impl Agent for OpenCode {
    fn id(&self) -> AgentId {
        AgentId::OpenCode
    }

    /// Found when `opencode` is on `PATH` or the config folder exists; the
    /// program comes first in `paths`, and only the program gives a version.
    fn detect(&self, env: &Env) -> Detection {
        let dir = Self::config_dir(env);
        let program = env.find_program("opencode");
        let mut paths: Vec<PathBuf> = program.iter().cloned().collect();
        if dir.is_dir() {
            paths.push(dir);
        }
        if paths.is_empty() {
            return Detection::NotFound {
                reason: not_installed(),
            };
        }
        let version = program.and_then(|path| version(env, &path));
        Detection::Found { version, paths }
    }

    /// The entry in the file that holds it or in the preferred one (see
    /// `entry_file`), as one change.
    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        let mut chain = FileChain::new();
        let file = entry_file(&mut chain, &Self::config_dir(env))?;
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
        // An entry that already holds exactly the owned keys, in whatever
        // format, is identical to the planned one.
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
        // OpenCode use ragflow ..."), not "Update ...".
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

    /// `opencode mcp list`.
    fn check_command(&self) -> Option<CheckCommand> {
        Some(CheckCommand::new("opencode", &["mcp", "list"]))
    }

    /// Takes out what the record lists for OpenCode, from the record alone.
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
    //! Tests of the OpenCode integration (task 4.5). Temporary homes only:
    //! the real OpenCode folders are never read, and no real program runs.

    use serde_json::{Value, json};

    use super::*;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::plan::{NO_DIFF, NO_ENTRY, Outcome, Plan};
    use crate::setup::plan_apply::apply;
    use crate::setup::record::{
        Drift, InstallRecord, Os, Probe, RecordStore, UtcTimestamp, detect_drift, key_path,
    };

    /// A strict JSON file with keys of the user and another server.
    const JSON_SEED: &str = "{\n  \"theme\": \"dark\",\n  \"plugin\": [\"a-plugin\"],\n  \"permission\": {\"bash\": \"ask\"},\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"local\", \"command\": [\"x\"]}\n    }\n  }\n}\n";

    /// The same kind of file as JSONC, with comments and a trailing comma.
    const JSONC_SEED: &str = "// my opencode settings\n{\n  /* theme */\n  \"theme\": \"dark\", // keep\n  \"plugin\": [\"a-plugin\",],\n}\n";

    /// A home with nothing of OpenCode in it and the program not on `PATH`.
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
        /// OpenCode's config folder in the home of the test.
        fn dir(&self) -> PathBuf {
            self.home.home().join(".config").join("opencode")
        }

        /// Writes `text` to the config folder as `name`; returns the path.
        fn put(&self, name: &str, text: &str) -> PathBuf {
            self.home.write(&[".config", "opencode", name], text)
        }

        /// The bytes of the config folder's `name`.
        fn bytes(&self, name: &str) -> Vec<u8> {
            std::fs::read(self.dir().join(name)).unwrap()
        }

        /// The text of the config folder's `name`.
        fn text(&self, name: &str) -> String {
            String::from_utf8(self.bytes(name)).unwrap()
        }

        /// The entry exactly as the installer plans it.
        fn entry(&self) -> Value {
            json!({
                "type": "local",
                "command": [self.binary.to_string_lossy()],
                "environment": {"RAGFLOW_CONFIG_PATH": self.settings.to_string_lossy()},
            })
        }

        /// The record target of the entry in `file`.
        fn target(file: &Path) -> Target {
            Target::JsonEntry {
                file: file.to_path_buf(),
                pointer: key_path(&["mcp", "servers", "ragflow"]).unwrap(),
                managed_keys: Some(
                    key_path(&["type", "command", "environment.RAGFLOW_CONFIG_PATH"]).unwrap(),
                ),
            }
        }

        /// Plans with the record of the test.
        fn plan(&self) -> Result<Vec<Change>, AgentProblem> {
            OpenCode::new().plan(
                &self.home.env,
                &self.binary,
                &self.settings,
                self.record.agents.get(&AgentId::OpenCode),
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

        /// The record of OpenCode.
        fn agent_record(&self) -> AgentRecord {
            self.record
                .agents
                .get(&AgentId::OpenCode)
                .cloned()
                .unwrap_or_default()
        }

        /// Removes everything the record lists for OpenCode.
        fn remove_all(&mut self) {
            let changes = OpenCode::new().plan_remove(&self.home.env, &self.agent_record());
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

    /// The names of the files the changes write.
    fn files_of(changes: &[Change]) -> Vec<&str> {
        changes
            .iter()
            .map(|c| c.file.file_name().unwrap().to_str().unwrap())
            .collect()
    }

    /// The value at `path` in a JSON or JSONC text.
    fn at(text: &str, path: &[&str]) -> Option<Value> {
        jedit::get(text, path).unwrap()
    }

    #[test]
    fn detect_by_program_by_folder_and_not_at_all() {
        let mut fx = fx(Os::Windows);
        let agent = OpenCode::new();
        assert_eq!(agent.id(), AgentId::OpenCode);
        // Nothing installed: not found, with a reason.
        match agent.detect(&fx.home.env) {
            Detection::NotFound { reason } => assert_eq!(reason, "OpenCode is not installed"),
            other => panic!("{other:?}"),
        }
        // The config folder alone proves OpenCode is there, without a version.
        fx.put("anything.json", "{}");
        match agent.detect(&fx.home.env) {
            Detection::Found { version, paths } => {
                assert_eq!(version, None);
                assert_eq!(paths, [fx.dir()]);
            }
            other => panic!("{other:?}"),
        }
        assert!(fx.home.runner.calls().is_empty());
        // The program gives the version; it comes before the folder.
        let program = fx.home.install_program("opencode");
        fx.home
            .runner
            .on("opencode", &["--version"], vec![Reply::ok("2.4.4\n")]);
        assert_eq!(
            agent.detect(&fx.home.env),
            Detection::Found {
                version: Some("2.4.4".to_owned()),
                paths: vec![program.clone(), fx.dir()],
            }
        );
        assert_eq!(fx.home.runner.args_of("opencode"), [vec!["--version"]]);
        assert_eq!(fx.home.runner.calls()[0].program, program);
        // Without a PATH the program is not found; the folder still is.
        fx.home.env.dirs.user_path.clear();
        assert_eq!(
            agent.detect(&fx.home.env),
            Detection::Found {
                version: None,
                paths: vec![fx.dir()],
            }
        );
    }

    #[test]
    fn a_failing_version_call_does_not_stop_detection() {
        let fx = fx(Os::Linux);
        let agent = OpenCode::new();
        let program = fx.home.install_program("opencode");
        fx.put("opencode.json", "{}\n");
        let found = Detection::Found {
            version: None,
            paths: vec![program, fx.dir()],
        };
        // Unscripted: running `opencode --version` fails to start.
        assert_eq!(agent.detect(&fx.home.env), found);
        // A non-zero exit hides even a version-looking line.
        fx.home.runner.on(
            "opencode",
            &["--version"],
            vec![Reply::exit(1, "2.4.4\n", "boom")],
        );
        assert_eq!(agent.detect(&fx.home.env), found);
        // Exit 0 with nothing printed: no version to show.
        fx.home
            .runner
            .on("opencode", &["--version"], vec![Reply::ok(" \n")]);
        assert_eq!(agent.detect(&fx.home.env), found);
        // Only the first line counts, trimmed.
        fx.home.runner.on(
            "opencode",
            &["--version"],
            vec![Reply::ok(" 2.4.4\nmore\n")],
        );
        let Detection::Found { version, .. } = agent.detect(&fx.home.env) else {
            panic!("found a moment ago");
        };
        assert_eq!(version.as_deref(), Some("2.4.4"));
    }

    #[test]
    fn the_config_folder_is_xdg_config_home_or_the_default() {
        let fx = fx(Os::Linux);
        assert_eq!(
            OpenCode::config_dir(&fx.home.env),
            fx.home.home().join(".config").join("opencode")
        );
        let mut env = fx.home.env.clone();
        env.dirs.xdg_config_home = Some(fx.home.home().join("xdg"));
        assert_eq!(
            OpenCode::config_dir(&env),
            fx.home.home().join("xdg").join("opencode")
        );
    }

    /// The token of another server, next to the entry of the installer in
    /// the file of the test of the difference.
    const TOKEN: &str = "other-server-token-not-a-real-one";

    #[test]
    fn the_difference_shows_the_entry_alone_and_never_the_token_of_another_server() {
        let fx = fx(Os::Windows);
        fx.home.install_program("opencode");
        // Another server sits next to the entry, with its token; the command
        // of the installer was changed outside it.
        let before = json!({
            "mcp": {"servers": {
                "other": {
                    "type": "local",
                    "command": ["other"],
                    "environment": {"OTHER_TOKEN": TOKEN}
                },
                "ragflow": {
                    "type": "local",
                    "command": ["old"],
                    "environment": {"RAGFLOW_CONFIG_PATH": fx.settings.to_string_lossy()}
                }
            }}
        });
        fx.put(
            "opencode.json",
            &serde_json::to_string_pretty(&before).unwrap(),
        );
        let changes = fx.plan().expect("plan");
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].hide_diff, "the entry is not hidden");
        let diff = changes[0].diff();
        assert!(diff.contains("-    \"old\""), "{diff}");
        let planned = serde_json::to_string(&fx.binary.to_string_lossy()).unwrap();
        assert!(diff.contains(&format!("+    {planned}")), "{diff}");
        assert!(!diff.contains(TOKEN), "the token of another server: {diff}");
        assert!(!diff.contains("\"other\""), "{diff}");
    }

    #[test]
    fn a_missing_file_is_created_with_the_entry() {
        let mut fx = fx(Os::Windows);
        // Only the program is installed: the config folder does not exist.
        fx.home.install_program("opencode");
        assert!(!fx.dir().exists());
        let changes = fx.install();
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        let file = fx.dir().join("opencode.json");
        assert_eq!(files_of(&changes), ["opencode.json"]);
        assert_eq!(change.file, file);
        assert_eq!(change.target, Fx::target(&file));
        assert_eq!(change.scope, SCOPE);
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert!(!change.owner_only);
        // The entry is not hidden: its difference shows the entry alone
        // (criterion 10.2).
        assert!(!change.hide_diff);
        let diff = change.diff();
        assert!(diff.contains(NO_ENTRY), "{diff}");
        assert!(diff.contains("+  \"type\": \"local\""), "{diff}");
        // `mcp`, `servers`, `ragflow` and `environment` are created.
        assert_eq!(change.missing_parents, Some(4));
        assert_eq!(
            change.summary,
            format!(
                "Let OpenCode use ragflow (adds ragflow to OpenCode's server list in {})",
                file.display()
            )
        );
        // Exactly what `opencode mcp add` writes, key by key.
        let expected = format!(
            "{{\n  \"mcp\": {{\n    \"servers\": {{\n      \"ragflow\": {{\n        \"type\": \"local\",\n        \"command\": [{}],\n        \"environment\": {{\n          \"RAGFLOW_CONFIG_PATH\": {}\n        }}\n      }}\n    }}\n  }}\n}}\n",
            Value::String(fx.binary.to_string_lossy().into_owned()),
            Value::String(fx.settings.to_string_lossy().into_owned()),
        );
        let after = String::from_utf8(change.after.clone().unwrap()).unwrap();
        assert_eq!(after, expected);
        assert_eq!(fx.text("opencode.json"), expected);
        assert_eq!(at(&expected, &ENTRY), Some(fx.entry()));
        assert!(!fx.dir().join("opencode.jsonc").exists());
        // Recorded, and matching the disk.
        let rec = fx.agent_record();
        assert_eq!(rec.managed.len(), 1);
        assert_eq!(rec.managed[0].target, change.target);
        assert_eq!(rec.managed[0].missing_parents, Some(4));
        assert!(rec.managed[0].created_file);
        assert!(rec.pending_user_steps.is_empty());
        fx.assert_no_drift();
    }

    #[test]
    fn jsonc_only_keeps_comments_and_trailing_commas() {
        let mut fx = fx(Os::Windows);
        fx.put("opencode.jsonc", JSONC_SEED);
        let changes = fx.install();
        assert_eq!(files_of(&changes), ["opencode.jsonc"]);
        assert_eq!(changes[0].action, Action::Add);
        assert_eq!(changes[0].before.as_deref(), Some(JSONC_SEED.as_bytes()));
        let added = fx.text("opencode.jsonc");
        // Everything of the user stays byte-identical: the entry is appended
        // after the last property, which keeps its trailing comma.
        let body = JSONC_SEED.strip_suffix("}\n").unwrap();
        assert!(added.starts_with(body), "{added}");
        assert!(added.ends_with("}\n"), "{added}");
        assert_eq!(at(&added, &ENTRY), Some(fx.entry()));
        for kept in [
            "// my opencode settings",
            "/* theme */",
            "// keep",
            "[\"a-plugin\",]",
        ] {
            assert!(added.contains(kept), "{kept} lost in {added}");
        }
        assert!(!fx.dir().join("opencode.json").exists());
        fx.assert_no_drift();
    }

    #[test]
    fn both_files_edit_the_one_holding_the_entry_else_the_jsonc() {
        let mut fx = fx(Os::Windows);
        fx.put("opencode.json", JSON_SEED);
        fx.put("opencode.jsonc", JSONC_SEED);
        // No entry yet: the JSONC file is preferred.
        assert_eq!(files_of(&fx.plan().unwrap()), ["opencode.jsonc"]);
        // The file that holds the entry wins, whichever it is.
        let old = r#"{"mcp":{"servers":{"ragflow":{"type":"local","command":["old"]}}}}"#;
        fx.put("opencode.json", old);
        let changes = fx.plan().unwrap();
        assert_eq!(files_of(&changes), ["opencode.json"]);
        assert_eq!(changes[0].action, Action::Update);
        fx.apply(changes);
        assert_eq!(fx.text("opencode.jsonc"), JSONC_SEED);
        assert_eq!(at(&fx.text("opencode.json"), &ENTRY), Some(fx.entry()));
        // Recorded there; planned again, nothing.
        assert!(fx.plan().unwrap().is_empty());
        fx.assert_no_drift();
    }

    #[test]
    fn a_server_in_both_files_is_a_duplicate_and_nothing_is_written() {
        let fx = fx(Os::Windows);
        let entry = r#"{"mcp":{"servers":{"ragflow":{"type":"local","command":["m","stdio"]}}}}"#;
        let json = fx.put("opencode.json", entry);
        let jsonc = fx.put("opencode.jsonc", entry);
        let problem = fx.plan().unwrap_err();
        assert_eq!(
            problem,
            AgentProblem::DuplicateEntry {
                files: vec![json.clone(), jsonc.clone()],
            }
        );
        let shown = problem.to_string();
        assert!(
            shown.starts_with("ragflow is set up in more than one file: "),
            "{shown}"
        );
        assert!(
            shown.contains(&json.display().to_string())
                && shown.contains(&jsonc.display().to_string()),
            "{shown}"
        );
        // Nothing was written or recorded.
        assert_eq!(fx.bytes("opencode.json"), entry.as_bytes());
        assert_eq!(fx.bytes("opencode.jsonc"), entry.as_bytes());
        assert!(fx.record.agents.is_empty());
        assert!(
            OpenCode::new()
                .plan_remove(&fx.home.env, &AgentRecord::default())
                .is_empty()
        );
    }

    #[test]
    fn an_existing_file_without_the_entry_says_add_and_with_it_update() {
        let fx = fx(Os::Windows);
        let jsonc = fx.put("opencode.jsonc", JSONC_SEED);
        let add = fx.plan().unwrap();
        assert_eq!(add[0].action, Action::Add);
        assert_eq!(
            add[0].summary,
            format!(
                "Let OpenCode use ragflow (adds ragflow to OpenCode's server list in {})",
                jsonc.display()
            )
        );
        // An entry with stale values (the `stdio` argument of an older
        // format) is updated, key by key.
        let old = r#"{"mcp":{"servers":{"ragflow":{"type":"remote","command":["old","stdio"]}}}}"#;
        fx.put("opencode.jsonc", old);
        let update = fx.plan().unwrap();
        assert_eq!(update[0].action, Action::Update);
        assert_eq!(
            update[0].summary,
            format!(
                "Update ragflow in OpenCode's server list ({})",
                jsonc.display()
            )
        );
        let after = String::from_utf8(update[0].after.clone().unwrap()).unwrap();
        assert_eq!(at(&after, &ENTRY), Some(fx.entry()));
        assert!(after.ends_with("}}}}"), "{after}");
    }

    #[test]
    fn other_servers_and_comments_stay_byte_identical() {
        let fx = fx(Os::Windows);
        fx.put("opencode.json", JSON_SEED);
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        let after = String::from_utf8(changes[0].after.clone().unwrap()).unwrap();
        // The entry is appended inside `mcp.servers`: everything up to the
        // end of `other`, and everything after it, is byte-identical.
        let other = r#"{"type": "local", "command": ["x"]}"#;
        let end = JSON_SEED.find(other).unwrap() + other.len();
        assert!(after.starts_with(&JSON_SEED[..end]), "{after}");
        assert!(after.ends_with(&JSON_SEED[end..]), "{after}");
        assert_eq!(at(&after, &ENTRY), Some(fx.entry()));
        assert_eq!(
            at(&after, &["mcp", "servers", "other"]),
            at(JSON_SEED, &["mcp", "servers", "other"])
        );
        for key in [["theme"], ["plugin"], ["permission"]] {
            assert_eq!(at(&after, &key), at(JSON_SEED, &key), "{key:?}");
        }
        assert_eq!(changes[0].action, Action::Add);
        assert_eq!(changes[0].before.as_deref(), Some(JSON_SEED.as_bytes()));
        // The entry and its `environment` are created; `mcp` and `servers`
        // are the user's.
        assert_eq!(changes[0].missing_parents, Some(2));
    }

    #[test]
    fn a_key_of_the_user_inside_the_entry_stays() {
        let mut fx = fx(Os::Windows);
        let seed = r#"{"mcp":{"servers":{"ragflow":{"type":"local","command":["old"],"enabled":false,"environment":{"A":"b"}}}}}"#;
        fx.put("opencode.json", seed);
        let changes = fx.install();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].missing_parents, Some(0));
        let installed = fx.text("opencode.json");
        let entry = at(&installed, &ENTRY).unwrap();
        assert_eq!(entry["enabled"], json!(false));
        assert_eq!(entry["environment"]["A"], json!("b"));
        assert_eq!(
            entry["environment"]["RAGFLOW_CONFIG_PATH"],
            json!(fx.settings.to_string_lossy())
        );
        assert_eq!(entry["command"], json!([fx.binary.to_string_lossy()]));
        // Byte-identical: the keys of the user are as they were written.
        assert!(installed.contains(r#""enabled":false"#), "{installed}");
        assert!(installed.contains(r#""A":"b"#), "{installed}");
        fx.assert_no_drift();
        // Another variable the user adds to the environment is not drift:
        // only `RAGFLOW_CONFIG_PATH` is the installer's.
        let with_more = installed.replace(r#""A":"b"#, r#""Z":"1","A":"b"#);
        assert_ne!(with_more, installed);
        fx.put("opencode.json", &with_more);
        fx.assert_no_drift();
        // Only the owned keys go. The keys of the user stay, written as
        // they were; the closing brace of an object that shared its line
        // with the removed key moves to its own line.
        fx.remove_all();
        let left = fx.text("opencode.json");
        for user in [r#""enabled":false"#, r#""Z":"1","A":"b""#] {
            assert!(left.contains(user), "{user} lost in {left}");
        }
        assert_eq!(
            at(&left, &ENTRY),
            Some(json!({"enabled": false, "environment": {"Z": "1", "A": "b"}}))
        );
        assert!(fx.agent_record().managed.is_empty());
    }

    #[test]
    fn a_stale_owned_key_is_removed_with_the_rest() {
        let mut fx = fx(Os::Windows);
        fx.install();
        // The user rewrote the entry afterwards: every owned key is stale,
        // and there is a key of the user's own.
        let stale =
            r#"{"mcp":{"servers":{"ragflow":{"command":["gone"],"timeout":30,"type":"remote"}}}}"#;
        fx.put("opencode.json", stale);
        assert!(
            !detect_drift(&fx.record, &Probe::default())
                .iter()
                .all(|r| r.drift == Drift::Unchanged)
        );
        fx.remove_all();
        // The stale owned keys go wherever they are; the key of the user
        // stays, inside an entry that is no longer the installer's.
        assert_eq!(
            fx.text("opencode.json"),
            r#"{"mcp":{"servers":{"ragflow":{"timeout":30}}}}"#
        );
        assert!(fx.agent_record().managed.is_empty());
    }

    #[test]
    fn an_identical_entry_changes_no_byte_but_is_recorded() {
        let mut fx = fx(Os::Windows);
        // As a user or an earlier `opencode mcp add` may have left it: the
        // same keys in another format, with a comment.
        let text = format!(
            "{{ // mine\n  \"mcp\": {{ \"servers\": {{ \"ragflow\": {} }} }}\n}}\n",
            serde_json::to_string(&fx.entry()).unwrap()
        );
        let file = fx.put("opencode.jsonc", &text);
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
                "Keep ragflow in OpenCode's server list as it is and track it ({})",
                file.display()
            )
        );
        assert_eq!(fx.text("opencode.jsonc"), text);
        let rec = fx.agent_record();
        assert_eq!(rec.managed.len(), 1);
        assert_eq!(rec.managed[0].target, Fx::target(&file));
        assert!(!rec.managed[0].created_file);
        fx.assert_no_drift();
        // Planned again with the record: nothing.
        assert!(fx.plan().unwrap().is_empty());
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_json_problem_and_nothing_changes() {
        let fx = fx(Os::Windows);
        let jsonc = fx.put("opencode.jsonc", "{ \"secret\": \"hunter2\", oops");
        let problem = fx.plan().unwrap_err();
        assert!(matches!(&problem, AgentProblem::Json { file, .. } if *file == jsonc));
        let shown = problem.to_string();
        assert!(shown.contains("opencode.jsonc"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!fx.dir().join("opencode.json").exists());
        assert_eq!(
            fx.bytes("opencode.jsonc"),
            b"{ \"secret\": \"hunter2\", oops"
        );
        // An entry that is not an object cannot take the edit.
        fx.put(
            "opencode.jsonc",
            r#"{"mcp":{"servers":{"ragflow":"oops"}}}"#,
        );
        assert!(matches!(fx.plan(), Err(AgentProblem::Json { .. })));
        // A top-level array.
        fx.put("opencode.jsonc", "[1]");
        assert!(matches!(fx.plan(), Err(AgentProblem::Json { .. })));
        // A file that is not UTF-8 text.
        let file = fx.dir().join("opencode.jsonc");
        std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        assert!(matches!(
            fx.plan(),
            Err(AgentProblem::Unreadable { kind, .. }) if kind == io::ErrorKind::InvalidData
        ));
        assert_eq!(fx.bytes("opencode.jsonc"), [0xff, 0xfe, 0x00]);
        assert!(fx.record.agents.is_empty());
    }

    #[test]
    fn a_round_trip_gives_the_original_bytes_and_prunes_a_created_parent() {
        // The file, a label, the file before, and the parents the installer
        // creates in it.
        let seeds: [(&str, &str, String, u32); 5] = [
            ("opencode.json", "strict JSON", JSON_SEED.to_owned(), 2),
            ("opencode.jsonc", "JSONC", JSONC_SEED.to_owned(), 4),
            (
                "opencode.json",
                "a parent the installer created",
                "{\n  \"mcp\": {\n    \"keep\": 1\n  }\n}\n".to_owned(),
                3,
            ),
            ("opencode.json", "CRLF", JSON_SEED.replace('\n', "\r\n"), 2),
            (
                "opencode.jsonc",
                "a BOM",
                format!("\u{feff}{JSONC_SEED}"),
                4,
            ),
        ];
        for (name, label, seed, created) in seeds {
            let mut fx = fx(Os::Windows);
            fx.put(name, &seed);
            let changes = fx.install();
            assert_eq!(changes[0].missing_parents, Some(created), "{label}");
            let installed = fx.text(name);
            assert_ne!(installed, seed, "{label}");
            assert_eq!(at(&installed, &ENTRY), Some(fx.entry()), "{label}");
            fx.assert_no_drift();
            fx.remove_all();
            assert_eq!(fx.text(name), seed, "{label}");
            assert!(fx.agent_record().managed.is_empty(), "{label}");
        }
        // The parent the installer created (`servers`) is gone after the
        // removal; `mcp` and the key of the user in it stay.
        let mut fx = fx(Os::Windows);
        fx.put(
            "opencode.json",
            "{\n  \"mcp\": {\n    \"keep\": 1\n  }\n}\n",
        );
        fx.install();
        assert!(at(&fx.text("opencode.json"), &["mcp", "servers"]).is_some());
        fx.remove_all();
        let left = fx.text("opencode.json");
        assert_eq!(at(&left, &["mcp", "servers"]), None);
        assert_eq!(at(&left, &["mcp", "keep"]), Some(json!(1)));
    }

    #[test]
    fn a_replan_plans_nothing_and_a_moved_binary_updates_the_recorded_entry() {
        let mut fx = fx(Os::Windows);
        fx.put("opencode.json", JSON_SEED);
        fx.install();
        assert!(fx.plan().unwrap().is_empty());
        // The binary moved: the recorded entry is updated, keeping its count.
        fx.binary = fx.home.bin().join("new").join("ragflow-claude-mcp");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].missing_parents, Some(2), "kept from the record");
        assert_eq!(
            changes[0].summary,
            format!(
                "Update ragflow in OpenCode's server list ({})",
                fx.dir().join("opencode.json").display()
            )
        );
        fx.apply(changes);
        assert_eq!(at(&fx.text("opencode.json"), &ENTRY), Some(fx.entry()));
        fx.assert_no_drift();
        assert!(fx.plan().unwrap().is_empty());
        // A settings file that moved is an update too.
        fx.settings = fx.home.home().join("elsewhere").join("config.json");
        let changes = fx.plan().unwrap();
        assert_eq!(changes.len(), 1);
        fx.apply(changes);
        assert_eq!(at(&fx.text("opencode.json"), &ENTRY), Some(fx.entry()));
    }

    #[test]
    fn the_check_command_is_opencode_mcp_list_and_no_step_is_left() {
        let agent: Box<dyn Agent> = Box::new(OpenCode::new());
        assert_eq!(agent.id(), AgentId::OpenCode);
        assert_eq!(
            agent.check_command(),
            Some(CheckCommand::new("opencode", &["mcp", "list"]))
        );
        assert!(agent.pending_steps().is_empty());
        assert_eq!(OpenCode, OpenCode::new());
    }

    #[test]
    fn removal_works_from_the_record_and_leaves_a_file_that_no_longer_parses() {
        let mut fx = fx(Os::Windows);
        fx.put("opencode.json", JSON_SEED);
        fx.install();
        let rec = fx.agent_record();
        // From the record alone: the environment changes nothing.
        let other = TestHome::new(Os::Linux);
        let changes = OpenCode::new().plan_remove(&other.env, &rec);
        assert_eq!(changes.len(), 1);
        let file = fx.dir().join("opencode.json");
        assert_eq!(changes[0].file, file);
        assert_eq!(changes[0].target, rec.managed[0].target);
        assert_eq!(changes[0].scope, SCOPE);
        assert_eq!(changes[0].action, Action::Remove);
        assert_eq!(changes[0].before, Some(fx.bytes("opencode.json")));
        assert_eq!(changes[0].after.as_deref(), Some(JSON_SEED.as_bytes()));
        assert_eq!(
            changes[0].summary,
            format!("Remove ragflow from OpenCode (changes {})", file.display())
        );
        // The file broke afterwards: it is left alone and nothing is planned.
        fx.put("opencode.json", "{ oops");
        assert!(OpenCode::new().plan_remove(&fx.home.env, &rec).is_empty());
        assert_eq!(fx.text("opencode.json"), "{ oops");
        // A file that is gone, or a record without entries: nothing either.
        std::fs::remove_file(&file).unwrap();
        assert!(OpenCode::new().plan_remove(&fx.home.env, &rec).is_empty());
        assert!(
            OpenCode::new()
                .plan_remove(&fx.home.env, &AgentRecord::default())
                .is_empty()
        );
    }
}
