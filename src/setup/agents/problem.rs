//! Agent planning problems and the per-file change chain, ported from mmhmem
//! (`src/setup/agents/problem.rs` of that project, Apache-2.0; task 4.1).
//! Spec: `.kiro/specs/agent-setup`, design.md §6 and §7; Requirement 4
//! (criteria 4.1, 4.2 and 4.6).
//!
//! An [`AgentProblem`] skips one agent and names files and fixed reasons,
//! never file contents; the other agents go on (criterion 4.2). [`FileChain`]
//! gives planners the "chained per file" rule of `plan.rs`: every change's
//! `before` is the previous change's `after` for the same file, or the bytes
//! on disk for the first one.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::setup::edit::json::JsonEditError;
use crate::setup::edit::toml::TomlEditError;
use crate::setup::plan::Change;

/// Why one agent cannot be planned. The other agents go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentProblem {
    /// A file could not be read.
    Unreadable {
        /// The file.
        file: PathBuf,
        /// The OS error kind (`InvalidData`: not UTF-8 text).
        kind: io::ErrorKind,
    },
    /// A JSON/JSONC file does not parse or cannot take the edit.
    Json {
        /// The file.
        file: PathBuf,
        /// What is wrong (never contains file text).
        error: JsonEditError,
    },
    /// A TOML file does not parse or cannot take the edit.
    Toml {
        /// The file.
        file: PathBuf,
        /// What is wrong (never contains file text).
        error: TomlEditError,
    },
    /// The server's entry is in more than one file the agent loads
    /// (OpenCode's `opencode.json` and `opencode.jsonc`); the user keeps one.
    DuplicateEntry {
        /// The files holding an entry.
        files: Vec<PathBuf>,
    },
    /// More than one profile was found (Claude Desktop); the user picks one.
    SeveralProfiles {
        /// The profile folders.
        profiles: Vec<PathBuf>,
    },
}

/// `a, b, c` for a list of paths.
fn list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for AgentProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { file, kind } if *kind == io::ErrorKind::InvalidData => {
                write!(f, "{} is not UTF-8 text", file.display())
            }
            Self::Unreadable { file, kind } => {
                write!(f, "{} could not be read ({kind})", file.display())
            }
            Self::Json { file, error } => write!(f, "{}: {error}", file.display()),
            Self::Toml { file, error } => write!(f, "{}: {error}", file.display()),
            Self::DuplicateEntry { files } => write!(
                f,
                "ragflow is set up in more than one file: {}; keep only one",
                list(files)
            ),
            Self::SeveralProfiles { profiles } => write!(
                f,
                "more than one profile was found: {}; choose one",
                list(profiles)
            ),
        }
    }
}

impl std::error::Error for AgentProblem {}

/// Reads a whole file; `Ok(None)` when it does not exist.
pub fn read_optional(file: &Path) -> Result<Option<Vec<u8>>, AgentProblem> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(AgentProblem::Unreadable {
            file: file.to_path_buf(),
            kind: e.kind(),
        }),
    }
}

/// One agent's planned changes, chained per file (see `plan.rs`).
///
/// Ask [`FileChain::bytes`] or [`FileChain::text`] for a file's current
/// content (the last planned `after`, else the disk), build the change from
/// it, then [`FileChain::push`] it.
#[derive(Debug, Default)]
pub struct FileChain {
    current: BTreeMap<PathBuf, Option<Vec<u8>>>,
    changes: Vec<Change>,
}

impl FileChain {
    /// An empty chain.
    pub fn new() -> Self {
        Self::default()
    }

    /// The file's bytes as the next change will see them (`None`: absent).
    pub fn bytes(&mut self, file: &Path) -> Result<Option<Vec<u8>>, AgentProblem> {
        if let Some(bytes) = self.current.get(file) {
            return Ok(bytes.clone());
        }
        let bytes = read_optional(file)?;
        self.current.insert(file.to_path_buf(), bytes.clone());
        Ok(bytes)
    }

    /// As [`FileChain::bytes`], decoded as UTF-8 text.
    pub fn text(&mut self, file: &Path) -> Result<Option<String>, AgentProblem> {
        self.bytes(file)?
            .map(|bytes| {
                String::from_utf8(bytes).map_err(|_| AgentProblem::Unreadable {
                    file: file.to_path_buf(),
                    kind: io::ErrorKind::InvalidData,
                })
            })
            .transpose()
    }

    /// Adds a change; its `after` becomes the file's current content.
    ///
    /// A change whose `before` is not what the chain holds for its file is not refused
    /// here: the check of a plan before the first write does that (`plan_check`), and the
    /// agent is skipped.
    pub fn push(&mut self, change: Change) {
        self.current
            .insert(change.file.clone(), change.after.clone());
        self.changes.push(change);
    }

