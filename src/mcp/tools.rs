//! The eight tools and their parameter types.
//!
//! Every tool is a function with the SDK's `#[tool]` attribute (design, Tool Contract),
//! and its input schema is written by hand: the function `schema` builds it from the same
//! entries as `server.py` of v0.2.1, so that `tools/list` carries exactly what the one of
//! v0.2.1 does, the property names, types, descriptions and required properties, with
//! bounds on `deepening_level` only (criterion 1.2). A schema derived from the parameter
//! type would not: it would make the optional properties nullable and add keywords of its
//! own. Two differences are the ones Requirement 8 approves: `use_rerank` is left out
//! (criterion 8.24), and `deepening_level` is described as criterion 7.19 says (8.9).
//!
//! A parameter type holds every argument as the JSON value it came as. So one of a wrong
//! type reaches the handler, where it fails as Table 2 of the requirements says and not
//! as an error of the SDK (criterion 4.7), and an optional argument that is absent is
//! told from one that is `null` (Table 3). The handlers come with task 4.2; until then
//! every tool answers an internal error of the SDK.

use rmcp::{
    ErrorData as McpError, handler::server::wrapper::Parameters, model::CallToolResult, tool,
    tool_router,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::RagflowMcp;

/// The description of `deepening_level`, the text of criterion 7.19 (approved change 8.9).
const DEEPENING_LEVEL: &str = "Level of query refinement (0-3). 0=none, 1=basic refinement: one refined search. 2=gap analysis: refined searches until the analysis finds nothing missing. 3=full optimization: gap analysis plus one result combined from every search. Default: 0";

/// The names of the eight tools in the order of v0.2.1, which is the order of `tools/list`.
pub(super) const TOOL_NAMES: [&str; 8] = [
    "ragflow_list_datasets",
    "ragflow_list_documents",
    "ragflow_get_chunks",
    "ragflow_list_sessions",
    "ragflow_reset_session",
    "ragflow_retrieval",
    "ragflow_retrieval_by_name",
    "ragflow_list_documents_by_name",
];

/// The argument of the tools that take one dataset: `dataset_id` as it came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct DatasetArguments {
    /// The ID of the dataset, of any JSON type until the handler validates it.
    pub dataset_id: Value,
}

/// The arguments of `ragflow_get_chunks`, as they came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct ChunksArguments {
    /// The ID of the dataset.
    pub dataset_id: Value,
    /// The ID of the document.
    pub document_id: Value,
}

/// The argument of `ragflow_list_documents_by_name`: `dataset_name` as it came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct DatasetNameArguments {
    /// The name of the dataset.
    pub dataset_name: Value,
}

/// The arguments of `ragflow_retrieval`, as they came in the call: an optional one is
/// `None` when it is absent and `Some` when it is present, whatever its type.
#[derive(Debug, Clone, Deserialize)]
pub struct RetrievalArguments {
    /// The IDs of the datasets to search.
    pub dataset_ids: Value,
    /// The query.
    pub query: Value,
    /// The name of the document to filter the results to.
    pub document_name: Option<Value>,
    /// The number of chunks for the vector cosine computation.
    pub top_k: Option<Value>,
    /// The minimum similarity score of a chunk.
    pub similarity_threshold: Option<Value>,
    /// The page of the result.
    pub page: Option<Value>,
    /// The number of chunks per page.
    pub page_size: Option<Value>,
    /// The level of query refinement.
    pub deepening_level: Option<Value>,
}

/// The arguments of `ragflow_retrieval_by_name`: those of `ragflow_retrieval` with
/// `dataset_names` in place of `dataset_ids`.
#[derive(Debug, Clone, Deserialize)]
pub struct RetrievalByNameArguments {
    /// The names of the datasets to search.
    pub dataset_names: Value,
    /// The query.
    pub query: Value,
    /// The name of the document to filter the results to.
    pub document_name: Option<Value>,
    /// The number of chunks for the vector cosine computation.
    pub top_k: Option<Value>,
    /// The minimum similarity score of a chunk.
    pub similarity_threshold: Option<Value>,
    /// The page of the result.
    pub page: Option<Value>,
    /// The number of chunks per page.
    pub page_size: Option<Value>,
    /// The level of query refinement.
    pub deepening_level: Option<Value>,
}

