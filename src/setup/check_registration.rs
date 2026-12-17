//! Ported from mmhmem, `src/setup/check_registration.rs` of that project
//! (Apache-2.0; task 5.2): the registration read back.
//!
//! [`Registration`] is how an agent will start the server `ragflow-claude-mcp`,
//! read from the bytes of the agent's own settings file (criterion 7.1;
//! design.md §8, step 1).
//!
//! The constructors read what the agent will read, not the installer's plan, so
//! the functional check starts exactly the command the agent starts. There is
//! one for each way an agent keeps its entry: Claude Code in `~/.claude.json`
//! ([`Registration::from_claude_json`]), Claude Desktop
//! ([`Registration::from_claude_desktop_json`]), Codex in `config.toml`
//! ([`Registration::from_codex_toml`]), OpenCode in `opencode.json`
//! ([`Registration::from_opencode_json`]) and Antigravity
//! ([`Registration::from_antigravity_json`]); [`Registration::parse`] chooses
//! by the agent. The bytes go through [`crate::setup::edit::json`] and
//! [`crate::setup::edit::toml`], so a file with comments reads too.
//!
//! Environment values are kept private: the `Debug` of [`Registration`] lists
//! the variable names only, and [`RegistrationError`] never repeats file text.
//!
//! The server takes no argument, so a registration has none: an entry that
//! gives the server an argument is [`RegistrationError::HasArgs`].
//! [`Registration::equals`] says whether two registrations are the same server:
//! the program and the settings file, whichever way the agent stores them.
//!
//! Spec: `.kiro/specs/agent-setup`, Requirement 7 (criterion 7.1).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::setup::agents::AgentId;
use crate::setup::check_session::ServerEntry;
use crate::setup::check_text;
use crate::setup::edit::json as jedit;
use crate::setup::edit::toml as tedit;
use crate::setup::record::Os;

/// The name of the server in the entry of every agent.
pub const NAME: &str = "ragflow";

/// The variable of the entry that names the settings file of the server.
pub const SETTINGS_VARIABLE: &str = "RAGFLOW_CONFIG_PATH";

/// The program, the folder and the environment an agent uses to start the
/// server.
#[derive(Clone, PartialEq, Eq)]
pub struct Registration {
    /// The program, as the settings name it (an absolute path or a bare name).
    pub program: PathBuf,
    /// The folder the agent starts the program in, when the settings name one.
    /// It is read as the agent has it; the session of the check does not use
    /// it, because the server takes its settings from
    /// [`SETTINGS_VARIABLE`].
    pub cwd: Option<PathBuf>,
    env: BTreeMap<String, String>,
}

impl fmt::Debug for Registration {
    /// The names of the variables, never their values: a value may hold a key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registration")
            .field("program", &self.program)
            .field("cwd", &self.cwd)
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Why no registration could be read. Messages never contain file text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", check_text::registration_reason(self))]
pub enum RegistrationError {
    /// The file is not valid text, JSON or TOML.
    Unreadable,
    /// The file has no entry under that name.
    Missing,
    /// The entry names no program.
    NoCommand,
    /// The entry starts a remote server, not a local program.
    NotLocal,
    /// The entry is switched off (`enabled = false`, `disabled = true`).
    Disabled,
    /// The entry gives the server an argument, and the server takes none.
    HasArgs,
    /// The entry does not start the program and the settings file the
    /// installer put in place.
    OtherEntry,
    /// A field of the entry has the wrong form.
    BadField(&'static str),
}

impl Registration {
    /// `program`, no folder and no environment.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }

    /// The same registration with one more variable of the environment.
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// The same registration started in `cwd`.
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The registration the installer writes: `binary`, with
    /// [`SETTINGS_VARIABLE`] naming `settings`.
    pub fn planned(binary: &Path, settings: &Path) -> Self {
        Self::new(binary).with_env(SETTINGS_VARIABLE, settings.to_string_lossy().into_owned())
    }

    /// The names of the variables of the environment (never their values).
    pub fn env_keys(&self) -> impl Iterator<Item = &str> {
        self.env.keys().map(String::as_str)
    }

    /// The value of [`SETTINGS_VARIABLE`] in the entry: the settings file of
    /// the server.
    pub fn settings_file(&self) -> Option<&str> {
        self.env.get(SETTINGS_VARIABLE).map(String::as_str)
    }

