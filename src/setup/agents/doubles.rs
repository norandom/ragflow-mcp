//! Test doubles for the agent modules, ported from mmhmem
//! (`src/setup/agents/doubles.rs` of that project, Apache-2.0; task 4.1).
//! Spec: `.kiro/specs/agent-setup`, criterion 9.5: a [`TestHome`] over a
//! temporary folder, a [`FakeRunner`] that replays scripted CLI answers and
//! records every call, and a [`FakeClock`] for waiting. The doubles of the
//! agents' own CLIs, with their captured outputs, belong to the tasks that
//! port the agent modules. Nothing here reads the real user folders or starts
//! a real agent or server.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::{Clock, CommandOutput, CommandRunner, Env, Invocation, RunError};
use crate::setup::dirs::UserDirs;
use crate::setup::record::Os;

/// A clock that only moves when slept on.
pub(crate) struct FakeClock {
    start: Instant,
    slept: Mutex<Duration>,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            slept: Mutex::new(Duration::ZERO),
        }
    }
}

impl FakeClock {
    /// The total time slept.
    pub(crate) fn slept(&self) -> Duration {
        *self.slept.lock().expect("clock lock")
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.start + self.slept()
    }

    fn sleep(&self, duration: Duration) {
        *self.slept.lock().expect("clock lock") += duration;
    }
}

/// A side effect of a scripted call (the file a real CLI writes).
pub(crate) type Effect = Arc<dyn Fn(&Invocation) + Send + Sync>;

/// One scripted answer.
#[derive(Debug, Clone)]
pub(crate) enum Reply {
    /// The program ran and printed this.
    Output(CommandOutput),
    /// The program ran past its time limit.
    TimedOut,
}

impl Reply {
    /// Exit code 0 with `stdout`.
    pub(crate) fn ok(stdout: &str) -> Self {
        Self::exit(0, stdout, "")
    }

    /// Exit `code` with both streams.
    pub(crate) fn exit(code: i32, stdout: &str, stderr: &str) -> Self {
        Self::Output(CommandOutput {
            code: Some(code),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        })
    }
}

/// One script: the answers to the calls of `program` whose arguments start
/// with `prefix`, and the effect they run.
struct Rule {
    program: String,
    prefix: Vec<String>,
    replies: VecDeque<Reply>,
    effect: Option<Effect>,
}

/// Replays scripted answers by program name and longest matching argument
/// prefix. Replies are used in order; the last one repeats. An unscripted
/// call is [`RunError::NotFound`].
#[derive(Default)]
pub(crate) struct FakeRunner {
    rules: Mutex<Vec<Rule>>,
    calls: Mutex<Vec<Invocation>>,
}

impl FakeRunner {
    /// No scripts yet.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Scripts `program args-prefix…` (replacing an earlier script for the
    /// same prefix).
    pub(crate) fn on(&self, program: &str, prefix: &[&str], replies: Vec<Reply>) {
        self.script(program, prefix, replies, None);
    }

    /// As [`FakeRunner::on`], running `effect` on every matching call.
    pub(crate) fn on_with(
        &self,
        program: &str,
        prefix: &[&str],
        replies: Vec<Reply>,
        effect: Effect,
    ) {
        self.script(program, prefix, replies, Some(effect));
    }

    fn script(&self, program: &str, prefix: &[&str], replies: Vec<Reply>, effect: Option<Effect>) {
        assert!(!replies.is_empty(), "a script needs at least one reply");
        let prefix: Vec<String> = prefix.iter().map(|a| (*a).to_owned()).collect();
        let mut rules = self.rules.lock().expect("rules lock");
        rules.retain(|r| !(r.program == program && r.prefix == prefix));
        rules.push(Rule {
            program: program.to_owned(),
            prefix,
            replies: replies.into(),
            effect,
        });
    }

    /// Every call so far, in order.
    pub(crate) fn calls(&self) -> Vec<Invocation> {
        self.calls.lock().expect("calls lock").clone()
    }

