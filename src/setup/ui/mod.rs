//! The entry of the installer, `ragflow-claude-mcp setup` (task 7.1 of the spec
//! `.kiro/specs/agent-setup`; design.md §1 "The entry" and §9 "The menu"; criteria 5.6 to
//! 5.9). Ported from mmhmem, `src/setup/ui/mod.rs` of that project (Apache-2.0), reduced to
//! what this crate needs.
//!
//! The binary sends `setup` here: [`SetupArgs::parse`] takes the internal arguments of the
//! install command and of the tests, in pairs and hidden from `--help`; anything else is a
//! bad argument, printed as [`text::BAD_ARGUMENT`] with the exit code 2 (criterion 5.8).
//! [`run`] gives the exit code of the command (criterion 5.9).
//!
//! [`run`] refuses on stderr, and before anything is read or changed, a `--release-dir`
//! that is not a folder, a run without a terminal that was not started by the install
//! command ([`text::NEEDS_TERMINAL`], criterion 5.7) and a process without a home folder
//! ([`text::NO_HOME`]). Then it reads the environment once (`process_deps`), lets a rerun
//! of the install command that brought a newer release ask its one question
//! (`update::rerun_of_the_install_command`, task 8.1) and hands the result to the front
//! end of the mode ([`detect_mode`]): the full-screen menu (task 7.3), the numbered
//! prompts and the run without a terminal (task 7.4). The screens go to stdout and the
//! refusals to stderr (criterion 12.4).
//!
//! [`Deps`] is what every screen needs from outside. Only `process_deps` reads the
//! process; tests build a `Deps` from arguments, over a temporary home.
//!
//! [`flow`] is the controller behind the three front ends (task 7.2): the
//! screen models that the menu and the prompts drive, built from [`Deps`]
//! with [`flow::Flow::load`].
//!
//! [`update`] is the command `ragflow-claude-mcp update` (task 8.1): [`update::run`] asks
//! once, downloads the release with the progress line, replaces the program and starts the
//! new one. Its sentences are `text_update.rs`.

mod app;
mod app_draw;
mod app_term;
mod fallback;
mod fallback_default;
#[cfg(test)]
mod fixtures;
pub mod flow;
mod flow_apply;
mod flow_home;
mod flow_install;
mod flow_remove;
mod flow_review;
mod flow_select;
mod flow_settings;
mod flow_update;
pub mod text;
pub mod text_remove;
pub mod text_update;
pub mod update;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::setup::agents::Env;
use crate::setup::check_agent::{McpProbe, ServerProbe};
use crate::setup::record::{ReleaseTag, UtcTimestamp};
use crate::setup::record_store::RecordStore;
use crate::setup::release::ReleaseSource;
use crate::setup::release_keys::trusted_release_keys;
use crate::setup::release_local::LocalRelease;
use crate::setup::release_target::Target;
use crate::setup::running::run_by;
use crate::setup::user_path::{UserPathStore, process_store};

use flow::{ModelTester, ServerModelTester};

/// The exit code of a run where everything is done and every chosen agent passed its check
/// or has only steps left to the user (criterion 5.9).
pub const EXIT_OK: u8 = 0;

/// The exit code of a failure or of a refusal (criterion 5.9).
pub const EXIT_ERROR: u8 = 1;

/// The exit code of a bad argument or of a cancel before the confirm (criteria 5.5, 5.8
/// and 5.9).
pub const EXIT_CANCELLED: u8 = 2;

/// The internal arguments of `ragflow-claude-mcp setup`; never shown in `--help`
/// (design.md §1).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SetupArgs {
    /// The release the install command downloaded (`--bootstrap <tag>`): the installer is
    /// running from the temporary folder of that command.
    pub bootstrap: Option<String>,
    /// A folder with the files of a release (`--release-dir <dir>`), for the tests, the
    /// end-to-end job and maintainers; it is served on `127.0.0.1` to the normal checks of
    /// a release.
    pub release_dir: Option<PathBuf>,
    /// This run was started by the previous program right after its update
    /// (`--restarted <tag>`).
    pub restarted: Option<String>,
    /// With `--restarted`: the release the previous run updated from
    /// (`--updated-from <tag>`).
    pub updated_from: Option<String>,
}

