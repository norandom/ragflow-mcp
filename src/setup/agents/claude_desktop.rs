//! Claude Desktop, ported from mmhmem (`src/setup/agents/claude_desktop.rs` of
//! that project, Apache-2.0; task 4.3; its tests follow the code in this
//! file). Spec: `.kiro/specs/agent-setup`, design.md §7 "The agents";
//! Requirement 4 (criteria 4.1, 4.2, 4.6 and 6.6).
//!
//! Claude Desktop has no command line, so the installer edits its files:
//!
//! - **MCP (required):** the leaf keys `command` (the installed binary, given
//!   by the caller) and `env.RAGFLOW_CONFIG_PATH` (the settings file, given by
//!   the caller) of `mcpServers.ragflow` in `claude_desktop_config.json`. The
//!   server takes no argument, so the entry has no `args`; an old one is
//!   removed. Each key is edited at its own path through
//!   [`crate::setup::edit::json`], so other servers, comments, whitespace and
//!   keys the user added inside the entry are kept byte-identical; a missing
//!   file starts from plain JSON (`{}\n`).
//! - **Pending step:** [`PENDING_STEPS`] (Desktop must be restarted); the
//!   caller adds it to the agent's record.
//!
//! **Profiles.** Windows has `%APPDATA%\Claude` and every MSIX
//! `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude`; macOS has
//! `~/Library/Application Support/Claude`, Linux `~/.config/Claude`. With
//! several profiles [`Agent::plan`] gives [`AgentProblem::SeveralProfiles`]
//! until the user picks one ([`ClaudeDesktop::with_profile`]); a profile
//! already in the install record is kept for updates.
//!
//! Removal takes out only the owned keys (`command`, `args` and
//! `env.RAGFLOW_CONFIG_PATH`) and then the entry and the parent objects this
//! install created, so a config that had other servers returns to its earlier
//! bytes and one the installer created is left as `{}`. If the user added keys
//! inside `mcpServers.ragflow`, they stay byte-identical in the object; without
//! the owned keys the entry counts as removed and leaves the record. A file
//! that no longer parses (or is gone) gives no change for that entry: the
//! flow reports it from the drift.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::{
    Agent, AgentId, AgentProblem, AgentRecord, CheckCommand, Detection, Env, FileChain,
    PendingUserStep,
};
use crate::setup::dirs::UserDirs;
use crate::setup::edit::json::{self as edit, JsonEditError};
use crate::setup::plan::{Action, Change};
use crate::setup::record::{KeySegment, ManagedEntry, Os, Scope, Target, key_path};

/// The config file name inside a profile folder.
pub const CONFIG_FILE: &str = "claude_desktop_config.json";

/// The steps only the user can do after an install.
pub const PENDING_STEPS: [PendingUserStep; 1] = [PendingUserStep::RestartClaudeDesktop];

/// Whose changes these are.
const SCOPE: Scope = Scope::Agent(AgentId::ClaudeDesktop);

/// The object keys of the entry, from the root of the file.
const ENTRY: [&str; 2] = ["mcpServers", "ragflow"];

/// The keys the installer owns, as the record names them: a key with a dot is
/// one key inside an object of the entry.
const OWNED: [&str; 3] = ["command", "args", "env.RAGFLOW_CONFIG_PATH"];

/// The path of `command`, the first key the installer writes.
const COMMAND: [&str; 3] = ["mcpServers", "ragflow", "command"];

/// The path of `args`, which the installer only takes out.
const ARGS: [&str; 3] = ["mcpServers", "ragflow", "args"];

/// The path of the variable that names the settings file.
const SETTINGS: [&str; 4] = ["mcpServers", "ragflow", "env", "RAGFLOW_CONFIG_PATH"];

/// The objects above its own keys that an entry has: `mcpServers` and the
/// entry itself. A recorded count of at least this says both were created.
const ENTRY_PARENTS: usize = COMMAND.len() - 1;

/// What a missing file starts from.
const EMPTY: &str = "{}\n";

/// The Claude Desktop profile folders that exist, in a fixed order: on
/// Windows the packages of the Store (sorted), then `%APPDATA%\Claude`;
/// elsewhere `~/Library/Application Support/Claude` and `~/.config/Claude`,
/// whichever of the two is there. Nothing is read: a profile is a folder
/// that exists.
pub fn profiles(dirs: &UserDirs) -> Vec<PathBuf> {
    if dirs.os == Os::Windows {
        let mut all = msix_profiles(dirs.local_app_data.as_deref());
        all.extend(dirs.appdata.iter().map(|a| a.join("Claude")));
        return all.into_iter().filter(|d| d.is_dir()).collect();
    }
    let mut found = Vec::new();
    let mac = dirs
        .home
        .join("Library")
        .join("Application Support")
        .join("Claude");
    if mac.is_dir() {
        found.push(mac);
    }
    let linux = dirs.home.join(".config").join("Claude");
    if linux.is_dir() {
        found.push(linux);
    }
    found
}

/// `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude` for every
/// package of the Store, sorted by name. Only the names are read here;
/// whether the profile folder exists is for the caller.
fn msix_profiles(local: Option<&Path>) -> Vec<PathBuf> {
    let Some(entries) = local.and_then(|l| std::fs::read_dir(l.join("Packages")).ok()) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
        .map(|e| e.path().join("LocalCache").join("Roaming").join("Claude"))
        .collect();
    dirs.sort();
    dirs
}

