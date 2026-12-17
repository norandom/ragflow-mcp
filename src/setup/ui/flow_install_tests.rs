//! Tests of the program copy, the `PATH` entry and the rights of the settings
//! file (task 7.2): temporary homes, the agent doubles, a fake user `PATH`
//! (never the registry) and no real process. Laid out as the tests of mmhmem
//! (`src/setup/ui/flow_install_tests.rs` of that project, Apache-2.0).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::setup::record::{BinaryInfo, EntryState, PathEntryInfo, Sha256Hex};
use crate::setup::ui::fixtures::{
    ALL, Fx, RUN, answer_settings, bare_with_clis, install, with_clis,
};
use crate::setup::user_path::{FakeUserPath, PathValue, ValueKind};

const NEW_PROGRAM: &[u8] = b"the program the install command downloaded";

/// A user PATH value as the registry stores it (UTF-16LE, one NUL).
fn reg(kind: ValueKind, text: &str) -> PathValue {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    PathValue {
        kind,
        data: units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
    }
}

/// `fx` started by the install command from `temp`, with a fake user PATH.
fn bootstrapped(fx: &mut Fx, temp: &Path, path: &Arc<FakeUserPath>) {
    let program = temp.join("ragflow-claude-mcp");
    std::fs::write(&program, NEW_PROGRAM).expect("the temporary program");
    fx.deps.install_from = Some(program);
    fx.deps.paths = path.clone();
}

/// Every file under `dir` whose text mentions `needle`.
fn files_naming(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_naming(&path, needle));
        } else if String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default())
            .replace("\\\\", "\\")
            .contains(needle)
        {
            found.push(path);
        }
    }
    found
}

/// `path` with the home folder of `fx` shown as `~`.
fn tidy(fx: &Fx, path: &Path) -> String {
    path.display()
        .to_string()
        .replace(&fx.home.home().display().to_string(), "~")
}

/// The folder of the program of `fx`.
fn folder(fx: &Fx) -> PathBuf {
    fx.deps
        .binary
        .parent()
        .expect("the folder of the program")
        .to_path_buf()
}

#[test]
fn a_bootstrap_install_copies_the_program_and_agents_launch_its_permanent_place() {
    let mut fx = bare_with_clis();
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    let original = reg(ValueKind::Plain, r"C:\Tools;%USERPROFILE%\bin");
    let path = Arc::new(FakeUserPath::with(Some(original.clone())));
    bootstrapped(&mut fx, temp.path(), &path);
    assert!(!fx.deps.binary.exists());

    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);

    // The review: the settings file, the program (no difference: its
    // SHA-256), the entry of `PATH`, then one file per agent (design.md §9
    // "Review").
    let review = flow.review();
    assert_eq!(review.groups.len(), 3 + ALL.len(), "{:?}", review.groups);
    assert_eq!(review.groups[0].file, tidy(&fx, &fx.settings()));
    assert_eq!(review.groups[1].file, tidy(&fx, &fx.deps.binary));
    let sha = Sha256Hex::of(NEW_PROGRAM);
    assert_eq!(
        review.groups[1].items[0].summary,
        text::change_binary(false, sha.as_str())
    );
    assert_eq!(
        flow.diff(review.groups[1].items[0].index),
        text::BINARY_DIFF
    );
    assert_eq!(review.groups[2].file, text::PATH_SETTING);
    assert_eq!(
        review.groups[2].items[0].summary,
        text::change_path(&tidy(&fx, &folder(&fx)))
    );
    assert_eq!(review.groups[2].items[0].mark, text::MARK_ADD);
    // The entry of `PATH` and the program show their difference: neither
    // holds a key.
    assert!(!review.groups[1].items[0].hidden && !review.groups[1].items[0].drifted);
    assert!(!review.groups[2].items[0].hidden && !review.groups[2].items[0].drifted);
    assert!(!review.groups[0].items[0].drifted);
    let diff = flow.diff(review.groups[2].items[0].index);
    assert!(
        diff.contains("PATH") && diff.contains(&tidy(&fx, &folder(&fx))),
        "{diff}"
    );

    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert_eq!(std::fs::read(&fx.deps.binary).expect("copied"), NEW_PROGRAM);
    let added = original.with_folder(&folder(&fx));
    assert_eq!(path.get(), Some(added.clone()));

    // Nothing anywhere names the temporary program; the settings of the
    // agents name the permanent one.
    let temp_text = temp.path().display().to_string();
    let args: Vec<String> = fx
        .home
        .runner
        .calls()
        .iter()
        .flat_map(|call| call.args.clone())
        .collect();
    assert!(args.iter().all(|arg| !arg.contains(&temp_text)), "{args:?}");
    let permanent = fx.deps.binary.display().to_string();
    let naming = files_naming(fx.home.dir.path(), &permanent);
    assert!(naming.len() > 1, "settings naming the program: {naming:?}");
    assert_eq!(
        files_naming(fx.home.dir.path(), &temp_text),
        Vec::<PathBuf>::new()
    );

    // The record holds the copied program and the added PATH entry (criterion
    // 6.1).
    let record = flow.record().expect("the record");
    assert_eq!(
        record.binary,
        Some(BinaryInfo {
            path: fx.deps.binary.clone(),
            sha256: Sha256Hex::of(NEW_PROGRAM),
        })
    );
    assert_eq!(
        record.path_entry,
        Some(PathEntryInfo {
            added: true,
            value: folder(&fx),
            created_value: false,
            trailing_separator: false,
        })
    );
    assert_eq!(record.managed.len(), 2, "the program and the entry of PATH");
    assert!(
        record
            .managed
            .iter()
            .all(|entry| entry.state == EntryState::Done)
    );
    // Where the installer changes `PATH`, the results do not say how to do it
    // by hand.
    assert!(
        flow.progress()
            .expect("the results")
            .steps_left
            .iter()
            .all(|line| !line.contains("PATH"))
    );

    // The second run of the same release: nothing to change, nothing written.
    let before = fx.digest();
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
        "{home:?}"
    );
    assert!(!home.actions.contains(&HomeAction::Install));
    assert_eq!(fx.digest(), before);
    assert_eq!(path.get(), Some(added));
}

