//! The built binary as a client of MCP sees it (task 4.4): the tools answer on stdio, the
//! logs go to stderr, and the server exits as criteria 9.3 and 9.4 say.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How long a test waits for an answer, or for the server to exit.
const WAIT: Duration = Duration::from_secs(30);

/// The eight tools of criterion 1.1, in the order of v0.2.1.
const TOOLS: [&str; 8] = [
    "ragflow_list_datasets",
    "ragflow_list_documents",
    "ragflow_get_chunks",
    "ragflow_list_sessions",
    "ragflow_reset_session",
    "ragflow_retrieval",
    "ragflow_retrieval_by_name",
    "ragflow_list_documents_by_name",
];

/// A settings file that does not exist: the server reads no settings file then (criterion
/// 2.2), whatever lies in the working directory of the test.
const NO_SETTINGS_FILE: &str = "tests/fixtures/no-such-directory/config.json";

/// A server started from the built binary, with its three streams piped. A thread reads each
/// of stdout and stderr line by line.
struct Server {
    child: Child,
    /// `None` once the test closed it.
    stdin: Option<ChildStdin>,
    /// Every line of stdout as it came.
    output: Vec<String>,
    /// `None` when the test closed its end of stdout before the server wrote to it.
    lines: Option<Receiver<String>>,
    /// Every line of stderr as it came.
    log: String,
    logs: Receiver<String>,
}

impl Server {
    /// Starts the server with `rust_log` as its `RUST_LOG`, or without the variable, and
    /// reads its stdout.
    fn start(rust_log: Option<&str>) -> Self {
        Self::spawn(rust_log, true)
    }

    /// [`Server::start`], or with the end of stdout of the test closed at once when
    /// `read_output` is not set: whatever the server writes to stdout then fails.
    fn spawn(rust_log: Option<&str>, read_output: bool) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ragflow-claude-mcp"));
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("RUST_LOG")
            // The settings of the machine that runs the test do not reach the server: no
            // variable and no file.
            .env_remove("RAGFLOW_BASE_URL")
            .env_remove("RAGFLOW_API_KEY")
            .env("RAGFLOW_CONFIG_PATH", NO_SETTINGS_FILE)
            // The server must not look a release up from a test.
            .env("RAGFLOW_NO_UPDATE_CHECK", "1");
        if let Some(level) = rust_log {
            command.env("RUST_LOG", level);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            // A process group of its own lets a test send the server an interrupt alone.
            command.creation_flags(interrupt::CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn().expect("the binary starts");
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let lines = read_output.then(|| pipe(stdout));
        let logs = pipe(child.stderr.take().expect("stderr is piped"));
        Self {
            child,
            stdin: Some(stdin),
            output: Vec::new(),
            lines,
            log: String::new(),
            logs,
        }
    }

    /// The number of the server's process.
    fn id(&self) -> u32 {
        self.child.id()
    }

    /// Sends the message as one line.
    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin is not closed yet");
        writeln!(stdin, "{message}").expect("the server reads its stdin");
        stdin.flush().expect("the server reads its stdin");
    }