    /// How the session of the check starts the server: the program with the
    /// environment of the entry.
    pub fn entry(&self) -> ServerEntry {
        ServerEntry {
            command: self.program.clone(),
            env: self
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    /// Whether `self` and `other` are the same server: the program and the
    /// settings file are equal under the rules of `os`, whichever way the agent
    /// stores them. Other variables and the folder are the user's and do not
    /// count.
    pub fn equals(&self, other: &Registration, os: Os) -> bool {
        let same_file = match (self.settings_file(), other.settings_file()) {
            (None, None) => true,
            (Some(left), Some(right)) => same_program(left, Path::new(right), os),
            _ => false,
        };
        same_program(&self.program.to_string_lossy(), &other.program, os) && same_file
    }

    /// The registration of `agent` in the bytes of its settings file, read the
    /// way that agent keeps its entry (the constructors below).
    pub fn parse(agent: AgentId, bytes: &[u8]) -> Result<Self, RegistrationError> {
        match agent {
            AgentId::ClaudeCode => Self::from_claude_json(bytes, NAME),
            AgentId::ClaudeDesktop => Self::from_claude_desktop_json(bytes, NAME),
            AgentId::Codex => Self::from_codex_toml(bytes, NAME),
            AgentId::OpenCode => Self::from_opencode_json(bytes, NAME),
            AgentId::Antigravity => Self::from_antigravity_json(bytes, NAME),
        }
    }

    /// The entry `mcpServers.<name>` of Claude Code (`~/.claude.json`), as
    /// `claude mcp add` writes it: `type` (`stdio` when present), `command`,
    /// `args` (empty) and `env`.
    pub fn from_claude_json(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        Self::claude_entry(bytes, name)
    }

    /// The entry `mcpServers.<name>` of Claude Desktop
    /// (`claude_desktop_config.json`): `command` and `env`, with no `args` and
    /// no `type`.
    pub fn from_claude_desktop_json(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        Self::claude_entry(bytes, name)
    }

    /// The table `[mcp_servers.<name>]` of the `config.toml` of Codex:
    /// `command`, optional `args`, `env`, `cwd` and `enabled`.
    pub fn from_codex_toml(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        let text = std::str::from_utf8(bytes).map_err(|_| RegistrationError::Unreadable)?;
        let entry = tedit::get_item_json(text, &["mcp_servers", name])
            .map_err(|_| RegistrationError::Unreadable)?
            .ok_or(RegistrationError::Missing)?;
        let entry = as_object(entry)?;
        check_enabled(&entry)?;
        let program = command_string(&entry)?;
        let args = optional_strings(&entry, "args")?;
        let env = optional_map(&entry, "env")?;
        Self::build(program, args, env, optional_cwd(&entry)?)
    }

    /// The entry `mcp.servers.<name>` of the `opencode.json(c)` of OpenCode:
    /// `command` as a list (the program first, nothing after it), optional
    /// `type` (`local`), `environment`, `cwd` and `enabled`.
    pub fn from_opencode_json(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        let entry = json_entry(bytes, &["mcp", "servers", name])?;
        match entry.get("type") {
            None | Some(Value::Null) => {}
            Some(Value::String(kind)) if kind == "local" => {}
            Some(_) => return Err(RegistrationError::NotLocal),
        }
        check_enabled(&entry)?;
        let mut command = match entry.get("command") {
            None | Some(Value::Null) => return Err(RegistrationError::NoCommand),
            Some(value) => strings(value, "command")?,
        };
        if command.first().is_none_or(String::is_empty) {
            return Err(RegistrationError::NoCommand);
        }
        let program = command.remove(0);
        let env = optional_map(&entry, "environment")?;
        Self::build(program, command, env, optional_cwd(&entry)?)
    }

    /// The entry `mcpServers.<name>` of the `mcp_config.json` of Antigravity,
    /// as `agy mcp add` writes it: `command`, optional `args` (the installer
    /// writes none), `disabled` (`false`) and `env`.
    pub fn from_antigravity_json(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        let entry = json_entry(bytes, &["mcpServers", name])?;
        match entry.get("type") {
            None | Some(Value::Null) => {}
            Some(Value::String(kind)) if kind == "stdio" => {}
            Some(_) => return Err(RegistrationError::NotLocal),
        }
        check_disabled(&entry)?;
        let program = command_string(&entry)?;
        let args = optional_strings(&entry, "args")?;
        let env = optional_map(&entry, "env")?;
        Self::build(program, args, env, optional_cwd(&entry)?)
    }

    /// The shape Claude Code and Claude Desktop share: `mcpServers.<name>`.
    fn claude_entry(bytes: &[u8], name: &str) -> Result<Self, RegistrationError> {
        let entry = json_entry(bytes, &["mcpServers", name])?;
        match entry.get("type") {
            None | Some(Value::Null) => {}
            Some(Value::String(kind)) if kind == "stdio" => {}
            Some(_) => return Err(RegistrationError::NotLocal),
        }
        let program = command_string(&entry)?;
        let args = optional_strings(&entry, "args")?;
        let env = optional_map(&entry, "env")?;
        Self::build(program, args, env, optional_cwd(&entry)?)
    }

    /// The registration, unless the entry gives the server an argument.
    fn build(
        program: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        cwd: Option<PathBuf>,
    ) -> Result<Self, RegistrationError> {
        if !args.is_empty() {
            return Err(RegistrationError::HasArgs);
        }
        Ok(Self {
            program: PathBuf::from(program),
            cwd,
            env,
        })
    }
}

/// Whether `shown`, as an agent prints or stores a program, names `program`.
/// Windows paths compare without case and with either slash.
pub fn same_program(shown: &str, program: &Path, os: Os) -> bool {
    let want = program.to_string_lossy();
    if os == Os::Windows {
        let norm = |s: &str| s.trim().replace('/', "\\").to_lowercase();
        norm(shown) == norm(&want)
    } else {
        shown.trim() == want
    }
}

fn json_entry(bytes: &[u8], path: &[&str]) -> Result<Map<String, Value>, RegistrationError> {
    let text = std::str::from_utf8(bytes).map_err(|_| RegistrationError::Unreadable)?;
    let entry = jedit::get(text, path)
        .map_err(|_| RegistrationError::Unreadable)?
        .ok_or(RegistrationError::Missing)?;
    as_object(entry)
}

fn as_object(value: Value) -> Result<Map<String, Value>, RegistrationError> {
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(RegistrationError::BadField("entry")),
    }
}

fn check_enabled(entry: &Map<String, Value>) -> Result<(), RegistrationError> {
    match entry.get("enabled") {
        None | Some(Value::Bool(true)) => Ok(()),
        Some(Value::Bool(false)) => Err(RegistrationError::Disabled),
        Some(_) => Err(RegistrationError::BadField("enabled")),
    }
}

/// Antigravity's switch: the entry is written with `disabled: false`.
fn check_disabled(entry: &Map<String, Value>) -> Result<(), RegistrationError> {
    match entry.get("disabled") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(()),
        Some(Value::Bool(true)) => Err(RegistrationError::Disabled),
        Some(_) => Err(RegistrationError::BadField("disabled")),
    }
}

fn command_string(entry: &Map<String, Value>) -> Result<String, RegistrationError> {
    match entry.get("command") {
        None | Some(Value::Null) => Err(RegistrationError::NoCommand),
        Some(Value::String(s)) if s.is_empty() => Err(RegistrationError::NoCommand),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(RegistrationError::BadField("command")),
    }
}

fn strings(value: &Value, field: &'static str) -> Result<Vec<String>, RegistrationError> {
    value
        .as_array()
        .ok_or(RegistrationError::BadField(field))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or(RegistrationError::BadField(field))
        })
        .collect()
}

