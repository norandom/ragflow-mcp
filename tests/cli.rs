//! The commands of the binary: `--version`, `--help`, an argument that is not a
//! command (criteria 12.2 and 12.3 of the spec `agent-setup`), and `setup` (task 7.1:
//! criteria 5.7 and 5.8; task 7.4: criterion 5.7 without a terminal). The server without an
//! argument is `tests/binary.rs`; the run of `update` in a terminal is
//! `src/setup/ui/update_tests.rs`, since a test has no terminal.
//!
//! The install command runs here on a temporary home: nothing of the real user is read or
//! written, and the check of the install talks to the fake RAGFlow of `tests/fake_ragflow.rs`.

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use fake_ragflow::FakeRagflow;
use ragflow_claude_mcp::setup::agents::AgentId;
use ragflow_claude_mcp::setup::dirs::UserDirs;
use ragflow_claude_mcp::setup::record::{InstallRecord, Os, PathEntryInfo, RecordStore};

/// The one line the binary prints on stderr for an argument that is not a command
/// (criterion 12.3). The text is written out here and not read from the library, so that a
/// change to it is a failed test.
const UNKNOWN_LINE: &str = "ragflow-claude-mcp: that is not a command it knows, so the server was not started. Run 'ragflow-claude-mcp --help' for what it takes.";

/// The one line the binary prints on stderr for an argument after `setup` that is not one
/// of its internal arguments (criterion 5.8), written out here for the same reason.
const SETUP_BAD_ARGUMENT_LINE: &str =
    "ragflow-claude-mcp setup does not take any options. Just run: ragflow-claude-mcp setup";

/// What `setup` says when there is no terminal window to ask in, and when the install
/// command starts it without the RAGFlow values in its environment (criterion 5.7).
const NEEDS_TERMINAL_LINE: &str = "ragflow-claude-mcp setup asks before it changes anything, and there is no terminal window here to ask in, so nothing was changed. To install, update or remove it, open a terminal window and run: ragflow-claude-mcp setup";

/// The key of RAGFlow in the settings file of a test. The fake does not ask for it; the
/// request of the server shows that the server read the file of the entry.
const RAGFLOW_KEY: &str = "test-key-0123456789";

/// The line of the check of an agent that is set up and waits only for the user (criterion
/// 7.5), written out here so that a change to it is a failed test.
const CLAUDE_DESKTOP_SET_UP: &str = "Claude Desktop: set up, restart Claude Desktop";

/// What `update` says on stderr when there is no terminal window to ask in (criterion 8.4
/// of the spec `agent-setup`; task 8.1).
const UPDATE_NEEDS_TERMINAL_LINE: &str = "ragflow-claude-mcp update asks before it changes anything, and there is no terminal window here to ask in, so nothing was changed. To update, open a terminal window and run: ragflow-claude-mcp update";

/// The one line the binary prints on stderr for an argument after `update` that is not one
/// of its internal arguments (criterion 5.8), written out here for the same reason.
const UPDATE_BAD_ARGUMENT_LINE: &str =
    "ragflow-claude-mcp update does not take any options. Just run: ragflow-claude-mcp update";

/// A settings file that does not exist, as in `tests/binary.rs`: a server started by
/// mistake would read no settings file, whatever lies in the working directory of the test.
const NO_SETTINGS_FILE: &str = "tests/fixtures/no-such-directory/config.json";

/// Runs the binary with `arguments`, with stdin at its end, and gives the exit code,
/// stdout and stderr.
fn run(arguments: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
        .args(arguments)
        .stdin(Stdio::null())
        .env_remove("RUST_LOG")
        .env_remove("RAGFLOW_BASE_URL")
        .env_remove("RAGFLOW_API_KEY")
        .env("RAGFLOW_CONFIG_PATH", NO_SETTINGS_FILE)
        .output()
        .expect("the binary starts");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    )
}

