//! The command `ragflow-claude-mcp update` (task 8.1 of the spec
//! `.kiro/specs/agent-setup`; design.md §1 "The entry" and §11 "`update`"; criteria 8.1 to
//! 8.4 and 5.9). Ported from mmhmem, `src/setup/ui/update.rs` of that project
//! (Apache-2.0), reduced to what this crate needs. Plain questions, so it works in every
//! terminal.
//!
//! **`ragflow-claude-mcp update`** ([`run`]). Without a terminal nothing is read or changed:
//! the refusal, on stderr as those of `setup`, says what to run instead
//! ([`refuse_without_terminal`], criterion 8.4). Without an install record it says to run
//! `setup` first, and a build without a release key, or a platform without a release, is
//! refused too (criteria 3.6 and 3.9): all before anything is looked up. Then it prints
//! `Looking for a newer release...` and looks the newest release up: when that fails,
//! nothing was changed and the exit code is 1; when the newest is the installed one, it
//! says so and the exit code is 0 (criterion 8.1). Otherwise it says which release is
//! installed and which is available, that the settings and the agents
//! stay as they are, and asks `Update now? [Y/n]` once (criterion 8.3): Enter is yes; `n`
//! or the end of the input is `Nothing was changed.`, exit code 2. A yes downloads the
//! release with the progress line on stderr, verifies it (Requirement 3), prints
//! `signature and checksum OK.`, replaces the program at its recorded path, records the
//! new release and hash, and starts the new program as `update --restarted <tag>
//! [--updated-from <tag>]` on the same terminal ([`spawn`]): the exit code of the command
//! is the one of the new program. The restarted run checks the agents again (criterion
//! 8.2) and never updates.
//!
//! **The install command run again** (`rerun_of_the_install_command`): when it brought a
//! release newer than the recorded one, the same question once, said as of the program
//! the command brings (`text_update::BROUGHT`). Yes copies the program it brought, which
//! the install command checked, to its permanent place with the recorded choices and
//! checks the agents, as a confirm does; no, or the end of the input, is `Nothing was
//! changed.`, exit code 2. When the recorded choices would change anything else, the
//! question is not asked and the installer goes on to its screens, which show every
//! change (criteria 5.4 and 6.4). Without a terminal the install command keeps its run
//! of task 7.4. A brought release that is not newer is never planned, with or without a
//! terminal (`flow_install::keep_installed_program`), so the question is never asked for
//! it.
//!
//! Differences from mmhmem: the refusal of a build without a release key, or of a platform
//! without a release, comes before the lookup and the question; the restarted run gets no
//! `--release-dir`, which it does not need.

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use super::flow::{Flow, Newest};
use super::text_update;
use super::{
    Deps, EXIT_CANCELLED, EXIT_ERROR, EXIT_OK, Mode, SetupArgs, current_mode, process_deps, text,
};
use crate::setup::download_line::Reporter;
use crate::setup::record::{ReleaseTag, Target};
use crate::setup::release_latest::latest_release_within;

/// How long `update` waits for each request of the newest-release lookup.
pub const NEWEST_WAIT: Duration = Duration::from_secs(15);

/// The internal arguments of `ragflow-claude-mcp update`; never shown in `--help`
/// (design.md §1).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpdateArgs {
    /// A folder with the files of a release (`--release-dir <dir>`), for the tests, the
    /// end-to-end job and maintainers; it is served on `127.0.0.1` to the normal checks of
    /// a release.
    pub release_dir: Option<PathBuf>,
    /// This run was started by the previous program right after its update
    /// (`--restarted <tag>`): it checks the agents again.
    pub restarted: Option<String>,
    /// With `--restarted`: the release the previous run updated from
    /// (`--updated-from <tag>`). The previous program passes it on and nothing reads
    /// it: the restarted run checks the agents, whatever the release was.
    pub updated_from: Option<String>,
}

impl UpdateArgs {
    /// Parses the arguments after `update` in pairs, as [`SetupArgs::parse`] does;
    /// `--bootstrap` is refused, since only the install command brings a program
    /// (design.md §1). `Err` holds the argument that is not an option of `update`; it is
    /// never printed: the caller prints [`text_update::BAD_ARGUMENT`] instead.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let setup = SetupArgs::parse(args)?;
        if setup.bootstrap.is_some() {
            return Err("--bootstrap".to_owned());
        }
        Ok(Self {
            release_dir: setup.release_dir,
            restarted: setup.restarted,
            updated_from: setup.updated_from,
        })
    }

    /// The same arguments as the ones of `setup`: what `process_deps` reads.
    fn setup_args(&self) -> SetupArgs {
        SetupArgs {
            bootstrap: None,
            release_dir: self.release_dir.clone(),
            restarted: self.restarted.clone(),
            updated_from: self.updated_from.clone(),
        }
    }
}

