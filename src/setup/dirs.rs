//! The folders of the user and of the agents, new in this crate (task 4.1 of
//! the spec `.kiro/specs/agent-setup`, design.md §3 "The folders of the
//! user"; criterion 9.5). Nothing is ported whole, but mmhmem (Apache-2.0)
//! reads the same variables in the type `ScanEnv` of its
//! `src/setup/adopt.rs` and finds the permanent place of the binary in its
//! `src/setup/adopt_table.rs`, which this file follows.
//!
//! [`UserDirs`] is the one place that reads the environment of the process
//! for the user folders and for the folders of the agents: the home folder,
//! `APPDATA`, `LOCALAPPDATA`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
//! `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `PATH`. [`UserDirs::from_process`] is
//! its only constructor that does; tests build one with [`UserDirs::new`] over
//! a temporary home and set the fields they need, so that no test works on
//! the real user folders or changes the environment of its process.
//!
//! The fixed places of the installer come from the same fields: the folder of
//! the program ([`UserDirs::program_folder`]) and the binary in it
//! ([`UserDirs::program_path`], criterion 9.4), and the folder of the settings
//! file, the record and the backups ([`UserDirs::state_folder`]), which
//! follows the location rules of [`crate::setup::record_store`], so that the
//! two modules name one and the same folder.

use std::path::PathBuf;

use crate::setup::record::{LocationError, LocationInput, Os};

/// The binary the installer installs, without its `.exe`.
const PROGRAM: &str = "ragflow-claude-mcp";

/// The folder of the program inside `%LOCALAPPDATA%\Programs` on Windows.
const PROGRAM_FOLDER: &str = "ragflow-mcp";

/// The folders of the user and of the agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    /// Which OS rules apply.
    pub os: Os,
    /// The user's home folder.
    pub home: PathBuf,
    /// `%APPDATA%` (Windows): the profile folder of Claude Desktop.
    pub appdata: Option<PathBuf>,
    /// `%LOCALAPPDATA%` (Windows): the profiles of the Store, the folder of
    /// the program and the folder of the settings file.
    pub local_app_data: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`: the config folder of OpenCode is in it.
    pub xdg_config_home: Option<PathBuf>,
    /// `XDG_STATE_HOME` (Linux): the folder of the settings file is in it.
    pub xdg_state_home: Option<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`: where Claude Code keeps its own settings.
    pub claude_config_dir: Option<PathBuf>,
    /// `CODEX_HOME`: the config folder of Codex.
    pub codex_home: Option<PathBuf>,
    /// The folders on the user's `PATH`, in order (empty when not known).
    pub user_path: Vec<PathBuf>,
}

impl UserDirs {
    /// The folders for the rules of `os` with only a home folder: every
    /// override is unset and `PATH` is empty.
    pub fn new(os: Os, home: impl Into<PathBuf>) -> Self {
        Self {
            os,
            home: home.into(),
            appdata: None,
            local_app_data: None,
            xdg_config_home: None,
            xdg_state_home: None,
            claude_config_dir: None,
            codex_home: None,
            user_path: Vec::new(),
        }
    }

