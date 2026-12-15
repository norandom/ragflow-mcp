//! The MCP server: its name, version and capabilities (criterion 1.3), the state its
//! handlers share, and its tools.

pub mod tools;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CacheScope, Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ResultType, ServerCapabilities, ServerConfig, ToolsCapability,
    },
    service::{RequestContext, RoleServer},
    tool_handler,
};
use serde_json::{Map, Value, json};

use crate::deepening::llm::ProviderSlot;
use crate::mcp::tools::TOOL_NAMES;
use crate::ragflow::RagflowClient;

/// The name of the server, as `initialize` reports it (criterion 1.3).
pub const SERVER_NAME: &str = "ragflow-mcp";

/// What the handlers of the tools share (design, `mcp`): the RAGFlow client with its
/// dataset cache, the provider of query deepening, and the chat session of each dataset.
pub struct SharedState {
    client: RagflowClient,
    provider: ProviderSlot,
    /// The chat session of each dataset, by dataset ID. Nothing in the server adds a
    /// session, as in v0.2.1, whose two session tools read a map that stays empty (design,
    /// decision 3); [`SharedState::with_session`] is for a test that needs one.
    sessions: Mutex<BTreeMap<String, String>>,
}

impl SharedState {
    /// The state of a server whose client talks to RAGFlow and whose deepening takes its
    /// provider from `provider`.
    #[must_use]
    pub fn new(client: RagflowClient, provider: ProviderSlot) -> Self {
        Self {
            client,
            provider,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    /// The same state with a chat session for the dataset. For a test: nothing in the
    /// server adds a session.
    #[must_use]
    pub fn with_session(self, dataset_id: impl Into<String>, chat_id: impl Into<String>) -> Self {
        self.add_session(dataset_id, chat_id);
        self
    }

    /// Puts the chat session of a dataset into the map.
    fn add_session(&self, dataset_id: impl Into<String>, chat_id: impl Into<String>) {
        self.sessions
            .lock()
            .expect("the lock of the session map is not poisoned")
            .insert(dataset_id.into(), chat_id.into());
    }

    /// The sessions as `ragflow_list_sessions` answers them (Table 1 of the
    /// requirements): each dataset with its chat ID and its own ID.
    fn sessions(&self) -> Value {
        let sessions = self
            .sessions
            .lock()
            .expect("the lock of the session map is not poisoned");
        Value::Object(
            sessions
                .iter()
                .map(|(dataset_id, chat_id)| {
                    (
                        dataset_id.clone(),
                        json!({"chat_id": chat_id, "dataset_id": dataset_id}),
                    )
                })
                .collect(),
        )
    }

    /// Ends the session of the dataset when it has one, and gives the chat ID of the
    /// session that ended.
    fn end_session(&self, dataset_id: &str) -> Option<String> {
        self.sessions
            .lock()
            .expect("the lock of the session map is not poisoned")
            .remove(dataset_id)
    }
}

/// The MCP server of the port: the eight tools of [`tools`] behind the SDK's server
/// handler, on a [`SharedState`] that every clone of the server shares.
///
/// The handlers are thin (design, `### mcp`): they validate an argument, call the RAGFlow
/// client, serialize, or map an error to text.
#[derive(Clone)]
pub struct RagflowMcp {
    state: Arc<SharedState>,
}

impl RagflowMcp {
    /// The server on the shared `state`.
    #[must_use]
    pub fn new(state: Arc<SharedState>) -> Self {
        Self { state }
    }
}

/// What `initialize` reports (criterion 1.3): the server name, the crate version as the
/// server version, the tools capability with change notifications enabled, and the logging
/// capability, and no other, as v0.2.1 does.
fn server_config() -> ServerConfig {
    let mut tools = ToolsCapability::default();
    tools.list_changed = Some(true);
    let mut capabilities = ServerCapabilities::builder()
        .enable_tools_with(tools)
        .build();
    // The logging capability stays in the struct; the method of the builder for it is
    // deprecated in `rmcp` 3.14 (SEP-2577).
    capabilities.logging = Some(Map::new());
    let mut config = ServerConfig::new(capabilities);
    config.server_info = Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION"));
    config
}

#[tool_handler]
impl ServerHandler for RagflowMcp {
    fn get_info(&self) -> ServerConfig {
        server_config()
    }

    /// `tools/list`: the eight tools in one page, in the order of v0.2.1. The router of
    /// the SDK keeps its routes in a hash map, which has no order of its own. A cursor in
    /// the request changes nothing, as in v0.2.1, whose handler of the list takes none;
    /// the rest is what the handler macro of the SDK generates.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let router = Self::tool_router();
        let tools = TOOL_NAMES
            .iter()
            .filter_map(|name| router.get(name).cloned())
            .collect();
        let supports_cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools,
            meta: None,
            next_cursor: None,
            ttl_ms: supports_cache_hints.then_some(0),
            cache_scope: supports_cache_hints.then_some(CacheScope::Public),
        })
    }
}
