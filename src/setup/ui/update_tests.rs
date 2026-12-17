//! Tests of the command `ragflow-claude-mcp update` and of the rerun of the install command
//! (task 8.1 of the spec `.kiro/specs/agent-setup`; criteria 8.1 to 8.4): runs over
//! temporary homes with the agent doubles and a local release folder (`--release-dir`)
//! that holds a release signed with a throwaway key. The new program to start is read
//! from the command's answer, not really started. The program that is replaced is a
//! stand-in file, never the test program. Adapted after mmhmem, `src/setup/ui/update_tests.rs`
//! of that project (Apache-2.0).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::setup::check::SessionFailure;
use crate::setup::plan::target_file;
use crate::setup::record::{BinaryInfo, CheckStep, Sha256Hex};
use crate::setup::release::{SUMS_NAME, SUMS_SIG_NAME};
use crate::setup::release_error::ReleaseError;
use crate::setup::release_fixtures::{FakeRelease, TRUSTED};
use crate::setup::release_keys::test_keys::public_key;
use crate::setup::release_local::LocalRelease;
use crate::setup::release_target::Target as Platform;
use crate::setup::ui::Releases;
use crate::setup::ui::fixtures::{ALL, Fx, PROGRAM, install, tag, with_clis};
use crate::setup::user_path::PATH_HINT;

/// The program inside the release of the tests.
const NEW: &[u8] = b"the program of the newer release";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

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

/// One run of the command on the home `fx`, with `answers` typed and `lookup` answering
/// the newest release: how it ended and everything it said.
fn run_with(
    fx: &Fx,
    args: &UpdateArgs,
    lookup: impl FnOnce(&Deps) -> Newest,
    answers: &str,
) -> (Ended, String) {
    let mut out = Vec::new();
    let ended = command(
        fx.deps.clone(),
        args,
        lookup,
        |label| Reporter::memory(label).0,
        &mut answers.as_bytes(),
        &mut out,
    );
    (
        ended,
        String::from_utf8(out).expect("the command prints UTF-8"),
    )
}

/// The same, with the newest release `newest`.
fn run(fx: &Fx, newest: Newest, answers: &str) -> (Ended, String) {
    run_with(fx, &UpdateArgs::default(), |_| newest, answers)
}

/// The offer of the update from its first line up to the question: the question waits
/// for its answer on the same line.
fn offer(installed: &str, newest: &str) -> String {
    format!(
        "{}\n{}\n{}",
        text_update::CHECKING_NEWEST,
        text_update::available(installed, newest),
        text_update::KEEPS_SETTINGS
    )
}

/// The hint for `PATH` in a home whose program is in `~/.local/bin`: the results of a
/// confirm end with it.
fn hint() -> String {
    PATH_HINT.replace("{folder}", "$HOME/.local/bin")
}

/// The new program the command starts after an update to `newest` from `from`.
fn restart(fx: &Fx, newest: &str, from: Option<&str>) -> Ended {
    let mut args = vec!["update", "--restarted", newest];
    if let Some(from) = from {
        args.extend(["--updated-from", from]);
    }
    Ended::Restart(Relaunch {
        program: fx.deps.binary.clone(),
        args: words(&args),
        tag: tag(newest),
    })
}

/// `fx` as the install command of release `brought` starts it: the running program is
/// the download of that command, in a temporary folder, and is not the installed one.
fn bootstrapped(fx: &mut Fx, temp: &Path, brought: &str) -> SetupArgs {
    let program = temp.join("ragflow-claude-mcp");
    std::fs::write(&program, NEW).expect("the temporary program");
    fx.deps.install_from = Some(program);
    fx.deps.version = tag(brought);
    SetupArgs::parse(&words(&["--bootstrap", brought])).expect("the arguments")
}

/// `fx` with the key of the tests trusted, so that a newer release may be looked for.
fn trusting(fx: &mut Fx) {
    fx.deps.releases.keys = vec![public_key(TRUSTED)];
}