impl SetupArgs {
    /// Parses the arguments after `setup`, in pairs: a flag and its value. `Err` holds the
    /// argument that is not an option of `setup`, or a flag without its value; it is never
    /// printed: the caller prints [`text::BAD_ARGUMENT`] instead (criterion 5.8).
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut out = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let value = it.next();
            match (arg.as_str(), value) {
                ("--bootstrap", Some(v)) => out.bootstrap = Some(v.clone()),
                ("--release-dir", Some(v)) => out.release_dir = Some(PathBuf::from(v)),
                ("--restarted", Some(v)) => out.restarted = Some(v.clone()),
                ("--updated-from", Some(v)) => out.updated_from = Some(v.clone()),
                _ => return Err(arg.clone()),
            }
        }
        Ok(out)
    }
}

/// How `setup` talks to the user (design.md §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The full-screen menu, for a terminal that can show it (task 7.3).
    Menu,
    /// The same screens as numbered prompts: `TERM=dumb`, or a raw mode that cannot be
    /// entered (criterion 5.6; task 7.4).
    Fallback,
    /// No terminal on stdin or on stdout: only the install command may act (criterion 5.7;
    /// task 7.4).
    NoTerminal,
}

/// Picks the mode from the facts of the terminal: no terminal on stdin or on stdout gives
/// [`Mode::NoTerminal`]; `TERM=dumb`, in any case, gives [`Mode::Fallback`]; else
/// [`Mode::Menu`].
pub fn detect_mode(stdin_tty: bool, stdout_tty: bool, term: Option<&str>) -> Mode {
    if !stdin_tty || !stdout_tty {
        Mode::NoTerminal
    } else if term.is_some_and(|term| term.eq_ignore_ascii_case("dumb")) {
        Mode::Fallback
    } else {
        Mode::Menu
    }
}

/// Where releases come from and the keys they must be signed with (component 10 of the
/// design).
#[derive(Debug, Clone)]
pub struct Releases {
    /// The release server: GitHub, or the folder of `--release-dir` served on `127.0.0.1`.
    pub source: ReleaseSource,
    /// The keys built into this program ([`trusted_release_keys`]); when the list is
    /// empty, no download is trusted (criterion 3.6).
    pub keys: Vec<[u8; 32]>,
    /// The platform of this computer; `None` when no release is for it (criterion 3.9).
    pub target: Option<Target>,
    /// Keeps the folder of `--release-dir` served for as long as the run lasts.
    pub local: Option<Arc<LocalRelease>>,
}

impl Releases {
    /// The releases of GitHub, checked with the keys built into this program.
    pub fn github() -> Self {
        Self {
            source: ReleaseSource::github(),
            keys: trusted_release_keys(),
            target: Target::current().ok(),
            local: None,
        }
    }

    /// The folder of `--release-dir`, served by `server`, checked with the same keys.
    pub fn local(server: LocalRelease) -> Self {
        Self {
            source: server.source().clone(),
            local: Some(Arc::new(server)),
            ..Self::github()
        }
    }
}

/// The programs, by name, that run the program at a path in other processes: the server that an
/// agent started, another window. Empty when none does.
pub type InUse = Arc<dyn Fn(&Path) -> Vec<String> + Send + Sync>;

/// The clock that names a run: the UTC time a plan is made at, which names
/// the folder of its backups (design.md §3). The real one is the wall
/// clock; a test fixes it.
pub type RunClock = Arc<dyn Fn() -> UtcTimestamp + Send + Sync>;

