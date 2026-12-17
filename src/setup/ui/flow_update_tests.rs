//! Tests of the action Update of the home screen (task 8.1 of the spec
//! `.kiro/specs/agent-setup`; criteria 3.5 to 3.7, 8.1 and 8.2): a temporary home with
//! the agent doubles and a local release folder (`--release-dir`) that holds a release
//! signed with a throwaway key. The program that is replaced is a stand-in file. Adapted
//! after mmhmem, `src/setup/ui/flow_update_tests.rs` of that project (Apache-2.0).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::setup::plan::target_file;
use crate::setup::record::{EntryState, ManagedEntry, Sha256Hex};
use crate::setup::release::{SUMS_NAME, SUMS_SIG_NAME};
use crate::setup::release_fixtures::{FakeRelease, TRUSTED};
use crate::setup::release_keys::test_keys::public_key;
use crate::setup::release_local::LocalRelease;
use crate::setup::release_target::Target as Platform;
use crate::setup::ui::fixtures::{ALL, Fx, at, install, tag, with_clis};
use crate::setup::ui::flow::HomeAction;
use crate::setup::ui::{EXIT_ERROR, EXIT_OK, Releases};

/// The program inside the release of the tests.
const NEW: &[u8] = b"the program of the newer release";

/// A local release folder (`--release-dir`) holding `fake` as its only release: the
/// archive, `SHA256SUMS` and its signature, as a published release has them.
fn release_folder(fake: &FakeRelease) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("the release folder");
    std::fs::write(dir.path().join(fake.archive_name()), &fake.archive).expect("archive");
    std::fs::write(dir.path().join(SUMS_NAME), &fake.sums).expect("sums");
    std::fs::write(dir.path().join(SUMS_SIG_NAME), &fake.sig).expect("signature");
    dir
}

/// An installed home (release v0.4.0) whose releases come from the folder `dir` for the
/// platform `target`, trusted through `keys`.
fn installed_on(dir: &Path, target: Platform, keys: Vec<[u8; 32]>) -> Fx {
    let mut fx = with_clis();
    install(&fx);
    let local = LocalRelease::serve(dir).expect("the release folder is served");
    fx.deps.releases = Releases {
        source: local.source().clone(),
        keys,
        target: Some(target),
        local: Some(Arc::new(local)),
    };
    fx
}

/// The settings file and every file the record manages for an agent, with their bytes:
/// what an update must keep.
fn kept_files(fx: &Fx) -> Vec<(PathBuf, Vec<u8>)> {
    let record = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    let mut files = vec![(
        fx.settings(),
        std::fs::read(fx.settings()).expect("the settings file"),
    )];
    for entry in record
        .agents
        .values()
        .flat_map(|agent| agent.managed.iter())
        .filter(|entry| !matches!(entry.target, Target::Binary { .. }))
    {
        let file = target_file(&entry.target).expect("a file of an agent");
        files.push((
            file.to_path_buf(),
            std::fs::read(file).expect("an agent file"),
        ));
    }
    files
}

/// The folders under the backups of `fx`: an update makes none, as it changes no file
/// of an agent.
fn backups(fx: &Fx) -> usize {
    let root = fx
        .deps
        .store
        .backup_dir(&at("1970-01-01T00:00:00Z"))
        .parent()
        .expect("the backups folder")
        .to_path_buf();
    std::fs::read_dir(root)
        .map(|read| read.count())
        .unwrap_or(0)
}

#[test]
fn the_home_screen_offers_the_update_only_when_the_newest_is_newer() {
    let mut fx = with_clis();
    // A key is trusted, so an update may be tried; without one the action is not
    // offered (`the_home_screen_offers_no_update_that_would_be_refused`).
    fx.deps.releases.keys = vec![public_key(TRUSTED)];
    // Nothing is installed: there is no program to update.
    let fresh = fx.flow(Newest::Known(tag("v0.4.1"))).home();
    assert!(!fresh.actions.is_empty());
    assert!(
        fresh
            .actions
            .iter()
            .all(|action| !matches!(action, HomeAction::Update(_))),
        "{:?}",
        fresh.actions
    );
    install(&fx);
    let update = HomeAction::Update(tag("v0.4.1"));
    assert_eq!(update.label(), "Update to v0.4.1 (keeps your settings)");
    for newest in ["v0.4.1", "v0.5.0", "v1.0.0"] {
        let home = fx.flow(Newest::Known(tag(newest))).home();
        assert_eq!(
            home.actions.first(),
            Some(&HomeAction::Update(tag(newest))),
            "{newest}: {:?}",
            home.actions
        );
        assert_eq!(
            home.actions[1..],
            [HomeAction::Change, HomeAction::Check, HomeAction::Remove],
            "{newest}"
        );
        // The agents are current, the program is not: the home screen says so.
        assert!(
            home.notes.contains(&text::HOME_UPDATE_AVAILABLE.to_owned()),
            "{newest}: {:?}",
            home.notes
        );
        assert!(
            !home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
            "{newest}: {:?}",
            home.notes
        );
    }
    // The newest is the installed one, is older, is still looked up or is unknown
    // (criterion 8.1): nothing is offered.
    for newest in [
        Newest::Checking,
        Newest::Unknown,
        Newest::Known(tag("v0.4.0")),
        Newest::Known(tag("v0.3.9")),
        Newest::Known(tag("v0.3.100")),
    ] {
        let home = fx.flow(newest.clone()).home();
        assert_eq!(
            home.actions,
            [HomeAction::Change, HomeAction::Check, HomeAction::Remove],
            "{newest:?}"
        );
        assert!(
            home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
            "{newest:?}: {:?}",
            home.notes
        );
    }
}

