//! Claude Code integration, ported from mmhmem (`src/setup/agents/claude_code.rs`
//! and `claude_code_remove.rs` of that project, Apache-2.0; task 4.2). Spec:
//! `.kiro/specs/agent-setup`, design.md §7 "The agents"; Requirement 4.
//!
//! What is planned:
//!
//! - **MCP** (the only thing this agent registers): the keys `type`, `command`
//!   and `args` of `mcpServers.ragflow` in `~/.claude.json`, and the key
//!   `RAGFLOW_CONFIG_PATH` of the `env` of that entry, edited as file bytes
//!   with `edit::json`, one key at a time at its own path (reviewable,
//!   journaled and rollback-safe, unlike `claude mcp add`). The file is
//!   rewritten by Claude Code often and can be large, so it is planned against
//!   its current bytes, never reformatted, and stays strict JSON. It can hold
//!   account data and other servers' secrets, so its diff is hidden; its
//!   permissions are kept as they are.
//!
//! The entry is the one `claude mcp add -s user ragflow -e
//! RAGFLOW_CONFIG_PATH=<settings> -- <binary>` writes (research.md §9, Claude
//! Code 2.1.317): `{"type": "stdio", "command": "<binary>", "args": [],
//! "env": {"RAGFLOW_CONFIG_PATH": "<settings>"}}`, keys in that order. The
//! server takes no argument, so `args` is `[]`. A key of the user inside the
//! entry stays, and so does a variable of the user beside `RAGFLOW_CONFIG_PATH`
//! in `env`. The binary and the settings file come from the caller
//! ([`Agent::plan`]). The file is `~/.claude.json` even when
//! `CLAUDE_CONFIG_DIR` is set: that is where the command of Claude Code writes
//! the user scope.
//!
//! A managed key with a dot, `env.RAGFLOW_CONFIG_PATH`, names one key inside
//! an object of the entry. The drift comparison reads it the same way, so the
//! other variables of `env` are the user's and are not hashed.
//!
//! **Removal** works from the record's entries only. Keys the user added
//! inside `mcpServers.ragflow` are kept, and so is the `ragflow` object while it
//! still holds such a key (a variable of the user in `env` keeps `env`); an
//! object left empty is removed, then as many parents as the record says the
//! installer created. A file that no longer parses is skipped by
//! [`Agent::plan_remove`]: its entry stays in the record (drift reports it as
//! unreadable) so a later run can remove it once it is fixed.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{
    Agent, AgentId, AgentProblem, AgentRecord, CheckCommand, Detection, Env, FileChain, Invocation,
};
use crate::setup::edit::json::{self as edit_json, JsonEditError};
use crate::setup::plan::{Action, Change, target_file};
use crate::setup::record::{
    EntryState, KeySegment, ManagedEntry, Observation, Scope, Sha256Hex, Target, key_path,
    observe_in,
};

/// This agent's scope.
const SCOPE: Scope = Scope::Agent(AgentId::ClaudeCode);
/// `mcpServers.ragflow`: where the entry lives.
const MCP_POINTER: [&str; 2] = ["mcpServers", "ragflow"];
/// The keys the installer writes inside its entry, in the order the command of
/// Claude Code writes them. `env.RAGFLOW_CONFIG_PATH` is the key
/// `RAGFLOW_CONFIG_PATH` inside the object `env` of the entry; a managed key
/// holds a dot only to separate the objects on the way.
const MCP_KEYS: [&str; 4] = ["type", "command", "args", "env.RAGFLOW_CONFIG_PATH"];

/// Claude Code. The agent registers the server only: the binary and the
/// settings file come with every call of [`Agent::plan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClaudeCode;

impl ClaudeCode {
    /// Claude Code. It holds nothing of its own: the paths come from the
    /// caller.
    pub fn new() -> Self {
        Self
    }
}

/// `~/.claude.json`: the user scope of Claude Code, where `claude mcp add -s
/// user` writes (research.md §9), whatever `CLAUDE_CONFIG_DIR` says.
fn claude_json(env: &Env) -> PathBuf {
    env.home().join(".claude.json")
}

/// The record's path of `parts`, names fixed in this module. They are plain
/// key names, so this cannot fail; an empty path would come out otherwise,
/// which no record holds.
fn keys(parts: &[&str]) -> Vec<KeySegment> {
    key_path(parts).unwrap_or_default()
}

/// The record's target of the entry: the pointer and the four keys the
/// installer owns.
fn mcp_target(file: &Path) -> Target {
    Target::JsonEntry {
        file: file.to_path_buf(),
        pointer: keys(&MCP_POINTER),
        managed_keys: Some(keys(&MCP_KEYS)),
    }
}

/// The path of a managed key inside the entry: the pointer, then the key
/// split at its dots (`env.RAGFLOW_CONFIG_PATH`).
fn key_path_of(key: &str) -> Vec<&str> {
    MCP_POINTER.iter().copied().chain(key.split('.')).collect()
}