/// Claude Desktop (design.md §7).
#[derive(Debug, Clone, Default)]
pub struct ClaudeDesktop {
    /// The profile folder the user picked, if any.
    profile: Option<PathBuf>,
}

impl ClaudeDesktop {
    /// The agent with no profile chosen: the profile in the install record
    /// is used, else the only one found.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same, with the profile folder the user picked. A folder that is
    /// not one of the profiles that were found is not used: the agent then
    /// plans as if nothing was chosen.
    pub fn with_profile(mut self, config_dir: impl Into<PathBuf>) -> Self {
        self.profile = Some(config_dir.into());
        self
    }

    /// The profile folder to write to: the chosen one when it is a profile
    /// that was found, else the one in the record, else the only one found.
    fn resolve(&self, env: &Env, rec: Option<&AgentRecord>) -> Result<PathBuf, AgentProblem> {
        let found = profiles(&env.dirs);
        let chosen = self.profile.as_ref().filter(|c| found.contains(c));
        if let Some(dir) = chosen.cloned().or_else(|| rec.and_then(recorded_profile)) {
            return Ok(dir);
        }
        match found.as_slice() {
            [only] => Ok(only.clone()),
            _ => Err(AgentProblem::SeveralProfiles { profiles: found }),
        }
    }
}

impl Agent for ClaudeDesktop {
    fn id(&self) -> AgentId {
        AgentId::ClaudeDesktop
    }

    /// Found when a profile folder exists. There is no command line, so
    /// there is no version, and not found names the folder only.
    fn detect(&self, env: &Env) -> Detection {
        let found = profiles(&env.dirs);
        if found.is_empty() {
            return Detection::NotFound {
                reason: "no Claude Desktop folder was found".to_owned(),
            };
        }
        Detection::Found {
            version: None,
            paths: found,
        }
    }

    fn plan(
        &self,
        env: &Env,
        binary: &Path,
        settings: &Path,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        let profile = self.resolve(env, rec)?;
        let mut chain = FileChain::new();
        entry_change(&mut chain, &profile, binary, settings, rec)?;
        Ok(chain.into_changes())
    }

    /// Desktop has no command of its own: the check starts the server from
    /// the entry it reads back, and the restart is the step left to the
    /// user.
    fn check_command(&self) -> Option<CheckCommand> {
        None
    }

    fn plan_remove(&self, _env: &Env, rec: &AgentRecord) -> Vec<Change> {
        let mut chain = FileChain::new();
        for entry in &rec.managed {
            // An entry whose file cannot be read or parsed is left alone.
            let _ = remove_entry(&mut chain, entry);
        }
        chain.into_changes()
    }

    /// Desktop must be restarted after an install ([`PENDING_STEPS`]).
    fn pending_steps(&self) -> Vec<PendingUserStep> {
        PENDING_STEPS.to_vec()
    }
}

/// The change that puts the entry into the config file of `profile`: the
/// owned keys, each at its own path. `None` when the file already holds the
/// planned entry and the record knows it.
fn entry_change(
    chain: &mut FileChain,
    profile: &Path,
    binary: &Path,
    settings: &Path,
    rec: Option<&AgentRecord>,
) -> Result<Option<Change>, AgentProblem> {
    let file = config_file(profile);
    let target = entry_target(&file);
    let recorded = rec.and_then(|r| find(r, &target));
    let before = chain.bytes(&file)?;
    let text = chain.text(&file)?;
    let input = text.as_deref().unwrap_or(EMPTY);
    let bad = |error| AgentProblem::Json {
        file: file.clone(),
        error,
    };
    let command = json!(binary.to_string_lossy());
    let config_path = json!(settings.to_string_lossy());
    let args = edit::get(input, &ARGS).map_err(bad)?;
    let same = edit::get(input, &COMMAND).map_err(bad)?.as_ref() == Some(&command)
        && edit::get(input, &SETTINGS).map_err(bad)?.as_ref() == Some(&config_path)
        && args.is_none();
    if same && recorded.is_some() {
        return Ok(None);
    }
    let existed = edit::get(input, &ENTRY).map_err(bad)?.is_some();
    // The parents the first `set` creates: `mcpServers` and the entry.
    let parents = edit::missing_parents(input, &COMMAND).map_err(bad)?;
    let mut after = edit::set(input, &COMMAND, &command).map_err(bad)?;
    after = edit::set(&after, &SETTINGS, &config_path).map_err(bad)?;
    if args.is_some() {
        after = edit::remove(&after, &ARGS).map_err(bad)?;
    }
    // A recorded entry keeps the count of its first install: the parents
    // exist by now. An entry that is identical but was never recorded is
    // written unchanged, so that the record is rebuilt (criterion 6.6).
    let missing = recorded
        .and_then(|e| e.missing_parents)
        .unwrap_or_else(|| u32::try_from(parents).unwrap_or(u32::MAX));
    Ok(Some(push(
        chain,
        Change {
            scope: SCOPE,
            target,
            file: file.clone(),
            action: if existed { Action::Update } else { Action::Add },
            before,
            after: Some(after.into_bytes()),
            // The difference of the entry shows the entry alone
            // (`Change::diff`): the other servers of the file and their
            // secrets never reach the screen (criterion 10.2). The file keeps
            // its own permissions.
            owner_only: false,
            hide_diff: false,
            missing_parents: Some(missing),
            summary: add_summary(&file),
        },
    )))
}