#[test]
fn is_newer_compares_the_three_numbers_of_the_tags() {
    for (newer, older) in [
        ("v0.4.1", "v0.4.0"),
        ("v0.5.0", "v0.4.9"),
        ("v1.0.0", "v0.9.9"),
        ("v0.4.10", "v0.4.9"),
        ("v0.0.1", "v0.0.0"),
    ] {
        assert!(is_newer(&tag(newer), &tag(older)), "{newer} > {older}");
        assert!(!is_newer(&tag(older), &tag(newer)), "{older} > {newer}");
    }
    assert!(!is_newer(&tag("v0.4.0"), &tag("v0.4.0")));
}

#[test]
fn the_update_action_replaces_the_program_keeps_the_rest_and_checks_again() {
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let mut fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let kept = kept_files(&fx);
    assert!(
        kept.len() > ALL.len(),
        "the settings file and a file per agent"
    );
    let before = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    let sessions = fx.probe.seen().len();
    let backups_before = backups(&fx);
    assert_eq!(before.release, Some(tag("v0.4.0")));
    // The program was changed outside setup (criterion 3.7), and a program the install
    // command brought is waiting to be copied: neither may survive the update.
    std::fs::write(&fx.deps.binary, b"a program put there by hand").expect("changed");
    let brought = tempfile::tempdir().expect("a temporary folder");
    let brought = brought.path().join("ragflow-claude-mcp");
    std::fs::write(&brought, b"the program the install command brought").expect("brought");
    fx.deps.install_from = Some(brought);

    let mut flow = fx.flow(Newest::Known(tag("v9.9.9")));
    assert!(
        flow.home().notes.contains(&text::BINARY_CHANGED.to_owned()),
        "the changed program is a note before the update"
    );
    assert_eq!(flow.update_refusal(), None);
    assert_eq!(flow.program_path(), fx.deps.binary);
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );

    // The results: the new release, then the check of every agent again (criterion 8.2).
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_OK, "{:?}", progress.lines);
    assert_eq!(progress.lines[0], "Updated to v9.9.9.");
    assert_eq!(progress.lines[1], "");
    assert_eq!(progress.lines[2], text::CHECKING);
    assert!(progress.lines.iter().any(|line| line == "Claude Code: OK"));
    assert_eq!(
        progress.steps_left,
        [
            text::STEP_RESTART_DESKTOP.to_owned(),
            text::STEP_APPROVE_CODEX.to_owned()
        ]
    );
    assert_eq!(flow.exit_code(), EXIT_OK);
    assert_eq!(
        fx.probe.seen().len(),
        sessions + ALL.len(),
        "one session per agent, at the install and now"
    );

    // The program is the one of the release, at its recorded place (criterion 3.4).
    assert_eq!(std::fs::read(&fx.deps.binary).expect("the program"), NEW);
    // The settings file and the entries of the agents are as they were.
    for (file, bytes) in &kept {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    assert_eq!(backups(&fx), backups_before, "an update backs nothing up");

    // The record names the new release and its hash (criterion 8.2), and the same agents.
    let after = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    assert_eq!(after.release, Some(tag("v9.9.9")));
    assert_eq!(
        after.binary,
        Some(BinaryInfo {
            path: fx.deps.binary.clone(),
            sha256: Sha256Hex::of(NEW),
        })
    );
    assert_eq!(after.settings_file, before.settings_file);
    assert_eq!(after.path_entry, before.path_entry);
    assert_eq!(after.agents.len(), before.agents.len());
    for (id, agent) in &after.agents {
        let old = &before.agents[id];
        assert_eq!(agent.managed.len(), old.managed.len(), "{id:?}");
        assert!(agent.last_check.is_some(), "{id:?} was checked again");
        assert_eq!(agent.pending_user_steps, old.pending_user_steps, "{id:?}");
    }
    let binary = Target::Binary {
        path: fx.deps.binary.clone(),
    };
    for entry in after.managed.iter().filter(|entry| entry.target == binary) {
        assert_eq!(entry.sha256, Some(Sha256Hex::of(NEW)));
    }

    // In the same run and in the next one the home screen finds the recorded program
    // (criterion 3.7) and nothing left to update. The note about the changed program is
    // gone, the brought program will not be copied over the new one, and the run stands
    // for the new release: a confirm made later in it names that release.
    assert_eq!(flow.home().installed, "Installed: v9.9.9");
    assert!(
        !flow.home().notes.contains(&text::BINARY_CHANGED.to_owned()),
        "the note about the changed program is gone in the same run"
    );
    assert_eq!(
        flow.home().actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove],
        "nothing is left to install in this run"
    );
    assert!(flow.deps.install_from.is_none());
    assert_eq!(flow.deps.version, tag("v9.9.9"));
    // The next run is started by no install command.
    fx.deps.install_from = None;
    let home = fx.flow(Newest::Known(tag("v9.9.9"))).home();
    assert_eq!(home.installed, "Installed: v9.9.9");
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );
    assert!(
        !home.notes.contains(&text::BINARY_CHANGED.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(
        flow.begin(&HomeAction::Change),
        Next::Settings,
        "nothing was brought that would be installed"
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
    let stored = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    assert_eq!(stored.release, Some(tag("v9.9.9")));
    assert_eq!(
        stored.binary.as_ref().map(|binary| binary.sha256.clone()),
        Some(Sha256Hex::of(NEW))
    );
    assert_eq!(std::fs::read(&fx.deps.binary).expect("the program"), NEW);
}

/// On Linux and macOS the replaced program keeps the mode of a program (design.md §10).
#[cfg(unix)]
#[test]
fn the_replaced_program_can_be_started() {
    use std::os::unix::fs::PermissionsExt;
    let platform = Platform::current().expect("the test host has a release");
    let fake = FakeRelease::good(platform, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let mut flow = fx.flow(Newest::Known(tag("v9.9.9")));
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );
    assert_eq!(flow.exit_code(), EXIT_OK, "{:?}", flow.progress());
    assert_eq!(std::fs::read(&fx.deps.binary).expect("the program"), NEW);
    let mode = std::fs::metadata(&fx.deps.binary)
        .expect("the program")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn a_home_update_without_a_trusted_key_changes_nothing() {
    // While no key is built in, the home screen offers no update (criterion 5.2); a
    // front end that sends the action anyway is refused before anything is
    // downloaded (criterion 3.6).
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, Vec::new());
    let before = fx.digest();
    let sessions = fx.probe.seen().len();
    let mut flow = fx.flow(Newest::Known(tag("v9.9.9")));
    let home = flow.home();
    assert!(
        home.actions
            .iter()
            .all(|action| !matches!(action, HomeAction::Update(_))),
        "{:?}",
        home.actions
    );
    assert_eq!(
        flow.update_refusal(),
        Some(ReleaseError::NoTrustedKeys),
        "refused before anything is downloaded"
    );
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_ERROR);
    assert_eq!(
        progress.lines,
        [
            ReleaseError::NoTrustedKeys.to_string(),
            text::UPDATE_FAILED.to_owned()
        ]
    );
    assert!(progress.steps_left.is_empty());
    assert_eq!(flow.exit_code(), EXIT_ERROR);
    assert_eq!(fx.digest(), before, "nothing was changed");
    assert_eq!(fx.probe.seen().len(), sessions, "no agent was checked");
}

#[test]
fn a_platform_without_a_release_is_refused() {
    let mut fx = with_clis();
    install(&fx);
    fx.deps.releases = Releases {
        keys: vec![public_key(TRUSTED)],
        target: None,
        ..Releases::github()
    };
    let mut flow = fx.flow(Newest::Known(tag("v9.9.9")));
    let refusal = flow.update_refusal().expect("no release for the platform");
    assert!(
        matches!(refusal, ReleaseError::Unsupported { ref os, ref arch } if os == std::env::consts::OS && arch == std::env::consts::ARCH),
        "{refusal}"
    );
    let before = fx.digest();
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );
    assert_eq!(flow.exit_code(), EXIT_ERROR);
    assert_eq!(
        flow.progress().expect("the results").lines[0],
        refusal.to_string()
    );
    assert_eq!(fx.digest(), before);
}

