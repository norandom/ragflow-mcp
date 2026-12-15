//! An MCP session with the server inside the test process, over an in-memory transport
//! (criterion 10.3). A test includes it with `#[path = "session.rs"] mod session;`.

use rmcp::service::{RoleClient, RoleServer, RunningService, serve_client, serve_server};

use ragflow_claude_mcp::mcp::RagflowMcp;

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

/// Opens a session over an in-memory duplex transport and runs `initialize` on it.
///
/// The two ends are served concurrently, because each waits for the other's first
/// message of the handshake. The server ends when the [`Session`] is dropped.
pub async fn open() -> Session {
    let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
    let (server, client) = tokio::join!(
        serve_server(RagflowMcp, server_transport),
        serve_client((), client_transport),
    );
    Session {
        _server: server.expect("the server initializes"),
        client: client.expect("the client initializes"),
    }
}

#[tokio::test]
async fn a_session_opens_and_its_client_sees_the_server() {
    let session = open().await;

    let info = session.client().peer_info().expect("initialize answered");
    let answer = serde_json::to_value(info.as_ref()).expect("the answer serializes");

    assert_eq!(answer["serverInfo"]["name"], "ragflow-mcp");
}