    /// The folders of this process: the home folder through `etcetera`, as
    /// `record_store` finds it, and `APPDATA`, `LOCALAPPDATA`,
    /// `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`
    /// and `PATH` from the environment (a variable that is empty counts as
    /// unset). `None` when no home folder is known. The only constructor that
    /// reads the environment: only the real `ragflow-claude-mcp setup` works
    /// with it, and tests build their folders with [`UserDirs::new`].
    pub fn from_process() -> Option<Self> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Some(Self {
            os: Os::current(),
            home: etcetera::home_dir().ok()?,
            appdata: var("APPDATA"),
            local_app_data: var("LOCALAPPDATA"),
            xdg_config_home: var("XDG_CONFIG_HOME"),
            xdg_state_home: var("XDG_STATE_HOME"),
            claude_config_dir: var("CLAUDE_CONFIG_DIR"),
            codex_home: var("CODEX_HOME"),
            user_path: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
        })
    }

    /// `XDG_CONFIG_HOME`, or `~/.config` (the folder of OpenCode is in it).
    pub fn config_home(&self) -> PathBuf {
        self.xdg_config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// `CLAUDE_CONFIG_DIR`, or `~/.claude`.
    pub fn claude_config_dir(&self) -> PathBuf {
        self.claude_config_dir
            .clone()
            .unwrap_or_else(|| self.home.join(".claude"))
    }

    /// `CODEX_HOME`, or `~/.codex`.
    pub fn codex_home(&self) -> PathBuf {
        self.codex_home
            .clone()
            .unwrap_or_else(|| self.home.join(".codex"))
    }

    /// The folder of the program (criterion 9.4):
    /// `%LOCALAPPDATA%\Programs\ragflow-mcp` on Windows, `~/.local/bin` on
    /// Linux and macOS. Without `LOCALAPPDATA`, `~/AppData/Local` stands in,
    /// as it does for the folder of the record.
    pub fn program_folder(&self) -> PathBuf {
        match self.os {
            Os::Windows => self
                .local_app_data
                .clone()
                .unwrap_or_else(|| self.home.join("AppData").join("Local"))
                .join("Programs")
                .join(PROGRAM_FOLDER),
            Os::Linux | Os::MacOs => self.home.join(".local").join("bin"),
        }
    }

    /// The installed binary: [`UserDirs::program_folder`] with
    /// `ragflow-claude-mcp.exe` on Windows and `ragflow-claude-mcp` elsewhere.
    pub fn program_path(&self) -> PathBuf {
        let name = if self.os == Os::Windows {
            format!("{PROGRAM}.exe")
        } else {
            PROGRAM.to_owned()
        };
        self.program_folder().join(name)
    }

    /// The inputs of the location rules of the record, built from these
    /// folders: the same home folder, the same `XDG_STATE_HOME` and the same
    /// `LOCALAPPDATA`.
    pub fn location_input(&self) -> LocationInput {
        let text = |dir: &Option<PathBuf>| dir.as_ref().map(|p| p.as_os_str().to_os_string());
        LocationInput {
            os: self.os,
            home: Some(self.home.clone()),
            xdg_state_home: text(&self.xdg_state_home),
            local_app_data: text(&self.local_app_data),
        }
    }

    /// The folder of the settings file, of the record and of the backups
    /// (design.md §3): `ragflow-mcp` under `%LOCALAPPDATA%` on Windows, under
    /// `~/Library/Application Support` on macOS and under `XDG_STATE_HOME`
    /// (else `~/.local/state`) on Linux, by the rules of `record_store`. An
    /// error needs no home folder, which this type always has.
    pub fn state_folder(&self) -> Result<PathBuf, LocationError> {
        self.location_input().resolve()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules of Windows with both AppData folders, as `TestHome` builds
    /// them under the home folder.
    fn windows(home: impl Into<PathBuf>) -> UserDirs {
        let home = home.into();
        let mut dirs = UserDirs::new(Os::Windows, home.clone());
        dirs.appdata = Some(home.join("AppData").join("Roaming"));
        dirs.local_app_data = Some(home.join("AppData").join("Local"));
        dirs
    }

    #[test]
    fn new_has_only_a_home_and_the_default_folders_follow_from_it() {
        let home = PathBuf::from("/home/u");
        let dirs = UserDirs::new(Os::Linux, home.clone());
        assert_eq!(dirs.os, Os::Linux);
        assert_eq!(dirs.home, home);
        assert_eq!(dirs.appdata, None);
        assert_eq!(dirs.local_app_data, None);
        assert_eq!(dirs.xdg_config_home, None);
        assert_eq!(dirs.xdg_state_home, None);
        assert_eq!(dirs.claude_config_dir, None);
        assert_eq!(dirs.codex_home, None);
        assert!(dirs.user_path.is_empty());
        assert_eq!(dirs.config_home(), home.join(".config"));
        assert_eq!(dirs.claude_config_dir(), home.join(".claude"));
        assert_eq!(dirs.codex_home(), home.join(".codex"));
    }

    #[test]
    fn an_override_wins_over_the_folder_under_the_home() {
        let mut dirs = UserDirs::new(Os::MacOs, "/Users/u");
        dirs.xdg_config_home = Some(PathBuf::from("/xdg/config"));
        dirs.claude_config_dir = Some(PathBuf::from("/x/claude"));
        dirs.codex_home = Some(PathBuf::from("/x/codex"));
        assert_eq!(dirs.config_home(), PathBuf::from("/xdg/config"));
        assert_eq!(dirs.claude_config_dir(), PathBuf::from("/x/claude"));
        assert_eq!(dirs.codex_home(), PathBuf::from("/x/codex"));
        // The other rules of the OS do not change the overrides.
        dirs.os = Os::Windows;
        assert_eq!(dirs.codex_home(), PathBuf::from("/x/codex"));
    }

    #[test]
    fn the_program_is_under_local_app_data_on_windows_and_in_local_bin_elsewhere() {
        let local = PathBuf::from(r"C:\Users\u")
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("ragflow-mcp");
        let dirs = windows(r"C:\Users\u");
        assert_eq!(dirs.program_folder(), local);
        assert_eq!(dirs.program_path(), local.join("ragflow-claude-mcp.exe"));
        // Without LOCALAPPDATA the folder is under the home, as for the record.
        let bare = UserDirs::new(Os::Windows, r"C:\Users\u");
        assert_eq!(bare.program_folder(), local);
        assert_eq!(bare.program_path(), dirs.program_path());
        // An override elsewhere is honoured.
        let mut elsewhere = windows(r"C:\Users\u");
        elsewhere.local_app_data = Some(PathBuf::from(r"D:\Apps"));
        assert_eq!(
            elsewhere.program_folder(),
            PathBuf::from(r"D:\Apps")
                .join("Programs")
                .join("ragflow-mcp")
        );
        for os in [Os::Linux, Os::MacOs] {
            let dirs = UserDirs::new(os, "/home/u");
            let bin = PathBuf::from("/home/u").join(".local").join("bin");
            assert_eq!(dirs.program_folder(), bin);
            assert_eq!(dirs.program_path(), bin.join("ragflow-claude-mcp"));
            // LOCALAPPDATA is a variable of Windows only.
            let mut with_local = dirs.clone();
            with_local.local_app_data = Some(PathBuf::from(r"C:\Users\u\AppData\Local"));
            assert_eq!(with_local.program_folder(), bin);
        }
    }

    #[test]
    fn the_state_folder_follows_the_rules_of_the_record() {
        // Linux: XDG_STATE_HOME when it is absolute, else ~/.local/state.
        let mut linux = UserDirs::new(Os::Linux, "/home/u");
        let home_state = PathBuf::from("/home/u")
            .join(".local")
            .join("state")
            .join("ragflow-mcp");
        assert_eq!(linux.state_folder(), Ok(home_state.clone()));
        linux.xdg_state_home = Some(PathBuf::from("relative/state"));
        assert_eq!(linux.state_folder(), Ok(home_state));
        linux.xdg_state_home = Some(PathBuf::from("/xdg/state"));
        assert_eq!(
            linux.location_input().resolve(),
            Ok(PathBuf::from("/xdg/state").join("ragflow-mcp"))
        );
        assert_eq!(linux.state_folder(), linux.location_input().resolve());
        // macOS: ~/Library/Application Support.
        let mac = UserDirs::new(Os::MacOs, "/Users/u");
        assert_eq!(
            mac.state_folder(),
            Ok(PathBuf::from("/Users/u")
                .join("Library")
                .join("Application Support")
                .join("ragflow-mcp"))
        );
        // Windows: %LOCALAPPDATA%, else ~/AppData/Local.
        let under_local = PathBuf::from(r"C:\Users\u")
            .join("AppData")
            .join("Local")
            .join("ragflow-mcp");
        assert_eq!(
            windows(r"C:\Users\u").state_folder(),
            Ok(under_local.clone())
        );
        assert_eq!(
            UserDirs::new(Os::Windows, r"C:\Users\u").state_folder(),
            Ok(under_local)
        );
        let mut elsewhere = windows(r"C:\Users\u");
        elsewhere.local_app_data = Some(PathBuf::from(r"D:\Apps"));
        assert_eq!(
            elsewhere.state_folder(),
            Ok(PathBuf::from(r"D:\Apps").join("ragflow-mcp"))
        );
    }

    #[test]
    fn the_program_and_the_record_live_in_different_folders() {
        for os in [Os::Windows, Os::Linux, Os::MacOs] {
            let dirs = UserDirs::new(os, "/home/u");
            assert_ne!(dirs.program_folder(), dirs.state_folder().unwrap());
            assert!(dirs.state_folder().unwrap().ends_with("ragflow-mcp"));
        }
    }

    #[test]
    fn from_process_follows_the_rules_of_this_os_and_of_the_record() {
        // Nothing here changes the environment of the process.
        let current = if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        };
        let Some(dirs) = UserDirs::from_process() else {
            // No home folder: the record cannot find one either.
            assert_eq!(LocationInput::from_process().home, None);
            return;
        };
        assert_eq!(dirs.os, current);
        assert!(dirs.home.is_absolute(), "{}", dirs.home.display());
        let path: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        assert_eq!(dirs.user_path, path);
        // The settings file and the record live where `record_store` says.
        assert_eq!(dirs.state_folder(), LocationInput::from_process().resolve());
        assert!(dirs.program_path().is_absolute());
    }
}