/// The keys the record says an earlier install wrote into the entry in `file`
/// at `mcpServers.ragflow` that this one no longer writes, for example an old
/// variable in `env`. Without a record there are none: a key cannot then be
/// told from one of the user.
fn stale_keys(rec: Option<&AgentRecord>, file: &Path) -> Vec<KeySegment> {
    rec.into_iter()
        .flat_map(|r| r.managed.iter())
        .filter(|entry| target_file(&entry.target) == Some(file))
        .filter_map(|entry| match &entry.target {
            Target::JsonEntry {
                pointer,
                managed_keys: Some(recorded),
                ..
            } if pointer.iter().map(KeySegment::as_str).eq(MCP_POINTER) => {
                Some(recorded.as_slice())
            }
            _ => None,
        })
        .flatten()
        .filter(|key| !MCP_KEYS.contains(&key.as_str()))
        .cloned()
        .collect()
}

/// What a change does to the entry, for the one line the review screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The entry is new.
    Add,
    /// The entry exists and is changed.
    Update,
    /// The entry is already the planned one.
    Keep,
    /// The entry is taken out.
    Remove,
}

impl Kind {
    /// One plain-language line, in the words of the texts of mmhmem.
    fn line(self, file: &Path) -> String {
        let file = file.display();
        match self {
            Self::Add => format!(
                "Let Claude Code use RAGFlow (adds ragflow to Claude Code's server list in {file})"
            ),
            Self::Update => format!("Update ragflow in Claude Code's server list ({file})"),
            Self::Keep => {
                format!("Keep ragflow in Claude Code's server list as it is and track it ({file})")
            }
            Self::Remove => format!("Remove ragflow from Claude Code (changes {file})"),
        }
    }
}

fn json_problem(file: &Path) -> impl Fn(JsonEditError) -> AgentProblem + use<> {
    let file = file.to_path_buf();
    move |error| AgentProblem::Json {
        file: file.clone(),
        error,
    }
}

fn hash_in(target: &Target, bytes: Option<&[u8]>) -> Option<Sha256Hex> {
    match observe_in(target, bytes?) {
        Observation::Present(hash) => Some(hash),
        _ => None,
    }
}

/// Hidden diff: `~/.claude.json` can hold account data and other servers'
/// secrets. It keeps its own permissions (written with `write_atomic`).
fn hides_contents(file: &Path) -> bool {
    file.file_name().is_some_and(|n| n == ".claude.json")
}

/// One install change before it is compared with the disk and the record.
struct Proposal {
    target: Target,
    file: PathBuf,
    after: Vec<u8>,
    missing_parents: Option<u32>,
    summary: String,
}

/// The change that brings `file` to the planned entry: the owned keys set one
/// by one, the keys an earlier install left removed. Reading only.
fn plan_entry(
    chain: &mut FileChain,
    file: &Path,
    binary: &Path,
    settings: &Path,
    rec: Option<&AgentRecord>,
) -> Result<Proposal, AgentProblem> {
    let err = json_problem(file);
    let target = mcp_target(file);
    let before = chain.text(file)?;
    let mut text = before.clone().unwrap_or_default();
    for key in stale_keys(rec, file) {
        text = remove_owned(&text, &MCP_POINTER, &key).map_err(&err)?;
    }
    let missing = edit_json::missing_parents(&text, &MCP_POINTER).map_err(&err)?;
    let values = [
        json!("stdio"),
        json!(binary.to_string_lossy()),
        json!([]),
        json!(settings.to_string_lossy()),
    ];
    for (key, value) in MCP_KEYS.iter().zip(values) {
        text = edit_json::set(&text, &key_path_of(key), &value).map_err(&err)?;
    }
    let present = hash_in(&target, before.as_deref().map(str::as_bytes)).is_some();
    let kind = match (present, before.as_deref() == Some(text.as_str())) {
        (false, _) => Kind::Add,
        (true, false) => Kind::Update,
        (true, true) => Kind::Keep,
    };
    Ok(Proposal {
        target,
        file: file.to_path_buf(),
        after: text.into_bytes(),
        missing_parents: Some(missing as u32),
        summary: kind.line(file),
    })
}

/// Adds `p` to the chain unless it changes nothing the record already has.
fn propose(
    chain: &mut FileChain,
    rec: Option<&AgentRecord>,
    p: Proposal,
) -> Result<(), AgentProblem> {
    let before = chain.bytes(&p.file)?;
    let present = hash_in(&p.target, before.as_deref()).is_some();
    let recorded = rec.and_then(|r| r.managed.iter().find(|e| e.target == p.target));
    let same_bytes = before.as_deref() == Some(p.after.as_slice());
    let after_hash = hash_in(&p.target, Some(&p.after));
    if same_bytes && recorded.is_some_and(|e| e.state == EntryState::Done && e.sha256 == after_hash)
    {
        return Ok(());
    }
    let missing_parents = match recorded {
        Some(e) if present => e.missing_parents.or(p.missing_parents),
        _ => p.missing_parents,
    };
    chain.push(Change {
        scope: SCOPE,
        owner_only: false,
        hide_diff: hides_contents(&p.file),
        target: p.target,
        file: p.file,
        action: if present { Action::Update } else { Action::Add },
        before,
        after: Some(p.after),
        missing_parents,
        summary: p.summary,
    });
    Ok(())
}