#[test]
fn parses_only_the_internal_arguments() {
    let args = UpdateArgs::parse(&words(&[
        "--release-dir",
        "releases",
        "--restarted",
        "v9.9.9",
        "--updated-from",
        "v0.4.0",
    ]))
    .expect("the internal arguments");
    assert_eq!(args.release_dir, Some(PathBuf::from("releases")));
    assert_eq!(args.restarted.as_deref(), Some("v9.9.9"));
    assert_eq!(args.updated_from.as_deref(), Some("v0.4.0"));
    assert_eq!(UpdateArgs::parse(&[]), Ok(UpdateArgs::default()));
    let setup = args.setup_args();
    assert!(setup.bootstrap.is_none());
    assert_eq!(setup.restarted.as_deref(), Some("v9.9.9"));
    assert_eq!(setup.release_dir, args.release_dir);
    // `--bootstrap` is how the install command starts the installer: `update` refuses
    // it (design.md §1). Anything else is a bad argument, and a flag without its value
    // too (criterion 5.8).
    for list in [
        &["--bootstrap", "v0.4.0"][..],
        &["--bogus"][..],
        &["--restarted"][..],
        &["v9.9.9"][..],
        &["secret-token-8f3a"][..],
    ] {
        let first = list[0];
        assert_eq!(
            UpdateArgs::parse(&words(list)),
            Err(first.to_owned()),
            "{first}"
        );
    }
}

#[test]
fn without_a_terminal_nothing_is_read_or_changed() {
    // Criterion 8.4: the command to run in a terminal window, and the exit code 1.
    let mut out = Vec::new();
    assert_eq!(
        refuse_without_terminal(Mode::NoTerminal, &mut out),
        Some(EXIT_ERROR)
    );
    let said = String::from_utf8(out).expect("UTF-8");
    assert_eq!(said, format!("{}\n", text_update::NEEDS_TERMINAL));
    assert!(said.contains("run: ragflow-claude-mcp update"), "{said}");
    // The mode of a terminal is never refused here: the command goes on.
    for mode in [Mode::Menu, Mode::Fallback] {
        let mut out = Vec::new();
        assert_eq!(refuse_without_terminal(mode, &mut out), None);
        assert!(out.is_empty(), "{mode:?}");
    }
}

#[test]
fn without_an_install_record_it_says_to_set_up_first_and_changes_nothing() {
    let fx = with_clis();
    let before = fx.digest();
    let no_lookup = |_: &Deps| -> Newest { panic!("no lookup without a record") };
    let (ended, said) = run_with(&fx, &UpdateArgs::default(), no_lookup, "y\n");
    assert_eq!(ended, Ended::Code(EXIT_ERROR));
    assert_eq!(said, format!("{}\n", text_update::NOT_SET_UP));
    // The run the previous program starts needs a record too.
    let args = UpdateArgs::parse(&words(&["--restarted", "v9.9.9"])).expect("arguments");
    let (ended, said) = run_with(&fx, &args, no_lookup, "");
    assert_eq!(ended, Ended::Code(EXIT_ERROR));
    assert_eq!(said, format!("{}\n", text_update::NOT_SET_UP));
    assert_eq!(fx.digest(), before);
}

#[test]
fn an_up_to_date_install_says_so_and_changes_nothing() {
    // Criterion 8.1 and the first case of the task: the newest stable release is the
    // installed one, or older. Nothing is asked: the `y` that waits is not read.
    let mut fx = with_clis();
    install(&fx);
    trusting(&mut fx);
    let before = fx.digest();
    let want = format!(
        "{}\n{}\n",
        text_update::CHECKING_NEWEST,
        text_update::up_to_date("v0.4.0")
    );
    for newest in [Newest::Known(tag("v0.4.0")), Newest::Known(tag("v0.3.9"))] {
        let (ended, said) = run(&fx, newest.clone(), "y\n");
        assert_eq!(ended, Ended::Code(EXIT_OK), "{newest:?}");
        assert_eq!(said, want, "{newest:?}");
    }
    assert_eq!(fx.digest(), before);
}