#[test]
fn version_prints_the_name_and_the_version() {
    for flag in ["--version", "-V"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, Some(0), "{flag}: {stderr}");
        assert_eq!(
            stdout,
            format!("ragflow-claude-mcp {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(stderr, "", "{flag}");
    }
}

#[test]
fn help_prints_the_commands() {
    for flag in ["--help", "-h"] {
        let (code, stdout, stderr) = run(&[flag]);
        assert_eq!(code, Some(0), "{flag}: {stderr}");
        let version = format!("ragflow-claude-mcp {}\n", env!("CARGO_PKG_VERSION"));
        assert!(stdout.starts_with(&version), "{flag}:\n{stdout}");
        for line in [
            "Usage:",
            "Serve the tools on stdio",
            "ragflow-claude-mcp setup",
            "Install the server into your agents",
            "ragflow-claude-mcp update",
            "Update the program to the newest release",
            "ragflow-claude-mcp --version",
            "ragflow-claude-mcp --help",
        ] {
            assert!(
                stdout.lines().any(|printed| printed.contains(line)),
                "{flag}: no line with '{line}':\n{stdout}"
            );
        }
        assert_eq!(stderr, "", "{flag}");
    }
}

#[test]
fn an_unknown_argument_prints_one_line_and_starts_no_server() {
    // A word, a flag, a command in another case and something that looks like a secret:
    // none is known, and the line is the fixed text, so the argument is not printed back.
    for argument in ["serve", "--port", "Setup", "secret-token-8f3a"] {
        let (code, stdout, stderr) = run(&[argument]);
        assert_eq!(code, Some(2), "{argument}");
        assert_eq!(stdout, "", "{argument}");
        assert_eq!(stderr, format!("{UNKNOWN_LINE}\n"), "{argument}");
        // A server that started would log so and, with stdin at its end, exit with 0.
        assert!(!stderr.contains("started on stdio"), "{argument}: {stderr}");
    }
}

/// An argument that is not text: a lone surrogate on Windows, a byte outside UTF-8 on
/// Unix. The binary must not panic on it (criterion 12.3).
#[cfg(windows)]
fn argument_that_is_not_text() -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(&[0xD800])
}

/// An argument that is not text: a byte outside UTF-8.
#[cfg(unix)]
fn argument_that_is_not_text() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![0xFF])
}

#[test]
fn an_argument_that_is_not_text_is_not_a_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
        .arg(argument_that_is_not_text())
        .stdin(Stdio::null())
        .output()
        .expect("the binary starts");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{UNKNOWN_LINE}\n")
    );
}

#[test]
fn setup_refuses_any_argument_with_one_line() {
    // An unknown flag, a flag without its value and a word that looks like a secret: none
    // is an option of `setup`, and the sentence is the fixed text, so the argument is not
    // printed back (criterion 5.8).
    for argument in ["--anything", "--bootstrap", "secret-token-8f3a"] {
        let (code, stdout, stderr) = run(&["setup", argument]);
        assert_eq!(code, Some(2), "{argument}");
        assert_eq!(stdout, "", "{argument}");
        assert_eq!(stderr, format!("{SETUP_BAD_ARGUMENT_LINE}\n"), "{argument}");
        assert!(!stderr.contains(argument), "{argument}: {stderr}");
    }
}