fn optional_strings(
    entry: &Map<String, Value>,
    field: &'static str,
) -> Result<Vec<String>, RegistrationError> {
    match entry.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => strings(value, field),
    }
}

fn optional_map(
    entry: &Map<String, Value>,
    field: &'static str,
) -> Result<BTreeMap<String, String>, RegistrationError> {
    let map = match entry.get(field) {
        None | Some(Value::Null) => return Ok(BTreeMap::new()),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(RegistrationError::BadField(field)),
    };
    map.iter()
        .map(|(k, v)| match v {
            Value::String(s) => Ok((k.clone(), s.clone())),
            _ => Err(RegistrationError::BadField(field)),
        })
        .collect()
}

fn optional_cwd(entry: &Map<String, Value>) -> Result<Option<PathBuf>, RegistrationError> {
    match entry.get("cwd") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(PathBuf::from(s))),
        Some(_) => Err(RegistrationError::BadField("cwd")),
    }
}

/// Tests of the registration read back (ported from `check_tests.rs` of
/// mmhmem): each file format, its problems, that no environment value reaches
/// `Display` or `Debug`, and when two registrations are the same server.
#[cfg(test)]
mod tests {
    use super::*;

    /// A key of RAGFlow, as an entry may hold one.
    const SECRET: &str = "ragflow-api-key-very-secret-0451";

