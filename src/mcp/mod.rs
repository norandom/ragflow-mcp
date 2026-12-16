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

use crate::config::{SettingsSource, load_settings};
use crate::deepening::llm::ProviderSlot;
use crate::error::ToolError;
use crate::mcp::tools::TOOL_NAMES;
use crate::ragflow::RagflowClient;

/// The name of the server, as `initialize` reports it (criterion 1.3).
pub const SERVER_NAME: &str = "ragflow-mcp";

/// What the handlers of the tools share (design, `mcp`): where the settings come from,
/// the RAGFlow client that the first tool call builds from them, the provider of query
/// deepening, and the chat session of each dataset.
pub struct SharedState {
    settings: Arc<dyn SettingsSource + Send + Sync>,
    /// The client of the first call that could build it (criterion 2.11): `None` until
    /// then, and again after a call that failed to build it.
    client: Mutex<Option<Arc<RagflowClient>>>,
    provider: ProviderSlot,
    /// The chat session of each dataset, by dataset ID. Nothing in the server adds a
    /// session, as in v0.2.1, whose two session tools read a map that stays empty (design,
    /// decision 3); [`SharedState::with_session`] is for a test that needs one.
    sessions: Mutex<BTreeMap<String, String>>,
}

impl SharedState {
    /// The state of a server that reads its settings from `settings`: for the client,
    /// on the first tool call (criterion 2.11), and for the provider of query deepening,
    /// on the first deepened call (criterion 7.18). Nothing is read before
    /// [`SharedState::client`] or the provider slot is asked.
    #[must_use]
    pub fn new(settings: Arc<dyn SettingsSource + Send + Sync>) -> Self {
        Self::with_provider(Arc::clone(&settings), ProviderSlot::new(settings))
    }

    /// [`Self::new`] with a `provider` of the caller's choosing: a test sends the
    /// provider of the slot to its fake.
    #[must_use]
    pub fn with_provider(
        settings: Arc<dyn SettingsSource + Send + Sync>,
        provider: ProviderSlot,
    ) -> Self {
        Self {
            settings,
            client: Mutex::new(None),
            provider,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    /// The client, built from the settings by the first call that needs it and kept
    /// from then on, for every tool alike (criterion 2.11). Nothing is kept when the
    /// build fails, so the next call reads the settings again.
    ///
    /// # Errors
    ///
    /// - The error of [`load_settings`]: [`ToolError::Configuration`] with the text of
    ///   criteria 2.3 to 2.5 or 2.7 to 2.9.
    /// - The error of [`RagflowClient::new`]: [`ToolError::Api`] with
    ///   `Unexpected API error: {detail}`, for a key that cannot go into a header
    ///   (criterion 8.17).
    pub(super) fn client(&self) -> Result<Arc<RagflowClient>, ToolError> {
        let mut slot = self
            .client
            .lock()
            .expect("the lock of the client is not poisoned");
        if let Some(client) = slot.as_ref() {
            return Ok(Arc::clone(client));
        }
        let settings = load_settings(self.settings.as_ref())?;
        let client = Arc::new(RagflowClient::new(
            &settings.base_url,
            settings.api_key.expose(),
            settings.cf_access.as_ref(),
        )?);
        tracing::info!("RAGFlow client initialized successfully");
        *slot = Some(Arc::clone(&client));
        Ok(client)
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