    /// The arguments of every call of `program`, in order.
    pub(crate) fn args_of(&self, program: &str) -> Vec<Vec<String>> {
        self.calls()
            .into_iter()
            .filter(|c| c.program_name() == program)
            .map(|c| c.args)
            .collect()
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, invocation: &Invocation) -> Result<CommandOutput, RunError> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(invocation.clone());
        let name = invocation.program_name();
        let (reply, effect) = {
            let mut rules = self.rules.lock().expect("rules lock");
            let rule = rules
                .iter_mut()
                .filter(|r| r.program == name && invocation.args.starts_with(&r.prefix))
                .max_by_key(|r| r.prefix.len())
                .ok_or_else(|| RunError::NotFound {
                    program: invocation.program.clone(),
                })?;
            let reply = if rule.replies.len() > 1 {
                rule.replies.pop_front().expect("non-empty")
            } else {
                rule.replies.front().cloned().expect("non-empty")
            };
            (reply, rule.effect.clone())
        };
        if let Some(effect) = effect {
            effect(invocation);
        }
        match reply {
            Reply::Output(out) => Ok(out),
            Reply::TimedOut => Err(RunError::TimedOut {
                program: invocation.program.clone(),
                after: invocation.timeout,
            }),
        }
    }
}

/// A temporary home with an injected environment: `home/` (with
/// `AppData/Roaming` and `AppData/Local` for Windows rules) and a `bin/`
/// folder that is the whole `PATH`. Nothing of the real user is visible.
pub(crate) struct TestHome {
    /// The temporary folder (deleted on drop).
    pub(crate) dir: TempDir,
    /// The environment agent modules get.
    pub(crate) env: Env,
    /// The runner inside `env`, for scripting and inspecting calls.
    pub(crate) runner: Arc<FakeRunner>,
    /// The clock inside `env`, which only moves when slept on.
    pub(crate) clock: Arc<FakeClock>,
}