/// Without a terminal: says to run `ragflow-claude-mcp update` in a terminal window on
/// `out` and gives [`EXIT_ERROR`] (criterion 8.4); `None` when the run may go on. Nothing
/// is read and nothing is changed before it. `run` gives stderr for `out`, as `setup`
/// gives it for its refusals.
pub fn refuse_without_terminal(mode: Mode, out: &mut dyn Write) -> Option<u8> {
    if mode != Mode::NoTerminal {
        return None;
    }
    let _ = writeln!(out, "{}", text_update::NEEDS_TERMINAL);
    Some(EXIT_ERROR)
}

/// The entry of `ragflow-claude-mcp update`: gives the exit code of the command (criterion
/// 5.9). The module docs tell the order of its steps; each refusal comes before anything
/// is read or changed.
pub fn run(args: UpdateArgs) -> u8 {
    // A `--release-dir` that is no folder is refused first, as `setup` refuses it.
    let setup = args.setup_args();
    if let Some(dir) = setup.release_dir.as_ref().filter(|dir| !dir.is_dir()) {
        eprintln!("{}", text::no_release_folder(&dir.display().to_string()));
        return EXIT_ERROR;
    }
    // Without a terminal the refusal goes to stderr, as those of `setup` do.
    if let Some(code) = refuse_without_terminal(current_mode(), &mut std::io::stderr().lock()) {
        return code;
    }
    let Some(deps) = process_deps(&setup) else {
        eprintln!("{}", text::NO_HOME);
        return EXIT_ERROR;
    };
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    match command(
        deps,
        &args,
        newest_release,
        Reporter::stderr,
        &mut input,
        &mut out,
    ) {
        Ended::Code(code) => code,
        Ended::Restart(relaunch) => match spawn(&relaunch) {
            Ok(code) => code,
            Err(error) => {
                eprintln!(
                    "{}",
                    text_update::restart_failed(relaunch.tag.as_str(), &error.kind().to_string())
                );
                EXIT_ERROR
            }
        },
    }
}

/// How `command` ends.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    /// The run is over: the exit code of the command.
    Code(u8),
    /// The program was replaced: the new one is started with this, and its exit code is
    /// the one of the command (criterion 8.3).
    Restart(Relaunch),
}

/// The new program to start after an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relaunch {
    /// The program at its permanent place.
    pub program: PathBuf,
    /// `update --restarted <tag>`, then `--updated-from <tag>` when a release was recorded.
    pub args: Vec<String>,
    /// The release updated to.
    pub tag: ReleaseTag,
}

/// The real start of the new program: runs it with this process's stdin, stdout and
/// stderr (the same terminal) and waits for it. `Err` when it could not start; a process
/// that ends without an exit code counts as 1.
pub fn spawn(relaunch: &Relaunch) -> std::io::Result<u8> {
    let status = std::process::Command::new(&relaunch.program)
        .args(&relaunch.args)
        .status()?;
    Ok(code_of(status))
}

/// The exit code of a finished process, as the command returns it.
fn code_of(status: ExitStatus) -> u8 {
    status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(EXIT_ERROR)
}