#[test]
fn an_unknown_newest_release_changes_nothing() {
    let mut fx = with_clis();
    install(&fx);
    trusting(&mut fx);
    let before = fx.digest();
    for newest in [Newest::Unknown, Newest::Checking] {
        let (ended, said) = run(&fx, newest.clone(), "y\n");
        assert_eq!(ended, Ended::Code(EXIT_ERROR), "{newest:?}");
        assert_eq!(
            said,
            format!(
                "{}\n{}\n",
                text_update::CHECKING_NEWEST,
                text_update::NEWEST_UNKNOWN
            ),
            "{newest:?}"
        );
    }
    assert_eq!(fx.digest(), before);
}

#[test]
fn a_declined_update_changes_nothing() {
    // Criterion 8.3 and the third case of the task: `n` and the end of the input give
    // `Nothing was changed.` and the code 2; so does an answer that is not yes, once
    // it is corrected.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let before = fx.digest();
    let head = format!(
        "{}\n{}",
        offer("v0.4.0", "v9.9.9"),
        text_update::PROMPT_UPDATE
    );
    for answers in ["n\n", "N\n", "no\n"] {
        let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), answers);
        assert_eq!(ended, Ended::Code(EXIT_CANCELLED), "{answers:?}");
        assert_eq!(
            said,
            format!("{head} {}\n", text::NOTHING_CHANGED),
            "{answers:?}"
        );
    }
    // The end of the input closes the line of the question.
    let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), "");
    assert_eq!(ended, Ended::Code(EXIT_CANCELLED));
    assert_eq!(said, format!("{head} \n{}\n", text::NOTHING_CHANGED));
    // An answer that is neither: the rule is said and the same question comes again.
    let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), "maybe\nno\n");
    assert_eq!(ended, Ended::Code(EXIT_CANCELLED));
    assert_eq!(
        said,
        format!(
            "{head} {}\n{} {}\n",
            text_update::BAD_ANSWER,
            text_update::PROMPT_UPDATE,
            text::NOTHING_CHANGED
        )
    );
    assert_eq!(fx.digest(), before, "nothing was changed");
    assert_eq!(
        std::fs::read(&fx.deps.binary).expect("the program"),
        PROGRAM
    );
}

#[test]
fn without_a_trusted_release_key_nothing_is_downloaded() {
    // Criterion 3.6: said before anything is looked up or asked while no key is built
    // in.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, Vec::new());
    let before = fx.digest();
    let no_lookup = |_: &Deps| -> Newest { panic!("no lookup without a trusted key") };
    let (ended, said) = run_with(&fx, &UpdateArgs::default(), no_lookup, "y\n");
    assert_eq!(ended, Ended::Code(EXIT_ERROR));
    // The refusal comes first: the sentence of the lookup is not said, since
    // nothing could be looked up.
    assert_eq!(said, format!("{}\n", ReleaseError::NoTrustedKeys));
    assert!(!said.contains("Downloading"), "{said}");
    assert!(!said.contains(text_update::PROMPT_UPDATE), "{said}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn an_accepted_update_replaces_the_program_and_starts_the_new_one() {
    // Criterion 8.3 and the second case of the task: the program is replaced, the
    // settings file and the entries stay, the record names the new release and hash,
    // and the new program is started as `update --restarted <tag>`.
    let expected = format!(
        "{}\n{} Downloading v9.9.9 ... {}\n",
        offer("v0.4.0", "v9.9.9"),
        text_update::PROMPT_UPDATE,
        text_update::VERIFIED
    );
    for answers in ["\n", "y\n", "YES\n"] {
        let fake = FakeRelease::good(Platform::WindowsX64, NEW);
        let dir = release_folder(&fake);
        let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
        let kept = kept_files(&fx);
        let sessions = fx.probe.seen().len();

        let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), answers);
        assert_eq!(ended, restart(&fx, "v9.9.9", Some("v0.4.0")), "{answers:?}");
        assert_eq!(said, expected, "{answers:?}");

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
        // The record names the new release and its hash (criterion 8.2).
        let stored = fx
            .deps
            .store
            .load()
            .expect("the record loads")
            .expect("a record");
        assert_eq!(stored.release, Some(tag("v9.9.9")));
        assert_eq!(
            stored.binary,
            Some(BinaryInfo {
                path: fx.deps.binary.clone(),
                sha256: Sha256Hex::of(NEW),
            })
        );
        // No agent is checked by the old program: the new one does it.
        assert_eq!(fx.probe.seen().len(), sessions);
    }
}

