//! The agents' environment and command runner, ported from mmhmem
//! (`src/setup/agents/env.rs` of that project, Apache-2.0; task 4.1. The
//! clock is in its `src/setup/check_agent.rs`.) Spec:
//! `.kiro/specs/agent-setup`, design.md §7 and §8; criteria 7.4 and 9.5.
//!
//! [`Env`] is everything an agent module may look at outside its own files:
//! the folders ([`UserDirs`]: home, OS, `PATH`, `APPDATA`, `LOCALAPPDATA`,
//! `XDG_CONFIG_HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`), a
//! [`CommandRunner`] for the agents' own CLIs and a [`Clock`] for a check that
//! waits. Tests build it over a temporary home with a replaying runner and a
//! clock that does not wait; only the real `ragflow-claude-mcp setup` calls
//! [`Env::from_process`].
//!
//! **No secrets in logs.** Agent CLIs can print secrets (`codex mcp list
//! --json` prints env values unmasked, research.md §9), so nothing here logs,
//! [`CommandOutput`]'s `Debug` shows only lengths and [`RunError`] names the
//! program, never its output.

use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::setup::dirs::UserDirs;
use crate::setup::record::Os;

/// The default time an agent CLI call may take: a command of an agent has 30
/// seconds (design.md §8; criterion 7.8). A step over MCP has its own limit
/// in the check.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// At most this many bytes of each output stream are kept.
pub const MAX_OUTPUT: u64 = 1024 * 1024;
/// How long to wait for the output pipes after the program has exited.
const PIPE_GRACE: Duration = Duration::from_millis(500);
/// How often a running program is polled.
const POLL: Duration = Duration::from_millis(10);

/// One call of an agent CLI: program, arguments, folder and time limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// The program (a resolved path, or a bare name).
    pub program: PathBuf,
    /// The arguments.
    pub args: Vec<String>,
    /// The working folder (`None`: the caller's).
    pub cwd: Option<PathBuf>,
    /// Extra environment variables set for the program. Never put a secret
    /// here: invocations are recorded by test doubles and shown in `Debug`.
    pub envs: Vec<(String, String)>,
    /// The time limit; the program is killed after it.
    pub timeout: Duration,
    /// Bytes written to the program's standard input, which is then closed
    /// (`None`: no input). Never a secret, for the same reason as `envs`.
    pub stdin: Option<Vec<u8>>,
}

impl Invocation {
    /// A call of `program` with `args`, the caller's folder and
    /// [`DEFAULT_TIMEOUT`].
    pub fn new(program: impl Into<PathBuf>, args: &[&str]) -> Self {
        Self {
            program: program.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: None,
            envs: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            stdin: None,
        }
    }

    /// Writes `bytes` to the program's standard input (never a secret).
    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self
    }

    /// Adds one argument.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Runs the program in `dir`.
    pub fn in_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Sets one environment variable for the program (never a secret).
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.envs.push((key.into(), value.into()));
        self
    }

    /// Sets the time limit.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The program's name without folder and extension, lower case
    /// (`C:\…\claude.cmd` → `claude`).
    pub fn program_name(&self) -> String {
        self.program
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

/// What a finished program printed. `Debug` shows only lengths.
#[derive(Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// The exit code (`None`: ended by a signal).
    pub code: Option<i32>,
    /// Standard output, lossily decoded as UTF-8.
    pub stdout: String,
    /// Standard error, lossily decoded as UTF-8.
    pub stderr: String,
}

impl CommandOutput {
    /// Exit code 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

impl fmt::Debug for CommandOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandOutput")
            .field("code", &self.code)
            .field("stdout_len", &self.stdout.len())
            .field("stderr_len", &self.stderr.len())
            .finish()
    }
}

