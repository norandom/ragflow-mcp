//! The functional check over MCP against the built binary (task 5.1; criterion 7.2,
//! criterion 7.3, criterion 7.8). The server starts as the entry of an agent says, with a
//! settings file that names the fake RAGFlow, and the report of the session says whether it
//! works: the three outcomes of the call, a RAGFlow that hangs, and programs that are not
//! the server.

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use fake_ragflow::FakeRagflow;
use ragflow_claude_mcp::setup::check::{
    STEP_TIMEOUT, SessionReport, TOOL_NAMES, check_session_blocking,
};
use ragflow_claude_mcp::setup::check_session::{ServerEntry, check_session};
use ragflow_claude_mcp::setup::record_check::{CheckDetail, CheckStep, StepOutcome};
use rmcp::RoleClient;
use rmcp::ServiceExt;
use rmcp::model::{ClientCapabilities, ClientConfig, Implementation};
use rmcp::transport::TokioChildProcess;
use serde_json::json;

/// The key of RAGFlow in the settings file of a test. The fake does not ask for it; the
/// request of the server shows that the server read the file.
const KEY: &str = "test-key-0123456789";

/// The request of `ragflow_list_datasets` to RAGFlow.
const DATASETS: (&str, &str) = ("GET", "/api/v1/datasets");

/// The deadline of a session against a RAGFlow that hangs: far shorter than [`STEP_TIMEOUT`]
/// and than the 30 seconds the server gives a request of its own.
const HANG: Duration = Duration::from_secs(5);

/// The deadline of a session with a program that is not the server.
const NO_SERVER: Duration = Duration::from_secs(3);

/// How much longer than its deadline a session may take to end.
const END: Duration = Duration::from_secs(10);

/// The built binary.
fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ragflow-claude-mcp"))
}

/// A settings file of a test, in the scratch directory of the integration tests and
/// removed when it is dropped.
struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    /// A file that names RAGFlow at `base_url`, with the key of the tests.
    fn pointing_at(name: &str, base_url: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("setup-check-{name}.json"));
        let settings = json!({"RAGFLOW_BASE_URL": base_url, "RAGFLOW_API_KEY": KEY});
        std::fs::write(
            &path,
            serde_json::to_vec(&settings).expect("the settings serialize"),
        )
        .expect("the settings file is written");
        Self { path }
    }
}

impl Drop for SettingsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The entry of an agent whose settings file is `file`: the built binary, the file, and no
/// lookup of a release (as `tests/binary.rs` starts the server). A variable of the machine
/// that runs the test is read before the file, so when the machine has one of the two, the
/// entry carries the value of the file under the same name.
fn entry_with(file: &SettingsFile, base_url: &str) -> ServerEntry {
    let mut env = vec![
        (
            "RAGFLOW_CONFIG_PATH".to_owned(),
            file.path.to_string_lossy().into_owned(),
        ),
        ("RAGFLOW_NO_UPDATE_CHECK".to_owned(), "1".to_owned()),
    ];
    for (name, value) in [("RAGFLOW_BASE_URL", base_url), ("RAGFLOW_API_KEY", KEY)] {
        if std::env::var_os(name).is_some() {
            env.push((name.to_owned(), value.to_owned()));
        }
    }
    ServerEntry {
        command: binary(),
        env,
    }
}

/// The entry of an agent with no settings file: `RAGFLOW_CONFIG_PATH` names a folder that
/// does not exist. The two variables of RAGFlow are empty in the entry, so that a machine
/// which has them in its own environment does not configure the server behind the back of
/// the test: an empty variable counts as set (criterion 2.6) and fails the check the same
/// way as no variable at all.
fn entry_without_settings() -> ServerEntry {
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("setup-check-no-such-folder")
        .join("config.json");
    assert!(!missing.exists());
    ServerEntry {
        command: binary(),
        env: vec![
            ("RAGFLOW_BASE_URL".to_owned(), String::new()),
            ("RAGFLOW_API_KEY".to_owned(), String::new()),
            (
                "RAGFLOW_CONFIG_PATH".to_owned(),
                missing.to_string_lossy().into_owned(),
            ),
            ("RAGFLOW_NO_UPDATE_CHECK".to_owned(), "1".to_owned()),
        ],
    }
}