/// The command over a flow built from `deps`, for a run that was not restarted: `lookup`
/// answers the newest release, `line` gives the progress line of the download
/// ([`Reporter::stderr`]; a test gives one that draws into memory), the answers come from
/// `input` and the sentences go to `out`. After a verified update the caller starts the
/// new program (`Ended::Restart`).
fn command(
    deps: Deps,
    args: &UpdateArgs,
    lookup: impl FnOnce(&Deps) -> Newest,
    line: impl FnOnce(&str) -> Reporter,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Ended {
    let mut flow = Flow::load(deps);
    let mut p = Prompt { input, out };
    if let Some(tag) = restarted_tag(args) {
        return Ended::Code(resumed(&mut flow, &tag, &mut p));
    }
    if flow.record().is_none() {
        p.say(text_update::NOT_SET_UP);
        return Ended::Code(EXIT_ERROR);
    }
    // Nothing could be done with a newer release: said before anything is looked up,
    // since the lookup could not lead to anything (criteria 3.6 and 3.9).
    if let Some(refusal) = flow.update_refusal() {
        p.say(&refusal.to_string());
        return Ended::Code(EXIT_ERROR);
    }
    p.say(text_update::CHECKING_NEWEST);
    flow.set_newest(lookup(&flow.deps));
    let installed = flow.installed_release();
    if *flow.newest() == Newest::Unknown || *flow.newest() == Newest::Checking {
        p.say(text_update::NEWEST_UNKNOWN);
        return Ended::Code(EXIT_ERROR);
    }
    // The newest stable release is the installed one, is older, or is not stable
    // (criterion 3.8): nothing to do (criterion 8.1).
    let Some(newest) = flow.newer_release() else {
        p.say(&text_update::up_to_date(installed.as_str()));
        return Ended::Code(EXIT_OK);
    };
    p.say(&text_update::available(installed.as_str(), newest.as_str()));
    p.say(text_update::KEEPS_SETTINGS);
    if !p.yes(text_update::PROMPT_UPDATE) {
        p.say(text::NOTHING_CHANGED);
        return Ended::Code(EXIT_CANCELLED);
    }
    // One progress line (bytes, percent, speed, time left) while the release downloads
    // (criterion 8.3): on stderr, while the sentences go to stdout.
    let reporter = line(newest.as_str());
    let from = flow.record().and_then(|record| record.release.clone());
    p.start(&text_update::downloading(newest.as_str()));
    match flow.replace_program(&newest, reporter.hook()) {
        Ok(problem) => {
            reporter.finish();
            // The note of the verification ends the line the prompt started.
            p.say(&format!(" {}", text_update::VERIFIED));
            if let Some(problem) = problem {
                p.say(&problem);
            }
            Ended::Restart(Relaunch {
                program: flow.program_path(),
                args: restarted_args(&newest, from.as_ref()),
                tag: newest,
            })
        }
        Err(error) => {
            reporter.finish();
            p.say("");
            p.say(&flow.shown(&error.to_string()));
            p.say(text::UPDATE_FAILED);
            Ended::Code(EXIT_ERROR)
        }
    }
}

/// `update --restarted <tag> [--updated-from <tag>]`: what the new program is started
/// with.
fn restarted_args(tag: &ReleaseTag, from: Option<&ReleaseTag>) -> Vec<String> {
    let mut args = vec![
        "update".to_owned(),
        "--restarted".to_owned(),
        tag.as_str().to_owned(),
    ];
    if let Some(from) = from {
        args.extend(["--updated-from".to_owned(), from.as_str().to_owned()]);
    }
    args
}

/// The release this run was restarted into, when it was (`--restarted <tag>` with a tag
/// that reads).
fn restarted_tag(args: &UpdateArgs) -> Option<ReleaseTag> {
    args.restarted
        .as_deref()
        .and_then(|tag| ReleaseTag::try_from(tag.to_owned()).ok())
}

/// The run the previous program started right after its update: the agents are checked
/// again (criterion 8.2), the results are said, and nothing else happens. Gives the exit
/// code (criterion 5.9).
fn resumed(flow: &mut Flow, tag: &ReleaseTag, p: &mut Prompt) -> u8 {
    if flow.record().is_none() {
        p.say(text_update::NOT_SET_UP);
        return EXIT_ERROR;
    }
    p.say(&text_update::updated_checking(tag.as_str()));
    flow.run_check();
    for line in result_lines(flow) {
        p.say(&line);
    }
    flow.exit_code()
}

/// The lines of the results without their heading `Checking ...` (the sentence before them
/// says the same): one per agent, the lines of a record that could not be saved, then
/// `Done.`, said only when the exit code is 0 (criterion 5.9), and the steps left to the
/// user as the progress screen shows them.
fn result_lines(flow: &Flow) -> Vec<String> {
    let Some(progress) = flow.progress() else {
        return Vec::new();
    };
    let mut lines: Vec<String> = Vec::new();
    for line in &progress.lines {
        let heading = line == text::CHECKING || (line.is_empty() && lines.is_empty());
        if !heading {
            lines.push(line.clone());
        }
    }
    let ok = progress.code == EXIT_OK;
    if ok {
        lines.push(String::new());
        lines.push(text::DONE.to_owned());
    }
    if !progress.steps_left.is_empty() {
        if !ok {
            lines.push(String::new());
        }
        lines.push(text::STEPS_LEFT.to_owned());
        lines.extend(progress.steps_left.iter().cloned());
    }
    lines
}

/// The newest stable release among the releases of `deps`: [`Newest::Unknown`] when the
/// lookup fails, takes too long, or the platform has no release.
fn newest_release(deps: &Deps) -> Newest {
    let releases = &deps.releases;
    let Some(target) = releases.target else {
        return Newest::Unknown;
    };
    match latest_release_within(&releases.source, target, NEWEST_WAIT) {
        Ok(latest) => Newest::Known(latest.tag),
        Err(_) => Newest::Unknown,
    }
}

/// The install command run again on a computer with an older release (design.md §11): in
/// a terminal, the question of `command` once, before the screens of the installer.
/// `Some` is the exit code of the run. `None` when this is not such a rerun (not started
/// by the install command, nothing installed, or the release it brought is not newer), so
/// the installer goes on.
pub(super) fn rerun_of_the_install_command(
    deps: &Deps,
    args: &SetupArgs,
    mode: Mode,
) -> Option<u8> {
    let (mut flow, (recorded, brought)) = newer_brought(deps, args, mode)?;
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    install_command(&mut flow, &recorded, &brought, &mut input, &mut out)
}

/// The flow of a rerun of the install command that brought a newer release, and the two
/// releases (`recorded`, `brought`). `None` unless the install command started this run in
/// a terminal from a program that is not the installed one, and brought a release newer
/// than the recorded one.
fn newer_brought(
    deps: &Deps,
    args: &SetupArgs,
    mode: Mode,
) -> Option<(Flow, (ReleaseTag, ReleaseTag))> {
    if mode == Mode::NoTerminal {
        return None;
    }
    // The install command names the release it brought; `setup` on its own brought none.
    // Whether a program was brought, and whether it is newer, `bootstrap_offer` says.
    args.bootstrap.as_deref()?;
    let flow = Flow::load(deps.clone());
    let offer = flow.bootstrap_offer()?;
    Some((flow, offer))
}

/// The question of the rerun: the two releases, said as of a program that is already on
/// this computer ([`text_update::brought`]), that the settings and the agents stay as
/// they are, and `Update now? [Y/n]` once. Yes confirms the plan of the recorded
/// choices, which is the program the install command brought and nothing else, and
/// checks the agents; no, or the end of the input, is `Nothing was changed.` with the
/// exit code 2. `None`, and nothing asked, when that plan would change anything else:
/// the screens of the installer show it before anything is written (criteria 5.4 and
/// 6.4).
fn install_command(
    flow: &mut Flow,
    recorded: &ReleaseTag,
    brought: &ReleaseTag,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Option<u8> {
    flow.selection = flow.recorded_selection();
    flow.make_plan();
    let only_program = flow.planned.as_ref().is_some_and(|planned| {
        planned.problems.is_empty()
            && !planned.plan.changes.is_empty()
            && planned
                .plan
                .changes
                .iter()
                .all(|change| matches!(change.target, Target::Binary { .. }))
    });
    if !only_program {
        return None;
    }
    let mut p = Prompt { input, out };
    p.say(&text_update::brought(recorded.as_str(), brought.as_str()));
    p.say(text_update::KEEPS_SETTINGS);
    if !p.yes(text_update::PROMPT_UPDATE) {
        p.say(text::NOTHING_CHANGED);
        return Some(EXIT_CANCELLED);
    }
    flow.confirm();
    p.say(&text_update::updated_checking(brought.as_str()));
    for line in result_lines(flow) {
        p.say(&line);
    }
    Some(flow.exit_code())
}

/// The plain questions and answers of the command.
struct Prompt<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
}

impl Prompt<'_> {
    /// Writes `line` and ends the line.
    fn say(&mut self, line: &str) {
        let _ = writeln!(self.out, "{line}");
    }

    /// Writes `text` without ending the line.
    fn start(&mut self, text: &str) {
        let _ = write!(self.out, "{text}");
        let _ = self.out.flush();
    }

    /// Asks `prompt` until the answer is yes (Enter too) or no; the end of the input, or
    /// an input that cannot be read, is no (criterion 8.3).
    fn yes(&mut self, prompt: &str) -> bool {
        loop {
            self.start(&format!("{prompt} "));
            let mut line = String::new();
            match self.input.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    self.say("");
                    return false;
                }
                Ok(_) => {}
            }
            match line.trim().to_lowercase().as_str() {
                "" | "y" | "yes" => return true,
                "n" | "no" => return false,
                _ => self.say(text_update::BAD_ANSWER),
            }
        }
    }
}