/// Why a program could not be run to the end. Names the program only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The program does not exist (or is not on `PATH`).
    NotFound {
        /// The program as given.
        program: PathBuf,
    },
    /// The program could not be started or waited for.
    Failed {
        /// The program as given.
        program: PathBuf,
        /// The OS error kind.
        kind: io::ErrorKind,
    },
    /// The program did not finish in time and was stopped.
    TimedOut {
        /// The program as given.
        program: PathBuf,
        /// The time limit.
        after: Duration,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { program } => write!(f, "{} was not found", program.display()),
            Self::Failed { program, kind } => {
                write!(f, "{} could not be run ({kind})", program.display())
            }
            Self::TimedOut { program, after } => write!(
                f,
                "{} did not finish within {} s and was stopped",
                program.display(),
                after.as_secs()
            ),
        }
    }
}

impl std::error::Error for RunError {}

/// Runs agent CLIs. Injected through [`Env`] so tests never start a real
/// agent.
pub trait CommandRunner: Send + Sync {
    /// Runs `invocation` to the end or until its time limit.
    fn run(&self, invocation: &Invocation) -> Result<CommandOutput, RunError>;
}

/// The real runner: `std::process` with a time limit, the invocation's
/// stdin (or none), both output streams captured (at most [`MAX_OUTPUT`] bytes
/// each) and never logged. The program inherits this process's environment,
/// as the agent CLI needs it to find its own configuration.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, invocation: &Invocation) -> Result<CommandOutput, RunError> {
        let program = invocation.program.clone();
        let mut command = std::process::Command::new(&invocation.program);
        command
            .args(&invocation.args)
            .stdin(if invocation.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = &invocation.cwd {
            command.current_dir(dir);
        }
        command.envs(invocation.envs.iter().map(|(k, v)| (k, v)));
        let mut child = command.spawn().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => RunError::NotFound {
                program: program.clone(),
            },
            kind => RunError::Failed {
                program: program.clone(),
                kind,
            },
        })?;
        let deadline = Instant::now() + invocation.timeout;
        feed(child.stdin.take(), invocation.stdin.clone());
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let status = wait_until(&mut child, deadline).map_err(|e| RunError::Failed {
            program: program.clone(),
            kind: e.kind(),
        })?;
        let Some(status) = status else {
            return Err(RunError::TimedOut {
                program,
                after: invocation.timeout,
            });
        };
        Ok(CommandOutput {
            code: status.code(),
            stdout: collect(&stdout, deadline),
            stderr: collect(&stderr, deadline),
        })
    }
}

/// Writes `bytes` to the program's stdin on its own thread and closes it,
/// so a program that does not read never blocks the runner.
fn feed(pipe: Option<std::process::ChildStdin>, bytes: Option<Vec<u8>>) {
    if let (Some(mut pipe), Some(bytes)) = (pipe, bytes) {
        thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&bytes);
        });
    }
}

/// Reads a pipe to the end on its own thread (so a full pipe never blocks
/// the program), keeping at most [`MAX_OUTPUT`] bytes.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut kept = Vec::new();
            let _ = (&mut pipe).take(MAX_OUTPUT).read_to_end(&mut kept);
            let _ = io::copy(&mut pipe, &mut io::sink());
            let _ = tx.send(kept);
        });
    }
    rx
}

/// The captured bytes of one pipe. A pipe a leftover child process keeps
/// open counts as empty after a short grace time.
fn collect(rx: &mpsc::Receiver<Vec<u8>>, deadline: Instant) -> String {
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .max(PIPE_GRACE);
    rx.recv_timeout(wait)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// Waits for the program; kills it at `deadline` (`Ok(None)`).
fn wait_until(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        thread::sleep(POLL);
    }
}

/// Time for a check that waits (the poll of OpenCode, design.md §8). Tests
/// replace it through [`Env::with_clock`], so nothing really waits.
pub trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> Instant;
    /// Waits `duration`.
    fn sleep(&self, duration: Duration);
}

/// The system clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The environment an agent module works in (design.md §7).
#[derive(Clone)]
pub struct Env {
    /// The folders of the user and of the agents, with the `PATH` the
    /// agent modules look programs up in.
    pub dirs: UserDirs,
    runner: Arc<dyn CommandRunner>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Env")
            .field("dirs", &self.dirs)
            .finish_non_exhaustive()
    }
}

