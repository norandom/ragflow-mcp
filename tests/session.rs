//! An MCP session with the server inside the test process, over an in-memory transport
//! (criterion 10.3), the shared state a test gives it, and the settings in memory that
//! the state reads. A test includes it with `#[path = "session.rs"] mod session;`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RoleServer, RunningService, serve_client, serve_server};
use serde_json::{Map, Value};

use ragflow_claude_mcp::config::SettingsSource;
use ragflow_claude_mcp::mcp::{RagflowMcp, SharedState};

/// The key of RAGFlow in the settings a test gives; the fakes do not ask for it unless a
/// test says so.
const KEY: &str = "test-key-0123456789";
/// A path whose directory does not exist, so that no settings file is read.
const NO_FILE: &str = "tests/fixtures/no-such-directory/config.json";

/// A session with the server of this process. `initialize` is done when [`open`] returns,
/// so a test sends the requests a client sends after that.
pub struct Session {
    client: RunningService<RoleClient, ()>,
    /// The server end, kept for the life of the session.
    _server: RunningService<RoleServer, RagflowMcp>,
}

impl Session {
    /// The client end of the session: what a test sends its requests through.
    pub fn client(&self) -> &RunningService<RoleClient, ()> {
        &self.client
    }
}

/// The settings of a test, in memory: environment variables over a settings file, as the
/// process has them, with a count of how often the server read them.
#[derive(Debug, Default)]
pub struct MemorySettings {
    environment: Mutex<Vec<(String, String)>>,
    file: Mutex<PathBuf>,
    reads: AtomicUsize,
}

impl MemorySettings {
    /// Settings without a variable and without a file.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same settings with the environment variable set to `value`, which counts as
    /// set even when it is empty (criterion 2.6).
    #[must_use]
    pub fn with(self, key: &str, value: &str) -> Self {
        self.set(key, value);
        self
    }

    /// The same settings with the file at `path` as their settings file.
    #[must_use]
    pub fn in_file(self, path: impl AsRef<Path>) -> Self {
        *self
            .file
            .lock()
            .expect("the lock of the file is not poisoned") = path.as_ref().to_path_buf();
        self
    }

    /// Sets or replaces an environment variable: before the state is built, and after it,
    /// to change the settings between two calls.
    pub fn set(&self, key: &str, value: &str) {
        let mut environment = self
            .environment
            .lock()
            .expect("the lock of the environment is not poisoned");
        match environment.iter_mut().find(|(name, _)| name == key) {
            Some((_, old)) => *old = value.to_owned(),
            None => environment.push((key.to_owned(), value.to_owned())),
        }
    }

    /// How often the server read the settings: once for each attempt to build the client
    /// or the provider (criteria 2.11 and 7.18).
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }
}

impl SettingsSource for MemorySettings {
    fn env(&self, key: &str) -> Option<String> {
        self.environment
            .lock()
            .expect("the lock of the environment is not poisoned")
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }

    fn file_path(&self) -> PathBuf {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.file
            .lock()
            .expect("the lock of the file is not poisoned")
            .clone()
    }
}

/// The shared state of a server whose settings name RAGFlow at `base_url`, with the key
/// of the tests and no settings file. Its deepening has no provider, so a deepened call
/// falls back to a standard retrieval (criterion 7.14).
pub fn state(base_url: &str) -> SharedState {
    let settings = MemorySettings::new()
        .with("RAGFLOW_BASE_URL", base_url)
        .with("RAGFLOW_API_KEY", KEY);
    SharedState::new(Arc::new(settings))
}

/// Opens a session over an in-memory duplex transport with a server on `state` and runs
/// `initialize` on it.
///
/// The two ends are served concurrently, because each waits for the other's first
/// message of the handshake. The server ends when the [`Session`] is dropped.
pub async fn open(state: Arc<SharedState>) -> Session {
    let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
    let (server, client) = tokio::join!(
        serve_server(RagflowMcp::new(state), server_transport),
        serve_client((), client_transport),
    );
    Session {
        _server: server.expect("the server initializes"),
        client: client.expect("the client initializes"),
    }
}

/// Calls the tool with the arguments, or without any, and gives its one text item.
///
/// A failed call is content too, which the SDK does not flag: v0.2.1 answers so, and
/// the port answers the same (Table 2).
pub async fn call(session: &Session, tool: &str, arguments: Option<Map<String, Value>>) -> String {
    let request = match arguments {
        Some(arguments) => CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments),
        None => CallToolRequestParams::new(tool.to_owned()),
    };
    let result = session
        .client()
        .call_tool(request)
        .await
        .unwrap_or_else(|error| panic!("{tool}: the SDK answered {error:?}"));
    assert_ne!(
        result.is_error,
        Some(true),
        "{tool}: a failed call is content, as v0.2.1 answers it"
    );
    let mut texts: Vec<String> = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.clone()))
        .collect();
    match texts.len() {
        1 => texts.remove(0),
        count => panic!("{tool}: {count} content items, one is due"),
    }
}

/// [`call`] with the arguments of a JSON object.
pub async fn call_json(session: &Session, tool: &str, arguments: Value) -> String {
    let arguments = arguments
        .as_object()
        .cloned()
        .expect("the arguments are an object");
    call(session, tool, Some(arguments)).await
}

#[tokio::test]
async fn a_session_opens_and_its_client_sees_the_server() {
    let session = open(Arc::new(state("http://127.0.0.1:9"))).await;

    let info = session.client().peer_info().expect("initialize answered");
    let answer = serde_json::to_value(info.as_ref()).expect("the answer serializes");

    assert_eq!(answer["serverInfo"]["name"], "ragflow-mcp");
}

#[tokio::test]
async fn the_settings_of_a_test_are_changed_and_read_on_demand() {
    let settings = Arc::new(MemorySettings::new().in_file(NO_FILE));
    settings.set("RAGFLOW_BASE_URL", "http://127.0.0.1:9");
    settings.set("RAGFLOW_BASE_URL", "http://127.0.0.1:10");
    settings.set("RAGFLOW_API_KEY", KEY);
    assert_eq!(
        SettingsSource::env(settings.as_ref(), "RAGFLOW_BASE_URL").as_deref(),
        Some("http://127.0.0.1:10"),
        "the last value wins"
    );

    let state = SharedState::new(settings.clone());
    assert_eq!(settings.reads(), 0, "nothing is read before a tool call");
    let session = open(Arc::new(state)).await;
    assert_eq!(settings.reads(), 0, "and initialize reads nothing");

    assert_eq!(call(&session, "ragflow_list_sessions", None).await, "{}");
    assert_eq!(
        settings.reads(),
        1,
        "the client is built on the first tool call"
    );
    assert_eq!(call(&session, "ragflow_list_sessions", None).await, "{}");
    assert_eq!(settings.reads(), 1, "and kept for the calls after it");
}
