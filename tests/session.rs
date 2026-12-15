//! An MCP session with the server inside the test process, over an in-memory transport
//! (criterion 10.3). A test includes it with `#[path = "session.rs"] mod session;`.

use std::path::PathBuf;
use std::sync::Arc;

use rmcp::service::{RoleClient, RoleServer, RunningService, serve_client, serve_server};

use ragflow_claude_mcp::config::SettingsSource;
use ragflow_claude_mcp::deepening::llm::ProviderSlot;
use ragflow_claude_mcp::mcp::{RagflowMcp, SharedState};
use ragflow_claude_mcp::ragflow::RagflowClient;

/// The key of RAGFlow the client of a state sends; the fakes do not ask for it.
const KEY: &str = "test-key-0123456789";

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

/// Settings in memory that hold nothing, so that a state built by [`state`] has no
/// provider and a deepening falls back to a standard retrieval (criterion 7.14).
struct MemorySource;

impl SettingsSource for MemorySource {
    fn env(&self, _key: &str) -> Option<String> {
        None
    }

    fn file_path(&self) -> PathBuf {
        PathBuf::from("tests/fixtures/no-such-directory/config.json")
    }
}

/// The shared state of a server whose client talks to RAGFlow at `base_url` and which
/// has no provider for query deepening.
pub fn state(base_url: &str) -> SharedState {
    let client = RagflowClient::new(base_url, KEY, None).expect("the client is built");
    SharedState::new(client, ProviderSlot::new(Arc::new(MemorySource)))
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

#[tokio::test]
async fn a_session_opens_and_its_client_sees_the_server() {
    let session = open(Arc::new(state("http://127.0.0.1:9"))).await;

    let info = session.client().peer_info().expect("initialize answered");
    let answer = serde_json::to_value(info.as_ref()).expect("the answer serializes");

    assert_eq!(answer["serverInfo"]["name"], "ragflow-mcp");
}