#[test]
fn only_the_newest_stable_release_is_taken() {
    // Criterion 3.8: a pre-release is never the newest release, and the action takes
    // only the newest stable release the lookup gave.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let before = fx.digest();

    let flow = fx.flow(Newest::Known(tag("v9.9.9-rc.1")));
    assert_eq!(
        flow.newer_release(),
        None,
        "a pre-release is no release to take"
    );
    assert!(
        flow.home()
            .actions
            .iter()
            .all(|action| !matches!(action, HomeAction::Update(_))),
        "{:?}",
        flow.home().actions
    );

    // The newest stable release this run found is v0.4.1: another tag is refused and
    // nothing changes.
    let mut flow = fx.flow(Newest::Known(tag("v0.4.1")));
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_ERROR);
    assert_eq!(
        progress.lines,
        [text::not_newest("v9.9.9"), text::UPDATE_FAILED.to_owned()]
    );
    assert_eq!(flow.exit_code(), EXIT_ERROR);
    assert_eq!(fx.digest(), before, "nothing was changed");
}

#[test]
fn a_home_update_whose_download_fails_keeps_the_program() {
    // The archive does not match the signed checksum list: the gate before the
    // extraction refuses it, and the old program stays (criterion 3.5).
    let mut fake = FakeRelease::good(Platform::WindowsX64, b"a program nobody signed");
    fake.resign_sums(b"some other archive");
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let before = fx.digest();
    let mut flow = fx.flow(Newest::Known(tag("v9.9.9")));
    assert_eq!(flow.update_refusal(), None);
    assert_eq!(
        flow.begin(&HomeAction::Update(tag("v9.9.9"))),
        Next::Progress
    );
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, EXIT_ERROR);
    assert_eq!(progress.lines.len(), 2, "{:?}", progress.lines);
    assert!(
        progress.lines[0].starts_with("The download ")
            && progress.lines[0].ends_with("Nothing was changed."),
        "{}",
        progress.lines[0]
    );
    assert_eq!(progress.lines[1], text::UPDATE_FAILED);
    assert_eq!(fx.digest(), before, "nothing was changed");
    let stored = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    assert_eq!(stored.release, Some(tag("v0.4.0")));
}