#[test]
fn the_progress_line_of_the_download_is_drawn_by_the_reporter_given() {
    // Criterion 8.3: the download reports to the hook of the reporter the caller
    // gave, so that a front end which draws elsewhere gets the line.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let slot = Arc::new(std::sync::Mutex::new(None));
    let taken = Arc::clone(&slot);
    let mut out = Vec::new();
    let ended = command(
        fx.deps.clone(),
        &UpdateArgs::default(),
        |_| Newest::Known(tag("v9.9.9")),
        move |label| {
            let (reporter, sink) = Reporter::memory(label);
            *taken.lock().expect("the slot") = Some(sink);
            reporter
        },
        &mut b"y\n".as_slice(),
        &mut out,
    );
    assert_eq!(ended, restart(&fx, "v9.9.9", Some("v0.4.0")));
    let sink = slot
        .lock()
        .expect("the slot")
        .clone()
        .expect("a reporter was given");
    let line = String::from_utf8(sink.lock().expect("the sink").clone()).expect("UTF-8");
    assert!(line.contains("Downloading v9.9.9: "), "{line:?}");
    assert!(line.contains("(100%)"), "{line:?}");
}

#[test]
fn without_a_recorded_release_the_new_program_is_started_without_updated_from() {
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let mut record = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    record.release = None;
    fx.deps.store.save(&record).expect("the record is saved");
    let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), "\n");
    assert_eq!(ended, restart(&fx, "v9.9.9", None));
    assert!(said.contains(&offer("v0.4.0", "v9.9.9")), "{said}");
}

#[test]
fn a_download_that_fails_changes_nothing_and_says_why() {
    // The archive does not match the signed checksum list: nothing is installed from
    // it and the old program stays (criteria 3.4 and 3.5).
    let mut fake = FakeRelease::good(Platform::WindowsX64, b"a program nobody signed");
    fake.resign_sums(b"some other archive");
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    let before = fx.digest();
    let (ended, said) = run(&fx, Newest::Known(tag("v9.9.9")), "y\n");
    assert_eq!(ended, Ended::Code(EXIT_ERROR));
    let wanted = format!("{} Downloading v9.9.9 ...", text_update::PROMPT_UPDATE);
    let mut lines = said.lines();
    assert_eq!(lines.next(), Some(text_update::CHECKING_NEWEST));
    let available = text_update::available("v0.4.0", "v9.9.9");
    assert_eq!(lines.next(), Some(available.as_str()));
    assert_eq!(lines.next(), Some(text_update::KEEPS_SETTINGS));
    assert_eq!(lines.next(), Some(wanted.as_str()), "{said}");
    // The line the download opened is closed, then the reason is said.
    let reason = lines.next().expect("the reason");
    assert!(
        reason.starts_with("The download ") && reason.ends_with("Nothing was changed."),
        "{reason}"
    );
    assert_eq!(lines.next(), Some(text::UPDATE_FAILED));
    assert_eq!(lines.next(), None, "{said}");
    assert_eq!(fx.digest(), before, "nothing was changed");
}