#[test]
fn setup_without_a_terminal_changes_nothing() {
    // stdin is null here, so there is no terminal to ask in: without `--bootstrap` the
    // installer says so and stops before it reads anything (criterion 5.7).
    let (code, stdout, stderr) = run(&["setup"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(stderr, format!("{NEEDS_TERMINAL_LINE}\n"));
    assert!(!stderr.contains("started on stdio"), "{stderr}");
}

#[test]
fn setup_of_the_install_command_without_a_terminal_reaches_its_install() {
    // `--bootstrap` is how the install command starts the installer, so the run goes past
    // the refusal above and reads the environment as the installer does (criterion 5.7).
    // Without `RAGFLOW_BASE_URL` and `RAGFLOW_API_KEY` there, and `run` sets neither, it
    // prints the command to run in a terminal window, like every refusal on stderr, and
    // gives the code 1.
    let (code, stdout, stderr) = run(&["setup", "--bootstrap", "v0.0.0"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(stderr, format!("{NEEDS_TERMINAL_LINE}\n"), "{stdout}");
    assert_eq!(stdout, "", "{stderr}");
    assert!(!stderr.contains("started on stdio"), "{stderr}");
}

/// A temporary home for the real binary: nothing of the real user is read or written. The
/// home folder, both AppData folders and the whole `PATH` are under the temporary folder.
struct TemporaryHome {
    folder: tempfile::TempDir,
    home: PathBuf,
}

impl TemporaryHome {
    /// The empty home, with the folders the installer looks in under it.
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("the temporary folder");
        let home = folder.path().join("home");
        for part in ["", "AppData/Local", "AppData/Roaming"] {
            let dir = if part.is_empty() {
                home.clone()
            } else {
                home.join(part)
            };
            std::fs::create_dir_all(dir).expect("a folder of the home");
        }
        std::fs::create_dir_all(folder.path().join("bin")).expect("the folder of PATH");
        Self { folder, home }
    }

    /// The profile folder of Claude Desktop, as `claude_desktop::profiles` finds it for
    /// the system of the test, with its configuration file: Claude Desktop is then the one
    /// agent the installer finds. It has no command of its own, so no real agent runs.
    fn claude_desktop(&self) -> PathBuf {
        let profile = if cfg!(windows) {
            self.home.join("AppData").join("Roaming").join("Claude")
        } else if cfg!(target_os = "macos") {
            self.home
                .join("Library")
                .join("Application Support")
                .join("Claude")
        } else {
            self.home.join(".config").join("Claude")
        };
        std::fs::create_dir_all(&profile).expect("the profile of Claude Desktop");
        let file = profile.join("claude_desktop_config.json");
        std::fs::write(
            &file,
            "{\n  \"mcpServers\": {\n    \"other\": {\n      \"command\": \"other\"\n    }\n  }\n}\n",
        )
        .expect("the configuration of Claude Desktop");
        file
    }

    /// The folders of this home as the binary sees them.
    fn dirs(&self) -> UserDirs {
        let mut dirs = UserDirs::new(Os::current(), &self.home);
        dirs.local_app_data = Some(self.home.join("AppData").join("Local"));
        dirs
    }

    /// Saves an install record that says the folder of the program is on `PATH` already,
    /// so that the installer does not put it there: on Windows that is the `PATH` value of
    /// the real user in the registry, which no test may touch. The record names no agent
    /// and no program, so for the installer this is a first install.
    fn settle_path(&self) -> RecordStore {
        let dirs = self.dirs();
        let store = RecordStore::locate(&dirs.location_input()).expect("the record folder");
        let mut record = InstallRecord::new();
        record.path_entry = Some(PathEntryInfo {
            added: false,
            value: dirs.program_folder(),
            created_value: false,
            trailing_separator: false,
        });
        store.save(&record).expect("the record is saved");
        store
    }

    /// The binary with `arguments`, without a terminal, on this home: the variables of
    /// the user folders, of `PATH` and of the settings name nothing of the real user.
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"));
        command
            .args(arguments)
            .stdin(Stdio::null())
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env_remove("HOMEDRIVE")
            .env_remove("HOMEPATH")
            .env("PATH", self.folder.path().join("bin"))
            .env("APPDATA", self.home.join("AppData").join("Roaming"))
            .env("LOCALAPPDATA", self.home.join("AppData").join("Local"))
            .env("RAGFLOW_NO_UPDATE_CHECK", "1");
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "RAGFLOW_CONFIG_PATH",
            "RUST_LOG",
            "RAGFLOW_BASE_URL",
            "RAGFLOW_API_KEY",
            "CF_ACCESS_CLIENT_ID",
            "CF_ACCESS_CLIENT_SECRET",
            "PROVIDER",
            "DSPY_MODEL",
            "LLM_BASE_URL",
            "OPENAI_API_KEY",
            "OPENROUTER_API_KEY",
        ] {
            command.env_remove(name);
        }
        command
    }

    /// A digest of every file and folder under the temporary folder.
    fn digest(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(Path::new(""), &mut hasher);
        hasher.finish()
    }

    fn hash(&self, relative: &Path, hasher: &mut DefaultHasher) {
        let Ok(read) = std::fs::read_dir(self.folder.path().join(relative)) else {
            return;
        };
        for entry in read {
            let path = entry.expect("an entry of the folder").path();
            let shown = path
                .strip_prefix(self.folder.path())
                .expect("under the temporary folder")
                .to_string_lossy()
                .into_owned();
            shown.hash(hasher);
            if path.is_dir() {
                self.hash(Path::new(&shown), hasher);
            } else {
                std::fs::read(&path).expect("a file").hash(hasher);
            }
        }
    }
}

/// The output of the binary with `arguments` on `home`, as exit code, stdout and stderr.
fn install_command(home: &TemporaryHome, arguments: &[&str]) -> (Option<i32>, String, String) {
    let output = home.command(arguments).output().expect("the binary starts");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    )
}