/// Everything the screens need from outside, so that the tests run over a temporary home.
#[derive(Clone)]
pub struct Deps {
    /// The environment of the agents: their folders, `PATH`, the system, and the runner
    /// of their own commands.
    pub env: Env,
    /// Where the install record and the backups live.
    pub store: RecordStore,
    /// The program the agents are set up to launch: always its permanent place, never a
    /// temporary copy.
    pub binary: PathBuf,
    /// The program to copy to [`Deps::binary`]: the running program when the install
    /// command started it from a temporary folder (`--bootstrap <tag>`), or when nothing is
    /// installed yet. `None` keeps what is there.
    pub install_from: Option<PathBuf>,
    /// The user's `PATH` value: the registry on Windows, none elsewhere. The
    /// flows add the folder of the program to it once, as a reviewed change.
    pub paths: Arc<dyn UserPathStore>,
    /// Where a newer release comes from and the keys it must be signed with.
    pub releases: Releases,
    /// The release this program is from: the tag of this build, or the one the
    /// install command brought (`--bootstrap <tag>`). The record names it after
    /// an install.
    pub version: ReleaseTag,
    /// The clock that names a run ([`RunClock`]): the time of the backup
    /// folder.
    pub now: RunClock,
    /// The session over MCP of the check of an agent: the real one, which
    /// starts the server, or a double in tests.
    pub probe: Arc<dyn McpProbe>,
    /// The test of the model of query deepening (criterion 2.7): the real one,
    /// through the provider of the server, or a double in tests.
    pub model: Arc<dyn ModelTester>,
    /// The programs that still run the installed program in other processes: a removal keeps
    /// it then and names them (criterion 8.7).
    pub in_use: InUse,
}

/// The [`Deps`] of a real run, and the only place that reads the environment of the
/// process and the place of the running program. `None` when no home folder is known (or
/// when the server of a `--release-dir` folder could not be started); `run` then prints
/// [`text::NO_HOME`] and changes nothing.
fn process_deps(args: &SetupArgs) -> Option<Deps> {
    let env = Env::from_process()?;
    let store = RecordStore::locate(&env.dirs.location_input()).ok()?;
    // The agents always launch the program at its permanent place: the recorded one, else
    // the standard place of this system.
    let recorded = store.load().ok().flatten().and_then(|record| record.binary);
    let binary = recorded.map_or_else(|| env.dirs.program_path(), |binary| binary.path);
    let running = std::env::current_exe().ok();
    let install_from = running.filter(|running| {
        !same_file(running, &binary) && (args.bootstrap.is_some() || !binary.exists())
    });
    // The install command names the release it brought; else this is the
    // build's own.
    let own = ReleaseTag::try_from(format!("v{}", env!("CARGO_PKG_VERSION"))).ok();
    let version = args
        .bootstrap
        .as_deref()
        .and_then(|tag| ReleaseTag::try_from(tag.to_owned()).ok())
        .or(own)?;
    let mut deps = Deps {
        env,
        store,
        binary,
        install_from,
        paths: process_store(),
        releases: Releases::github(),
        version,
        now: Arc::new(UtcTimestamp::now),
        probe: Arc::new(ServerProbe),
        model: Arc::new(ServerModelTester),
        in_use: Arc::new(run_by),
    };
    if let Some(dir) = &args.release_dir {
        // `run` made sure that the folder is a folder before anything was read.
        deps.releases = Releases::local(LocalRelease::serve(dir).ok()?);
    }
    Some(deps)
}

/// Whether two paths name the same file, also through links.
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        // One of them is not there: the paths as they were given.
        _ => a == b,
    }
}

/// The entry of `ragflow-claude-mcp setup`: gives the exit code of the command (criterion
/// 5.9). The module docs tell the order of its refusals; each comes before anything is
/// read or changed.
pub fn run(args: SetupArgs) -> u8 {
    let mode = current_mode();
    if let Some(sentence) = early_refusal(&args, mode) {
        eprintln!("{sentence}");
        return EXIT_ERROR;
    }
    let Some(deps) = process_deps(&args) else {
        eprintln!("{}", text::NO_HOME);
        return EXIT_ERROR;
    };
    // The install command run again on a computer with an older release asks the question
    // of the update once, before the screens (task 8.1; design.md §11).
    if let Some(code) = update::rerun_of_the_install_command(&deps, &args, mode) {
        return code;
    }
    match mode {
        Mode::Menu => run_menu(deps, &args),
        Mode::Fallback => run_fallback(deps, &args),
        Mode::NoTerminal => run_without_terminal(deps, &args),
    }
}