/// Takes the owned keys out of `text`, then the entry when nothing of the
/// user is left in it, then `mcpServers` when the installer created it
/// (`missing`: the parents recorded at the install). An `env` that is left
/// without a property goes with its variable. A key that is already gone
/// changes nothing.
fn take_out(text: &str, missing: Option<u32>) -> Result<String, JsonEditError> {
    let created = usize::try_from(missing.unwrap_or(0)).unwrap_or(usize::MAX);
    let entry = 1 + usize::from(created >= ENTRY_PARENTS);
    let text = edit::remove_and_prune(text, &SETTINGS, 1)?;
    let text = edit::remove_and_prune(&text, &ARGS, entry)?;
    edit::remove_and_prune(&text, &COMMAND, entry)
}

/// The change that takes one recorded entry out (`None`: nothing to do).
fn remove_entry(
    chain: &mut FileChain,
    entry: &ManagedEntry,
) -> Result<Option<Change>, AgentProblem> {
    let Target::JsonEntry { file, pointer, .. } = &entry.target else {
        return Ok(None);
    };
    if !is_entry(pointer) {
        return Ok(None);
    }
    let before = chain.bytes(file)?;
    let Some(text) = chain.text(file)? else {
        return Ok(None);
    };
    let after = take_out(&text, entry.missing_parents).map_err(|error| AgentProblem::Json {
        file: file.clone(),
        error,
    })?;
    Ok(Some(push(
        chain,
        Change {
            scope: SCOPE,
            target: entry.target.clone(),
            file: file.clone(),
            action: Action::Remove,
            before,
            after: Some(after.into_bytes()),
            // The difference of the entry shows the entry alone
            // (`Change::diff`): criterion 10.2. The file keeps its own
            // permissions.
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: remove_summary(file),
        },
    )))
}

/// `profile/claude_desktop_config.json`.
fn config_file(profile: &Path) -> PathBuf {
    profile.join(CONFIG_FILE)
}

/// The record's target of the entry in `file`: its object keys from the root
/// and the keys the installer owns in it.
fn entry_target(file: &Path) -> Target {
    Target::JsonEntry {
        file: file.to_path_buf(),
        pointer: keys(&ENTRY),
        managed_keys: Some(keys(&OWNED)),
    }
}

/// The key path of the static `segments`. They are the literals of this
/// file, which [`KeySegment`] accepts, so the empty path of a refused
/// segment is never built; a test pins the target.
fn keys(segments: &[&str]) -> Vec<KeySegment> {
    key_path(segments).unwrap_or_default()
}

fn find<'a>(rec: &'a AgentRecord, target: &Target) -> Option<&'a ManagedEntry> {
    rec.managed.iter().find(|e| &e.target == target)
}

fn is_entry(pointer: &[KeySegment]) -> bool {
    pointer.iter().map(KeySegment::as_str).eq(ENTRY)
}

/// The profile folder of the recorded entry.
fn recorded_profile(rec: &AgentRecord) -> Option<PathBuf> {
    rec.managed.iter().find_map(|e| match &e.target {
        Target::JsonEntry { file, pointer, .. } if is_entry(pointer) => {
            file.parent().map(Path::to_path_buf)
        }
        _ => None,
    })
}

fn push(chain: &mut FileChain, change: Change) -> Change {
    chain.push(change.clone());
    change
}

/// "Let Claude Desktop use ragflow (adds ragflow to Claude Desktop's server
/// list in <file>)".
fn add_summary(file: &Path) -> String {
    let label = AgentId::ClaudeDesktop.label();
    format!(
        "Let {label} use ragflow (adds ragflow to {label}'s server list in {})",
        file.display()
    )
}

/// "Remove ragflow from Claude Desktop (changes <file>)".
fn remove_summary(file: &Path) -> String {
    format!(
        "Remove ragflow from {} (changes {})",
        AgentId::ClaudeDesktop.label(),
        file.display()
    )
}