#[test]
fn the_install_command_without_the_ragflow_values_changes_nothing() {
    let home = TemporaryHome::new();
    home.claude_desktop();
    home.settle_path();
    let before = home.digest();
    let (code, stdout, stderr) = install_command(&home, &["setup", "--bootstrap", "v0.0.0"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(stderr, format!("{NEEDS_TERMINAL_LINE}\n"), "{stdout}");
    assert_eq!(stdout, "", "{stderr}");
    assert_eq!(home.digest(), before);
}

#[test]
fn the_install_command_with_the_ragflow_values_installs_and_checks() {
    let fake = FakeRagflow::start();
    let home = TemporaryHome::new();
    let config = home.claude_desktop();
    let store = home.settle_path();
    let dirs = home.dirs();
    let output = home
        .command(&["setup", "--bootstrap", "v0.0.0"])
        .env("RAGFLOW_BASE_URL", fake.base_url())
        .env("RAGFLOW_API_KEY", RAGFLOW_KEY)
        .output()
        .expect("the binary starts");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert_eq!(stderr, "", "{stdout}");

    // The two values of the environment are in the settings file (criterion 5.7), and
    // the key is in no line of the output (criterion 10.2).
    let settings_file = store.dir().join("config.json");
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings_file).expect("the settings file"))
            .expect("the settings file is JSON");
    assert_eq!(settings["RAGFLOW_BASE_URL"], fake.base_url());
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert!(!stdout.contains(RAGFLOW_KEY), "{stdout}");

    // The entry of Claude Desktop names the program and the settings file (criterion
    // 2.1), and the other server of the file stays.
    let entry: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&config).expect("the configuration of Claude Desktop"),
    )
    .expect("the configuration is JSON");
    let ragflow = &entry["mcpServers"]["ragflow"];
    assert_eq!(
        PathBuf::from(ragflow["command"].as_str().expect("the command")),
        dirs.program_path()
    );
    assert_eq!(
        PathBuf::from(
            ragflow["env"]["RAGFLOW_CONFIG_PATH"]
                .as_str()
                .expect("the settings file")
        ),
        settings_file
    );
    assert_eq!(entry["mcpServers"]["other"]["command"], "other");

    // The program is at its permanent place (criterion 9.4), and nothing was put on
    // `PATH`.
    assert!(std::fs::read(dirs.program_path()).is_ok());
    let on_path = std::fs::read_dir(home.folder.path().join("bin"))
        .expect("the folder of PATH")
        .count();
    assert_eq!(on_path, 0);

    // The check ran: the server of the entry answered through the fake RAGFlow, and the
    // step left to the user is named (criteria 7.5 and 7.6).
    assert!(stdout.contains(CLAUDE_DESKTOP_SET_UP), "{stdout}");
    assert!(stdout.contains("Restart Claude Desktop"), "{stdout}");
    assert!(
        !fake.requests_to("GET", "/api/v1/datasets").is_empty(),
        "{stdout}"
    );

    // The record names the release, the one agent that was found, and its check.
    let record = store.load().expect("the record loads").expect("a record");
    assert_eq!(
        record.release.as_ref().map(|release| release.as_str()),
        Some("v0.0.0")
    );
    assert_eq!(
        record.agents.keys().copied().collect::<Vec<_>>(),
        [AgentId::ClaudeDesktop]
    );
    assert!(record.agents[&AgentId::ClaudeDesktop].last_check.is_some());
}