/// What `run` refuses before anything is read: the sentence for stderr, or `None` when
/// the run may go on. A `--release-dir` that is not a folder comes first; then a run
/// without a terminal that was not started by the install command (criterion 5.7).
fn early_refusal(args: &SetupArgs, mode: Mode) -> Option<String> {
    if let Some(dir) = args.release_dir.as_ref().filter(|dir| !dir.is_dir()) {
        return Some(text::no_release_folder(&dir.display().to_string()));
    }
    if mode == Mode::NoTerminal && args.bootstrap.is_none() {
        return Some(text::NEEDS_TERMINAL.to_owned());
    }
    None
}

/// The mode of this process: its standard streams and its `TERM`.
fn current_mode() -> Mode {
    let term = std::env::var("TERM").ok();
    detect_mode(
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
        term.as_deref(),
    )
}

/// The full-screen menu, for a terminal that can show it (criterion 5.1). A terminal
/// whose raw mode or alternate screen is refused gets the numbered prompts instead
/// (criterion 5.6), with the dependencies as they were.
fn run_menu(deps: Deps, args: &SetupArgs) -> u8 {
    match app_term::run_terminal(deps) {
        Ok(done) => done.said(),
        Err(unavailable) => run_fallback(unavailable.0, args),
    }
}

/// The same screens as numbered prompts, for `TERM=dumb` or a terminal whose raw mode
/// cannot be entered (criterion 5.6): [`fallback`] loads the flow, looks the newest
/// release up away from the thread that reads the console and runs the session.
fn run_fallback(deps: Deps, _args: &SetupArgs) -> u8 {
    fallback::start(deps)
}