/// A JSON object with the entries given, in their order.
fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// A property with a type and a description, in that order.
fn property(kind: &str, description: &str) -> Value {
    Value::Object(object([
        ("type", json!(kind)),
        ("description", json!(description)),
    ]))
}

/// A property that is an array of strings, as v0.2.1 declares its lists.
fn strings(description: &str) -> Value {
    Value::Object(object([
        ("type", json!("array")),
        ("items", Value::Object(object([("type", json!("string"))]))),
        ("description", json!(description)),
    ]))
}

/// The property `deepening_level`: an integer from 0 to 3, the only property with bounds.
fn deepening_level() -> Value {
    Value::Object(object([
        ("type", json!("integer")),
        ("description", json!(DEEPENING_LEVEL)),
        ("minimum", json!(0)),
        ("maximum", json!(3)),
    ]))
}

/// The input schema of a tool: `type`, its `properties` in the order of v0.2.1, and
/// `required` when the tool has a required property, and no other keyword.
fn schema(properties: &[(&str, Value)], required: &[&str]) -> Map<String, Value> {
    let mut schema = object([
        ("type", json!("object")),
        (
            "properties",
            Value::Object(
                properties
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
            ),
        ),
    ]);
    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }
    schema
}

/// The schema of a tool without arguments.
fn no_arguments() -> Map<String, Value> {
    schema(&[], &[])
}

/// The schema of a tool whose one argument is `dataset_id`, described as v0.2.1 does.
fn dataset_schema(description: &str) -> Map<String, Value> {
    schema(
        &[("dataset_id", property("string", description))],
        &["dataset_id"],
    )
}

/// The schema of `ragflow_get_chunks`.
fn chunks_schema() -> Map<String, Value> {
    schema(
        &[
            ("dataset_id", property("string", "ID of the dataset")),
            (
                "document_id",
                property("string", "ID of the document to get chunks from"),
            ),
        ],
        &["dataset_id", "document_id"],
    )
}

/// The schema of `ragflow_list_documents_by_name`.
fn dataset_name_schema() -> Map<String, Value> {
    schema(
        &[(
            "dataset_name",
            property(
                "string",
                "Name of the dataset/knowledge base to list documents from",
            ),
        )],
        &["dataset_name"],
    )
}

/// The properties both retrieval tools share after their first one: `query`, then the
/// optional ones in the order of v0.2.1, without `use_rerank` (criterion 8.24).
fn retrieval_properties() -> Vec<(&'static str, Value)> {
    vec![
        ("query", property("string", "Search query or question")),
        (
            "document_name",
            property(
                "string",
                "Optional document name to filter results to specific document",
            ),
        ),
        (
            "top_k",
            property(
                "integer",
                "Number of chunks for vector cosine computation. Defaults to 1024.",
            ),
        ),
        (
            "similarity_threshold",
            property(
                "number",
                "Minimum similarity score for chunks (0.0 to 1.0). Defaults to 0.2.",
            ),
        ),
        (
            "page",
            property("integer", "Page number for pagination. Defaults to 1."),
        ),
        (
            "page_size",
            property("integer", "Number of chunks per page. Defaults to 10."),
        ),
        ("deepening_level", deepening_level()),
    ]
}

/// The schema of `ragflow_retrieval`.
fn retrieval_schema() -> Map<String, Value> {
    let mut properties = vec![(
        "dataset_ids",
        strings("List of IDs of the datasets/knowledge bases to search"),
    )];
    properties.extend(retrieval_properties());
    schema(&properties, &["dataset_ids", "query"])
}