/// Takes the managed key `key` out of the entry at `pointer`.
///
/// A key with a dot names a key inside objects of the entry. An object on the
/// way that is left empty goes too: the installer created it for that key. One
/// that still holds a variable of the user stays.
fn remove_owned(text: &str, pointer: &[&str], key: &KeySegment) -> Result<String, JsonEditError> {
    let mut path: Vec<&str> = pointer.to_vec();
    path.extend(key.as_str().split('.'));
    let mut out = edit_json::remove(text, &path)?;
    while path.len() > pointer.len() + 1 {
        path.pop();
        let left_empty = edit_json::get(&out, &path)?
            .is_some_and(|value| value.as_object().is_some_and(serde_json::Map::is_empty));
        if !left_empty {
            break;
        }
        out = edit_json::remove(&out, &path)?;
    }
    Ok(out)
}

/// Takes the installer's keys out of its JSON entry (the whole entry without
/// `managed`); an entry left empty goes too, then `missing` parents.
fn remove_entry(
    text: &str,
    pointer: &[KeySegment],
    managed: Option<&[KeySegment]>,
    missing: usize,
) -> Result<String, JsonEditError> {
    let pointer: Vec<&str> = pointer.iter().map(KeySegment::as_str).collect();
    let Some(managed) = managed else {
        return edit_json::remove_and_prune(text, &pointer, missing);
    };
    let mut out = text.to_owned();
    for key in managed {
        out = remove_owned(&out, &pointer, key)?;
    }
    match edit_json::get(&out, &pointer)? {
        Some(Value::Object(map)) if map.is_empty() => {
            edit_json::remove_and_prune(&out, &pointer, missing)
        }
        _ => Ok(out),
    }
}

fn text_of(file: &Path, bytes: &[u8]) -> Result<String, AgentProblem> {
    String::from_utf8(bytes.to_vec()).map_err(|_| AgentProblem::Unreadable {
        file: file.to_path_buf(),
        kind: io::ErrorKind::InvalidData,
    })
}

/// The change that takes `entry` out of its file, `None` when nothing is left
/// to take out. Only a JSON entry is removed: this agent records nothing else.
fn removal(chain: &mut FileChain, entry: &ManagedEntry) -> Result<Option<Change>, AgentProblem> {
    let Target::JsonEntry {
        file,
        pointer,
        managed_keys,
        ..
    } = &entry.target
    else {
        return Ok(None);
    };
    let Some(before) = chain.bytes(file)? else {
        return Ok(None);
    };
    let text = text_of(file, &before)?;
    let missing = entry.missing_parents.unwrap_or(0) as usize;
    let err = json_problem(file);
    let after = remove_entry(&text, pointer, managed_keys.as_deref(), missing).map_err(&err)?;
    if after.as_bytes() == before.as_slice() {
        return Ok(None);
    }
    Ok(Some(Change {
        scope: SCOPE,
        target: entry.target.clone(),
        owner_only: false,
        hide_diff: hides_contents(file),
        summary: Kind::Remove.line(file),
        file: file.clone(),
        action: Action::Remove,
        before: Some(before),
        after: Some(after.into_bytes()),
        missing_parents: None,
    }))
}

impl Agent for ClaudeCode {
    fn id(&self) -> AgentId {
        AgentId::ClaudeCode
    }

    fn detect(&self, env: &Env) -> Detection {
        let program = env.find_program("claude");
        let mut paths: Vec<PathBuf> = program.iter().cloned().collect();
        let home_dir = env.home().join(".claude");
        let config_dir = env.claude_config_dir();
        for dir in [&home_dir, &config_dir] {
            if dir.is_dir() && !paths.contains(dir) {
                paths.push(dir.clone());
            }
        }
        if paths.is_empty() {
            let folders = if home_dir == config_dir {
                format!("{} does not exist", home_dir.display())
            } else {
                format!(
                    "neither {} nor {} exists",
                    home_dir.display(),
                    config_dir.display()
                )
            };
            return Detection::NotFound {
                reason: format!("claude is not on PATH and {folders}"),
            };
        }
        let version = program.and_then(|p| version(env, &p));
        Detection::Found { version, paths }
    }

    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        let file = claude_json(env);
        let mut chain = FileChain::new();
        let proposal = plan_entry(&mut chain, &file, binary, settings, rec)?;
        propose(&mut chain, rec, proposal)?;
        Ok(chain.into_changes())
    }

    fn check_command(&self) -> Option<CheckCommand> {
        Some(CheckCommand::new("claude", &["mcp", "get", "ragflow"]))
    }

    fn plan_remove(&self, _env: &Env, rec: &AgentRecord) -> Vec<Change> {
        let mut chain = FileChain::new();
        for entry in &rec.managed {
            // A file that no longer parses is skipped; its entry stays in
            // the record and drift reports it.
            if let Ok(Some(change)) = removal(&mut chain, entry) {
                chain.push(change);
            }
        }
        chain.into_changes()
    }
}