/// The run without a terminal, started by the install command (criterion 5.7): only
/// `--bootstrap` gets here, because `early_refusal` answered every other run without a
/// terminal. [`fallback_default::bootstrap`] reads the environment of the process.
fn run_without_terminal(deps: Deps, args: &SetupArgs) -> u8 {
    fallback_default::bootstrap(deps, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::agents::SystemRunner;
    use crate::setup::dirs::UserDirs;
    use crate::setup::plan::Action;
    use crate::setup::record::{Os, PendingUserStep};
    use crate::setup::user_path::NoUserPath;

    /// The arguments after `setup`, as `main` hands them over.
    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The last word before each colon of `text`, a word being letters, digits and `_`:
    /// what stands where the name of a key would stand before its value.
    fn words_before_a_colon(text: &str) -> Vec<String> {
        text.match_indices(':')
            .map(|(at, _)| {
                let before = text[..at].trim_end();
                before
                    .chars()
                    .rev()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect::<Vec<char>>()
                    .into_iter()
                    .rev()
                    .collect()
            })
            .collect()
    }

    /// Whether `word` names a secret, as `RAGFLOW_API_KEY` or `token` do.
    fn names_a_secret(word: &str) -> bool {
        let lower = word.to_lowercase();
        ["key", "token", "secret", "password"]
            .iter()
            .any(|ending| lower.ends_with(ending))
    }

    #[test]
    fn parses_the_arguments_in_pairs() {
        let args = SetupArgs::parse(&words(&[
            "--bootstrap",
            "v0.4.0",
            "--release-dir",
            "releases",
            "--restarted",
            "v0.4.1",
            "--updated-from",
            "v0.4.0",
        ]))
        .unwrap();
        assert_eq!(args.bootstrap.as_deref(), Some("v0.4.0"));
        assert_eq!(args.release_dir, Some(PathBuf::from("releases")));
        assert_eq!(args.restarted.as_deref(), Some("v0.4.1"));
        assert_eq!(args.updated_from.as_deref(), Some("v0.4.0"));
    }

    #[test]
    fn the_empty_list_is_no_option() {
        assert_eq!(SetupArgs::parse(&[]), Ok(SetupArgs::default()));
        let none = SetupArgs::default();
        assert!(none.bootstrap.is_none() && none.release_dir.is_none());
        assert!(none.restarted.is_none() && none.updated_from.is_none());
    }

    #[test]
    fn a_flag_without_its_value_is_a_bad_argument() {
        for flag in [
            "--bootstrap",
            "--release-dir",
            "--restarted",
            "--updated-from",
        ] {
            assert_eq!(
                SetupArgs::parse(&words(&[flag])),
                Err(flag.to_owned()),
                "{flag}"
            );
            let after_a_pair = words(&["--bootstrap", "v0.4.0", flag]);
            assert_eq!(
                SetupArgs::parse(&after_a_pair),
                Err(flag.to_owned()),
                "{flag} after a pair"
            );
        }
    }

    #[test]
    fn an_unknown_flag_is_a_bad_argument() {
        for list in [
            &["--anything"][..],
            &["--anything", "v0.4.0"],
            &["-b", "v0.4.0"],
            &["v0.4.0"],
            &["secret-token-8f3a"],
        ] {
            let first = list[0];
            assert_eq!(
                SetupArgs::parse(&words(list)),
                Err(first.to_owned()),
                "{first}"
            );
        }
    }

    #[test]
    fn detects_the_mode_from_the_terminal() {
        assert_eq!(detect_mode(true, true, Some("xterm-256color")), Mode::Menu);
        assert_eq!(detect_mode(true, true, None), Mode::Menu);
        assert_eq!(detect_mode(true, true, Some("dumb")), Mode::Fallback);
        assert_eq!(detect_mode(true, true, Some("DUMB")), Mode::Fallback);
        // No terminal on stdin, or none on stdout.
        assert_eq!(detect_mode(false, true, Some("xterm")), Mode::NoTerminal);
        assert_eq!(detect_mode(true, false, Some("dumb")), Mode::NoTerminal);
    }

    #[test]
    fn the_exit_codes_are_those_of_the_design() {
        assert_eq!((EXIT_OK, EXIT_ERROR, EXIT_CANCELLED), (0, 1, 2));
    }

    #[test]
    fn a_release_folder_that_is_no_folder_is_refused_first() {
        let args = SetupArgs::parse(&words(&[
            "--release-dir",
            "no-such-release-folder",
            "--bootstrap",
            "v0.4.0",
        ]))
        .unwrap();
        let sentence = early_refusal(&args, Mode::Menu);
        assert_eq!(
            sentence,
            Some(
                "The release folder no-such-release-folder is not a folder on this computer. \
                 Nothing was changed."
                    .to_owned()
            )
        );
        // With or without a terminal: the folder comes first.
        assert_eq!(early_refusal(&args, Mode::NoTerminal), sentence);
    }

    #[test]
    fn without_a_terminal_only_the_install_command_goes_on() {
        let plain = SetupArgs::default();
        assert_eq!(
            early_refusal(&plain, Mode::NoTerminal),
            Some(text::NEEDS_TERMINAL.to_owned())
        );
        let bootstrap = SetupArgs::parse(&words(&["--bootstrap", "v0.4.0"])).unwrap();
        assert_eq!(early_refusal(&bootstrap, Mode::NoTerminal), None);
        let restarted = SetupArgs::parse(&words(&["--restarted", "v0.4.0"])).unwrap();
        assert_eq!(
            early_refusal(&restarted, Mode::NoTerminal),
            Some(text::NEEDS_TERMINAL.to_owned())
        );
        for mode in [Mode::Menu, Mode::Fallback] {
            assert_eq!(early_refusal(&plain, mode), None);
            assert_eq!(early_refusal(&restarted, mode), None);
        }
    }

    #[test]
    fn releases_come_from_github_or_from_a_folder() {
        let github = Releases::github();
        assert_eq!(github.source, ReleaseSource::github());
        assert_eq!(github.keys, trusted_release_keys());
        assert!(github.local.is_none());
        let dir = tempfile::tempdir().unwrap();
        let folder = Releases::local(LocalRelease::serve(dir.path()).unwrap());
        assert_ne!(folder.source, github.source);
        assert_eq!(folder.keys, github.keys);
        assert!(folder.local.is_some());
    }

    #[test]
    fn a_deps_is_built_from_arguments() {
        let home = Path::new("/home/nobody");
        let deps = Deps {
            env: Env::new(UserDirs::new(Os::Linux, home), Arc::new(SystemRunner)),
            store: RecordStore::new("/nowhere"),
            binary: home.join(".local").join("bin").join("ragflow-claude-mcp"),
            install_from: None,
            paths: Arc::new(NoUserPath),
            releases: Releases {
                keys: Vec::new(),
                ..Releases::github()
            },
            version: ReleaseTag::try_from("v0.4.0".to_owned()).expect("a release tag"),
            now: Arc::new(|| {
                UtcTimestamp::try_from("2026-12-17T10:00:00Z".to_owned()).expect("a time")
            }),
            probe: Arc::new(ServerProbe),
            model: Arc::new(ServerModelTester),
            in_use: Arc::new(|path| {
                if path.ends_with("ragflow-claude-mcp") {
                    vec!["codex".to_owned()]
                } else {
                    Vec::new()
                }
            }),
        };
        assert_eq!(deps.env.home(), home);
        assert_eq!(deps.store.dir(), Path::new("/nowhere"));
        assert!(deps.binary.ends_with("ragflow-claude-mcp"));
        assert!(deps.install_from.is_none());
        assert!(!deps.paths.supported());
        assert_eq!(deps.version.as_str(), "v0.4.0");
        assert_eq!((deps.now)().as_str(), "2026-12-17T10:00:00Z");
        assert!(deps.releases.keys.is_empty());
        assert_eq!((deps.in_use)(&deps.binary), ["codex"]);
        let clone = deps.clone();
        assert_eq!(clone.store, deps.store);
        assert_eq!(clone.binary, deps.binary);
        assert!(Arc::ptr_eq(&clone.probe, &deps.probe));
        assert!(Arc::ptr_eq(&clone.model, &deps.model));
    }

    #[test]
    fn the_two_sentences_of_the_design_are_exact() {
        assert_eq!(
            text::BAD_ARGUMENT,
            "ragflow-claude-mcp setup does not take any options. Just run: ragflow-claude-mcp setup"
        );
        assert_eq!(
            text::NEEDS_TERMINAL,
            "ragflow-claude-mcp setup asks before it changes anything, and there is no terminal window here to ask in, so nothing was changed. To install, update or remove it, open a terminal window and run: ragflow-claude-mcp setup"
        );
        assert_eq!(text::NOTHING_CHANGED, "Nothing was changed.");
    }

    #[test]
    fn every_text_is_one_paragraph() {
        for text in text::ALL
            .iter()
            .chain(text_update::ALL)
            .chain(text_remove::ALL)
        {
            assert!(!text.is_empty());
            assert_eq!(
                text.trim_start(),
                *text,
                "{text:?} has a space at its start"
            );
            // `RAGFLOW_DID_NOT_ANSWER` is the start of its sentence: its last space is
            // for the reason that `ragflow_did_not_answer` puts after it.
            if *text != text::RAGFLOW_DID_NOT_ANSWER {
                assert_eq!(text.trim_end(), *text, "{text:?} has a space at its end");
            }
            assert!(
                !text.contains(['\n', '\r']),
                "{text:?} has a line break in the middle"
            );
        }
        // Every text of the module is listed; a text that is added goes into `ALL` too.
        assert_eq!(text::ALL.len(), 151);
        assert_eq!(text_update::ALL.len(), 15);
        assert_eq!(text_remove::ALL.len(), 21);
        for listed in [
            text::BAD_ARGUMENT,
            text::NEEDS_TERMINAL,
            text::NO_HOME,
            text::PATH_HINT,
        ] {
            assert!(text::ALL.contains(&listed), "{listed}");
        }
    }

    #[test]
    fn no_text_holds_a_key() {
        for text in text::ALL
            .iter()
            .chain(text_update::ALL)
            .chain(text_remove::ALL)
        {
            assert!(!text.contains("sk-"), "{text:?}");
            for word in words_before_a_colon(text) {
                assert!(
                    !names_a_secret(&word),
                    "{text:?}: {word} stands before a colon"
                );
            }
        }
        // The rule catches a text that shows a key next to the name of its setting.
        assert_eq!(
            words_before_a_colon("OPENAI_API_KEY: sk-not-a-real-key"),
            vec!["OPENAI_API_KEY".to_owned()]
        );
        assert!(names_a_secret("OPENAI_API_KEY"));
        assert!(names_a_secret("token"));
        assert!(!names_a_secret("release"));
    }

    #[test]
    fn no_text_holds_a_path_of_a_machine() {
        for text in text::ALL
            .iter()
            .chain(text_update::ALL)
            .chain(text_remove::ALL)
        {
            for part in [
                "/home/", "/Users/", "C:\\", "C:/", "AppData", ".local/", ".claude", ".codex",
                "Library/",
            ] {
                assert!(!text.contains(part), "{text:?} holds {part}");
            }
        }
    }

    #[test]
    fn a_key_never_comes_out_of_a_text() {
        let secret = "sk-not-a-real-key-0123456789";
        assert_eq!(
            text::key_state("RAGFLOW_API_KEY", Some(secret)),
            "RAGFLOW_API_KEY (set)"
        );
        assert_eq!(
            text::key_state("RAGFLOW_API_KEY", Some("")),
            "RAGFLOW_API_KEY (not set)"
        );
        assert_eq!(
            text::key_state("RAGFLOW_API_KEY", None),
            "RAGFLOW_API_KEY (not set)"
        );
    }

    #[test]
    fn the_sentences_with_arguments_are_filled() {
        assert_eq!(
            text::title("0.4.0", true),
            "ragflow-claude-mcp 0.4.0 is set up"
        );
        assert_eq!(
            text::title("0.4.0", false),
            "ragflow-claude-mcp 0.4.0 is not set up yet"
        );
        assert_eq!(text::installed(Some("v0.4.0")), "Installed: v0.4.0");
        assert_eq!(text::installed(None), "Installed: nothing yet");
        assert_eq!(text::NEWEST_CHECKING, "Newest release: checking...");
        assert_eq!(text::NEWEST_UNKNOWN, "Newest release: unknown (offline?)");
        assert_eq!(text::newest("v0.4.1"), "Newest release: v0.4.1");
        assert_eq!(
            text::update_to("v0.4.1"),
            "Update to v0.4.1 (keeps your settings)"
        );
        assert_eq!(text::model_ok("gpt-4.1-mini"), "Model gpt-4.1-mini: OK");
        assert_eq!(
            text::model_warning("gpt-4.1-mini", "HTTP 401."),
            "Warning: the model gpt-4.1-mini did not answer (HTTP 401). You can go on, but \
             query deepening will not work until the model answers."
        );
        assert_eq!(
            text::agent_not_found("Codex", "codex is not on PATH."),
            "Codex: not found (codex is not on PATH)"
        );
        assert_eq!(
            text::ragflow_did_not_answer("connection refused."),
            "RAGFlow did not answer: connection refused"
        );
        assert_eq!(
            text::pending_step(PendingUserStep::RestartClaudeDesktop),
            "Restart Claude Desktop"
        );
        assert_eq!(
            text::pending_step(PendingUserStep::ApproveInCodex),
            "Approve the server in Codex"
        );
        assert_eq!(
            text::agent_step_left(
                "Claude Desktop",
                text::pending_step(PendingUserStep::RestartClaudeDesktop)
            ),
            "Claude Desktop: set up, restart Claude Desktop"
        );
        assert_eq!(text::agent_ok("Claude Code"), "Claude Code: OK");
        assert_eq!(
            text::restored("OpenCode", "the check timed out."),
            "OpenCode: failed, your settings were restored: the check timed out"
        );
        assert_eq!(
            text::review_line(text::mark(Action::Add), "a file"),
            "+ a file"
        );
        assert_eq!(
            (text::mark(Action::Update), text::mark(Action::Remove)),
            ("~", "-")
        );
        assert_eq!(text::diff_ask(2), "d 2 shows the difference of one file");
        assert_eq!(
            text::review_hidden("config.json"),
            "config.json: the settings file, without its contents (they hold your keys)"
        );
        assert_eq!(
            text::no_release_folder("releases"),
            "The release folder releases is not a folder on this computer. Nothing was changed."
        );
    }
}
