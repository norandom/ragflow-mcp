//! The sentences of the action Remove of `setup` (task 8.2 of the spec
//! `.kiro/specs/agent-setup`; criteria 8.5 to 8.8). Adapted after mmhmem,
//! `src/setup/ui/text_remove.rs` of that project (Apache-2.0), with the question about the
//! settings file of this crate.
//!
//! The same rules as in `super::text`: plain words, one paragraph, no key and no path of a
//! machine; a constant with a `{placeholder}` is filled by the function next to it. [`ALL`]
//! lists every text of this module.

use crate::setup::agents::AgentId;

/// The title of the screen of the removal.
pub const TITLE: &str = "Remove what setup added";

/// What the removal takes out (criterion 8.5): the first line of its screen.
pub const INTRO: &str = "This takes out everything setup added: the ragflow entry in each of \
    your agents, the ragflow-claude-mcp program and its place on your PATH. Your other \
    settings stay as they are.";

/// Contains `{folder}`.
pub const CHANGE_PATH: &str = "Take {folder} out of your PATH again (setup added it)";

pub const CHANGE_PROGRAM: &str = "Delete the ragflow-claude-mcp program";

pub const CHANGE_PROGRAM_RUNNING: &str = "Delete the ragflow-claude-mcp program (it is running \
    now, so it is deleted as soon as setup closes)";

pub const CHANGE_SETTINGS: &str = "Delete your settings file, with your RAGFlow address and keys";

pub const RECORD_FILE: &str = "Delete the list setup keeps of what it installed";

/// The question about the settings file (criterion 8.6), word for word.
pub const ASK_SETTINGS: &str =
    "Delete your settings file too? It holds your RAGFlow address and keys. [y/N]";

pub const KEEP_SETTINGS: &str = "Your settings file stays.";

pub const DELETE_SETTINGS: &str = "Your settings file is deleted too.";

pub const LEGEND: &str =
    "y delete your settings file too · n keep it · enter see the review · esc back · q quit";

pub const HELP: &str = "y = delete your settings file too, n = keep it, Enter = see the \
    review, b = back, q = quit.";

/// Contains `{file}` and `{reason}`.
pub const FILE_UNREADABLE: &str =
    "{file} could not be read ({reason}), so its ragflow entry was left as it is";

pub const KEPT_FOR_SKIPPED: &str = "The ragflow-claude-mcp program and the list of what setup \
    installed were kept, because not every agent could be cleaned up. Fix the file named \
    above, then run ragflow-claude-mcp setup and choose Remove again.";

/// Contains `{agent}`.
pub const KEPT_IN_USE: &str = "The ragflow-claude-mcp program could not be deleted yet, \
    because {agent} still has the server running. So the program, its place on your PATH and \
    the list of what setup installed were kept; your agents no longer start \
    ragflow-claude-mcp. Close that agent, then run ragflow-claude-mcp setup and choose Remove \
    again.";

pub const RECORD_DELETED: &str = "Deleted the list of what setup installed.";

/// Contains `{dir}`.
pub const BACKUPS_KEPT: &str = "Copies of your settings from before the removal are kept in \
    {dir}, in case you need them. You can delete that folder.";

/// Contains `{reason}`.
pub const RECORD_FAILED: &str = "The list of what setup installed could not be deleted ({reason}). Everything else was \
    removed.";

pub const REMOVED: &str = "ragflow-claude-mcp was removed.";

pub const PROGRAM_LATER: &str = "The ragflow-claude-mcp program is deleted as soon as setup \
    closes.";

/// Contains `{name}`: a program that is not one of the agents.
pub const ANOTHER_PROGRAM: &str = "another program ({name})";

fn fill(template: &str, key: &str, value: &str) -> String {
    template.replace(&format!("{{{key}}}"), value)
}

/// The review line of the `PATH` removal.
pub fn change_path(folder: &str) -> String {
    fill(CHANGE_PATH, "folder", folder)
}

/// "<file> could not be read (<reason>), so …".
pub fn file_unreadable(file: &str, reason: &str) -> String {
    fill(FILE_UNREADABLE, "file", file).replace("{reason}", reason)
}

/// Who has the server running keeps the program.
pub fn kept_in_use(agent: &str) -> String {
    fill(KEPT_IN_USE, "agent", agent)
}

/// Where the backups of the removal are.
pub fn backups_kept(dir: &str) -> String {
    fill(BACKUPS_KEPT, "dir", dir)
}

/// The record could not be deleted.
pub fn record_failed(reason: &str) -> String {
    fill(RECORD_FAILED, "reason", reason)
}

/// A program that is not one of the agents.
pub fn another_program(name: &str) -> String {
    fill(ANOTHER_PROGRAM, "name", name)
}

/// The agent a program stands for, as [`crate::setup::running::run_by`] names it, else
/// another program.
pub fn agent_of(program: &str) -> String {
    match program {
        "claude" => AgentId::ClaudeCode.label().to_owned(),
        "claude-desktop" => AgentId::ClaudeDesktop.label().to_owned(),
        "codex" => AgentId::Codex.label().to_owned(),
        "opencode" => AgentId::OpenCode.label().to_owned(),
        "agy" | "antigravity" => AgentId::Antigravity.label().to_owned(),
        other => another_program(other),
    }
}

/// Every text above (for the tests of the texts).
pub const ALL: &[&str] = &[
    TITLE,
    INTRO,
    CHANGE_PATH,
    CHANGE_PROGRAM,
    CHANGE_PROGRAM_RUNNING,
    CHANGE_SETTINGS,
    RECORD_FILE,
    ASK_SETTINGS,
    KEEP_SETTINGS,
    DELETE_SETTINGS,
    LEGEND,
    HELP,
    FILE_UNREADABLE,
    KEPT_FOR_SKIPPED,
    KEPT_IN_USE,
    RECORD_DELETED,
    BACKUPS_KEPT,
    RECORD_FAILED,
    REMOVED,
    PROGRAM_LATER,
    ANOTHER_PROGRAM,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_about_the_settings_file_is_the_one_of_criterion_8_6() {
        assert_eq!(
            ASK_SETTINGS,
            "Delete your settings file too? It holds your RAGFlow address and keys. [y/N]"
        );
    }

    #[test]
    fn a_program_names_its_agent() {
        assert_eq!(agent_of("claude"), "Claude Code");
        assert_eq!(agent_of("claude-desktop"), "Claude Desktop");
        assert_eq!(agent_of("codex"), "Codex");
        assert_eq!(agent_of("opencode"), "OpenCode");
        assert_eq!(agent_of("agy"), "Antigravity");
        assert_eq!(agent_of("node"), "another program (node)");
    }

    #[test]
    fn every_text_is_listed() {
        assert_eq!(ALL.len(), 21);
        for text in ALL {
            assert!(!text.is_empty(), "an empty text is listed");
            // Each listed text is one of the constants: none holds a line break.
            assert!(!text.contains(['\n', '\r']), "{text:?}");
        }
        assert_eq!(
            ALL.iter().filter(|text| text.contains('{')).count(),
            6,
            "the texts with a placeholder"
        );
    }
}