/// `claude --version` → `2.1.317`; `None` when it fails.
fn version(env: &Env, program: &Path) -> Option<String> {
    let out = env.run(&Invocation::new(program, &["--version"])).ok()?;
    if !out.success() {
        return None;
    }
    out.stdout.split_whitespace().next().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::edit::json::{Dialect, dialect};
    use crate::setup::plan::{HIDDEN_DIFF, Outcome, Plan};
    use crate::setup::plan_apply;
    use crate::setup::record::{
        Drift, DriftReport, InstallRecord, Os, Probe, RecordStore, UtcTimestamp, detect_drift,
    };

    /// `~/.claude.json` with unrelated settings, another server and odd
    /// formatting.
    const CLAUDE_JSON: &str = "{\n  \"numStartups\" : 42,\n\t\"oauthAccount\": {\"emailAddress\": \"user@example.com\"},\n  \"mcpServers\": {\n      \"other\": { \"type\": \"stdio\", \"command\": \"other-server\", \"args\": [], \"env\": {\"TOKEN\": \"secret-value\"} }\n  },\n  \"projects\": {\"C:\\\\work\": {\"allowedTools\": []}}\n}\n";

    /// Where the entry goes in [`CLAUDE_JSON`]: after the `other` line.
    const AFTER_OTHER: &str = "  },\n  \"projects\"";

    struct Rig {
        home: TestHome,
        store: RecordStore,
        record: InstallRecord,
        agent: ClaudeCode,
        binary: PathBuf,
        settings: PathBuf,
        runs: u32,
    }

    fn rig() -> Rig {
        let home = TestHome::new(Os::current());
        let store = RecordStore::new(home.dir.path().join("state"));
        let binary = home.bin().join(if cfg!(windows) {
            "ragflow-claude-mcp.exe"
        } else {
            "ragflow-claude-mcp"
        });
        let settings = home.home().join("ragflow-mcp").join("settings.json");
        Rig {
            home,
            store,
            record: InstallRecord::new(),
            agent: ClaudeCode::new(),
            binary,
            settings,
            runs: 0,
        }
    }

    impl Rig {
        fn file(&self) -> PathBuf {
            claude_json(&self.home.env)
        }

        fn rec(&self) -> Option<&AgentRecord> {
            self.record.agents.get(&AgentId::ClaudeCode)
        }

        fn plan(&self, rec: Option<&AgentRecord>) -> Vec<Change> {
            self.agent
                .plan(&self.home.env, &self.binary, &self.settings, rec)
                .expect("planned")
        }

        fn apply(&mut self, changes: Vec<Change>) {
            self.runs += 1;
            let run = UtcTimestamp::try_from(format!("2026-12-16T09:{:02}:00Z", self.runs))
                .expect("a valid time");
            let report = plan_apply::apply(&Plan { run, changes }, &self.store, &mut self.record);
            for agent in &report.agents {
                assert_eq!(agent.outcome, Outcome::Applied, "{:?}", agent.scope);
            }
        }

        fn install(&mut self) {
            let changes = self.plan(self.rec());
            self.apply(changes);
        }

        fn remove_all(&mut self) {
            let rec = self.rec().cloned().expect("recorded");
            let changes = self.agent.plan_remove(&self.home.env, &rec);
            self.apply(changes);
        }

        fn assert_no_drift(&self) {
            let reports = detect_drift(&self.record, &Probe::default());
            assert!(!reports.is_empty());
            for report in reports {
                assert_eq!(report.drift, Drift::Unchanged, "{:?}", report.target);
            }
        }
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// `path` as JSON writes it.
    fn quoted(path: &Path) -> String {
        Value::String(text(path)).to_string()
    }

    fn read(file: &Path) -> Vec<u8> {
        std::fs::read(file).expect("file")
    }

    fn read_text(file: &Path) -> String {
        String::from_utf8(read(file)).expect("UTF-8")
    }

    fn json_of(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).expect("strict JSON")
    }

    /// The entry `claude mcp add -s user ragflow -e RAGFLOW_CONFIG_PATH=<settings>
    /// -- <binary>` writes (research.md §9).
    fn entry(binary: &Path, settings: &Path) -> Value {
        json!({
            "type": "stdio",
            "command": text(binary),
            "args": [],
            "env": { "RAGFLOW_CONFIG_PATH": text(settings) },
        })
    }

    /// A recorded entry in the `done` state.
    fn recorded(target: Target) -> ManagedEntry {
        ManagedEntry {
            target,
            sha256: Some(Sha256Hex::of(b"an earlier install")),
            before_sha256: None,
            was_managed: false,
            backup: None,
            missing_parents: Some(0),
            created_file: false,
            state: EntryState::Done,
        }
    }

    /// The value `T` gives without arguments: `ClaudeCode` is one a registry
    /// builds this way.
    fn by_default<T: Default>() -> T {
        T::default()
    }

    #[test]
    fn detects_the_cli_with_its_version() {
        let r = rig();
        let program = r.home.install_program("claude");
        r.home.runner.on(
            "claude",
            &["--version"],
            vec![Reply::ok("2.1.317 (Claude Code)\n")],
        );
        assert_eq!(
            r.agent.detect(&r.home.env),
            Detection::Found {
                version: Some("2.1.317".to_owned()),
                paths: vec![program.clone()],
            }
        );
        // The program was asked once, for its version only.
        assert_eq!(r.home.runner.args_of("claude"), [vec!["--version"]]);
        // A CLI that fails, prints nothing or hangs still means found, without
        // a version.
        for reply in [Reply::exit(1, "", ""), Reply::ok("\n"), Reply::TimedOut] {
            r.home.runner.on("claude", &["--version"], vec![reply]);
            assert_eq!(
                r.agent.detect(&r.home.env),
                Detection::Found {
                    version: None,
                    paths: vec![program.clone()],
                }
            );
        }
    }

    #[test]
    fn detects_the_folder_alone_and_tolerates_a_failing_cli() {
        let r = rig();
        let Detection::NotFound { reason } = r.agent.detect(&r.home.env) else {
            unreachable!("nothing is installed in a fresh home");
        };
        assert_eq!(
            reason,
            format!(
                "claude is not on PATH and {} does not exist",
                r.home.home().join(".claude").display()
            )
        );
        assert!(!r.agent.detect(&r.home.env).is_found());
        assert!(r.home.runner.calls().is_empty(), "nothing was run");
        let dir = r.home.home().join(".claude");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            r.agent.detect(&r.home.env),
            Detection::Found {
                version: None,
                paths: vec![dir.clone()],
            }
        );
        r.home.install_program("claude");
        // Unscripted: running `claude --version` fails.
        let Detection::Found { version, paths } = r.agent.detect(&r.home.env) else {
            unreachable!("found by its folder a moment ago");
        };
        assert_eq!(version, None);
        assert_eq!(paths.len(), 2);
        assert!(paths[0].starts_with(r.home.bin()));
        assert_eq!(paths[1], dir);
        assert_eq!(r.home.runner.args_of("claude"), [vec!["--version"]]);
    }

    #[test]
    fn detects_the_folder_of_claude_config_dir_when_it_is_set() {
        let mut r = rig();
        let home_dir = r.home.home().join(".claude");
        let config_dir = r.home.home().join("config-of-claude");
        r.home.env.dirs.claude_config_dir = Some(config_dir.clone());
        let Detection::NotFound { reason } = r.agent.detect(&r.home.env) else {
            unreachable!("nothing is installed in a fresh home");
        };
        assert_eq!(
            reason,
            format!(
                "claude is not on PATH and neither {} nor {} exists",
                home_dir.display(),
                config_dir.display()
            )
        );
        std::fs::create_dir_all(&config_dir).unwrap();
        assert_eq!(
            r.agent.detect(&r.home.env),
            Detection::Found {
                version: None,
                paths: vec![config_dir.clone()],
            }
        );
        // Both folders are named, each once.
        std::fs::create_dir_all(&home_dir).unwrap();
        assert_eq!(
            r.agent.detect(&r.home.env),
            Detection::Found {
                version: None,
                paths: vec![home_dir, config_dir],
            }
        );
        // The entry still goes to `~/.claude.json`.
        assert_eq!(r.file(), r.home.home().join(".claude.json"));
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].file, r.home.home().join(".claude.json"));
    }

    #[test]
    fn the_agent_has_its_id_its_check_command_and_no_pending_step() {
        let home = TestHome::new(Os::Linux);
        let agent: Box<dyn Agent> = Box::new(ClaudeCode::new());
        assert_eq!(agent.id(), AgentId::ClaudeCode);
        assert_eq!(
            agent.check_command(),
            Some(CheckCommand::new("claude", &["mcp", "get", "ragflow"]))
        );
        assert!(agent.pending_steps().is_empty());
        assert_eq!(ClaudeCode::new(), by_default());
        assert!(!agent.detect(&home.env).is_found());
    }

    #[test]
    fn install_writes_the_entry_as_the_command_of_claude_code_does_and_replans_to_nothing() {
        let mut r = rig();
        let file = r.file();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.scope, SCOPE);
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.file, file);
        assert_eq!(change.before.as_deref(), Some(CLAUDE_JSON.as_bytes()));
        assert!(!change.owner_only, ".claude.json keeps its own permissions");
        assert!(change.hide_diff, ".claude.json can hold secrets");
        assert_eq!(change.diff(), HIDDEN_DIFF);
        assert_eq!(change.missing_parents, Some(0), "`mcpServers` was there");
        assert_eq!(
            change.summary,
            format!(
                "Let Claude Code use RAGFlow (adds ragflow to Claude Code's server list in {})",
                file.display()
            )
        );
        // The entry is the one `claude mcp add` writes, its keys in its order.
        let after = json_of(change.after.as_deref().unwrap());
        let names: Vec<&str> = after["mcpServers"]["ragflow"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(names, ["type", "command", "args", "env"]);
        let mut want = json_of(CLAUDE_JSON.as_bytes());
        want["mcpServers"]["ragflow"] = entry(&r.binary, &r.settings);
        assert_eq!(after, want);
        // The plan only read.
        assert_eq!(read(&file), CLAUDE_JSON.as_bytes());
        r.apply(changes);
        assert_eq!(json_of(&read(&file)), want);
        r.assert_no_drift();
        assert!(r.plan(r.rec()).is_empty(), "a re-plan changes nothing");
        let entries = &r.rec().unwrap().managed;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target, mcp_target(&file));
        assert_eq!(entries[0].missing_parents, Some(0));
        assert_eq!(entries[0].state, EntryState::Done);
    }

    #[test]
    fn a_missing_file_is_created_with_the_entry() {
        let mut r = rig();
        let file = r.file();
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert_eq!(
            change.missing_parents,
            Some(1),
            "`mcpServers` is created with the entry"
        );
        assert_eq!(
            change.summary,
            format!(
                "Let Claude Code use RAGFlow (adds ragflow to Claude Code's server list in {})",
                file.display()
            )
        );
        let after = change.after.clone().unwrap();
        assert_eq!(
            std::str::from_utf8(&after).unwrap(),
            format!(
                "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"type\": \"stdio\",\n      \"command\": {},\n      \"args\": [],\n      \"env\": {{\n        \"RAGFLOW_CONFIG_PATH\": {}\n      }}\n    }}\n  }}\n}}\n",
                quoted(&r.binary),
                quoted(&r.settings)
            ),
            "a strict JSON file, laid out as the editor appends"
        );
        assert_eq!(
            dialect(std::str::from_utf8(&after).unwrap()),
            Ok(Dialect::Json)
        );
        assert!(!file.exists(), "the plan wrote nothing");
        r.apply(changes);
        assert_eq!(read(&file), after);
        r.assert_no_drift();
    }

    #[test]
    fn every_other_server_and_key_of_the_file_stays_byte_identical() {
        let r = rig();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        let changes = r.plan(None);
        let after = std::str::from_utf8(changes[0].after.as_deref().unwrap()).unwrap();
        // `other` only gains the comma that separates it from the new entry;
        // the entry is one span after it; all the rest is the original text.
        let (head, tail) = CLAUDE_JSON.split_once(AFTER_OTHER).unwrap();
        let head = head.trim_end();
        let Some(rest) = after.strip_prefix(head) else {
            panic!("{after}");
        };
        let Some(rest) = rest.strip_prefix(",\n") else {
            panic!("{after}");
        };
        let Some(inserted) = rest.strip_suffix(tail) else {
            panic!("{after}");
        };
        assert!(inserted.contains("\"ragflow\""), "{inserted}");
        assert!(
            inserted.contains(&format!("\"command\": {}", quoted(&r.binary))),
            "{inserted}"
        );
        assert!(
            inserted.contains(&format!("\"RAGFLOW_CONFIG_PATH\": {}", quoted(&r.settings))),
            "{inserted}"
        );
        assert!(!head.contains("ragflow") && !tail.contains("ragflow"));
    }

    #[test]
    fn a_key_of_the_user_inside_the_entry_stays_through_the_plan_and_the_removal() {
        let mut r = rig();
        let file = r.file();
        // The user made the `ragflow` entry by hand, with a key of their own
        // and another program.
        r.home.write(
            &[".claude.json"],
            "{\n  \"mcpServers\": {\n    \"ragflow\": {\n      \"note\": \"mine\",\n      \"type\": \"stdio\",\n      \"command\": \"/old/program\",\n      \"args\": [\"--old\"]\n    }\n  }\n}\n",
        );
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].missing_parents, Some(0));
        let after = std::str::from_utf8(changes[0].after.as_deref().unwrap()).unwrap();
        let mut want = entry(&r.binary, &r.settings);
        want["note"] = json!("mine");
        assert_eq!(json_of(after.as_bytes())["mcpServers"]["ragflow"], want);
        assert!(after.contains("\"note\": \"mine\",\n"), "{after}");
        assert!(!after.contains("/old/program"));
        assert!(!after.contains("--old"));
        r.apply(changes);
        // The key of the user is no drift and no change.
        r.assert_no_drift();
        assert!(r.plan(r.rec()).is_empty());
        r.remove_all();
        let left = read_text(&file);
        assert!(left.contains("\"note\": \"mine\""), "{left}");
        assert!(!left.contains("RAGFLOW_CONFIG_PATH"));
        assert_eq!(
            json_of(left.as_bytes())["mcpServers"]["ragflow"],
            json!({ "note": "mine" })
        );
        assert!(r.rec().is_none_or(|rec| rec.managed.is_empty()));
    }

    #[test]
    fn a_variable_of_the_user_in_env_stays_beside_the_owned_one() {
        let mut r = rig();
        let file = r.file();
        r.home.write(
            &[".claude.json"],
            "{\n  \"mcpServers\": {\n    \"ragflow\": {\n      \"type\": \"stdio\",\n      \"command\": \"/old/server\",\n      \"env\": {\"TOKEN\": \"user-token\"}\n    }\n  }\n}\n",
        );
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        let after = std::str::from_utf8(changes[0].after.as_deref().unwrap()).unwrap();
        assert!(
            after.contains("\"TOKEN\": \"user-token\""),
            "as it was written"
        );
        assert_eq!(
            json_of(after.as_bytes())["mcpServers"]["ragflow"]["env"],
            json!({ "TOKEN": "user-token", "RAGFLOW_CONFIG_PATH": text(&r.settings) })
        );
        r.apply(changes);
        // Only `RAGFLOW_CONFIG_PATH` of `env` is hashed: `TOKEN` is no drift.
        r.assert_no_drift();
        assert!(r.plan(r.rec()).is_empty());
        r.remove_all();
        let left = read_text(&file);
        assert_eq!(
            json_of(left.as_bytes())["mcpServers"]["ragflow"],
            json!({ "env": { "TOKEN": "user-token" } })
        );
        assert!(left.contains("\"TOKEN\": \"user-token\""), "{left}");
        assert!(!left.contains("RAGFLOW_CONFIG_PATH"));
        assert!(!left.contains("/old/server"));
        assert!(r.rec().is_none_or(|rec| rec.managed.is_empty()));
    }

    #[test]
    fn a_stale_owned_key_is_removed() {
        let r = rig();
        let file = r.file();
        // An entry of an older install: the server used to take the argument
        // `stdio`, and an installer left one of its variables in `env`.
        r.home.write(
            &[".claude.json"],
            "{\n  \"mcpServers\": {\n    \"ragflow\": { \"type\": \"stdio\", \"command\": \"/old/server\", \"args\": [\"stdio\"], \"env\": {\"OLD_VARIABLE\": \"1\"} }\n  }\n}\n",
        );
        // Without the record the old variable cannot be told from one of the
        // user: it stays, and the owned keys are the planned ones.
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        let after = json_of(changes[0].after.as_deref().unwrap());
        assert_eq!(after["mcpServers"]["ragflow"]["args"], json!([]));
        assert_eq!(
            after["mcpServers"]["ragflow"]["command"],
            json!(text(&r.binary))
        );
        assert_eq!(after["mcpServers"]["ragflow"]["env"]["OLD_VARIABLE"], "1");
        // The record of that install names the key it wrote: the plan takes
        // the variable out, and only then.
        let mut rec = AgentRecord::default();
        rec.managed.push(recorded(Target::JsonEntry {
            file: file.clone(),
            pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
            managed_keys: Some(key_path(&["type", "command", "args", "env.OLD_VARIABLE"]).unwrap()),
        }));
        let changes = r.plan(Some(&rec));
        assert_eq!(changes.len(), 1);
        let after = std::str::from_utf8(changes[0].after.as_deref().unwrap()).unwrap();
        assert_eq!(
            json_of(after.as_bytes())["mcpServers"]["ragflow"],
            entry(&r.binary, &r.settings)
        );
        assert!(!after.contains("OLD_VARIABLE"), "{after}");
        assert!(!after.contains("/old/server"));
        assert!(!after.contains("\"stdio\"],"));
        // While the entry is there, the count of created parents is the one
        // the record kept.
        assert_eq!(changes[0].missing_parents, Some(0));
    }

    #[test]
    fn an_identical_entry_changes_no_byte_and_is_still_recorded() {
        let mut r = rig();
        let file = r.file();
        // As `claude mcp add -s user ragflow -e RAGFLOW_CONFIG_PATH=… -- …`
        // left it (research.md §9), among the keys of Claude Code itself.
        let added = format!(
            "{{\n  \"numStartups\": 7,\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"type\": \"stdio\",\n      \"command\": {},\n      \"args\": [],\n      \"env\": {{\n        \"RAGFLOW_CONFIG_PATH\": {}\n      }}\n    }}\n  }}\n}}\n",
            quoted(&r.binary),
            quoted(&r.settings)
        );
        r.home.write(&[".claude.json"], &added);
        let changes = r.plan(None);
        assert_eq!(
            changes.len(),
            1,
            "the entry is recorded, so there is one change"
        );
        let change = &changes[0];
        assert_eq!(change.action, Action::Update);
        // Not one byte differs, so the diff has nothing to show even where it
        // is not hidden.
        assert_eq!(change.before, change.after);
        assert!(change.hide_diff);
        assert_eq!(change.diff(), HIDDEN_DIFF);
        assert_eq!(change.missing_parents, Some(0));
        assert_eq!(
            change.summary,
            format!(
                "Keep ragflow in Claude Code's server list as it is and track it ({})",
                file.display()
            )
        );
        // The apply does not replace the file: its time stays as it was.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        r.apply(changes);
        assert_eq!(read_text(&file), added);
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), old);
        let entries = &r.rec().unwrap().managed;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target, mcp_target(&file));
        assert_eq!(entries[0].state, EntryState::Done);
        r.assert_no_drift();
        assert!(
            r.plan(r.rec()).is_empty(),
            "now that it is recorded, a re-plan has nothing to do"
        );
        // The removal leaves the file as Claude Code had it without the server.
        r.remove_all();
        assert_eq!(
            json_of(&read(&file)),
            json!({ "numStartups": 7, "mcpServers": {} })
        );
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_json_problem_and_nothing_is_planned() {
        let r = rig();
        let file = r.file();
        let broken = "{\"apiKeyHelper\": \"sk-secret-123\",, \"mcpServers\": [";
        r.home.write(&[".claude.json"], broken);
        let problem = r
            .agent
            .plan(&r.home.env, &r.binary, &r.settings, None)
            .unwrap_err();
        assert!(matches!(&problem, AgentProblem::Json { file: at, .. } if at == &file));
        let message = problem.to_string();
        assert!(
            message.starts_with(&format!("{}: not valid JSON (", file.display())),
            "{message}"
        );
        assert!(!message.contains("sk-secret"), "{message}");
        assert_eq!(read_text(&file), broken);
    }

    #[test]
    fn a_file_that_is_not_text_is_unreadable() {
        let r = rig();
        let file = r.file();
        std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        let problem = r
            .agent
            .plan(&r.home.env, &r.binary, &r.settings, None)
            .unwrap_err();
        assert_eq!(
            problem,
            AgentProblem::Unreadable {
                file: file.clone(),
                kind: io::ErrorKind::InvalidData,
            }
        );
        assert_eq!(
            problem.to_string(),
            format!("{} is not UTF-8 text", file.display())
        );
        assert_eq!(read(&file), [0xff, 0xfe, 0x00]);
    }

    #[test]
    fn a_round_trip_restores_the_original_bytes_of_a_file_that_had_the_parent_object() {
        let mut r = rig();
        let file = r.file();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        r.install();
        assert!(read_text(&file).contains("\"ragflow\""));
        r.assert_no_drift();
        let changes = r.agent.plan_remove(&r.home.env, r.rec().unwrap());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Remove);
        assert_eq!(changes[0].target, mcp_target(&file));
        assert_eq!(changes[0].scope, SCOPE);
        assert_eq!(changes[0].diff(), HIDDEN_DIFF);
        assert_eq!(
            changes[0].summary,
            format!(
                "Remove ragflow from Claude Code (changes {})",
                file.display()
            )
        );
        // The plan only read.
        assert!(read_text(&file).contains("\"ragflow\""));
        r.apply(changes);
        assert_eq!(read(&file), CLAUDE_JSON.as_bytes());
        assert!(r.rec().is_none_or(|rec| rec.managed.is_empty()));
        // A second removal has nothing left to take out.
        let rec = r.rec().cloned().unwrap_or_default();
        assert!(r.agent.plan_remove(&r.home.env, &rec).is_empty());
    }

    #[test]
    fn a_round_trip_of_a_one_line_file_restores_its_value() {
        let mut r = rig();
        let file = r.file();
        let original = "{\"mcpServers\": {\"other\": {\"command\": \"x\"}}, \"numStartups\": 3}\n";
        r.home.write(&[".claude.json"], original);
        r.install();
        assert!(read_text(&file).contains("\"ragflow\""));
        r.remove_all();
        // `edit::json` lays a one-line object out on several lines when it
        // appends to it, so the value is what comes back, every other entry
        // as it was.
        assert_eq!(json_of(&read(&file)), json_of(original.as_bytes()));
        assert!(!read_text(&file).contains("ragflow"));
    }

    #[test]
    fn removal_prunes_only_the_parents_the_installer_created() {
        let mut r = rig();
        let file = r.file();
        // No `mcpServers` before: the installer creates it, and the removal
        // takes it out again.
        r.home
            .write(&[".claude.json"], "{\n  \"numStartups\": 1\n}\n");
        let changes = r.plan(None);
        assert_eq!(changes[0].missing_parents, Some(1));
        r.apply(changes);
        assert_eq!(r.rec().unwrap().managed[0].missing_parents, Some(1));
        r.remove_all();
        // `edit::json` lays the object out as it appends to it, so the value
        // is what is restored here.
        assert_eq!(json_of(&read(&file)), json!({ "numStartups": 1 }));
        assert!(r.rec().is_none_or(|rec| rec.managed.is_empty()));
        // A file that did not exist is left as an empty object.
        std::fs::remove_file(&file).unwrap();
        r.record = InstallRecord::new();
        r.install();
        r.remove_all();
        assert_eq!(json_of(&read(&file)), json!({}));
    }

    #[test]
    fn removal_skips_a_file_that_no_longer_parses() {
        let mut r = rig();
        let file = r.file();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        r.install();
        let installed = read(&file);
        std::fs::write(&file, "{ broken").unwrap();
        let rec = r.rec().cloned().unwrap();
        assert!(r.agent.plan_remove(&r.home.env, &rec).is_empty());
        assert_eq!(read_text(&file), "{ broken");
        // The entry stays in the record, and drift reports the file as
        // unreadable.
        assert_eq!(r.rec().unwrap().managed.len(), 1);
        assert!(matches!(
            detect_drift(&r.record, &Probe::default()).as_slice(),
            [DriftReport {
                drift: Drift::Unreadable { .. },
                ..
            }]
        ));
        // Repaired, the file is removed from as planned.
        std::fs::write(&file, &installed).unwrap();
        let changes = r.agent.plan_remove(&r.home.env, &rec);
        r.apply(changes);
        assert_eq!(read(&file), CLAUDE_JSON.as_bytes());
    }

    #[test]
    fn removal_plans_nothing_for_a_file_that_is_gone() {
        let mut r = rig();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        r.install();
        std::fs::remove_file(r.file()).unwrap();
        let rec = r.rec().cloned().unwrap();
        assert!(r.agent.plan_remove(&r.home.env, &rec).is_empty());
    }

    #[test]
    fn removal_works_from_the_entries_of_the_record_only() {
        let mut r = rig();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        r.install();
        let installed = read(&r.file());
        // An empty record plans nothing: the entry stays as it is.
        let changes = r.agent.plan_remove(&r.home.env, &AgentRecord::default());
        assert!(changes.is_empty());
        // An entry of another kind is not this agent's to take out.
        let mut rec = AgentRecord::default();
        rec.managed.push(recorded(Target::File { file: r.file() }));
        assert!(r.agent.plan_remove(&r.home.env, &rec).is_empty());
        assert_eq!(read(&r.file()), installed);
    }

    #[test]
    fn the_target_names_the_pointer_and_the_four_managed_keys() {
        let r = rig();
        let file = r.file();
        r.home.write(&[".claude.json"], CLAUDE_JSON);
        let changes = r.plan(None);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].scope, Scope::Agent(AgentId::ClaudeCode));
        assert_eq!(
            changes[0].target,
            Target::JsonEntry {
                file: file.clone(),
                pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
                managed_keys: Some(
                    key_path(&["type", "command", "args", "env.RAGFLOW_CONFIG_PATH"]).unwrap()
                ),
            }
        );
        assert_eq!(target_file(&changes[0].target), Some(file.as_path()));
    }
}