/// Tests of the Claude Desktop agent (task 4.3): the profiles of each system,
/// the plan, a re-plan, the apply with its drift check, the removal and files
/// that do not parse. Temporary homes only; the settings file is a path here
/// and is never created or read.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;
    use crate::setup::agents::doubles::TestHome;
    use crate::setup::plan::{NO_DIFF, Outcome, Plan};
    use crate::setup::plan_apply;
    use crate::setup::record::{
        Drift, InstallRecord, Probe, RecordStore, UtcTimestamp, detect_drift,
    };

    /// A config of the user: CRLF line endings, tabs, a key and a server.
    const OTHER_SERVERS: &str = "{\r\n\t\"theme\" : \"dark\",\r\n\t\"mcpServers\": {\r\n\t\t\"files\":{\"command\":\"npx\",\"args\":[\"-y\", \"fs\"]}\r\n\t}\r\n}";

    /// The same as JSONC, with comments and a trailing comma to keep.
    const COMMENTED: &str = "{\r\n\t// my theme\r\n\t\"theme\" : \"dark\",\r\n\t/* the servers Desktop starts */\r\n\t\"mcpServers\": {\r\n\t\t\"files\":{\"command\":\"npx\",\"args\":[\"-y\", \"fs\"]}, // keep me\r\n\t},\r\n}\r\n";

    const ID: AgentId = AgentId::ClaudeDesktop;

    /// The installed binary, as the trait passes it.
    fn binary(home: &TestHome) -> PathBuf {
        home.bin().join("ragflow-claude-mcp")
    }

    /// The settings file, as the trait passes it (a path only).
    fn settings(home: &TestHome) -> PathBuf {
        home.home().join("state").join("config.json")
    }

    /// Plans the entry as the flow does.
    fn plan(
        home: &TestHome,
        desktop: &ClaudeDesktop,
        rec: Option<&AgentRecord>,
    ) -> Result<Vec<Change>, AgentProblem> {
        desktop.plan(&home.env, &binary(home), &settings(home), rec)
    }

    /// `%APPDATA%\Claude`, created.
    fn appdata_profile(home: &TestHome) -> PathBuf {
        let dir = home.env.dirs.appdata.clone().unwrap().join("Claude");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The profile folder of a package of the Store, created.
    fn msix_profile(home: &TestHome) -> PathBuf {
        let local = home.env.dirs.local_app_data.clone().unwrap();
        let dir = local
            .join("Packages")
            .join("Claude_pzs8sxrjxfjjc")
            .join("LocalCache")
            .join("Roaming")
            .join("Claude");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn store(home: &TestHome) -> RecordStore {
        RecordStore::new(home.dir.path().join("state"))
    }

    fn run() -> UtcTimestamp {
        UtcTimestamp::try_from("2026-11-04T09:30:00Z".to_owned()).unwrap()
    }

    /// Applies `changes` as the flow does; the agent must come out applied.
    fn apply(home: &TestHome, changes: Vec<Change>, record: &mut InstallRecord) {
        let report = plan_apply::apply(
            &Plan {
                run: run(),
                changes,
            },
            &store(home),
            record,
        );
        assert_eq!(
            report.agent(SCOPE).map(|a| &a.outcome),
            Some(&Outcome::Applied)
        );
    }

    /// Nothing is `applying`, and every entry of the record matches its file.
    fn drift_is_clean(record: &InstallRecord) {
        assert!(record.applying().is_empty());
        for report in detect_drift(record, &Probe::default()) {
            assert_eq!(report.drift, Drift::Unchanged, "{:?}", report.target);
        }
    }

    /// Installs the entry with no record and returns the record.
    fn install(home: &TestHome, desktop: &ClaudeDesktop) -> InstallRecord {
        let changes = plan(home, desktop, None).unwrap();
        let mut record = InstallRecord::new();
        apply(home, changes, &mut record);
        record
    }

    /// The agent's part of the record (empty when it has none).
    fn agent_record(record: &InstallRecord) -> AgentRecord {
        record.agents.get(&ID).cloned().unwrap_or_default()
    }

    fn config_of(profile: &Path) -> PathBuf {
        profile.join(CONFIG_FILE)
    }

    fn read(file: &Path) -> String {
        std::fs::read_to_string(file).unwrap()
    }

    fn read_json(file: &Path) -> Value {
        serde_json::from_str(&read(file)).unwrap()
    }

    /// `path` as JSON writes it between the quotes (backslashes doubled).
    fn escaped(path: &Path) -> String {
        serde_json::to_string(&path.to_string_lossy())
            .unwrap()
            .trim_matches('"')
            .to_owned()
    }

    /// The entry the installer writes, as a value.
    fn entry(home: &TestHome) -> Value {
        json!({
            "command": binary(home).to_string_lossy(),
            "env": { "RAGFLOW_CONFIG_PATH": settings(home).to_string_lossy() }
        })
    }

    /// The file the installer creates where none was: the empty object it
    /// starts from, holding the entry; LF and two spaces.
    fn created(home: &TestHome) -> String {
        format!(
            "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"command\": \"{}\",\n      \"env\": {{\n        \"RAGFLOW_CONFIG_PATH\": \"{}\"\n      }}\n    }}\n  }}\n}}\n",
            escaped(&binary(home)),
            escaped(&settings(home))
        )
    }

    /// Plans the removal of the agent's recorded entry.
    fn removal(home: &TestHome, record: &InstallRecord) -> Vec<Change> {
        ClaudeDesktop::new().plan_remove(&home.env, &agent_record(record))
    }

    #[test]
    fn nothing_found_is_not_found_with_a_plain_reason() {
        let home = TestHome::new(Os::Windows);
        let desktop = ClaudeDesktop::new();
        let Detection::NotFound { reason } = desktop.detect(&home.env) else {
            panic!("expected NotFound");
        };
        assert_eq!(reason, "no Claude Desktop folder was found");
        assert!(profiles(&home.env.dirs).is_empty());
        // Without a profile there is nothing to plan.
        assert!(plan(&home, &desktop, None).is_err());
    }

    #[test]
    fn appdata_profile_is_found_installed_and_replanned_to_nothing() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let desktop = ClaudeDesktop::new();
        assert_eq!(desktop.id(), ID);
        assert_eq!(
            desktop.detect(&home.env),
            Detection::Found {
                version: None,
                paths: vec![profile.clone()]
            }
        );
        assert_eq!(profiles(&home.env.dirs), vec![profile.clone()]);

        let changes = plan(&home, &desktop, None).unwrap();
        assert_eq!(changes.len(), 1);
        let file = config_of(&profile);
        assert_eq!(changes[0].file, file);
        assert_eq!(changes[0].target, entry_target(&file));
        assert_eq!(changes[0].scope, SCOPE);
        assert_eq!(
            changes[0].summary,
            format!(
                "Let Claude Desktop use ragflow (adds ragflow to Claude Desktop's server list in {})",
                file.display()
            )
        );
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        assert_eq!(read(&file), created(&home));
        assert_eq!(read_json(&file)["mcpServers"]["ragflow"], entry(&home));
        assert_eq!(agent_record(&record).managed.len(), 1);
        drift_is_clean(&record);
        // A second install changes nothing.
        assert!(
            plan(&home, &desktop, record.agents.get(&ID))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn profile_of_the_store_is_found_and_used() {
        let home = TestHome::new(Os::Windows);
        let profile = msix_profile(&home);
        // Another package, and one of Claude without its profile folder.
        let packages = home
            .env
            .dirs
            .local_app_data
            .clone()
            .unwrap()
            .join("Packages");
        std::fs::create_dir_all(
            packages
                .join("Other_pzs8sxrjxfjjc")
                .join("LocalCache")
                .join("Roaming")
                .join("Claude"),
        )
        .unwrap();
        std::fs::create_dir_all(packages.join("Claude_without_profile")).unwrap();
        assert_eq!(
            profiles(&home.env.dirs),
            vec![profile.clone()],
            "the profile folder is what counts"
        );
        let record = install(&home, &ClaudeDesktop::new());
        assert_eq!(
            read_json(&config_of(&profile))["mcpServers"]["ragflow"],
            entry(&home)
        );
        drift_is_clean(&record);
    }

    #[test]
    fn several_profiles_stop_only_until_one_is_chosen() {
        let home = TestHome::new(Os::Windows);
        let appdata = appdata_profile(&home);
        let msix = msix_profile(&home);
        let desktop = ClaudeDesktop::new();
        let Detection::Found { paths, .. } = desktop.detect(&home.env) else {
            panic!("expected Found");
        };
        assert_eq!(paths, vec![msix.clone(), appdata.clone()]);
        let problem = plan(&home, &desktop, None).unwrap_err();
        assert_eq!(
            problem,
            AgentProblem::SeveralProfiles {
                profiles: paths.clone()
            }
        );
        assert!(problem.to_string().contains(&appdata.display().to_string()));
        // Nothing was written.
        assert!(!config_of(&appdata).exists() && !config_of(&msix).exists());

        // The chosen profile is the one written to; the other stays as it is.
        let mut record = install(&home, &ClaudeDesktop::new().with_profile(&appdata));
        assert!(config_of(&appdata).is_file() && !config_of(&msix).exists());
        // An update without a choice keeps the recorded profile.
        let rec = agent_record(&record);
        assert!(plan(&home, &desktop, Some(&rec)).unwrap().is_empty());
        let moved = home.home().join("new").join("ragflow-claude-mcp");
        let changes = desktop
            .plan(&home.env, &moved, &settings(&home), Some(&rec))
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].file, config_of(&appdata));
        apply(&home, changes, &mut record);
        assert_eq!(
            read_json(&config_of(&appdata))["mcpServers"]["ragflow"]["command"],
            json!(moved.to_string_lossy())
        );
        assert!(!config_of(&msix).exists());
        // A choice that is not a profile does not guess.
        let unknown = ClaudeDesktop::new().with_profile(home.home().join("elsewhere"));
        assert_eq!(
            plan(&home, &unknown, None),
            Err(AgentProblem::SeveralProfiles {
                profiles: paths.clone()
            })
        );
        // The other profile can be chosen instead.
        let changes = plan(&home, &ClaudeDesktop::new().with_profile(&msix), None).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].file, config_of(&msix));
        assert!(!config_of(&msix).exists(), "planning writes nothing");
    }

    #[test]
    fn macos_profile_is_found_and_used() {
        let home = TestHome::new(Os::MacOs);
        let desktop = ClaudeDesktop::new();
        assert_eq!(
            desktop.detect(&home.env),
            Detection::NotFound {
                reason: "no Claude Desktop folder was found".to_owned()
            }
        );
        let support = home
            .home()
            .join("Library")
            .join("Application Support")
            .join("Claude");
        std::fs::create_dir_all(&support).unwrap();
        assert_eq!(
            desktop.detect(&home.env),
            Detection::Found {
                version: None,
                paths: vec![support.clone()]
            }
        );
        install(&home, &desktop);
        assert_eq!(read(&config_of(&support)), created(&home));
        // The folder of the Linux rule beside it is a second profile.
        std::fs::create_dir_all(home.home().join(".config").join("Claude")).unwrap();
        assert!(matches!(
            plan(&home, &desktop, None),
            Err(AgentProblem::SeveralProfiles { .. })
        ));
    }

    #[test]
    fn linux_profile_is_found_and_used() {
        let home = TestHome::new(Os::Linux);
        let desktop = ClaudeDesktop::new();
        assert!(!desktop.detect(&home.env).is_found());
        let dir = home.home().join(".config").join("Claude");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            desktop.detect(&home.env),
            Detection::Found {
                version: None,
                paths: vec![dir.clone()]
            }
        );
        install(&home, &desktop);
        assert_eq!(read(&config_of(&dir)), created(&home));
    }

    #[test]
    fn a_missing_file_is_created_from_an_empty_object_with_the_entry() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert_eq!(change.missing_parents, Some(2));
        let after = std::str::from_utf8(change.after.as_deref().unwrap()).unwrap();
        assert_eq!(after, created(&home));
        assert_eq!(edit::get(after, &ENTRY).unwrap(), Some(entry(&home)));
        assert_eq!(edit::get(after, &ARGS).unwrap(), None);
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        let target = entry_target(&config_of(&profile));
        assert_eq!(
            record.find(SCOPE, &target).map(|e| e.missing_parents),
            Some(Some(2))
        );
        drift_is_clean(&record);
    }

    #[test]
    fn other_servers_and_comments_stay_and_a_round_trip_gives_the_original_bytes() {
        // What the installer adds around its entry. The strict JSON file
        // gains the comma after `files`, a new line and the entry; the JSONC
        // file writes with trailing commas, as it already does, a new line
        // and the entry with its own.
        for (seeded, comma, before) in [
            (OTHER_SERVERS, "", ",\r\n\t\t"),
            (COMMENTED, ",", "\r\n\t\t"),
        ] {
            let home = TestHome::new(Os::Windows);
            let file = config_of(&appdata_profile(&home));
            std::fs::write(&file, seeded).unwrap();
            let mut record = install(&home, &ClaudeDesktop::new());
            let installed = read(&file);
            let block = format!(
                "\"ragflow\": {{\r\n\t\t\t\"command\": \"{}\",\r\n\t\t\t\"env\": {{\r\n\t\t\t\t\"RAGFLOW_CONFIG_PATH\": \"{}\"{comma}\r\n\t\t\t}}{comma}\r\n\t\t}}{comma}",
                escaped(&binary(&home)),
                escaped(&settings(&home))
            );
            // Nothing but the entry, and what JSON needs around it, is added.
            assert_eq!(
                installed.replace(&format!("{before}{block}"), ""),
                seeded,
                "{installed}"
            );
            assert_eq!(edit::get(&installed, &ENTRY).unwrap(), Some(entry(&home)));
            assert_eq!(
                edit::get(&installed, &["mcpServers", "files"]).unwrap(),
                Some(json!({ "command": "npx", "args": ["-y", "fs"] }))
            );
            assert_eq!(
                edit::get(&installed, &["theme"]).unwrap(),
                Some(json!("dark"))
            );
            assert_eq!(
                record
                    .find(SCOPE, &entry_target(&file))
                    .and_then(|e| e.missing_parents),
                Some(1),
                "`mcpServers` was there, the entry was not"
            );
            drift_is_clean(&record);

            let changes = removal(&home, &record);
            assert_eq!(changes.len(), 1);
            assert!(changes[0].action == Action::Remove && changes[0].file == file);
            apply(&home, changes, &mut record);
            assert_eq!(read(&file), seeded, "the round trip changed bytes");
            assert!(agent_record(&record).managed.is_empty());
        }
    }

    #[test]
    fn an_old_args_is_removed_and_the_other_keys_updated() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        let seeded = "{\n  \"mcpServers\": {\n    \"ragflow\": {\n      \"command\": \"old\",\n      \"args\": [\"stdio\"],\n      \"env\": { \"RAGFLOW_CONFIG_PATH\": \"old\" }\n    }\n  }\n}\n";
        std::fs::write(&file, seeded).unwrap();
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].before.as_deref(), Some(seeded.as_bytes()));
        assert_eq!(changes[0].missing_parents, Some(0));
        // The difference shows the entry alone, before and after
        // (criterion 10.2): the old lines go, the planned ones come.
        let diff = changes[0].diff();
        for line in [
            "-  \"args\": [".to_owned(),
            "-    \"stdio\"".to_owned(),
            "-  \"command\": \"old\",".to_owned(),
            "-    \"RAGFLOW_CONFIG_PATH\": \"old\"".to_owned(),
            format!("+  \"command\": \"{}\",", escaped(&binary(&home))),
            format!(
                "+    \"RAGFLOW_CONFIG_PATH\": \"{}\"",
                escaped(&settings(&home))
            ),
        ] {
            assert!(diff.contains(&line), "the diff lacks {line:?}:\n{diff}");
        }
        let after = changes[0].after.as_deref().expect("the planned file");
        let after = String::from_utf8(after.to_vec()).expect("text");
        assert!(after.contains(&escaped(&binary(&home))), "{after}");
        assert!(!after.contains("[\"stdio\"]"), "{after}");
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        // The line of `args` is gone; every other line keeps its place.
        assert_eq!(
            read(&file),
            format!(
                "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"command\": \"{}\",\n      \"env\": {{ \"RAGFLOW_CONFIG_PATH\": \"{}\" }}\n    }}\n  }}\n}}\n",
                escaped(&binary(&home)),
                escaped(&settings(&home))
            )
        );
        assert_eq!(read_json(&file)["mcpServers"]["ragflow"], entry(&home));
        drift_is_clean(&record);

        // The entry and `mcpServers` were the user's: the owned keys go, the
        // empty entry goes with them, `mcpServers` stays.
        let changes = removal(&home, &record);
        assert_eq!(changes.len(), 1);
        apply(&home, changes, &mut record);
        assert_eq!(read(&file), "{\n  \"mcpServers\": {}\n}\n");
        assert!(agent_record(&record).managed.is_empty());
    }

    #[test]
    fn an_identical_entry_changes_no_byte_and_is_still_recorded() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        let seeded = format!(
            "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{ \"command\": \"{}\", \"env\": {{ \"RAGFLOW_CONFIG_PATH\": \"{}\" }} }}\n  }}\n}}\n",
            escaped(&binary(&home)),
            escaped(&settings(&home))
        );
        std::fs::write(&file, &seeded).unwrap();
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        // Nothing is recorded yet: the entry is planned unchanged, so that
        // the record is rebuilt (criterion 6.6).
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(changes[0].before, changes[0].after);
        // Nothing changes: there is no difference at all.
        assert_eq!(changes[0].diff(), NO_DIFF);
        assert_eq!(changes[0].missing_parents, Some(0));
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        assert_eq!(read(&file), seeded);
        assert_eq!(agent_record(&record).managed.len(), 1);
        drift_is_clean(&record);
        // From now on a plan is empty.
        assert!(
            plan(&home, &ClaudeDesktop::new(), record.agents.get(&ID))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_problem_and_changes_nothing() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        let desktop = ClaudeDesktop::new();
        for broken in ["{ \"secret-token-123\": ", "[1]", "{ \"mcpServers\": [] }"] {
            std::fs::write(&file, broken).unwrap();
            let problem = plan(&home, &desktop, None).unwrap_err();
            assert!(
                matches!(&problem, AgentProblem::Json { file, .. } if file == &config_of(&profile)),
                "{problem:?}"
            );
            let text = problem.to_string();
            assert!(text.contains(CONFIG_FILE), "{text}");
            assert!(!text.contains("secret-token-123"), "{text}");
            assert_eq!(read(&file), broken);
        }
        // The same once the entry is recorded.
        std::fs::write(&file, "{}\n").unwrap();
        let record = install(&home, &desktop);
        let installed = read(&file);
        std::fs::write(&file, "{ \"secret-token-123\": ").unwrap();
        let problem = plan(&home, &desktop, record.agents.get(&ID)).unwrap_err();
        assert!(matches!(problem, AgentProblem::Json { .. }));
        assert_eq!(read(&file), "{ \"secret-token-123\": ");
        // Repaired by the user: the plan is empty again.
        std::fs::write(&file, installed).unwrap();
        assert!(
            plan(&home, &desktop, record.agents.get(&ID))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn removal_leaves_an_empty_object_where_the_installer_created_the_file() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        let mut record = install(&home, &ClaudeDesktop::new());
        let changes = removal(&home, &record);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Remove);
        assert_eq!(changes[0].target, entry_target(&file));
        assert_eq!(
            changes[0].before.as_deref(),
            Some(created(&home).as_bytes())
        );
        assert_eq!(changes[0].missing_parents, None);
        assert_eq!(
            changes[0].summary,
            format!(
                "Remove ragflow from Claude Desktop (changes {})",
                file.display()
            )
        );
        apply(&home, changes, &mut record);
        // The file stays (it is Desktop's own), as the empty object the
        // installer started from.
        assert_eq!(read(&file), "{}\n");
        assert!(agent_record(&record).managed.is_empty());
    }

    #[test]
    fn user_keys_inside_the_entry_stay_and_keep_it_after_a_removal() {
        let home = TestHome::new(Os::Windows);
        let file = config_of(&appdata_profile(&home));
        let seeded = "{\n  \"mcpServers\": {\n    \"ragflow\": {\n      \"env\": {\n        \"A\": \"1\"\n      }\n    },\n    \"x\": {}\n  }\n}\n";
        std::fs::write(&file, seeded).unwrap();
        let mut record = install(&home, &ClaudeDesktop::new());
        // The keys of the user keep their lines and their place; the
        // installer's `command` comes after them.
        assert_eq!(
            read(&file),
            format!(
                "{{\n  \"mcpServers\": {{\n    \"ragflow\": {{\n      \"env\": {{\n        \"A\": \"1\",\n        \"RAGFLOW_CONFIG_PATH\": \"{}\"\n      }},\n      \"command\": \"{}\"\n    }},\n    \"x\": {{}}\n  }}\n}}\n",
                escaped(&settings(&home)),
                escaped(&binary(&home))
            )
        );
        drift_is_clean(&record);
        // A change of the user's variable is not drift: only the owned keys
        // are compared.
        let edited = read(&file).replace("\"A\": \"1\"", "\"A\": \"2\"");
        std::fs::write(&file, &edited).unwrap();
        drift_is_clean(&record);

        let changes = removal(&home, &record);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].action == Action::Remove && changes[0].file == file);
        apply(&home, changes, &mut record);
        // The entry stays for the key of the user, byte-identical to what
        // the user has now.
        assert_eq!(read(&file), seeded.replace("\"A\": \"1\"", "\"A\": \"2\""));
        assert!(agent_record(&record).managed.is_empty());
    }

    #[test]
    fn a_moved_binary_updates_the_command_and_keeps_the_recorded_parents() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        std::fs::write(&file, OTHER_SERVERS).unwrap();
        let mut record = install(&home, &ClaudeDesktop::new());
        let rec = agent_record(&record);
        assert_eq!(rec.managed[0].missing_parents, Some(1));
        let moved = home.home().join("new").join("ragflow-claude-mcp");
        let changes = ClaudeDesktop::new()
            .plan(&home.env, &moved, &settings(&home), Some(&rec))
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].action, Action::Update);
        assert_eq!(
            changes[0].missing_parents,
            Some(1),
            "the count of the first install is kept"
        );
        // The difference of the entry shows the command that goes and the
        // one that comes.
        let diff = changes[0].diff();
        assert!(
            diff.lines()
                .any(|l| l.starts_with('-') && l.contains(escaped(&binary(&home)).as_str())),
            "{diff}"
        );
        assert!(
            diff.lines()
                .any(|l| l.starts_with('+') && l.contains(escaped(&moved).as_str())),
            "{diff}"
        );
        apply(&home, changes, &mut record);
        let mut expected = entry(&home);
        expected["command"] = json!(moved.to_string_lossy());
        assert_eq!(read_json(&file)["mcpServers"]["ragflow"], expected);
        drift_is_clean(&record);
    }

    /// The token of another server, next to the entry of the installer in
    /// the file of the test of the difference.
    const TOKEN: &str = "other-server-token-not-a-real-one";

    #[test]
    fn the_difference_shows_the_entry_alone_and_never_the_token_of_another_server() {
        let home = TestHome::new(Os::Windows);
        let file = config_of(&appdata_profile(&home));
        // Another server sits next to the entry, with its token; the entry
        // of the installer was changed outside it.
        let seeded = "{\n  \"mcpServers\": {\n    \"ragflow\": {\n      \"command\": \"old\"\n    },\n\
             \"other\": {\n      \"command\": \"other\",\n\
             \"env\": { \"OTHER_TOKEN\": \"other-server-token-not-a-real-one\" }\n    }\n  }\n}\n";
        std::fs::write(&file, seeded).unwrap();
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].hide_diff, "the entry is not hidden");
        let diff = changes[0].diff();
        assert!(diff.contains("-  \"command\": \"old\""), "{diff}");
        assert!(diff.contains(&escaped(&binary(&home))), "{diff}");
        assert!(!diff.contains(TOKEN), "the token of another server: {diff}");
        assert!(!diff.contains("\"other\""), "{diff}");
    }

    #[test]
    fn missing_parents_counts_the_objects_the_installer_creates() {
        let home = TestHome::new(Os::Windows);
        let file = config_of(&appdata_profile(&home));
        // Neither `mcpServers` nor the entry was there (2); `mcpServers` was
        // (1). Both round trips give the original bytes.
        for (seeded, count) in [
            ("{\n  \"theme\": \"dark\"\n}\n", 2u32),
            ("{\n  \"mcpServers\": {\n    \"x\": {}\n  }\n}\n", 1u32),
        ] {
            std::fs::write(&file, seeded).unwrap();
            let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
            assert_eq!(changes[0].missing_parents, Some(count), "{seeded}");
            let mut record = InstallRecord::new();
            apply(&home, changes, &mut record);
            apply(&home, removal(&home, &record), &mut record);
            assert_eq!(read(&file), seeded, "the round trip changed bytes");
        }
        // An empty entry the user made: nothing was created, so `mcpServers`
        // stays; the entry itself still goes.
        std::fs::write(
            &file,
            "{\n  \"mcpServers\": {\n    \"ragflow\": {}\n  }\n}\n",
        )
        .unwrap();
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        assert_eq!(changes[0].missing_parents, Some(0));
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        apply(&home, removal(&home, &record), &mut record);
        assert_eq!(read(&file), "{\n  \"mcpServers\": {}\n}\n");
        // A one-line object is laid out on several lines by the editor when
        // it adds the entry: the round trip gives the content back, not the
        // bytes.
        std::fs::write(&file, "{\"theme\": \"dark\"}\n").unwrap();
        let changes = plan(&home, &ClaudeDesktop::new(), None).unwrap();
        assert_eq!(changes[0].missing_parents, Some(2));
        let mut record = InstallRecord::new();
        apply(&home, changes, &mut record);
        apply(&home, removal(&home, &record), &mut record);
        assert_eq!(read(&file), "{\n  \"theme\": \"dark\"\n}\n");
    }

    #[test]
    fn a_file_that_no_longer_parses_or_is_gone_is_skipped_by_the_removal() {
        let home = TestHome::new(Os::Windows);
        let profile = appdata_profile(&home);
        let file = config_of(&profile);
        let record = install(&home, &ClaudeDesktop::new());
        assert!(
            ClaudeDesktop::new()
                .plan_remove(&home.env, &AgentRecord::default())
                .is_empty()
        );
        std::fs::write(&file, "{ \"secret-token-123\": ").unwrap();
        assert!(
            removal(&home, &record).is_empty(),
            "not parsed, not touched"
        );
        assert_eq!(read(&file), "{ \"secret-token-123\": ");
        std::fs::remove_file(&file).unwrap();
        assert!(removal(&home, &record).is_empty());
    }

    #[test]
    fn the_target_names_the_entry_and_the_owned_keys() {
        let file = Path::new(r"C:\Users\u\AppData\Roaming\Claude\claude_desktop_config.json");
        assert_eq!(
            entry_target(file),
            Target::JsonEntry {
                file: file.to_path_buf(),
                pointer: key_path(&["mcpServers", "ragflow"]).unwrap(),
                managed_keys: Some(
                    key_path(&["command", "args", "env.RAGFLOW_CONFIG_PATH"]).unwrap()
                ),
            }
        );
    }

    #[test]
    fn the_step_left_to_the_user_is_the_restart_and_there_is_no_command() {
        let desktop = ClaudeDesktop::new();
        assert_eq!(
            desktop.pending_steps(),
            [PendingUserStep::RestartClaudeDesktop]
        );
        assert_eq!(PENDING_STEPS, [PendingUserStep::RestartClaudeDesktop]);
        assert_eq!(desktop.check_command(), None);
    }
}