/// The schema of `ragflow_retrieval_by_name`.
fn retrieval_by_name_schema() -> Map<String, Value> {
    let mut properties = vec![(
        "dataset_names",
        strings(
            "List of names of the datasets/knowledge bases to search (e.g., ['BASF', 'Legal'])",
        ),
    )];
    properties.extend(retrieval_properties());
    schema(&properties, &["dataset_names", "query"])
}

/// What every tool answers until task 4.2 gives the tools their handlers.
fn not_yet(tool: &str) -> Result<CallToolResult, McpError> {
    Err(McpError::internal_error(
        format!("{tool} has no handler until task 4.2"),
        None,
    ))
}

#[tool_router(vis = "pub(super)")]
impl RagflowMcp {
    /// The tool `ragflow_list_datasets`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_list_datasets",
        description = "List all available datasets/knowledge bases in RAGFlow",
        input_schema = no_arguments()
    )]
    fn list_datasets(&self) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_list_datasets")
    }

    /// The tool `ragflow_list_documents`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_list_documents",
        description = "List documents in a specific dataset",
        input_schema = dataset_schema("ID of the dataset to list documents from")
    )]
    fn list_documents(
        &self,
        Parameters(_arguments): Parameters<DatasetArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_list_documents")
    }

    /// The tool `ragflow_get_chunks`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_get_chunks",
        description = "Get chunks with references from a specific document",
        input_schema = chunks_schema()
    )]
    fn get_chunks(
        &self,
        Parameters(_arguments): Parameters<ChunksArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_get_chunks")
    }

    /// The tool `ragflow_list_sessions`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_list_sessions",
        description = "List active chat sessions for all datasets",
        input_schema = no_arguments()
    )]
    fn list_sessions(&self) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_list_sessions")
    }

    /// The tool `ragflow_reset_session`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_reset_session",
        description = "Reset/clear the chat session for a specific dataset",
        input_schema = dataset_schema("ID of the dataset to reset session for")
    )]
    fn reset_session(
        &self,
        Parameters(_arguments): Parameters<DatasetArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_reset_session")
    }

    /// The tool `ragflow_retrieval`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_retrieval",
        description = "Retrieve document chunks directly from RAGFlow datasets using the retrieval API. Returns raw chunks with similarity scores.",
        input_schema = retrieval_schema()
    )]
    fn retrieval(
        &self,
        Parameters(_arguments): Parameters<RetrievalArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_retrieval")
    }

    /// The tool `ragflow_retrieval_by_name`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_retrieval_by_name",
        description = "Retrieve document chunks by dataset names using the retrieval API. Returns raw chunks with similarity scores.",
        input_schema = retrieval_by_name_schema()
    )]
    fn retrieval_by_name(
        &self,
        Parameters(_arguments): Parameters<RetrievalByNameArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_retrieval_by_name")
    }

    /// The tool `ragflow_list_documents_by_name`; its handler comes with task 4.2.
    #[tool(
        name = "ragflow_list_documents_by_name",
        description = "List documents in a dataset by dataset name",
        input_schema = dataset_name_schema()
    )]
    fn list_documents_by_name(
        &self,
        Parameters(_arguments): Parameters<DatasetNameArguments>,
    ) -> Result<CallToolResult, McpError> {
        not_yet("ragflow_list_documents_by_name")
    }
}

#[cfg(test)]
mod tests {
    use super::{RagflowMcp, TOOL_NAMES};

    #[test]
    fn the_order_names_every_tool_of_the_router_once_and_no_other() {
        let router = RagflowMcp::tool_router();

        let mut routes: Vec<String> = router
            .list_all()
            .into_iter()
            .map(|tool| tool.name.into_owned())
            .collect();
        routes.sort();
        let mut named: Vec<String> = TOOL_NAMES.iter().map(|name| name.to_string()).collect();
        named.sort();
        assert_eq!(
            named, routes,
            "every tool of the router once, and no name without a tool"
        );
    }
}