#[test]
fn the_newest_release_is_looked_up_in_the_release_folder() {
    // The real lookup, against the folder of `--release-dir`, through the checks of a
    // release on GitHub: the whole command with it.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    assert_eq!(newest_release(&fx.deps), Newest::Known(tag("v9.9.9")));
    let (ended, said) = run_with(&fx, &UpdateArgs::default(), newest_release, "y\n");
    assert_eq!(ended, restart(&fx, "v9.9.9", Some("v0.4.0")), "{said}");
    assert_eq!(std::fs::read(&fx.deps.binary).expect("the program"), NEW);

    // Run again: the release of the folder is the installed one now, so the command
    // says so, gives the code 0 and changes nothing (criterion 8.1), through the real
    // lookup.
    let before = fx.digest();
    let (ended, said) = run_with(&fx, &UpdateArgs::default(), newest_release, "y\n");
    assert_eq!(ended, Ended::Code(EXIT_OK), "{said}");
    assert_eq!(
        said,
        format!(
            "{}\n{}\n",
            text_update::CHECKING_NEWEST,
            text_update::up_to_date("v9.9.9")
        )
    );
    assert_eq!(fx.digest(), before);

    // A folder without any release: unknown, so nothing would be changed.
    let empty = tempfile::tempdir().expect("an empty folder");
    let local = LocalRelease::serve(empty.path()).expect("the folder is served");
    let deps = Deps {
        releases: Releases {
            source: local.source().clone(),
            keys: vec![public_key(TRUSTED)],
            target: Some(fake.target),
            local: Some(Arc::new(local)),
        },
        ..fx.deps.clone()
    };
    assert_eq!(newest_release(&deps), Newest::Unknown);
    // A platform without a release is unknown to the lookup too.
    let none = Deps {
        releases: Releases {
            keys: vec![public_key(TRUSTED)],
            target: None,
            ..Releases::github()
        },
        ..fx.deps.clone()
    };
    assert_eq!(newest_release(&none), Newest::Unknown);
}

