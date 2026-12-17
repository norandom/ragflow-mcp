//! The sentences of the command `ragflow-claude-mcp update` and of the rerun of the install
//! command (task 8.1 of the spec `.kiro/specs/agent-setup`; design.md §11 "`update`";
//! criteria 8.1 to 8.4). Ported after mmhmem, `src/setup/ui/text_update.rs` of that project
//! (Apache-2.0), with the sentences of the design of this crate.
//!
//! The same rules as in `super::text`: plain words, one paragraph, no key and no path of a
//! machine; a constant with a `{placeholder}` is filled by the function next to it. [`ALL`]
//! lists every text of this module, and the tests of the entry (`super`) that check those
//! rules for `super::text` run over it too. The refusals of the release chain are those of
//! `crate::setup::release_error`; `Nothing was changed.` and `Done.` are
//! `super::text::NOTHING_CHANGED` and `super::text::DONE`.

/// An argument that is not an option of `update` (criterion 5.8; design.md §1): the command
/// takes no option a user needs. Printed with the exit code 2.
pub const BAD_ARGUMENT: &str = "ragflow-claude-mcp update does not take any options. \
    Just run: ragflow-claude-mcp update";

/// `update` without a terminal (criterion 8.4): nothing was read and nothing was changed;
/// the sentence names what to run instead.
pub const NEEDS_TERMINAL: &str = "ragflow-claude-mcp update asks before it changes anything, \
    and there is no terminal window here to ask in, so nothing was changed. To update, open \
    a terminal window and run: ragflow-claude-mcp update";

/// There is no install record, so there is no program and no agent to update: the exit
/// code 1.
pub const NOT_SET_UP: &str = "ragflow-claude-mcp is not set up on this computer yet, so \
    there is nothing to update and nothing was changed. To install it, run: \
    ragflow-claude-mcp setup";

/// The first line of the command (design.md §11).
pub const CHECKING_NEWEST: &str = "Looking for a newer release...";

/// The newest release could not be looked up: nothing was changed and the exit code is 1.
pub const NEWEST_UNKNOWN: &str = "Could not look for a newer release (no internet connection, \
    or the release server did not answer), so nothing was changed. Please try again later.";

/// The newest stable release is the installed one (criterion 8.1): the exit code 0. Contains
/// `{version}`; see [`up_to_date`].
pub const UP_TO_DATE: &str = "ragflow-claude-mcp {version} is up to date. Nothing was changed.";

/// The installed and the newest release (design.md §11). Contains `{installed}` and
/// `{newest}`; see [`available`].
pub const AVAILABLE: &str = "ragflow-claude-mcp {installed} is installed. {newest} is available.";

/// The rerun of the install command: the installed release, and the one the command
/// brings, which is already on this computer. Contains `{installed}` and `{newest}`; see
/// [`brought`].
pub const BROUGHT: &str =
    "ragflow-claude-mcp {installed} is installed. This install command brings {newest}.";

/// What the update leaves alone (design.md §11).
pub const KEEPS_SETTINGS: &str = "Your settings and your agents stay as they are.";

/// The one question of the update (criterion 8.3): Enter is yes, `n` or the end of the
/// input is no.
pub const PROMPT_UPDATE: &str = "Update now? [Y/n]";

/// An answer that is neither yes nor no: the same question comes again.
pub const BAD_ANSWER: &str = "Please answer y for yes or n for no, then press enter.";

/// Said without ending the line, so that the progress line and the note of the verification
/// follow on it. Contains `{version}`; see [`downloading`].
pub const DOWNLOADING: &str = "Downloading {version} ...";

/// The release passed the signature and the checksum (design.md §11; Requirement 3).
pub const VERIFIED: &str = "signature and checksum OK.";

/// The first line of the run the new program starts with: it checks the agents again
/// (criterion 8.2). Contains `{version}`; see [`updated_checking`].
pub const UPDATED_CHECKING: &str = "Updated to {version}. Checking your agents...";

/// The program was replaced, but the new one could not be started: the exit code 1. The
/// agents are not checked until the user does what the sentence says. Contains `{version}`
/// and `{reason}`; see [`restart_failed`].
pub const RESTART_FAILED: &str = "ragflow-claude-mcp was updated to {version}, but the new \
    program could not be started ({reason}). Your settings and your agents stay as they \
    are. To check your agents, run ragflow-claude-mcp setup and choose Check again.";