    /// The answer to the request with the number `id`, after the lines that come before it.
    fn answer(&mut self, id: u64) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let line = self.line(deadline);
            let message: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
                panic!("stdout holds a line that is not JSON: {line:?} ({error})")
            });
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    /// The next line of stdout, which [`Server::output`] keeps.
    fn line(&mut self, deadline: Instant) -> String {
        let received = self
            .lines
            .as_ref()
            .expect("the test reads stdout")
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let line = received.unwrap_or_else(|error| {
            panic!(
                "no line from the server: {error}\nits log:\n{}",
                self.log_so_far()
            )
        });
        self.output.push(line.clone());
        line
    }

    /// The log lines that arrived so far.
    fn log_so_far(&mut self) -> String {
        self.take_log_in(WAIT);
        self.log.clone()
    }

    /// Ends the server: closes its stdin when `close_stdin` is set, waits for its exit, and
    /// gives the status, the lines of stdout and the log. The server is killed when it does
    /// not exit in time.
    fn finish(mut self, close_stdin: bool) -> (ExitStatus, Vec<String>, String) {
        if close_stdin {
            self.stdin = None;
        }
        let status = self.wait_for_exit();
        let deadline = Instant::now() + WAIT;
        if let Some(lines) = &self.lines {
            while let Some(line) = next(lines, deadline) {
                self.output.push(line);
            }
        }
        self.take_log_in(WAIT);
        (
            status,
            std::mem::take(&mut self.output),
            std::mem::take(&mut self.log),
        )
    }

    /// Waits for the exit of the server, or kills it when [`WAIT`] passes first.
    fn wait_for_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                outcome => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!(
                        "the server did not exit in time: {outcome:?}\nits log:\n{}",
                        self.log_so_far()
                    );
                }
            }
        }
    }

    /// Puts the log lines that arrive before `deadline` into the log.
    fn take_log_in(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while let Some(line) = next(&self.logs, deadline) {
            self.log.push_str(&line);
            self.log.push('\n');
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // A test that failed would leave its server running until this process ends.
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Reads the lines of `stream` in a thread of its own and hands them over one by one.
fn pipe(stream: impl Read + Send + 'static) -> Receiver<String> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else {
                break;
            };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    receive
}

/// The next line of the channel: `None` once the reader of the stream has ended.
fn next(receiver: &Receiver<String>, deadline: Instant) -> Option<String> {
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(line) => Some(line),
        Err(RecvTimeoutError::Disconnected) => None,
        Err(RecvTimeoutError::Timeout) => {
            panic!("the server's stream did not end in time")
        }
    }
}

/// Checks that every line is a message of the protocol and nothing else (criterion 1.4).
fn assert_json_rpc(lines: &[String]) {
    for line in lines {
        let message: Value = serde_json::from_str(line).unwrap_or_else(|error| {
            panic!("stdout holds a line that is not JSON: {line:?} ({error})")
        });
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
    }
}

/// Runs `initialize` as a client does and checks its answer (criterion 1.3). The server has
/// its listener for an interrupt in place when this returns.
fn initialize(server: &mut Server) {
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test-client", "version": "0.0.0"},
        },
    }));
    let answer = server.answer(1);
    assert_eq!(answer["jsonrpc"], "2.0");
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answer["result"]["serverInfo"]["name"], "ragflow-mcp");
    assert_eq!(
        answer["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        answer["result"]["capabilities"]["tools"]["listChanged"],
        true
    );
    assert!(answer["result"]["capabilities"]["logging"].is_object());
    server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
}

#[test]
fn the_tools_answer_over_stdio_and_the_end_of_stdin_ends_the_server_with_code_0() {
    let mut server = Server::start(None);
    initialize(&mut server);
    server.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let answer = server.answer(2);
    let names: Vec<&str> = answer["result"]["tools"]
        .as_array()
        .expect("tools is an array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool has a name"))
        .collect();
    assert_eq!(names, TOOLS);

    let (status, output, log) = server.finish(true);
    assert_eq!(status.code(), Some(0));
    // The two answers and nothing else: no log and no blank line (criterion 1.4).
    assert_json_rpc(&output);
    assert_eq!(output.len(), 2, "{output:?}");
    // The log is on stderr, at INFO as the variable is unset (criterion 9.1).
    assert!(log.contains(" INFO "), "{log}");
    assert!(log.contains(env!("CARGO_PKG_NAME")), "{log}");
    assert!(!log.contains("jsonrpc"), "{log}");
}

#[test]
fn rust_log_changes_the_level_of_the_log() {
    let mut server = Server::start(Some("error"));
    initialize(&mut server);
    let (status, output, log) = server.finish(true);
    assert_eq!(status.code(), Some(0));
    assert_json_rpc(&output);
    // The lines of the level INFO, the start of the server and the end of its input, are
    // gone; nothing of a higher level is left (criterion 9.5).
    assert!(log.is_empty(), "{log}");
}