    /// The changes so far, in order.
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// The changes, in order.
    pub fn into_changes(self) -> Vec<Change> {
        self.changes
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::setup::agents::doubles::TestHome;
    use crate::setup::edit::toml::TomlEditError;
    use crate::setup::plan::Action;
    use crate::setup::record::{AgentId, Os, Scope, Target};

    /// A change that replaces the whole file `file` with `after`.
    fn replace(id: Scope, file: &Path, before: Option<Vec<u8>>, after: &[u8]) -> Change {
        Change {
            scope: id,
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
            after: Some(after.to_vec()),
            owner_only: false,
            hide_diff: false,
            missing_parents: None,
            summary: String::from("a change of the test"),
        }
    }

    /// Appends `line` to the file as the chain sees it.
    fn append(
        chain: &mut FileChain,
        id: Scope,
        file: &Path,
        line: &str,
    ) -> Result<Change, AgentProblem> {
        let before = chain.bytes(file)?;
        let mut after = before.clone().unwrap_or_default();
        after.extend_from_slice(line.as_bytes());
        Ok(replace(id, file, before, &after))
    }

    /// Appends `line` to the file as the chain sees it, and adds the change.
    fn push_line(chain: &mut FileChain, id: Scope, file: &Path, line: &str) -> Change {
        let change = append(chain, id, file, line).expect("readable");
        chain.push(change.clone());
        change
    }

    #[test]
    fn file_chain_reports_unreadable_and_non_text_files() {
        let home = TestHome::new(Os::Linux);
        let mut chain = FileChain::new();
        assert_eq!(chain.bytes(&home.home().join("absent")).unwrap(), None);
        let binary = home.home().join("bin.dat");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        let err = chain.text(&binary).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("{} is not UTF-8 text", binary.display())
        );
        assert!(
            matches!(err, AgentProblem::Unreadable { kind, .. } if kind == io::ErrorKind::InvalidData)
        );
        let dir_err = read_optional(home.home()).unwrap_err();
        assert!(matches!(dir_err, AgentProblem::Unreadable { .. }));
        let shown = dir_err.to_string();
        assert!(
            shown.starts_with(&format!("{} could not be read (", home.home().display())),
            "{shown}"
        );
    }

    #[test]
    fn a_chain_reads_a_file_once_and_sees_the_last_planned_bytes() {
        let home = TestHome::new(Os::Linux);
        let file = home.write(&["notes", "a.txt"], "start\n");
        let scope = Scope::Agent(AgentId::Codex);
        let mut chain = FileChain::new();
        let first = push_line(&mut chain, scope, &file, "one\n");
        let second = push_line(&mut chain, scope, &file, "two\n");
        let changes = [first.clone(), second.clone()];
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].before.as_deref(), Some(&b"start\n"[..]));
        assert_eq!(changes[0].after.as_deref(), Some(&b"start\none\n"[..]));
        // The second change starts where the first ended, not at the disk.
        assert_eq!(changes[1].before, changes[0].after);
        assert_eq!(changes[1].after.as_deref(), Some(&b"start\none\ntwo\n"[..]));
        // The chain holds the same changes, in order, and the planned bytes.
        assert_eq!(chain.changes(), changes);
        assert_eq!(chain.bytes(&file).unwrap(), changes[1].after);
        assert_eq!(
            chain.text(&file).unwrap().as_deref(),
            Some("start\none\ntwo\n")
        );
        // Nothing was written.
        assert_eq!(std::fs::read(&file).unwrap(), b"start\n");
        assert_eq!(chain.into_changes(), changes);
        // Two files are chained apart.
        let other = home.home().join("b.txt");
        let mut chain = FileChain::new();
        push_line(&mut chain, scope, &file, "x");
        let other_change = push_line(&mut chain, scope, &other, "y");
        assert_eq!(other_change.before, None);
        assert_eq!(other_change.action, Action::Add);
        assert_eq!(chain.bytes(&other).unwrap().as_deref(), Some(&b"y"[..]));
        assert_eq!(chain.text(&file).unwrap().as_deref(), Some("start\nx"));
        // An empty chain has nothing.
        assert!(FileChain::new().changes().is_empty());
        assert!(FileChain::default().into_changes().is_empty());
    }

    #[test]
    fn agent_problems_name_files_never_contents() {
        let file = PathBuf::from("settings.json");
        let problem = AgentProblem::Json {
            file: file.clone(),
            error: JsonEditError::RootNotObject,
        };
        assert_eq!(
            problem.to_string(),
            "settings.json: the top-level JSON value is not an object"
        );
        let toml = AgentProblem::Toml {
            file: PathBuf::from("config.toml"),
            error: TomlEditError::Syntax { line: 3, column: 1 },
        };
        assert_eq!(
            toml.to_string(),
            "config.toml: invalid TOML at line 3, column 1"
        );
        let dup = AgentProblem::DuplicateEntry {
            files: vec![
                PathBuf::from("opencode.json"),
                PathBuf::from("opencode.jsonc"),
            ],
        };
        assert_eq!(
            dup.to_string(),
            "ragflow is set up in more than one file: opencode.json, opencode.jsonc; keep only one"
        );
        let one = AgentProblem::DuplicateEntry {
            files: vec![PathBuf::from("opencode.jsonc")],
        };
        assert_eq!(
            one.to_string(),
            "ragflow is set up in more than one file: opencode.jsonc; keep only one"
        );
        let profiles = AgentProblem::SeveralProfiles {
            profiles: vec![PathBuf::from("a"), PathBuf::from("b")],
        };
        assert_eq!(
            profiles.to_string(),
            "more than one profile was found: a, b; choose one"
        );
    }
}
