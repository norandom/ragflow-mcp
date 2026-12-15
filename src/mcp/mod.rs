//! The MCP server: its name, version and capabilities (criterion 1.3), and its tools.

pub mod tools;

use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CacheScope, Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ResultType, ServerCapabilities, ServerConfig, ToolsCapability,
    },
    service::{RequestContext, RoleServer},
    tool_handler,
};
use serde_json::Map;

use crate::mcp::tools::TOOL_NAMES;

/// The name of the server, as `initialize` reports it (criterion 1.3).
pub const SERVER_NAME: &str = "ragflow-mcp";

/// The MCP server of the port: the eight tools of [`tools`] behind the SDK's server
/// handler. It holds no state yet; the shared state comes with task 4.2.
///
/// The handlers are thin (design, `### mcp`): they validate an argument, call the RAGFlow
/// client, serialize, or map an error to text.
#[derive(Clone, Copy, Debug, Default)]
pub struct RagflowMcp;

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