#[test]
fn the_folder_of_the_backups_is_named_after_the_clock_of_the_run() {
    let fx = with_clis();
    let flow = install(&fx);
    // Every run of a test starts at the fixed time of the dependencies.
    let run = crate::setup::record::UtcTimestamp::try_from(RUN.to_owned()).expect("a time");
    assert_eq!((fx.deps.now)(), run);
    let backups = fx.deps.store.backup_dir(&run);
    assert_eq!(
        backups,
        fx.deps
            .store
            .dir()
            .join("backups")
            .join("2026-12-17T10-00-00Z")
    );
    let kept = std::fs::read_dir(&backups)
        .map(|read| read.count())
        .unwrap_or(0);
    assert!(kept >= ALL.len(), "{kept} backups in {}", backups.display());
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.lines[0], text::backups_in(&tidy(&fx, &backups)));
}

#[test]
fn a_folder_already_on_path_is_kept_and_recorded_as_not_added() {
    let mut fx = bare_with_clis();
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    let text = format!(r"C:\Tools;{}", folder(&fx).display());
    let original = reg(ValueKind::Expand, &text);
    let path = Arc::new(FakeUserPath::with(Some(original.clone())));
    bootstrapped(&mut fx, temp.path(), &path);
    let flow = install(&fx);
    // The value is not written, and the record says the folder was there
    // already.
    assert_eq!(path.get(), Some(original));
    assert_eq!(
        flow.record().expect("record").path_entry,
        Some(PathEntryInfo {
            added: false,
            value: folder(&fx),
            created_value: false,
            trailing_separator: false,
        })
    );
    assert_eq!(
        flow.record().expect("record").managed.len(),
        1,
        "the program only"
    );
    assert!(
        flow.progress()
            .expect("the results")
            .steps_left
            .iter()
            .all(|line| !line.contains("PATH"))
    );
}

#[test]
fn without_a_path_store_nothing_is_edited_and_the_results_say_how_to_add_the_folder() {
    let fx = with_clis();
    assert!(!fx.deps.paths.supported());
    let flow = install(&fx);
    let steps = &flow.progress().expect("the results").steps_left;
    let hint = crate::setup::user_path::PATH_HINT.replace("{folder}", "$HOME/.local/bin");
    assert_eq!(steps.last(), Some(&hint), "{steps:?}");
    assert_eq!(
        flow.record().expect("record").path_entry,
        Some(PathEntryInfo {
            added: false,
            value: folder(&fx),
            created_value: false,
            trailing_separator: false,
        })
    );

    // With the folder on `PATH` already, there is nothing left to do.
    let mut on_path = with_clis();
    on_path.deps.env.dirs.user_path.push(folder(&on_path));
    let flow = install(&on_path);
    let steps = &flow.progress().expect("the results").steps_left;
    assert!(steps.iter().all(|line| !line.contains("PATH")), "{steps:?}");
    assert_eq!(flow.exit_code(), 0);
}

#[cfg(unix)]
#[test]
fn a_settings_file_that_others_could_read_is_written_again_for_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    use crate::setup::ui::fixtures::tag;

    let fx = with_clis();
    install(&fx);
    let open = std::fs::Permissions::from_mode(0o644);
    std::fs::set_permissions(fx.settings(), open).expect("opened to others");
    // The home screen offers the install again: the recorded choices are not
    // current.
    let mut flow = fx.flow(Newest::Known(tag("v0.4.0")));
    let home = flow.home();
    assert!(
        !home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(
        home.actions,
        [
            HomeAction::Install,
            HomeAction::Change,
            HomeAction::Check,
            HomeAction::Remove
        ]
    );
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    let review = flow.review();
    assert_eq!(review.groups.len(), 1, "{:?}", review.groups);
    assert_eq!(review.groups[0].file, tidy(&fx, &fx.settings()));
    assert!(review.groups[0].items[0].hidden);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let mode = std::fs::metadata(fx.settings())
        .expect("the settings file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // The user is told (criterion 10.3), and everything is current again.
    assert!(
        flow.progress()
            .expect("the results")
            .lines
            .iter()
            .any(|line| line.contains("could be read by other users")),
        "{:?}",
        flow.progress()
    );
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
        "{:?}",
        home.notes
    );
}