/// A program that is not the server and never answers: the command interpreter, with no
/// argument. It reads the request of the handshake as something it was given to run and
/// answers with error text that is not JSON-RPC, when it answers at all.
#[cfg(windows)]
fn not_the_server() -> PathBuf {
    PathBuf::from("cmd.exe")
}

/// A program that is not the server and never answers: the shell, with no argument. It
/// reads the request of the handshake as something it was given to run and answers with
/// error text that is not JSON-RPC.
#[cfg(not(windows))]
fn not_the_server() -> PathBuf {
    PathBuf::from("/bin/sh")
}

/// A program that is not the server and ends at once, after a line that is not JSON-RPC: a
/// batch file on Windows and a shell script elsewhere, in the scratch directory of the
/// integration tests.
fn program_that_ends_at_once() -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    #[cfg(windows)]
    let (path, bytes) = (
        folder.join("setup-check-ends-at-once.cmd"),
        &b"@echo off\r\necho not a JSON-RPC message\r\nexit /b 0\r\n"[..],
    );
    #[cfg(not(windows))]
    let (path, bytes) = (
        folder.join("setup-check-ends-at-once.sh"),
        &b"#!/bin/sh\necho 'not a JSON-RPC message'\nexit 0\n"[..],
    );
    std::fs::write(&path, bytes).expect("the program is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("the program is made runnable");
    }
    path
}

/// Starts the server of `entry` for a session of the test itself, as the check starts it.
fn start(entry: &ServerEntry) -> std::io::Result<TokioChildProcess> {
    let mut command = tokio::process::Command::new(&entry.command);
    command
        .envs(entry.env.iter().map(|(name, value)| (name, value)))
        .kill_on_drop(true);
    TokioChildProcess::builder(command)
        .stderr(Stdio::null())
        .spawn()
        .map(|(transport, _)| transport)
}

/// The outcome of the three steps, in their order.
fn outcomes(report: &SessionReport) -> [StepOutcome; 3] {
    [report.handshake, report.tools_list, report.list_datasets]
}

#[test]
fn a_ragflow_that_answers_passes_the_three_steps() {
    let fake = FakeRagflow::start();
    let file = SettingsFile::pointing_at("answers", &fake.base_url());
    let report = check_session_blocking(&entry_with(&file, &fake.base_url()));

    assert_eq!(
        report.details(),
        [
            CheckDetail {
                step: CheckStep::Handshake,
                outcome: StepOutcome::Pass,
            },
            CheckDetail {
                step: CheckStep::ToolsList,
                outcome: StepOutcome::Pass,
            },
            CheckDetail {
                step: CheckStep::ListDatasets,
                outcome: StepOutcome::Pass,
            },
        ]
    );
    assert_eq!(report.note, None);
    assert!(report.passed());
    assert!(!report.failed());
    assert!(!report.pending());

    // The server read the file of the entry: its one request carries the key of the file.
    let requests = fake.requests_to(DATASETS.0, DATASETS.1);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {KEY}").as_str())
    );
}

#[tokio::test]
async fn no_settings_file_fails_the_listing_and_passes_the_steps_before() {
    let report = check_session(&entry_without_settings(), STEP_TIMEOUT).await;

    assert_eq!(
        outcomes(&report),
        [StepOutcome::Pass, StepOutcome::Pass, StepOutcome::Fail]
    );
    assert_eq!(
        report.note.as_deref(),
        Some("the settings of the server are missing or invalid")
    );
    assert!(report.failed());
    assert!(!report.passed());
    assert!(!report.pending());
}

#[tokio::test]
async fn a_ragflow_that_answers_500_leaves_the_listing_pending() {
    let fake = FakeRagflow::start();
    fake.fail_with_status(DATASETS.0, DATASETS.1, 500);
    let file = SettingsFile::pointing_at("status-500", &fake.base_url());
    let report = check_session(&entry_with(&file, &fake.base_url()), STEP_TIMEOUT).await;

    assert_eq!(outcomes(&report), [StepOutcome::Pass; 3]);
    let note = report.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("RAGFlow did not answer: "), "{note}");
    assert!(report.pending());
    assert!(!report.passed());
    assert!(!report.failed());
    // The reason is cut and says nothing of the key.
    assert!(note.chars().count() <= "RAGFlow did not answer: ".chars().count() + 200);
    assert!(!note.contains(KEY));
}