impl Env {
    /// An environment over `dirs` whose agent CLIs run through `runner`;
    /// waiting uses the system clock.
    pub fn new(dirs: UserDirs, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            dirs,
            runner,
            clock: Arc::new(SystemClock),
        }
    }

    /// The same environment with another clock (tests: no real waiting).
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// The clock a check waits with.
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// The real environment of this process with the [`SystemRunner`].
    /// Only `ragflow-claude-mcp setup` itself calls this; tests never do.
    pub fn from_process() -> Option<Self> {
        Some(Self::new(UserDirs::from_process()?, Arc::new(SystemRunner)))
    }

    /// Which OS rules apply.
    pub fn os(&self) -> Os {
        self.dirs.os
    }

    /// The user's home folder.
    pub fn home(&self) -> &Path {
        &self.dirs.home
    }

    /// The folders on `PATH` (empty when not known).
    pub fn path_dirs(&self) -> &[PathBuf] {
        &self.dirs.user_path
    }

    /// `XDG_CONFIG_HOME`, or `~/.config`.
    pub fn config_home(&self) -> PathBuf {
        self.dirs.config_home()
    }

    /// `CLAUDE_CONFIG_DIR`, or `~/.claude`.
    pub fn claude_config_dir(&self) -> PathBuf {
        self.dirs.claude_config_dir()
    }

    /// `CODEX_HOME`, or `~/.codex`.
    pub fn codex_home(&self) -> PathBuf {
        self.dirs.codex_home()
    }

    /// Finds `name` in [`Env::path_dirs`] only (never the process `PATH`),
    /// with the host's executable rules (`PATHEXT` on Windows).
    pub fn find_program(&self, name: &str) -> Option<PathBuf> {
        if self.dirs.user_path.is_empty() {
            return None;
        }
        let joined = std::env::join_paths(&self.dirs.user_path).ok()?;
        which::which_in(name, Some(joined), self.home()).ok()
    }

    /// Runs one agent CLI call through the injected runner.
    pub fn run(&self, invocation: &Invocation) -> Result<CommandOutput, RunError> {
        self.runner.run(invocation)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::setup::agents::doubles::{Reply, TestHome};
    use crate::setup::record::Os;

    #[test]
    fn test_home_is_isolated_from_the_real_user_folders() {
        // Nothing here changes the environment of the process.
        let home = TestHome::new(Os::Windows);
        let root = home.dir.path();
        assert!(home.home().starts_with(root));
        assert_eq!(home.env.path_dirs(), [home.bin()]);
        assert!(
            home.env
                .dirs
                .appdata
                .as_ref()
                .is_some_and(|dir| dir.starts_with(root))
        );
        assert!(
            home.env
                .dirs
                .local_app_data
                .as_ref()
                .is_some_and(|dir| dir.starts_with(root))
        );
        assert_eq!(home.env.os(), Os::Windows);
        assert_eq!(home.env.codex_home(), home.home().join(".codex"));
        assert_eq!(home.env.claude_config_dir(), home.home().join(".claude"));
        assert_eq!(home.env.config_home(), home.home().join(".config"));
        let linux = TestHome::new(Os::Linux);
        assert_eq!(linux.env.dirs.appdata, None);
        assert_eq!(linux.env.dirs.local_app_data, None);
        // `from_process` exists for `ragflow-claude-mcp setup`; tests only name it.
        let _real: fn() -> Option<Env> = Env::from_process;
    }

    #[test]
    fn overrides_win_over_the_home_defaults() {
        let mut home = TestHome::new(Os::Linux);
        home.env.dirs.codex_home = Some(PathBuf::from("/x/codex"));
        home.env.dirs.claude_config_dir = Some(PathBuf::from("/x/claude"));
        home.env.dirs.xdg_config_home = Some(PathBuf::from("/x/config"));
        assert_eq!(home.env.codex_home(), PathBuf::from("/x/codex"));
        assert_eq!(home.env.claude_config_dir(), PathBuf::from("/x/claude"));
        assert_eq!(home.env.config_home(), PathBuf::from("/x/config"));
        home.env.dirs.os = Os::MacOs;
        assert_eq!(home.env.os(), Os::MacOs);
    }

    #[test]
    fn programs_are_found_only_on_the_injected_path() {
        let mut home = TestHome::new(Os::current());
        assert_eq!(home.env.find_program("fake"), None);
        let installed = home.install_program("fake");
        let found = home.env.find_program("fake").expect("found");
        assert_eq!(found.file_name(), installed.file_name());
        assert!(found.starts_with(home.bin()));
        // A program that is not there is not found.
        assert_eq!(home.env.find_program("absent-agent"), None);
        // An empty `PATH` finds nothing, although the program is there.
        home.env.dirs.user_path.clear();
        assert_eq!(home.env.find_program("fake"), None);
    }

    #[test]
    fn invocation_helpers_set_what_the_runner_receives() {
        let invocation = Invocation::new("codex", &["mcp"])
            .arg("list")
            .in_dir("/home/u/project")
            .env("CODEX_HOME", "/x/codex")
            .timeout(Duration::from_secs(3))
            .stdin(b"{}");
        assert_eq!(invocation.args, ["mcp", "list"]);
        assert_eq!(
            invocation.cwd.as_deref(),
            Some(Path::new("/home/u/project"))
        );
        assert_eq!(
            invocation.envs,
            [("CODEX_HOME".to_owned(), "/x/codex".to_owned())]
        );
        assert_eq!(invocation.timeout, Duration::from_secs(3));
        assert_eq!(invocation.stdin.as_deref(), Some(&b"{}"[..]));
        // The default call: the caller's folder, the default time limit.
        let bare = Invocation::new("claude", &["--version"]);
        assert_eq!(bare.cwd, None);
        assert_eq!(bare.timeout, Duration::from_secs(30));
        assert!(bare.envs.is_empty());
        assert_eq!(bare.stdin, None);
        // The name a script is keyed by. The path with a folder comes from the
        // system: only Windows splits a name at a backslash.
        assert_eq!(bare.program_name(), "claude");
        let mixed_case = if cfg!(windows) {
            PathBuf::from(r"C:\Tools\Claude.CMD")
        } else {
            PathBuf::from("/opt/Tools/Claude.CMD")
        };
        assert_eq!(Invocation::new(&mixed_case, &[]).program_name(), "claude");
        assert_eq!(Invocation::new("/opt/agy", &[]).program_name(), "agy");
    }

    #[test]
    fn env_runs_through_the_injected_runner_and_names_the_program_only() {
        let home = TestHome::new(Os::Linux);
        let err = home
            .env
            .run(&Invocation::new("claude", &["mcp", "get", "ragflow"]))
            .unwrap_err();
        assert!(matches!(err, RunError::NotFound { .. }));
        assert_eq!(err.to_string(), "claude was not found");
        home.runner.on("codex", &["mcp"], vec![Reply::TimedOut]);
        let slow = Invocation::new("codex", &["mcp", "get"]).timeout(Duration::from_secs(3));
        let err = home.env.run(&slow).unwrap_err();
        assert_eq!(
            err.to_string(),
            "codex did not finish within 3 s and was stopped"
        );
        home.runner.on(
            "codex",
            &["mcp", "list"],
            vec![Reply::exit(1, "", "bad config")],
        );
        let out = home
            .env
            .run(&Invocation::new("codex", &["mcp", "list"]))
            .expect("ran");
        assert_eq!((out.code, out.stderr.as_str()), (Some(1), "bad config"));
        assert_eq!(home.runner.calls().len(), 3);
        assert_eq!(
            home.runner.args_of("codex"),
            [vec!["mcp", "get"], vec!["mcp", "list"]]
        );
    }

    #[test]
    fn command_output_debug_hides_the_text() {
        let out = CommandOutput {
            code: Some(0),
            stdout: "OPENAI_API_KEY=sk-secret".to_owned(),
            stderr: String::new(),
        };
        let shown = format!("{out:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("stdout_len: 24"), "{shown}");
        assert!(out.success());
        assert!(
            !CommandOutput {
                code: Some(1),
                stdout: String::new(),
                stderr: String::new(),
            }
            .success()
        );
    }

    /// Spawned by the system-runner tests; sleeps or prints only when asked
    /// to.
    #[test]
    #[ignore = "helper for the system-runner tests"]
    fn runner_helper() {
        if std::env::var_os("RAGFLOW_RUNNER_SLEEP").is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
        if std::env::var_os("RAGFLOW_RUNNER_FLOOD").is_some() {
            let block = "x".repeat(64 * 1024);
            // Well past MAX_OUTPUT on stdout; a short line on stderr.
            for _ in 0..40 {
                println!("{block}");
            }
            eprintln!("a short line on stderr\nsecond line\n");
        }
    }

    #[test]
    fn system_runner_runs_programs_and_stops_them_at_the_limit() {
        let me = std::env::current_exe().expect("test binary");
        let list = Invocation::new(&me, &["--list", "--format", "terse", "--ignored"]);
        let out = SystemRunner.run(&list).expect("ran");
        assert!(out.success(), "{out:?}");
        assert!(out.stdout.contains("runner_helper"), "{}", out.stdout);
        assert!(out.stderr.is_empty(), "{}", out.stderr);
        let sleep = Invocation::new(&me, &["--ignored", "--exact"])
            .arg("setup::agents::env::tests::runner_helper")
            .env("RAGFLOW_RUNNER_SLEEP", "1")
            .timeout(Duration::from_millis(300));
        let err = SystemRunner.run(&sleep).unwrap_err();
        assert!(matches!(err, RunError::TimedOut { .. }), "{err:?}");
        // The text names the program and the limit, never an output.
        assert_eq!(
            err.to_string(),
            format!("{} did not finish within 0 s and was stopped", me.display())
        );
        let missing = Invocation::new(me.with_file_name("no-such-program-ragflow"), &[]);
        assert!(matches!(
            SystemRunner.run(&missing),
            Err(RunError::NotFound { .. })
        ));
        // A working folder that does not exist cannot be run either.
        let nowhere = Invocation::new(&me, &["--version"]).in_dir("/no/such/dir");
        assert!(SystemRunner.run(&nowhere).is_err());
    }

    #[test]
    fn system_runner_keeps_at_most_one_mib_of_each_stream() {
        let me = std::env::current_exe().expect("test binary");
        let flood = Invocation::new(
            &me,
            &["--ignored", "--exact", "--nocapture", "--test-threads=1"],
        )
        .arg("setup::agents::env::tests::runner_helper")
        .env("RAGFLOW_RUNNER_FLOOD", "1");
        let out = SystemRunner.run(&flood).expect("ran");
        assert!(out.success(), "{out:?}");
        assert_eq!(out.stdout.len(), MAX_OUTPUT as usize);
        // The other stream is kept whole, line endings as written.
        assert!(out.stderr.contains("a short line on stderr"), "{out:?}");
        assert!(out.stderr.contains("second line"), "{out:?}");
        assert!(out.stderr.len() < 4096, "{out:?}");
    }

    #[test]
    fn a_clock_is_the_one_the_environment_was_built_with() {
        let home = TestHome::new(Os::Linux);
        let before = home.env.clock().now();
        home.env.clock().sleep(Duration::from_secs(5));
        assert_eq!(home.env.clock().now() - before, Duration::from_secs(5));
        assert_eq!(home.clock.slept(), Duration::from_secs(5));
        // The system clock is the default of `Env::new`.
        let system = Env::new(home.env.dirs.clone(), home.runner.clone());
        let start = system.clock().now();
        system.clock().sleep(Duration::from_millis(5));
        assert!(system.clock().now() >= start + Duration::from_millis(5));
    }
}