#[test]
fn record_update_names_the_new_release_and_hash() {
    let program = Path::new("/nowhere/ragflow-claude-mcp");
    let other = Path::new("/nowhere/.claude.json");
    let entry = |target: Target, sha: &[u8]| ManagedEntry {
        target,
        sha256: Some(Sha256Hex::of(sha)),
        before_sha256: None,
        was_managed: false,
        backup: None,
        missing_parents: None,
        created_file: false,
        state: EntryState::Done,
    };
    let mut record = InstallRecord::new();
    record.release = Some(tag("v0.4.0"));
    record.binary = Some(BinaryInfo {
        path: program.to_path_buf(),
        sha256: Sha256Hex::of(b"OLD"),
    });
    record.managed = vec![
        entry(
            Target::Binary {
                path: program.to_path_buf(),
            },
            b"OLD",
        ),
        entry(
            Target::File {
                file: other.to_path_buf(),
            },
            b"UNTOUCHED",
        ),
    ];
    record.agents.insert(
        crate::setup::record::AgentId::Codex,
        crate::setup::record::AgentRecord::default(),
    );
    let installed = InstalledBinary {
        tag: tag("v9.9.9"),
        archive_sha256: Sha256Hex::of(b"ARCHIVE"),
        path: program.to_path_buf(),
        sha256: Sha256Hex::of(NEW),
    };
    record_update(&mut record, &installed);
    assert_eq!(record.release, Some(tag("v9.9.9")));
    assert_eq!(
        record.binary,
        Some(BinaryInfo {
            path: program.to_path_buf(),
            sha256: Sha256Hex::of(NEW),
        })
    );
    // The managed entry of the program follows; every other entry stays.
    assert_eq!(record.managed[0].sha256, Some(Sha256Hex::of(NEW)));
    assert_eq!(record.managed[1].sha256, Some(Sha256Hex::of(b"UNTOUCHED")));
    assert_eq!(record.agents.len(), 1);
    // A record that was empty gets its first release.
    let mut fresh = InstallRecord::new();
    record_update(&mut fresh, &installed);
    assert_eq!(fresh.release, Some(tag("v9.9.9")));
    assert_eq!(
        fresh.binary.as_ref().map(|binary| binary.sha256.clone()),
        Some(Sha256Hex::of(NEW))
    );
    assert!(fresh.managed.is_empty() && fresh.agents.is_empty());
}
