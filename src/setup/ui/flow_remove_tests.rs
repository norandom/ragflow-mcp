//! Tests of the removal (task 8.2 of the spec `agent-setup`; criteria 8.5 to 8.8).
//! Adapted after mmhmem, `src/setup/ui/flow_remove_tests.rs` of that project (Apache-2.0):
//! whole removals after whole installs on a temporary home, where what stays is compared
//! with what was there before the install.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::setup::ui::fixtures::{Fx, at, install, with_clis};
use crate::setup::ui::flow::HomeAction;
use crate::setup::user_path::{FakeUserPath, PathValue};

/// The five files the install changes, as they are before it: each holds a server
/// of the user.
fn before_install(fx: &Fx) -> Vec<(PathBuf, Vec<u8>)> {
    let home = fx.home.home();
    [
        home.join(".claude.json"),
        home.join(".codex").join("config.toml"),
        home.join(".config").join("opencode").join("opencode.jsonc"),
        home.join(".config")
            .join("Claude")
            .join("claude_desktop_config.json"),
        home.join(".gemini").join("config").join("mcp_config.json"),
    ]
    .into_iter()
    .map(|file| {
        let bytes = std::fs::read(&file).expect("the file of an agent");
        (file, bytes)
    })
    .collect()
}

fn assert_files_are(before: &[(PathBuf, Vec<u8>)], except: Option<&Path>) {
    for (file, bytes) in before {
        if except.is_some_and(|skipped| skipped == file) {
            continue;
        }
        let now = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert_eq!(now, *bytes, "{}", file.display());
    }
}

/// An install on `fx`, then the removal planned and its question answered.
fn installed(fx: &Fx, delete_settings: bool) -> Flow {
    let mut flow = install(fx);
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    assert_eq!(flow.removal().question, Some(say::ASK_SETTINGS));
    flow.answer_removal(delete_settings);
    assert_eq!(flow.leave_removal(), Next::Review);
    flow
}

#[test]
fn remove_is_offered_once_a_record_exists() {
    let fx = with_clis();
    let flow = fx.flow(crate::setup::ui::flow::Newest::Unknown);
    assert!(!flow.home().actions.contains(&HomeAction::Remove));
    let flow = install(&fx);
    assert!(flow.home().actions.contains(&HomeAction::Remove));
}

#[test]
fn a_removal_takes_out_only_what_setup_added_and_keeps_the_backups() {
    let fx = with_clis();
    let before = before_install(&fx);
    let mut flow = installed(&fx, false);
    let backups = fx
        .deps
        .store
        .backup_dir(&at(crate::setup::ui::fixtures::RUN));
    assert!(backups.is_dir(), "the install kept backups");

    flow.confirm();

    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_OK, "{:?}", progress.lines);
    // The servers of the user are as they were, byte for byte (criterion 8.5).
    assert_files_are(&before, None);
    assert!(!fx.deps.binary.exists(), "the program is gone");
    let record = fx.deps.store.record_path();
    assert!(!record.exists(), "the list of what setup installed is gone");
    assert!(flow.record().is_none());
    // The settings file stays unless the user says yes (criterion 8.6).
    assert!(fx.settings().is_file());
    // The backups stay (criterion 8.5).
    assert!(backups.is_dir());
    let lines = progress.all_lines().join("\n");
    assert!(lines.contains(say::RECORD_DELETED), "{lines}");
    assert!(
        lines.contains("Copies of your settings from before the removal are kept in "),
        "{lines}"
    );
    assert!(lines.ends_with(say::REMOVED), "{lines}");
    assert!(!lines.contains("other-token-not-a-real-one"), "{lines}");
}

#[test]
fn yes_deletes_the_settings_file_too_and_no_keeps_it() {
    let fx = with_clis();
    let mut flow = installed(&fx, true);
    assert!(fx.settings().is_file());
    assert!(
        flow.review()
            .items()
            .iter()
            .any(|item| item.summary == say::CHANGE_SETTINGS)
    );

    flow.confirm();

    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
    assert!(
        !fx.settings().exists(),
        "yes deletes the settings file (criterion 8.6)"
    );

    let other = with_clis();
    let mut flow = installed(&other, false);
    assert!(
        !flow
            .review()
            .items()
            .iter()
            .any(|item| item.summary == say::CHANGE_SETTINGS)
    );
    flow.confirm();
    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
    assert!(other.settings().is_file());
}

#[test]
fn the_answer_can_change_until_the_review_is_confirmed() {
    let fx = with_clis();
    let mut flow = install(&fx);
    let digest = fx.digest();
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    assert!(!flow.removal().delete_settings);
    flow.answer_removal(true);
    assert!(flow.removal().delete_settings);
    flow.answer_removal(false);
    assert!(!flow.removal().delete_settings);
    assert!(
        !flow
            .review()
            .items()
            .iter()
            .any(|item| item.summary == say::CHANGE_SETTINGS)
    );
    flow.answer_removal(true);
    assert!(
        flow.review()
            .items()
            .iter()
            .any(|item| item.summary == say::CHANGE_SETTINGS)
    );
    // Nothing is written before the confirm (criterion 8.8).
    assert_eq!(fx.digest(), digest);
}