#[test]
fn the_restarted_run_checks_the_agents_again() {
    // Criterion 8.2: the run the new program starts checks every agent, says the
    // results, asks nothing and never updates.
    let fake = FakeRelease::good(Platform::WindowsX64, NEW);
    let dir = release_folder(&fake);
    let mut fx = installed_on(dir.path(), fake.target, vec![public_key(TRUSTED)]);
    std::fs::write(&fx.deps.binary, NEW).expect("the new program is in place");
    let sessions = fx.probe.seen().len();
    // Forget the earlier checks: a stored check can only be the new one.
    let mut record = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    for agent in record.agents.values_mut() {
        agent.last_check = None;
    }
    record.release = Some(tag("v9.9.9"));
    fx.deps.store.save(&record).expect("the record is saved");
    // The new program: it is release v9.9.9 and runs from its permanent place.
    fx.deps.version = tag("v9.9.9");
    fx.deps.install_from = None;
    let kept = kept_files(&fx);
    let args = UpdateArgs::parse(&words(&[
        "--restarted",
        "v9.9.9",
        "--updated-from",
        "v0.4.0",
    ]))
    .expect("the arguments");
    let no_lookup = |_: &Deps| -> Newest { panic!("a restarted run looks nothing up") };
    let (ended, said) = run_with(&fx, &args, no_lookup, "n\n");

    assert_eq!(ended, Ended::Code(EXIT_OK), "{said}");
    assert_eq!(
        said,
        format!(
            "{}\nClaude Code: OK\nClaude Desktop: set up, restart Claude Desktop\nCodex: set \
             up, approve the server in Codex\nOpenCode: OK\nAntigravity: OK\n\n{}\n{}\nRestart \
             Claude Desktop\nApprove the server in Codex\n",
            text_update::updated_checking("v9.9.9"),
            text::DONE,
            text::STEPS_LEFT
        )
    );
    assert_eq!(
        fx.probe.seen().len(),
        sessions + ALL.len(),
        "one session per agent, checked again"
    );
    let stored = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    assert_eq!(stored.release, Some(tag("v9.9.9")));
    assert!(
        stored
            .agents
            .values()
            .all(|agent| agent.last_check.is_some()),
        "checked again: {stored:?}"
    );
    // Nothing else was written: the program and the files of the agents are as they
    // were.
    for (file, bytes) in &kept {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    assert_eq!(std::fs::read(&fx.deps.binary).expect("the program"), NEW);

    // A failing check again gives the code 1 (criterion 5.9), and no `Done.`.
    fx.probe.fail_with(SessionFailure::ExitedEarly {
        step: CheckStep::Handshake,
    });
    let (ended, said) = run_with(&fx, &args, |_| Newest::Checking, "");
    assert_eq!(ended, Ended::Code(EXIT_ERROR), "{said}");
    assert!(
        said.starts_with(&format!(
            "{}\nClaude Code: failed",
            text_update::updated_checking("v9.9.9")
        )),
        "{said}"
    );
    assert!(!said.contains(text::DONE), "{said}");
}

#[cfg(unix)]
#[test]
fn the_exit_code_of_the_new_program_is_returned() {
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(code_of(ExitStatus::from_raw(0)), EXIT_OK);
    assert_eq!(
        code_of(ExitStatus::from_raw(i32::from(EXIT_CANCELLED) << 8)),
        EXIT_CANCELLED
    );
    // Killed by a signal: there is no code, so it counts as a failure.
    for signal in [1, 9, 15] {
        assert_eq!(code_of(ExitStatus::from_raw(signal)), EXIT_ERROR);
    }
}

#[cfg(windows)]
#[test]
fn the_exit_code_of_the_new_program_is_returned() {
    use std::os::windows::process::ExitStatusExt;
    assert_eq!(code_of(ExitStatus::from_raw(0)), EXIT_OK);
    assert_eq!(
        code_of(ExitStatus::from_raw(u32::from(EXIT_CANCELLED))),
        EXIT_CANCELLED
    );
    // A code above one byte cannot be returned: it counts as a failure.
    assert_eq!(code_of(ExitStatus::from_raw(0x102)), EXIT_ERROR);
}

#[test]
fn the_new_program_is_started_and_its_code_returned() {
    // The stand-in for the new program is this test program itself, asked to list its
    // tests in the terse form and to match none: it prints nothing and ends at once with
    // the code 0.
    let relaunch = Relaunch {
        program: std::env::current_exe().expect("this program"),
        args: words(&[
            "--list",
            "--format",
            "terse",
            "--exact",
            "zz_no_test_is_called_zz",
        ]),
        tag: tag("v9.9.9"),
    };
    assert_eq!(spawn(&relaunch).expect("the new program starts"), EXIT_OK);
    // A program that is not there cannot be started: said with the kind of the error,
    // never with a path.
    let missing = tempfile::tempdir().expect("a temporary folder");
    let relaunch = Relaunch {
        program: missing.path().join("ragflow-claude-mcp"),
        args: words(&["update", "--restarted", "v9.9.9"]),
        tag: tag("v9.9.9"),
    };
    let error = spawn(&relaunch).expect_err("there is no such program");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    // The sentence names the kind of the error and the release, never a path.
    let kind = error.kind().to_string();
    let said = text_update::restart_failed("v9.9.9", &kind);
    assert_eq!(
        said,
        format!(
            "ragflow-claude-mcp was updated to v9.9.9, but the new program could not be \
             started ({kind}). Your settings and your agents stay as they are. To check \
             your agents, run ragflow-claude-mcp setup and choose Check again."
        )
    );
    assert!(
        !said.contains(&missing.path().display().to_string()),
        "{said}"
    );
}

#[test]
fn the_install_command_run_again_on_an_older_release_asks_once() {
    // Design.md §11: a rerun of the install command on a computer with an older release
    // asks the same question once.
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    let mut fx = with_clis();
    install(&fx);
    let args = bootstrapped(&mut fx, temp.path(), "v0.5.0");
    let releases = (tag("v0.4.0"), tag("v0.5.0"));
    assert_eq!(
        newer_brought(&fx.deps, &args, Mode::Menu).map(|(_, offer)| offer),
        Some(releases.clone())
    );
    assert_eq!(
        newer_brought(&fx.deps, &args, Mode::Fallback).map(|(_, offer)| offer),
        Some(releases.clone())
    );
    let (recorded, brought) = (tag("v0.4.0"), tag("v0.5.0"));
    let kept = kept_files(&fx);
    let before = fx.digest();

    // No: nothing was changed, the code 2.
    let mut out = Vec::new();
    let mut flow = fx.flow(Newest::Unknown);
    let code = install_command(
        &mut flow,
        &recorded,
        &brought,
        &mut "n\n".as_bytes(),
        &mut out,
    );
    assert_eq!(code, Some(EXIT_CANCELLED));
    let said = String::from_utf8(out).expect("UTF-8");
    assert_eq!(
        said,
        format!(
            "{}\n{}\n{} {}\n",
            text_update::brought("v0.4.0", "v0.5.0"),
            text_update::KEEPS_SETTINGS,
            text_update::PROMPT_UPDATE,
            text::NOTHING_CHANGED
        )
    );
    assert_eq!(fx.digest(), before);
    assert_eq!(
        std::fs::read(&fx.deps.binary).expect("the program"),
        PROGRAM
    );

    // The end of the input is no as well, and it closes the line of the question:
    // nothing was changed, the code 2.
    let mut out = Vec::new();
    let mut flow = fx.flow(Newest::Unknown);
    let code = install_command(&mut flow, &recorded, &brought, &mut "".as_bytes(), &mut out);
    assert_eq!(code, Some(EXIT_CANCELLED));
    let said = String::from_utf8(out).expect("UTF-8");
    assert!(
        said.ends_with(&format!(
            "{} \n{}\n",
            text_update::PROMPT_UPDATE,
            text::NOTHING_CHANGED
        )),
        "{said}"
    );
    assert_eq!(
        said.matches(text_update::PROMPT_UPDATE).count(),
        1,
        "{said}"
    );
    assert_eq!(fx.digest(), before);

    // Yes, with Enter: the program the command brought is copied to its permanent
    // place, the agents are checked, and the code is 0.
    let sessions = fx.probe.seen().len();
    let mut out = Vec::new();
    let mut flow = fx.flow(Newest::Unknown);
    let code = install_command(
        &mut flow,
        &recorded,
        &brought,
        &mut "\n".as_bytes(),
        &mut out,
    );
    let said = String::from_utf8(out).expect("UTF-8");
    assert_eq!(code, Some(EXIT_OK), "{said}");
    let start = format!(
        "{}\n{}\n{} {}\n",
        text_update::brought("v0.4.0", "v0.5.0"),
        text_update::KEEPS_SETTINGS,
        text_update::PROMPT_UPDATE,
        text_update::updated_checking("v0.5.0")
    );
    assert!(said.starts_with(&start), "{said}");
    for line in [
        "Claude Code: OK",
        "Claude Desktop: set up, restart Claude Desktop",
        "Codex: set up, approve the server in Codex",
        "OpenCode: OK",
        "Antigravity: OK",
    ] {
        assert!(said.contains(&format!("\n{line}\n")), "{line}: {said}");
    }
    assert!(
        said.ends_with(&format!(
            "\nDone.\nSteps left to you:\nRestart Claude Desktop\nApprove the server in \
             Codex\n{}\n",
            hint()
        )),
        "{said}"
    );
    // The question was asked once.
    assert_eq!(said.matches(text_update::PROMPT_UPDATE).count(), 1);
    assert_eq!(fx.probe.seen().len(), sessions + ALL.len());
    assert_eq!(std::fs::read(&fx.deps.binary).expect("copied"), NEW);
    for (file, bytes) in &kept {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    let stored = fx
        .deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record");
    assert_eq!(stored.release, Some(tag("v0.5.0")));
    assert_eq!(
        stored.binary,
        Some(BinaryInfo {
            path: fx.deps.binary.clone(),
            sha256: Sha256Hex::of(NEW),
        })
    );
    assert!(stored.settings_file.is_some());
}

#[test]
fn the_install_command_of_the_same_or_an_older_release_opens_the_installer() {
    // No question is asked, so the installer goes on to its screens.
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    for brought in ["v0.4.0", "v0.3.0"] {
        let mut fx = with_clis();
        install(&fx);
        let args = bootstrapped(&mut fx, temp.path(), brought);
        assert!(
            newer_brought(&fx.deps, &args, Mode::Menu).is_none(),
            "{brought}"
        );
    }
    // A first install is no update either.
    let mut fx = with_clis();
    let args = bootstrapped(&mut fx, temp.path(), "v0.5.0");
    assert!(newer_brought(&fx.deps, &args, Mode::Menu).is_none());
    // Without a terminal the install command keeps its own run.
    let mut fx = with_clis();
    install(&fx);
    let args = bootstrapped(&mut fx, temp.path(), "v0.5.0");
    assert!(newer_brought(&fx.deps, &args, Mode::NoTerminal).is_none());
    // `setup` on its own brought no program, and neither did a run from the permanent
    // place.
    let plain = SetupArgs::parse(&[]).expect("no arguments");
    assert!(newer_brought(&fx.deps, &plain, Mode::Menu).is_none());
    let mut no_copy = fx.deps.clone();
    no_copy.install_from = None;
    assert!(newer_brought(&no_copy, &args, Mode::Menu).is_none());
}

#[test]
fn the_program_brought_by_an_older_install_command_is_never_planned() {
    // A rerun of an older or of the same install command on an installed computer:
    // the program it brought is not planned, so that neither the review nor the run
    // without a terminal can replace the installed program, and the home screen
    // says so.
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    for (brought, installed) in [("v0.3.0", "v0.4.0"), ("v0.4.0", "v0.4.0")] {
        let mut fx = with_clis();
        install(&fx);
        let _args = bootstrapped(&mut fx, temp.path(), brought);
        let flow = fx.flow(Newest::Unknown);
        assert!(flow.deps.install_from.is_none(), "{brought}: still planned");
        let home = flow.home();
        assert!(
            home.notes
                .contains(&text::brought_not_newer(brought, installed)),
            "{brought}: {:?}",
            home.notes
        );
    }
    // A newer release is planned, and without the note.
    let mut fx = with_clis();
    install(&fx);
    let _args = bootstrapped(&mut fx, temp.path(), "v0.5.0");
    let flow = fx.flow(Newest::Unknown);
    assert!(
        flow.deps.install_from.is_some(),
        "a newer release is planned"
    );
    assert!(
        !flow
            .home()
            .notes
            .contains(&text::brought_not_newer("v0.5.0", "v0.4.0")),
        "no note for a newer release"
    );
}

#[test]
fn a_rerun_that_would_change_more_than_the_program_asks_nothing() {
    // An entry of an agent was deleted outside the installer: adding it again must be
    // shown first (criteria 5.4 and 6.4), so the one question is not asked and the
    // screens of the installer take over. Nothing is written here.
    let temp = tempfile::tempdir().expect("the temporary folder of the install command");
    let mut fx = with_clis();
    install(&fx);
    let args = bootstrapped(&mut fx, temp.path(), "v0.5.0");
    let (_, (recorded, brought)) =
        newer_brought(&fx.deps, &args, Mode::Menu).expect("the release is newer");
    let codex = fx.home.home().join(".codex").join("config.toml");
    std::fs::remove_file(&codex).expect("deleted outside the installer");
    let before = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    let mut out = Vec::new();
    let code = install_command(
        &mut flow,
        &recorded,
        &brought,
        &mut "y\n".as_bytes(),
        &mut out,
    );
    assert_eq!(code, None, "the screens of the installer show the change");
    assert!(out.is_empty(), "nothing was asked");
    assert_eq!(fx.digest(), before);
    assert_eq!(
        std::fs::read(&fx.deps.binary).expect("the program"),
        PROGRAM
    );
}