#[test]
fn an_interrupt_logs_the_shutdown_and_ends_the_server_with_code_0() {
    let mut server = Server::start(None);
    initialize(&mut server);
    server.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let _ = server.answer(2);
    // The server answers a request and reads stdin again at once, a read that nothing can
    // cancel: that is the state it is in when a user interrupts it, and the state in which
    // its exit is hardest. The wait makes sure it has got there.
    thread::sleep(Duration::from_millis(100));
    if !send_interrupt(server.id()) {
        eprintln!("skipped: this platform does not let the test send an interrupt");
        return;
    }
    // stdin stays open: the interrupt alone ends the server (criterion 9.4).
    let (status, output, log) = server.finish(false);
    assert_eq!(status.code(), Some(0));
    assert!(log.contains("Server shutdown requested"), "{log}");
    assert_json_rpc(&output);
}

#[test]
fn the_end_of_stdin_before_initialize_ends_the_server_with_code_0() {
    let server = Server::start(None);
    let (status, output, _) = server.finish(true);
    assert_eq!(status.code(), Some(0));
    assert!(output.is_empty(), "{output:?}");
}

#[test]
fn a_tool_of_the_binary_answers_the_configuration_error_without_settings() {
    // The first call of a tool reads the settings from the environment of the process
    // (criterion 2.11), finds none and answers the text of Table 2, never an error of the
    // protocol (criterion 1.8). Before it, nothing was read: `initialize` and `tools/list`
    // were answered (criterion 2.13).
    let mut server = Server::start(None);
    initialize(&mut server);
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "ragflow_list_sessions", "arguments": {}},
    }));
    let answer = server.answer(2);
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("the answer is one text item");
    assert!(text.starts_with("Configuration Error: "), "{text}");

    let (status, output, _) = server.finish(true);
    assert_eq!(status.code(), Some(0));
    assert_json_rpc(&output);
}

#[test]
fn a_client_that_is_gone_is_a_server_error_and_ends_the_server_with_code_1() {
    // The test holds no end of the pipe of stdout, so the answer to `initialize` cannot be
    // written: a failure of the server, as in v0.2.1.
    let mut server = Server::spawn(None, false);
    server.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test-client", "version": "0.0.0"},
        },
    }));
    let (status, output, log) = server.finish(false);
    assert_eq!(status.code(), Some(1));
    assert!(output.is_empty(), "{output:?}");
    assert!(log.contains(" ERROR "), "{log}");
    assert!(log.contains("Server error:"), "{log}");
}

#[test]
fn a_request_before_initialize_is_answered_as_an_error_and_the_server_goes_on() {
    // v0.2.1 raises `RuntimeError("Received request before initialization was complete")`,
    // logs `Server error: ...` and exits with code 1. The SDK of the port answers the request
    // with an error of the protocol and waits on for `initialize`.
    let mut server = Server::start(None);
    server.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let answer = server.answer(1);
    assert!(answer["error"].is_object(), "{answer}");
    assert!(answer.get("result").is_none(), "{answer}");

    initialize(&mut server);
    let (status, output, _) = server.finish(true);
    assert_eq!(status.code(), Some(0));
    assert_json_rpc(&output);
}

/// Sends an interrupt to the process `pid`, as Ctrl+C reaches a server that a user runs in a
/// terminal. Gives `false` when the platform does not let a test send one.
fn send_interrupt(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let outcome = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status();
        assert!(
            matches!(&outcome, Ok(status) if status.success()),
            "`kill -INT {pid}` failed: {outcome:?}"
        );
        true
    }
    #[cfg(windows)]
    {
        interrupt::send(pid)
    }
}

#[cfg(windows)]
mod interrupt {
    /// `CREATE_NEW_PROCESS_GROUP` of `CreateProcess`: the server is the root of a process
    /// group of its own.
    pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    /// `CTRL_BREAK_EVENT`. A process group alone can be sent Ctrl+Break, where Ctrl+C would
    /// go to every process of the console; the server treats both as an interrupt.
    const CTRL_BREAK_EVENT: u32 = 1;

    unsafe extern "system" {
        // From kernel32, which every Rust program on Windows links.
        fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    }

    /// Sends Ctrl+Break to the process group of the server `pid`. Fails when the test has no
    /// console to send it from.
    pub fn send(pid: u32) -> bool {
        // SAFETY: the two arguments are the documented constants and a process group that
        // exists while the server runs.
        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) };
        if sent == 0 {
            eprintln!(
                "cannot send an interrupt: {}",
                std::io::Error::last_os_error()
            );
        }
        sent != 0
    }
}