#[test]
fn nothing_changes_before_the_review_is_confirmed() {
    let fx = with_clis();
    let mut flow = install(&fx);
    let digest = fx.digest();
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    let _ = flow.removal();
    assert_eq!(fx.digest(), digest);
    assert_eq!(flow.leave_removal(), Next::Review);
    let review = flow.review();
    assert!(!review.is_empty());
    assert!(review.intro.contains(&say::INTRO.to_owned()));
    assert!(review.groups.iter().any(|group| {
        group
            .items
            .iter()
            .any(|item| item.summary == say::RECORD_FILE)
    }));
    for item in review.items() {
        let _ = flow.diff(item.index);
        let _ = flow.diff_file(item.index);
    }
    assert_eq!(fx.digest(), digest);
}

#[test]
fn the_question_is_not_asked_without_a_settings_file() {
    let fx = with_clis();
    let mut flow = install(&fx);
    std::fs::remove_file(fx.settings()).expect("the settings file");
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Review);
    assert_eq!(flow.removal().question, None);
    flow.confirm();
    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
}

#[test]
fn a_running_server_keeps_the_program_and_says_which_agent_has_it_open() {
    let mut fx = with_clis();
    fx.deps.in_use = Arc::new(|_| vec!["codex".to_owned(), "claude-desktop".to_owned()]);
    let before = before_install(&fx);
    let mut flow = install(&fx);
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    let who = say::kept_in_use("Codex and Claude Desktop");
    assert_eq!(
        flow.removal().in_use_by.as_deref(),
        Some("Codex and Claude Desktop")
    );
    flow.answer_removal(false);
    assert_eq!(flow.leave_removal(), Next::Review);

    flow.confirm();

    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_ERROR, "{:?}", progress.lines);
    assert!(progress.all_lines().contains(&who), "{:?}", progress.lines);
    // The agents no longer start the program; the rest waits (criterion 8.7).
    assert_files_are(&before, None);
    assert!(fx.deps.binary.exists(), "the program stays while it runs");
    assert!(fx.settings().is_file());
    let record = fx
        .deps
        .store
        .load()
        .expect("the record can be read")
        .expect("the record stays");
    assert!(
        record.binary.is_some(),
        "the record still names the program"
    );
    assert!(record.settings_file.is_some());
    assert!(record.agents.values().all(|agent| agent.managed.is_empty()));
}

#[test]
fn an_agent_whose_file_does_not_parse_is_left_as_it_is_and_the_program_is_kept() {
    let fx = with_clis();
    let before = before_install(&fx);
    let mut flow = install(&fx);
    let broken = before[4].0.clone();
    std::fs::write(&broken, "{ this is no JSON any more").expect("break the file");
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    flow.answer_removal(false);
    assert_eq!(flow.leave_removal(), Next::Review);
    let review = flow.review();
    assert_eq!(review.problems.len(), 1, "{:?}", review.problems);
    assert!(
        review.problems[0].contains("could not be read"),
        "{}",
        review.problems[0]
    );

    flow.confirm();

    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_ERROR, "{:?}", progress.lines);
    assert!(
        progress
            .all_lines()
            .iter()
            .any(|line| *line == say::KEPT_FOR_SKIPPED)
    );
    // The other agents are cleaned up; the broken file, the program and the record stay.
    assert_files_are(&before, Some(&broken));
    assert_eq!(
        std::fs::read_to_string(&broken).expect("still there"),
        "{ this is no JSON any more"
    );
    assert!(fx.deps.binary.exists());
    assert!(fx.deps.store.record_path().exists());
    assert!(fx.settings().is_file());
}

#[test]
fn the_folder_of_the_program_is_taken_out_of_the_path_again() {
    let mut fx = with_clis();
    let original = PathValue::new_with(Path::new("/usr/local/bin"));
    let paths = Arc::new(FakeUserPath::with(Some(original.clone())));
    fx.deps.paths = paths.clone();
    let folder = fx.deps.binary.parent().expect("the folder").to_path_buf();
    let mut flow = install(&fx);
    assert!(paths.get().expect("PATH").entries().contains(&folder));
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Removal);
    flow.answer_removal(false);
    assert_eq!(flow.leave_removal(), Next::Review);
    assert!(
        flow.review()
            .items()
            .iter()
            .any(|item| item.summary.starts_with("Take ")),
        "{:?}",
        flow.review()
            .items()
            .iter()
            .map(|item| &item.summary)
            .collect::<Vec<_>>()
    );

    flow.confirm();

    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
    // The folder is out again and every other byte of the value is as it was.
    assert_eq!(paths.get(), Some(original));
}

#[test]
fn without_a_record_nothing_is_removed() {
    let fx = with_clis();
    let mut flow = fx.flow(crate::setup::ui::flow::Newest::Unknown);
    let digest = fx.digest();
    assert_eq!(flow.begin(&HomeAction::Remove), Next::Progress);
    assert_eq!(flow.exit_code(), EXIT_OK);
    assert_eq!(fx.digest(), digest);
}