impl TestHome {
    /// A fresh home for `os` rules with no agent installed.
    pub(crate) fn new(os: Os) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&bin).expect("bin");
        let mut dirs = UserDirs::new(os, &home);
        if os == Os::Windows {
            dirs.appdata = Some(home.join("AppData").join("Roaming"));
            dirs.local_app_data = Some(home.join("AppData").join("Local"));
        }
        dirs.user_path = vec![bin];
        let runner = Arc::new(FakeRunner::new());
        let clock = Arc::new(FakeClock::default());
        let env = Env::new(dirs, runner.clone()).with_clock(clock.clone());
        Self {
            dir,
            env,
            runner,
            clock,
        }
    }

    /// The home folder.
    pub(crate) fn home(&self) -> &Path {
        self.env.home()
    }

    /// The `PATH` folder.
    pub(crate) fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    /// Puts an empty program called `name` on `PATH` (host executable rules)
    /// and returns its path.
    pub(crate) fn install_program(&self, name: &str) -> PathBuf {
        let file = if cfg!(windows) {
            self.bin().join(format!("{name}.exe"))
        } else {
            self.bin().join(name)
        };
        std::fs::write(&file, b"").expect("program file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&file, mode).expect("chmod");
        }
        file
    }

    /// Writes `text` to `home/<rel>`, creating folders, and returns the path.
    pub(crate) fn write(&self, rel: &[&str], text: &str) -> PathBuf {
        let file = rel.iter().fold(self.home().to_path_buf(), |p, s| p.join(s));
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).expect("parent folders");
        }
        std::fs::write(&file, text).expect("write file");
        file
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::setup::record::Os;

    #[test]
    fn unscripted_calls_are_not_found_and_timeouts_replay() {
        let runner = FakeRunner::new();
        let err = runner.run(&Invocation::new("claude", &["mcp", "get", "ragflow"]));
        assert!(matches!(err, Err(RunError::NotFound { .. })));
        runner.on("codex", &["mcp"], vec![Reply::TimedOut]);
        runner.on(
            "codex",
            &["mcp", "list"],
            vec![Reply::exit(1, "", "bad config")],
        );
        let slow = Invocation::new("codex", &["mcp", "get"]).timeout(Duration::from_secs(3));
        let err = runner.run(&slow).unwrap_err();
        assert_eq!(
            err.to_string(),
            "codex did not finish within 3 s and was stopped"
        );
        let out = runner
            .run(&Invocation::new("codex", &["mcp", "list"]))
            .unwrap();
        assert_eq!((out.code, out.stderr.as_str()), (Some(1), "bad config"));
        assert_eq!(runner.calls().len(), 3);
        // Every call is recorded as it was made, failures included.
        assert_eq!(runner.calls()[2].program, PathBuf::from("codex"));
        assert_eq!(runner.calls()[0].program_name(), "claude");
    }

    #[test]
    fn the_longest_matching_prefix_wins_and_the_last_reply_repeats() {
        let runner = FakeRunner::new();
        runner.on("codex", &["mcp"], vec![Reply::ok("generic")]);
        runner.on(
            "opencode",
            &["mcp", "list"],
            vec![
                Reply::ok("No MCP servers configured\n"),
                Reply::ok("✓ ragflow connected\n"),
            ],
        );
        // As the race of research.md §9: the first answer says nothing, every
        // later one is connected.
        let list = Invocation::new("opencode", &["mcp", "list"]);
        assert_eq!(
            runner.run(&list).unwrap().stdout,
            "No MCP servers configured\n"
        );
        assert_eq!(runner.run(&list).unwrap().stdout, "✓ ragflow connected\n");
        assert_eq!(runner.run(&list).unwrap().stdout, "✓ ragflow connected\n");
        // A longer argument list still matches the prefix.
        assert_eq!(
            runner
                .run(&Invocation::new("opencode", &["mcp", "list", "--json"]))
                .unwrap()
                .stdout,
            "✓ ragflow connected\n"
        );
        // A prefix that is not a prefix of the arguments does not match.
        assert!(matches!(
            runner.run(&Invocation::new("opencode", &["mcp", "add"])),
            Err(RunError::NotFound { .. })
        ));
        // The call that matched nothing is recorded like the others.
        assert_eq!(
            runner.args_of("opencode"),
            [
                vec!["mcp", "list"],
                vec!["mcp", "list"],
                vec!["mcp", "list"],
                vec!["mcp", "list", "--json"],
                vec!["mcp", "add"],
            ]
        );
        assert!(runner.args_of("claude").is_empty());
        assert_eq!(runner.calls().len(), 5);
    }

    #[test]
    fn a_script_matches_the_program_name_without_folder_or_extension() {
        let home = TestHome::new(Os::Windows);
        let program = home.install_program("claude");
        home.runner.on(
            "claude",
            &["--version"],
            vec![Reply::ok("2.1.317 (Claude Code)\n")],
        );
        // A bare name, a full path and a mixed-case `.CMD` are one program.
        assert_eq!(
            home.env
                .run(&Invocation::new("claude", &["--version"]))
                .unwrap()
                .stdout,
            "2.1.317 (Claude Code)\n"
        );
        assert!(
            home.env
                .run(&Invocation::new(&program, &["--version"]))
                .unwrap()
                .success()
        );
        // The path with a folder comes from the system (see `env.rs`).
        let mixed_case = if cfg!(windows) {
            PathBuf::from(r"C:\Tools\Claude.CMD")
        } else {
            PathBuf::from("/opt/Tools/Claude.CMD")
        };
        assert!(
            home.env
                .run(&Invocation::new(&mixed_case, &["--version"]))
                .unwrap()
                .success()
        );
        // Another program with the same arguments is not scripted.
        assert!(matches!(
            home.env.run(&Invocation::new("codex", &["--version"])),
            Err(RunError::NotFound { .. })
        ));
        // The call is recorded with the program as it was given.
        assert_eq!(home.runner.calls()[1].program, program);
        assert_eq!(
            home.runner.args_of("claude"),
            [vec!["--version"], vec!["--version"], vec!["--version"]]
        );
    }

    #[test]
    fn an_effect_runs_on_every_matching_call_and_a_new_script_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.json");
        let target = file.clone();
        let runner = FakeRunner::new();
        let effect: Effect = Arc::new(move |inv: &Invocation| {
            // As the real CLI writes the file it adds a server to.
            let name = inv.args.last().unwrap();
            let mut root: serde_json::Value = std::fs::read_to_string(&target)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            root["mcp"]["servers"][name.as_str()] = serde_json::json!({"type": "local"});
            std::fs::write(&target, format!("{}\n", root)).unwrap();
        });
        runner.on_with("opencode", &["mcp", "add"], vec![Reply::ok("")], effect);
        runner
            .run(&Invocation::new("opencode", &["mcp", "add", "ragflow"]).in_dir(dir.path()))
            .unwrap();
        runner
            .run(&Invocation::new("opencode", &["mcp", "add", "other"]).in_dir(dir.path()))
            .unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(value["mcp"]["servers"]["ragflow"]["type"], "local");
        assert_eq!(value["mcp"]["servers"]["other"]["type"], "local");
        // The calls carried their working folder.
        assert!(
            runner
                .calls()
                .iter()
                .all(|c| c.cwd.as_deref() == Some(dir.path()))
        );
        // A script for the same prefix replaces the earlier one, effect included.
        runner.on(
            "opencode",
            &["mcp", "add"],
            vec![Reply::exit(1, "", "refused")],
        );
        let out = runner
            .run(&Invocation::new("opencode", &["mcp", "add", "third"]).in_dir(dir.path()))
            .unwrap();
        assert_eq!((out.code, out.stderr.as_str()), (Some(1), "refused"));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("other"));
        assert!(!text.contains("third"));
        // A script of another prefix is a script apart.
        runner.on(
            "opencode",
            &["service", "status"],
            vec![Reply::ok("stopped\n")],
        );
        assert_eq!(
            runner
                .run(&Invocation::new("opencode", &["service", "status"]))
                .unwrap()
                .stdout,
            "stopped\n"
        );
        assert_eq!(runner.calls().len(), 4);
    }

    #[test]
    fn the_fake_clock_moves_only_when_slept_on() {
        let clock = FakeClock::default();
        let start = clock.now();
        assert_eq!(clock.slept(), Duration::ZERO);
        assert_eq!(clock.now(), start);
        clock.sleep(Duration::from_millis(250));
        clock.sleep(Duration::from_secs(2));
        assert_eq!(clock.now(), start + Duration::from_millis(2_250));
        assert_eq!(clock.slept(), Duration::from_millis(2_250));
    }

    #[test]
    fn test_home_writes_files_and_puts_programs_on_its_path() {
        let home = TestHome::new(Os::Linux);
        let root = home.dir.path();
        // Everything is under the temporary folder.
        assert!(home.home().starts_with(root));
        assert!(home.bin().starts_with(root));
        assert_eq!(home.env.path_dirs(), [home.bin()]);
        // `write` creates the folders and returns the path under the home.
        let file = home.write(&[".gemini", "config", "mcp_config.json"], "{}\n");
        assert_eq!(
            file,
            home.home()
                .join(".gemini")
                .join("config")
                .join("mcp_config.json")
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}\n");
        // `install_program` puts a program on the PATH the environment has,
        // under the name of the host (`.exe` on Windows).
        let program = home.install_program("agy");
        let name = format!("agy{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(program, home.bin().join(&name));
        assert_eq!(program.file_name().unwrap().to_string_lossy(), name);
        let found = home.env.find_program("agy").expect("found on the PATH");
        assert_eq!(found.file_name(), program.file_name());
        assert!(found.starts_with(home.bin()));
        assert_eq!(home.env.find_program("claude"), None);
        // The home sees the rules of its OS.
        let windows = TestHome::new(Os::Windows);
        let roaming = windows.home().join("AppData").join("Roaming");
        assert_eq!(windows.env.dirs.appdata.as_deref(), Some(roaming.as_path()));
        assert!(
            windows
                .env
                .dirs
                .local_app_data
                .as_ref()
                .is_some_and(|dir| dir.starts_with(windows.home()))
        );
        assert_eq!(home.env.dirs.appdata, None);
    }
}