/// A folder that stands for the home folder of the user, with the variables that say
/// where the record, the settings and the agents live. It is removed when dropped, and
/// its files tell whether a run changed anything.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-home-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the home folder of the test");
        Self(dir)
    }

    /// The binary with this home folder and the environment of `run`.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"));
        command
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("APPDATA", self.0.join("roaming"))
            .env_remove("RUST_LOG")
            .env_remove("RAGFLOW_BASE_URL")
            .env_remove("RAGFLOW_API_KEY")
            .env("RAGFLOW_CONFIG_PATH", NO_SETTINGS_FILE);
        command
    }

    /// Every file under the home folder, by its path from there.
    fn files(&self) -> Vec<String> {
        let mut found = Vec::new();
        list_files(&self.0, &self.0, &mut found);
        found.sort();
        found
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Collects the files under `dir` into `found`, by their paths from `root`.
fn list_files(root: &Path, dir: &Path, found: &mut Vec<String>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            list_files(root, &path, found);
        } else if let Ok(relative) = path.strip_prefix(root) {
            found.push(relative.display().to_string());
        }
    }
}

#[test]
fn update_without_a_terminal_changes_nothing() {
    // Criterion 8.4 of the spec `agent-setup` (task 8.1): stdin and stdout are pipes
    // here, so there is no terminal to ask in. `update` says what to run instead and
    // gives the code 1; nothing is read and nothing is changed, whichever internal
    // arguments it was given.
    let home = Home::new("update");
    let releases = home.0.join("releases");
    std::fs::create_dir_all(&releases).expect("an empty release folder");
    let release_dir = releases.display().to_string();
    for arguments in [
        vec!["update"],
        vec!["update", "--release-dir", release_dir.as_str()],
        vec![
            "update",
            "--restarted",
            "v9.9.9",
            "--updated-from",
            "v0.4.0",
        ],
    ] {
        let output = home
            .command()
            .args(&arguments)
            .stdin(Stdio::null())
            .output()
            .expect("the binary starts");
        let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
        let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
        assert_eq!(
            output.status.code(),
            Some(1),
            "{arguments:?}: {stdout}{stderr}"
        );
        // The refusal goes to stderr, as those of `setup` do.
        assert_eq!(stdout, "", "{arguments:?}");
        assert_eq!(
            stderr,
            format!("{UPDATE_NEEDS_TERMINAL_LINE}\n"),
            "{arguments:?}"
        );
        assert!(!stderr.contains("started on stdio"), "{arguments:?}");
    }
    // The home folder of the user is as it was: no file was made.
    assert_eq!(home.files(), Vec::<String>::new());
}

#[test]
fn update_refuses_any_argument_with_one_line() {
    // An unknown flag, `--bootstrap` (only the install command brings a program), a flag
    // without its value and a word that looks like a secret: none is an option of
    // `update`, and the sentence is the fixed text, so the argument is not printed back
    // (criterion 5.8; design.md §1).
    for arguments in [
        vec!["update", "--anything"],
        vec!["update", "--bootstrap", "v0.4.0"],
        vec!["update", "--restarted"],
        vec!["update", "secret-token-8f3a"],
    ] {
        let (code, stdout, stderr) = run(&arguments);
        assert_eq!(code, Some(2), "{arguments:?}");
        assert_eq!(stdout, "", "{arguments:?}");
        assert_eq!(
            stderr,
            format!("{UPDATE_BAD_ARGUMENT_LINE}\n"),
            "{arguments:?}"
        );
        for argument in &arguments[1..] {
            assert!(!stderr.contains(argument), "{arguments:?}: {stderr}");
        }
    }
}

#[test]
fn update_of_a_release_folder_that_is_no_folder_is_refused_first() {
    // As `setup` refuses it: on stderr, with the code 1, and before anything is read.
    let (code, stdout, stderr) = run(&[
        "update",
        "--release-dir",
        "tests/fixtures/no-such-release-folder",
    ]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "The release folder tests/fixtures/no-such-release-folder is not a folder on this \
         computer. Nothing was changed.\n"
    );
}