    /// A program as a Windows file names it (data of a test, never a file).
    const WINDOWS_BINARY: &str =
        r"C:\Users\Ann Lee\AppData\Local\Programs\ragflow-mcp\ragflow-claude-mcp.exe";

    /// The same program as JSON writes it.
    const WINDOWS_BINARY_JSON: &str =
        r"C:\\Users\\Ann Lee\\AppData\\Local\\Programs\\ragflow-mcp\\ragflow-claude-mcp.exe";

    #[test]
    fn claude_code_entry_with_windows_path_and_env() {
        let text = format!(
            r#"{{
  "numStartups": 3,
  "mcpServers": {{
    "other": {{"type": "stdio", "command": "npx", "args": ["x"]}},
    "ragflow": {{
      "type": "stdio",
      "command": "{WINDOWS_BINARY_JSON}",
      "args": [],
      "env": {{"RAGFLOW_API_KEY": "{SECRET}", "ANOTHER_VARIABLE": "a value"}}
    }}
  }}
}}"#
        );
        let reg = Registration::from_claude_json(text.as_bytes(), NAME).expect("read back");
        assert_eq!(reg.program, PathBuf::from(WINDOWS_BINARY));
        assert!(reg.cwd.is_none());
        assert_eq!(
            reg.env_keys().collect::<Vec<_>>(),
            ["ANOTHER_VARIABLE", "RAGFLOW_API_KEY"]
        );
        assert_eq!(
            reg.entry().env,
            [
                ("ANOTHER_VARIABLE".to_owned(), "a value".to_owned()),
                ("RAGFLOW_API_KEY".to_owned(), SECRET.to_owned()),
            ]
        );
        assert!(reg.settings_file().is_none());
    }

    #[test]
    fn claude_desktop_entry_without_type_args_or_env() {
        let text = "\u{feff}{\"mcpServers\":{\"ragflow\":{\"command\":\"/usr/local/bin/ragflow-claude-mcp\",\"env\":{}}}}";
        let reg = Registration::from_claude_desktop_json(text.as_bytes(), NAME)
            .expect("a byte order mark and no type");
        assert_eq!(
            reg.program,
            PathBuf::from("/usr/local/bin/ragflow-claude-mcp")
        );
        assert!(reg.entry().env.is_empty());
    }

    #[test]
    fn claude_json_problems_are_named_without_file_text() {
        let cases: [(&str, RegistrationError); 6] = [
            ("{not json", RegistrationError::Unreadable),
            (r#"{"mcpServers":{}}"#, RegistrationError::Missing),
            (
                r#"{"mcpServers":{"ragflow":{"args":[]}}}"#,
                RegistrationError::NoCommand,
            ),
            (
                r#"{"mcpServers":{"ragflow":{"type":"http","url":"https://x"}}}"#,
                RegistrationError::NotLocal,
            ),
            (
                r#"{"mcpServers":{"ragflow":{"command":"m","args":"stdio"}}}"#,
                RegistrationError::BadField("args"),
            ),
            (
                r#"{"mcpServers":{"ragflow":{"command":"m","env":{"K":1}}}}"#,
                RegistrationError::BadField("env"),
            ),
        ];
        for (text, want) in cases {
            let got = Registration::from_claude_json(text.as_bytes(), NAME).unwrap_err();
            assert_eq!(got, want, "{text}");
            assert!(!got.to_string().contains("stdio") && !got.to_string().contains("http"));
        }
        let not_utf8 = Registration::from_claude_json(&[0xff, 0xfe, 0x00], NAME).unwrap_err();
        assert_eq!(not_utf8, RegistrationError::Unreadable);
    }

    #[test]
    fn codex_table_with_env_cwd_and_windows_paths() {
        let text = "model = \"o3\"\r\n\r\n[mcp_servers.ragflow]\r\n\
                    command = 'C:\\Users\\ann\\.local\\bin\\ragflow-claude-mcp.exe'\r\n\
                    cwd = 'C:\\Users\\ann'\r\n\
                    startup_timeout_sec = 20\r\n\
                    \r\n[mcp_servers.ragflow.env]\r\nRAGFLOW_CONFIG_PATH = \"C:\\\\state\\\\config.json\"\r\n";
        let reg = Registration::from_codex_toml(text.as_bytes(), NAME).expect("read back");
        assert_eq!(
            reg.program,
            PathBuf::from(r"C:\Users\ann\.local\bin\ragflow-claude-mcp.exe")
        );
        assert_eq!(reg.cwd, Some(PathBuf::from(r"C:\Users\ann")));
        assert_eq!(
            reg.settings_file(),
            Some("C:\\state\\config.json"),
            "the table of the environment is read"
        );
        assert_eq!(reg.env_keys().collect::<Vec<_>>(), [SETTINGS_VARIABLE]);
    }

    #[test]
    fn codex_table_problems() {
        let cases: [(&str, RegistrationError); 6] = [
            ("[mcp_servers.ragflow\n", RegistrationError::Unreadable),
            (
                "[mcp_servers.other]\ncommand = \"x\"\n",
                RegistrationError::Missing,
            ),
            (
                "[mcp_servers.ragflow]\ncommand = \"x\"\nenabled = false\n",
                RegistrationError::Disabled,
            ),
            (
                "[mcp_servers.ragflow]\ncommand = [\"x\"]\n",
                RegistrationError::BadField("command"),
            ),
            (
                "[mcp_servers.ragflow]\ncommand = \"x\"\nargs = [\"stdio\"]\n",
                RegistrationError::HasArgs,
            ),
            (
                "[mcp_servers.ragflow]\ncommand = \"x\"\ncwd = 1\n",
                RegistrationError::BadField("cwd"),
            ),
        ];
        for (text, want) in cases {
            let got = Registration::from_codex_toml(text.as_bytes(), NAME).unwrap_err();
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn opencode_entry_from_jsonc_with_environment() {
        let text = r#"{
  // user comment
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "ragflow": {
        "type": "local",
        "command": ["C:\\Tools\\ragflow-claude-mcp.exe"],
        "enabled": true,
        "environment": {"RAGFLOW_API_KEY": "ragflow-api-key-very-secret-0451"},
      },
    },
  },
}"#;
        let reg = Registration::from_opencode_json(text.as_bytes(), NAME).expect("read back");
        assert_eq!(
            reg.program,
            PathBuf::from(r"C:\Tools\ragflow-claude-mcp.exe")
        );
        assert_eq!(reg.env_keys().collect::<Vec<_>>(), ["RAGFLOW_API_KEY"]);
    }

    #[test]
    fn opencode_entry_problems() {
        let entry = |body: &str| format!(r#"{{"mcp":{{"servers":{{"ragflow":{body}}}}}}}"#);
        let cases: [(String, RegistrationError); 6] = [
            (
                entry(r#"{"type":"remote","url":"x"}"#),
                RegistrationError::NotLocal,
            ),
            (
                entry(r#"{"type":"local","command":[]}"#),
                RegistrationError::NoCommand,
            ),
            (entry(r#"{"type":"local"}"#), RegistrationError::NoCommand),
            (
                entry(r#"{"type":"local","command":"ragflow-claude-mcp"}"#),
                RegistrationError::BadField("command"),
            ),
            (
                entry(r#"{"type":"local","command":["m"],"enabled":false}"#),
                RegistrationError::Disabled,
            ),
            (
                entry(r#"{"type":"local","command":["m","serve"]}"#),
                RegistrationError::HasArgs,
            ),
        ];
        for (text, want) in cases {
            let got = Registration::from_opencode_json(text.as_bytes(), NAME).unwrap_err();
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn antigravity_entry_with_its_switch() {
        let text = r#"{"mcpServers":{"ragflow":{"command": "/opt/bin/ragflow-claude-mcp", "disabled": false, "env": {"RAGFLOW_CONFIG_PATH": "/state/config.json"}}}}"#;
        let reg = Registration::from_antigravity_json(text.as_bytes(), NAME).expect("read back");
        assert_eq!(reg.settings_file(), Some("/state/config.json"));
        let off = text.replace("false", "true");
        assert_eq!(
            Registration::from_antigravity_json(off.as_bytes(), NAME).unwrap_err(),
            RegistrationError::Disabled
        );
        let args = text.replace("\"disabled\"", "\"args\": [\"serve\"], \"disabled\"");
        assert_eq!(
            Registration::from_antigravity_json(args.as_bytes(), NAME).unwrap_err(),
            RegistrationError::HasArgs
        );
    }

    #[test]
    fn no_env_value_in_display_or_debug() {
        let reg = Registration::new("/nowhere/ragflow-claude-mcp-missing")
            .with_env("RAGFLOW_API_KEY", SECRET);
        assert!(!format!("{reg:?}").contains(SECRET));
        assert!(format!("{reg:?}").contains("RAGFLOW_API_KEY"));
        let entry = reg.entry();
        assert!(!format!("{entry:?}").contains(SECRET));
        assert!(format!("{entry:?}").contains("RAGFLOW_API_KEY"));
    }

    #[test]
    fn parse_reads_the_way_each_agent_keeps_its_entry() {
        let binary = "/opt/ragflow-claude-mcp";
        let settings = "/state/config.json";
        let files: [(AgentId, String); 5] = [
            (
                AgentId::ClaudeCode,
                format!(
                    r#"{{"mcpServers":{{"ragflow":{{"type":"stdio","command":"{binary}","args":[],"env":{{"RAGFLOW_CONFIG_PATH":"{settings}"}}}}}}}}"#
                ),
            ),
            (
                AgentId::ClaudeDesktop,
                format!(
                    r#"{{"mcpServers":{{"ragflow":{{"command":"{binary}","env":{{"RAGFLOW_CONFIG_PATH":"{settings}"}}}}}}}}"#
                ),
            ),
            (
                AgentId::Codex,
                format!(
                    "[mcp_servers.ragflow]\ncommand = \"{binary}\"\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"{settings}\"\n"
                ),
            ),
            (
                AgentId::OpenCode,
                format!(
                    r#"{{"mcp":{{"servers":{{"ragflow":{{"type":"local","command":["{binary}"],"environment":{{"RAGFLOW_CONFIG_PATH":"{settings}"}}}}}}}}}}"#
                ),
            ),
            (
                AgentId::Antigravity,
                format!(
                    r#"{{"mcpServers":{{"ragflow":{{"command":"{binary}","disabled":false,"env":{{"RAGFLOW_CONFIG_PATH":"{settings}"}}}}}}}}"#
                ),
            ),
        ];
        let planned = Registration::planned(Path::new(binary), Path::new(settings));
        for (agent, text) in files {
            let found = Registration::parse(agent, text.as_bytes())
                .unwrap_or_else(|_| panic!("{}", agent.label()));
            assert!(
                found.equals(&planned, Os::Linux),
                "{}: {:?}",
                agent.label(),
                found
            );
            assert!(planned.equals(&found, Os::Linux), "either way");
        }
    }

    #[test]
    fn equals_compares_the_program_and_the_settings_file_only() {
        let a = Path::new("/opt/ragflow-claude-mcp");
        let b = Path::new("/opt/other/ragflow-claude-mcp");
        let settings = Path::new("/state/config.json");
        let same = Registration::planned(a, settings).with_env("USER_TOKEN", "one");
        let other_env = Registration::planned(a, settings).with_env("USER_TOKEN", "two");
        assert!(
            same.equals(&other_env, Os::Linux),
            "other variables do not count"
        );
        assert!(!same.equals(&Registration::planned(b, settings), Os::Linux));
        assert!(!same.equals(
            &Registration::planned(a, Path::new("/elsewhere/config.json")),
            Os::Linux
        ));
        assert!(!same.equals(&Registration::new(a), Os::Linux));
        assert!(
            same.equals(
                &Registration::planned(a, settings).with_cwd("/nowhere"),
                Os::Linux
            ),
            "the folder does not count"
        );
        let windows = Path::new(r"C:\Tools\ragflow-claude-mcp.exe");
        let shown = "c:/tools/RAGFLOW-CLAUDE-MCP.exe ";
        assert!(same_program(shown, windows, Os::Windows));
        // A space around the name is trimmed on every system; the case is kept.
        assert!(same_program("/opt/ragflow-claude-mcp ", a, Os::Linux));
        assert!(
            !same_program("/OPT/ragflow-claude-mcp", a, Os::Linux),
            "Unix keeps the case"
        );
    }
}