#[tokio::test]
async fn a_ragflow_that_closes_the_connection_leaves_the_listing_pending() {
    let fake = FakeRagflow::start();
    fake.close_connection_on(DATASETS.0, DATASETS.1);
    let file = SettingsFile::pointing_at("closed", &fake.base_url());
    let report = check_session(&entry_with(&file, &fake.base_url()), STEP_TIMEOUT).await;

    assert_eq!(outcomes(&report), [StepOutcome::Pass; 3]);
    let note = report.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("RAGFlow did not answer: "), "{note}");
    assert!(report.pending());
    assert!(!report.failed());
}

#[tokio::test]
async fn a_ragflow_that_hangs_ends_at_the_deadline() {
    let fake = FakeRagflow::start();
    fake.hang_on(DATASETS.0, DATASETS.1);
    let file = SettingsFile::pointing_at("hangs", &fake.base_url());
    let started = Instant::now();
    let report = check_session(&entry_with(&file, &fake.base_url()), HANG).await;
    let elapsed = started.elapsed();

    assert_eq!(
        outcomes(&report),
        [StepOutcome::Pass, StepOutcome::Pass, StepOutcome::Fail]
    );
    assert_eq!(
        report.note,
        Some(format!(
            "the server did not answer in {} seconds",
            HANG.as_secs()
        ))
    );
    assert!(report.failed());
    // The step was reached: the fake has the request, and hangs on it still.
    assert_eq!(fake.requests_to(DATASETS.0, DATASETS.1).len(), 1);
    // The deadline ended the session, and the server did not hold it any longer.
    assert!(elapsed >= HANG, "{elapsed:?}");
    assert!(elapsed < HANG + END, "{elapsed:?}");
}

#[tokio::test]
async fn a_program_that_is_not_the_server_fails_the_handshake() {
    let entry = ServerEntry {
        command: not_the_server(),
        env: Vec::new(),
    };
    let started = Instant::now();
    let report = check_session(&entry, NO_SERVER).await;
    let elapsed = started.elapsed();

    assert_eq!(
        outcomes(&report),
        [
            StepOutcome::Fail,
            StepOutcome::Skipped,
            StepOutcome::Skipped
        ]
    );
    assert_eq!(
        report.details()[1..],
        [
            CheckDetail {
                step: CheckStep::ToolsList,
                outcome: StepOutcome::Skipped,
            },
            CheckDetail {
                step: CheckStep::ListDatasets,
                outcome: StepOutcome::Skipped,
            },
        ]
    );
    // It never answers as the server does: the deadline ends the session.
    assert_eq!(
        report.note,
        Some(format!(
            "the server did not answer in {} seconds",
            NO_SERVER.as_secs()
        ))
    );
    assert!(report.failed());
    assert!(elapsed >= NO_SERVER, "{elapsed:?}");
    assert!(elapsed < NO_SERVER + END, "{elapsed:?}");
}

#[tokio::test]
async fn a_program_that_ends_at_once_fails_the_handshake() {
    let entry = ServerEntry {
        command: program_that_ends_at_once(),
        env: Vec::new(),
    };
    let started = Instant::now();
    let report = check_session(&entry, NO_SERVER).await;

    assert_eq!(
        outcomes(&report),
        [
            StepOutcome::Fail,
            StepOutcome::Skipped,
            StepOutcome::Skipped
        ]
    );
    assert_eq!(
        report.note.as_deref(),
        Some("the server stopped right after it started")
    );
    assert!(report.failed());
    // The end of the program ended the session, long before the deadline.
    assert!(started.elapsed() < NO_SERVER, "{:?}", started.elapsed());
}

#[tokio::test]
async fn the_server_lists_exactly_the_eight_tools() {
    let fake = FakeRagflow::start();
    let file = SettingsFile::pointing_at("tools", &fake.base_url());
    let entry = entry_with(&file, &fake.base_url());
    let transport = start(&entry).expect("the server starts");
    let me = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("setup-check-test", env!("CARGO_PKG_VERSION")),
    );
    let client = ServiceExt::<RoleClient>::serve(me, transport)
        .await
        .expect("the handshake");
    let tools = client.list_all_tools().await.expect("tools/list");
    let listed: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(listed, TOOL_NAMES);
    tokio::time::timeout(END, client.cancel())
        .await
        .expect("the server ends")
        .expect("the service is cancelled");
}