/// Fills the `{key}` placeholders of `template` with their values.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(template.to_owned(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}

/// [`UP_TO_DATE`] with `version` in place of `{version}`.
pub fn up_to_date(version: &str) -> String {
    fill(UP_TO_DATE, &[("version", version)])
}

/// [`AVAILABLE`] with `installed` and `newest` in place of their placeholders:
/// `ragflow-claude-mcp v0.4.0 is installed. v0.4.1 is available.`
pub fn available(installed: &str, newest: &str) -> String {
    fill(AVAILABLE, &[("installed", installed), ("newest", newest)])
}

/// [`BROUGHT`] with `installed` and `newest` in place of their placeholders:
/// `ragflow-claude-mcp v0.4.0 is installed. This install command brings v0.5.0.`
pub fn brought(installed: &str, newest: &str) -> String {
    fill(BROUGHT, &[("installed", installed), ("newest", newest)])
}

/// [`DOWNLOADING`] with `version` in place of `{version}`.
pub fn downloading(version: &str) -> String {
    fill(DOWNLOADING, &[("version", version)])
}

/// [`UPDATED_CHECKING`] with `version` in place of `{version}`.
pub fn updated_checking(version: &str) -> String {
    fill(UPDATED_CHECKING, &[("version", version)])
}

/// [`RESTART_FAILED`] with `version` and `reason` in place of their placeholders. `reason`
/// is the kind of the error and never a path.
pub fn restart_failed(version: &str, reason: &str) -> String {
    fill(RESTART_FAILED, &[("version", version), ("reason", reason)])
}

/// Every text of this module, for the tests that check the rules of the module docs. A text
/// that is added goes in here too.
pub const ALL: &[&str] = &[
    BAD_ARGUMENT,
    NEEDS_TERMINAL,
    NOT_SET_UP,
    CHECKING_NEWEST,
    NEWEST_UNKNOWN,
    UP_TO_DATE,
    AVAILABLE,
    BROUGHT,
    KEEPS_SETTINGS,
    PROMPT_UPDATE,
    BAD_ANSWER,
    DOWNLOADING,
    VERIFIED,
    UPDATED_CHECKING,
    RESTART_FAILED,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sentences_of_the_design_are_exact() {
        assert_eq!(CHECKING_NEWEST, "Looking for a newer release...");
        assert_eq!(
            available("v0.4.0", "v0.4.1"),
            "ragflow-claude-mcp v0.4.0 is installed. v0.4.1 is available."
        );
        assert_eq!(
            brought("v0.4.0", "v0.5.0"),
            "ragflow-claude-mcp v0.4.0 is installed. This install command brings v0.5.0."
        );
        assert_eq!(
            KEEPS_SETTINGS,
            "Your settings and your agents stay as they are."
        );
        assert_eq!(PROMPT_UPDATE, "Update now? [Y/n]");
        assert_eq!(VERIFIED, "signature and checksum OK.");
        assert_eq!(super::super::text::NOTHING_CHANGED, "Nothing was changed.");
    }

    #[test]
    fn the_sentences_with_arguments_are_filled() {
        assert_eq!(
            up_to_date("v0.4.1"),
            "ragflow-claude-mcp v0.4.1 is up to date. Nothing was changed."
        );
        assert_eq!(downloading("v9.9.9"), "Downloading v9.9.9 ...");
        assert_eq!(
            updated_checking("v9.9.9"),
            "Updated to v9.9.9. Checking your agents..."
        );
        assert_eq!(
            restart_failed("v9.9.9", "permission denied"),
            "ragflow-claude-mcp was updated to v9.9.9, but the new program could not be \
             started (permission denied). Your settings and your agents stay as they are. To \
             check your agents, run ragflow-claude-mcp setup and choose Check again."
        );
        // The three sentences end with what to run instead, as those of `setup` do.
        assert!(NEEDS_TERMINAL.ends_with("run: ragflow-claude-mcp update"));
        assert!(BAD_ARGUMENT.ends_with("Just run: ragflow-claude-mcp update"));
        assert!(NOT_SET_UP.ends_with("run: ragflow-claude-mcp setup"));
        assert!(!NEEDS_TERMINAL.contains("setup"), "{NEEDS_TERMINAL}");
        for sentence in [NEWEST_UNKNOWN, BAD_ANSWER] {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
    }

    #[test]
    fn every_text_is_listed() {
        assert_eq!(ALL.len(), 15);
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
