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
//! as an error of the SDK (criterion 4.7); an optional argument that is absent gets the
//! default of Table 3 and is not validated (criterion 4.4), and is told from one that is
//! `null`, which is validated like any other value; and a required argument that is
//! missing comes as `null`, which its validator refuses with the message of Table 5
//! (criterion 4.8).
//!
//! Every handler takes the client from the shared state first, before any argument is
//! validated, so that without a configuration every tool answers with the configuration
//! error (criterion 2.11). The handlers validate with the validators of
//! [`crate::validation`], because the client of the port validates nothing where the
//! client of v0.2.1 does, call the client, and answer one text item: the result as JSON
//! indented by two spaces (criterion 1.5), or the text of Table 2 for a failed call
//! (criterion 1.8).

use rmcp::{
    ErrorData as McpError,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    tool, tool_router,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use super::{RagflowMcp, SharedState};
use crate::deepening::retrieval_with_deepening;
use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::ragflow::retrieval::RetrievalRequest;
use crate::validation::{
    redact, validate_dataset_id, validate_dataset_ids, validate_dataset_name,
    validate_dataset_names, validate_deepening_level, validate_document_id, validate_document_name,
    validate_page, validate_page_size, validate_query, validate_similarity_threshold,
    validate_top_k,
};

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

/// The argument of the tools that take one dataset: `dataset_id` as it came in the call,
/// or `null` when the call left it out (criterion 4.8).
#[derive(Debug, Clone, Deserialize)]
pub struct DatasetArguments {
    /// The ID of the dataset, of any JSON type until the handler validates it.
    #[serde(default)]
    pub dataset_id: Value,
}

/// The arguments of `ragflow_get_chunks`, as they came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct ChunksArguments {
    /// The ID of the dataset.
    #[serde(default)]
    pub dataset_id: Value,
    /// The ID of the document.
    #[serde(default)]
    pub document_id: Value,
}

/// The argument of `ragflow_list_documents_by_name`: `dataset_name` as it came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct DatasetNameArguments {
    /// The name of the dataset.
    #[serde(default)]
    pub dataset_name: Value,
}

/// The arguments of a retrieval that both retrieval tools share, as they came in the
/// call: an optional one is `None` when it is absent and `Some` when it is present,
/// whatever its type, `null` included (see [`present`]).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RetrievalOptions {
    /// The query; `null` when the call left it out.
    #[serde(default)]
    pub query: Value,
    /// The name of the document to filter the results to.
    #[serde(default, deserialize_with = "present")]
    pub document_name: Option<Value>,
    /// The number of chunks for the vector cosine computation.
    #[serde(default, deserialize_with = "present")]
    pub top_k: Option<Value>,
    /// The minimum similarity score of a chunk.
    #[serde(default, deserialize_with = "present")]
    pub similarity_threshold: Option<Value>,
    /// The page of the result.
    #[serde(default, deserialize_with = "present")]
    pub page: Option<Value>,
    /// The number of chunks per page.
    #[serde(default, deserialize_with = "present")]
    pub page_size: Option<Value>,
    /// The level of query refinement.
    #[serde(default, deserialize_with = "present")]
    pub deepening_level: Option<Value>,
}

/// An optional argument as it came in the call. `Option<Value>` alone would make `null`
/// into `None`, as if the call left the argument out; here `null` stays a value that is
/// present, so its validator answers it as an argument of the wrong type (criterion 4.7),
/// where an absent one gets its default (criterion 4.4).
fn present<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// The arguments of `ragflow_retrieval`, as they came in the call.
#[derive(Debug, Clone, Deserialize)]
pub struct RetrievalArguments {
    /// The IDs of the datasets to search.
    #[serde(default)]
    pub dataset_ids: Value,
    /// Everything after the dataset IDs.
    #[serde(flatten)]
    pub options: RetrievalOptions,
}

/// The arguments of `ragflow_retrieval_by_name`: those of `ragflow_retrieval` with
/// `dataset_names` in place of `dataset_ids`.
#[derive(Debug, Clone, Deserialize)]
pub struct RetrievalByNameArguments {
    /// The names of the datasets to search.
    #[serde(default)]
    pub dataset_names: Value,
    /// Everything after the dataset names.
    #[serde(flatten)]
    pub options: RetrievalOptions,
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

/// What a handler answers before its error becomes text: the result, or the error of
/// the call.
type Answer = Result<CallToolResult, ToolError>;

/// One text item, as v0.2.1 answers a tool. A failed call is content too: its handlers
/// return the text of Table 2 and its SDK does not flag it, so a client that reads
/// `isError` sees the same from the port.
fn text(content: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(content)])
}

/// The answer of a handler as the SDK takes it: a failed call is one text item with the
/// text of Table 2 and never a protocol error (criterion 1.8).
///
/// The failure is logged at the level v0.2.1 gives it: an argument that failed validation
/// and a dataset that was not found at WARN, every other failure at ERROR, with the
/// detail redacted.
fn answered(tool: &str, answer: Answer) -> Result<CallToolResult, McpError> {
    answer.or_else(|error| {
        match &error {
            ToolError::Validation(message) => {
                tracing::warn!("Validation error in {tool}: {}", redact(message));
            }
            ToolError::DatasetNotFound { .. } => {
                tracing::warn!(
                    "Dataset not found in {tool}: {}",
                    redact(&error.to_string())
                );
            }
            ToolError::Api(message) | ToolError::Connection(message) => {
                tracing::error!("RAGFlow API error in {tool}: {}", redact(message));
            }
            ToolError::Configuration(message) => {
                tracing::error!("Configuration error in {tool}: {}", redact(message));
            }
            ToolError::Other(message) => {
                tracing::error!("Unexpected error in {tool}: {}", redact(message));
            }
        }
        Ok(text(error.tool_text()))
    })
}

/// One text item with the JSON indented by two spaces (criterion 1.5): every field in
/// the order it came (criterion 1.7), and a character outside ASCII as UTF-8
/// (criterion 8.5).
fn json_result(result: Value) -> Answer {
    match serde_json::to_string_pretty(&result) {
        Ok(json) => Ok(text(json)),
        // A `Value` always serializes; the arm is here because no handler unwraps.
        Err(error) => Err(ToolError::Other(error.to_string())),
    }
}

/// A retrieval as a call asks for it once its arguments passed the validators.
struct Asked {
    /// What the client sends.
    request: RetrievalRequest,
    /// The level of deepening; 0 is a standard retrieval.
    level: u8,
}

/// Validates the arguments of a retrieval in the order of criterion 4.3: the dataset IDs,
/// the query, the deepening level when the call gives one, the document name, the page,
/// the page size, the similarity threshold and `top_k`. An optional argument that is
/// absent gets its default of Table 3 and is not validated (criterion 4.4).
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5, for the first argument that
/// fails.
fn ask_retrieval(dataset_ids: &Value, options: &RetrievalOptions) -> Result<Asked, ToolError> {
    let mut request = RetrievalRequest::new(
        validate_dataset_ids(dataset_ids)?,
        validate_query(&options.query)?,
    );
    let level = asked_level(options.deepening_level.as_ref())?;
    request.document_name = document_name(options.document_name.as_ref())?;
    request.page = given(options.page.as_ref(), validate_page, request.page)?;
    request.page_size = given(
        options.page_size.as_ref(),
        validate_page_size,
        request.page_size,
    )?;
    request.similarity_threshold = given(
        options.similarity_threshold.as_ref(),
        validate_similarity_threshold,
        request.similarity_threshold,
    )?;
    request.top_k = given(options.top_k.as_ref(), validate_top_k, request.top_k)?;
    Ok(Asked { request, level })
}

/// An optional argument: `default` when the call leaves it out, which is not validated
/// (criterion 4.4), and what `validate` returns when it is there, whatever its type.
fn given<T>(
    value: Option<&Value>,
    validate: fn(&Value) -> Result<T, ToolError>,
    default: T,
) -> Result<T, ToolError> {
    match value {
        None => Ok(default),
        Some(value) => validate(value),
    }
}

/// The level of deepening of a call (criterion 4.6): 0 when the call leaves it out
/// (Table 3). A level that is given must be an integer, whatever type it came as
/// (criterion 4.7); one above 3 fails with the message of Table 5; and 0 or below is 0,
/// a standard retrieval, which is what v0.2.1 runs for every level that is not above 0.
fn asked_level(level: Option<&Value>) -> Result<u8, ToolError> {
    let Some(level) = level else {
        return Ok(0);
    };
    if level.as_i64().is_some_and(|level| level <= 0) {
        return Ok(0);
    }
    // The validator has passed here, so the level is 1 to 3 and fits.
    validate_deepening_level(level).map(|level| level as u8)
}

/// The document filter of a call (criterion 6.4): none when the call leaves the name
/// out or gives an empty text, which v0.2.1 does not validate either; a name that is
/// blank validates to empty text and filters nothing; and any other value is validated,
/// so one that is not text fails as an argument of the wrong type (criterion 4.7).
fn document_name(value: Option<&Value>) -> Result<Option<String>, ToolError> {
    match value {
        None => Ok(None),
        Some(value) if value.as_str().is_some_and(str::is_empty) => Ok(None),
        Some(value) => validate_document_name(value).map(|name| (!name.is_empty()).then_some(name)),
    }
}

/// Runs the retrieval of a call over `dataset_ids`: a standard retrieval at level 0 and
/// the loop of deepening above (criteria 7.1 to 7.3), and gives the answer.
async fn retrieve(
    state: &SharedState,
    client: &RagflowClient,
    dataset_ids: &Value,
    options: &RetrievalOptions,
) -> Result<Value, ToolError> {
    let asked = ask_retrieval(dataset_ids, options)?;
    retrieval_with_deepening(client, &state.provider, &asked.request, asked.level).await
}

/// `datasets_found` (criterion 6.8): each name of the call, as it came, next to the ID
/// it resolved to, in the order of the request and as far as both go, as `zip` pairs them
/// in v0.2.1.
fn datasets_found(names: &Value, dataset_ids: &[String]) -> Value {
    let names = names.as_array().map(Vec::as_slice).unwrap_or(&[]);
    Value::Array(
        names
            .iter()
            .zip(dataset_ids)
            .map(|(name, dataset_id)| json!({"name": name, "id": dataset_id}))
            .collect(),
    )
}

#[tool_router(vis = "pub(super)")]
impl RagflowMcp {
    /// The tool `ragflow_list_datasets` (Table 1).
    #[tool(
        name = "ragflow_list_datasets",
        description = "List all available datasets/knowledge bases in RAGFlow",
        input_schema = no_arguments()
    )]
    async fn list_datasets(&self) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_list_datasets",
            async {
                let client = self.state.client()?;
                client.list_datasets().await.and_then(json_result)
            }
            .await,
        )
    }

    /// The tool `ragflow_list_documents`. The ID is validated here: the client of the
    /// port validates nothing where the client of v0.2.1 does.
    #[tool(
        name = "ragflow_list_documents",
        description = "List documents in a specific dataset",
        input_schema = dataset_schema("ID of the dataset to list documents from")
    )]
    async fn list_documents(
        &self,
        Parameters(arguments): Parameters<DatasetArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_list_documents",
            async {
                // The client comes first, before any argument is validated, as in the
                // dispatcher of v0.2.1: without a configuration every tool answers with the
                // configuration error (criterion 2.11).
                let client = self.state.client()?;
                let dataset_id = validate_dataset_id(&arguments.dataset_id)?;
                json_result(client.list_documents(&dataset_id).await?)
            }
            .await,
        )
    }

    /// The tool `ragflow_get_chunks`: both IDs are validated, the dataset first, as the
    /// client of v0.2.1 validates them.
    #[tool(
        name = "ragflow_get_chunks",
        description = "Get chunks with references from a specific document",
        input_schema = chunks_schema()
    )]
    async fn get_chunks(
        &self,
        Parameters(arguments): Parameters<ChunksArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_get_chunks",
            async {
                let client = self.state.client()?;
                let dataset_id = validate_dataset_id(&arguments.dataset_id)?;
                let document_id = validate_document_id(&arguments.document_id)?;
                json_result(
                    client
                        .get_document_chunks(&dataset_id, &document_id)
                        .await?,
                )
            }
            .await,
        )
    }

    /// The tool `ragflow_list_sessions`: the sessions as JSON, `{}` when there is none.
    #[tool(
        name = "ragflow_list_sessions",
        description = "List active chat sessions for all datasets",
        input_schema = no_arguments()
    )]
    async fn list_sessions(&self) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_list_sessions",
            async {
                // The client is asked for even here, so that the tool answers the
                // configuration error without a configuration (criterion 2.11).
                self.state.client()?;
                json_result(self.state.sessions())
            }
            .await,
        )
    }

    /// The tool `ragflow_reset_session`: the ID is validated before the session is
    /// looked at (criterion 4.5), and the answer is plain text (Table 1).
    #[tool(
        name = "ragflow_reset_session",
        description = "Reset/clear the chat session for a specific dataset",
        input_schema = dataset_schema("ID of the dataset to reset session for")
    )]
    async fn reset_session(
        &self,
        Parameters(arguments): Parameters<DatasetArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_reset_session",
            async {
                self.state.client()?;
                let dataset_id = validate_dataset_id(&arguments.dataset_id)?;
                // The first ten characters, as v0.2.1 shows them; the ID is ASCII by its rule.
                let prefix: String = dataset_id.chars().take(10).collect();
                Ok(match self.state.end_session(&dataset_id) {
                    Some(old_session) => text(format!(
                        "Session reset for dataset {prefix}.... Old session: {old_session}"
                    )),
                    None => text(format!("No active session found for dataset {prefix}...")),
                })
            }
            .await,
        )
    }

    /// The tool `ragflow_retrieval`.
    #[tool(
        name = "ragflow_retrieval",
        description = "Retrieve document chunks directly from RAGFlow datasets using the retrieval API. Returns raw chunks with similarity scores.",
        input_schema = retrieval_schema()
    )]
    async fn retrieval(
        &self,
        Parameters(arguments): Parameters<RetrievalArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_retrieval",
            async {
                let client = self.state.client()?;
                retrieve(
                    &self.state,
                    &client,
                    &arguments.dataset_ids,
                    &arguments.options,
                )
                .await
                .and_then(json_result)
            }
            .await,
        )
    }

    /// The tool `ragflow_retrieval_by_name`: the names are resolved to IDs first, with
    /// one refresh of the cache and one lookup again (criterion 5.5), and the retrieval
    /// runs over the IDs as the other retrieval tool does.
    #[tool(
        name = "ragflow_retrieval_by_name",
        description = "Retrieve document chunks by dataset names using the retrieval API. Returns raw chunks with similarity scores.",
        input_schema = retrieval_by_name_schema()
    )]
    async fn retrieval_by_name(
        &self,
        Parameters(arguments): Parameters<RetrievalByNameArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered(
            "ragflow_retrieval_by_name",
            async {
                let client = self.state.client()?;
                // The whole list is validated before any name is resolved (criterion 5.4).
                let names = validate_dataset_names(&arguments.dataset_names)?;
                let dataset_ids = match client.find_datasets_by_names(&names).await {
                    Ok(dataset_ids) => dataset_ids,
                    // An error of the refresh or of the second lookup fails the call.
                    Err(ToolError::DatasetNotFound { .. }) => {
                        tracing::info!(
                            "One or more datasets in {names:?} not found, refreshing cache..."
                        );
                        client.list_datasets().await?;
                        client.find_datasets_by_names(&names).await?
                    }
                    Err(error) => return Err(error),
                };
                // The IDs are validated as the client of v0.2.1 validates them, and the
                // other arguments of the retrieval follow.
                let retrieval_result = retrieve(
                    &self.state,
                    &client,
                    &json!(dataset_ids),
                    &arguments.options,
                )
                .await?;
                json_result(json!({
                    "datasets_found": datasets_found(&arguments.dataset_names, &dataset_ids),
                    "retrieval_result": retrieval_result,
                }))
            }
            .await,
        )
    }

    /// The tool `ragflow_list_documents_by_name`: the name is validated and resolved with
    /// one refresh and a retry (criterion 5.5), the ID found is validated as the client of
    /// v0.2.1 validates it, and the documents come under `dataset_found`.
    #[tool(
        name = "ragflow_list_documents_by_name",
        description = "List documents in a dataset by dataset name",
        input_schema = dataset_name_schema()
    )]
    async fn list_documents_by_name(
        &self,
        Parameters(arguments): Parameters<DatasetNameArguments>,
    ) -> Result<CallToolResult, McpError> {
        answered("ragflow_list_documents_by_name", async {
            let client = self.state.client()?;
            let name = validate_dataset_name(&arguments.dataset_name)?;
            let dataset_id = client.resolve_dataset_name(&name).await?;
            let dataset_id = validate_dataset_id(&json!(dataset_id))?;
            let documents = client.list_documents(&dataset_id).await?;
            // The name as the call gave it (Table 1).
            json_result(json!({"dataset_found": {"name": arguments.dataset_name, "id": dataset_id}, "documents": documents}))
        }
        .await)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        RagflowMcp, RetrievalArguments, RetrievalByNameArguments, RetrievalOptions, TOOL_NAMES,
        ask_retrieval, asked_level, datasets_found, document_name,
    };
    use crate::error::ToolError;
    use crate::ragflow::retrieval::RetrievalRequest;

    /// The options of a retrieval from the arguments of a call, as the SDK hands them to
    /// the handler.
    fn options(arguments: Value) -> RetrievalOptions {
        serde_json::from_value(arguments).expect("the options deserialize from any JSON values")
    }

    /// The text of the failed call that the arguments of a retrieval lead to.
    fn failure_of(dataset_ids: &Value, options: &RetrievalOptions) -> String {
        match ask_retrieval(dataset_ids, options) {
            Ok(_) => panic!("the arguments should fail"),
            Err(error) => error.tool_text(),
        }
    }

    #[test]
    fn a_required_argument_that_the_call_left_out_comes_as_null() {
        let arguments: RetrievalArguments =
            serde_json::from_value(json!({})).expect("any JSON values deserialize");
        assert!(arguments.dataset_ids.is_null(), "criterion 4.8");
        assert!(arguments.options.query.is_null(), "criterion 4.8");
        assert_eq!(arguments.options.page, None, "an absent optional argument");

        let arguments: RetrievalArguments = serde_json::from_value(json!({
            "dataset_ids": ["ds1"], "query": "q", "page": 2, "use_rerank": true,
        }))
        .expect("any JSON values deserialize");
        assert_eq!(arguments.options.query, json!("q"));
        assert_eq!(arguments.options.page, Some(json!(2)));
        assert_eq!(arguments.options.deepening_level, None);

        let arguments: RetrievalArguments = serde_json::from_value(json!({
            "dataset_ids": ["ds1"], "query": "q", "page": null, "document_name": null,
        }))
        .expect("any JSON values deserialize");
        assert_eq!(
            arguments.options.page,
            Some(Value::Null),
            "a present null stays present"
        );
        assert_eq!(arguments.options.document_name, Some(Value::Null));
        assert_eq!(arguments.options.top_k, None);

        let arguments: RetrievalByNameArguments =
            serde_json::from_value(json!({})).expect("any JSON values deserialize");
        assert!(arguments.dataset_names.is_null(), "criterion 4.8");
    }

    #[test]
    fn the_deepening_level_is_zero_unless_an_integer_above_zero_is_given() {
        assert_eq!(asked_level(None), Ok(0), "Table 3");
        for level in [json!(0), json!(-1), json!(-100)] {
            assert_eq!(
                asked_level(Some(&level)),
                Ok(0),
                "{level}: a standard retrieval (criterion 4.6)"
            );
        }
        for level in [1_u8, 2, 3] {
            assert_eq!(asked_level(Some(&json!(level))), Ok(level));
        }

        let ToolError::Validation(message) =
            asked_level(Some(&json!(4))).expect_err("above 3 fails")
        else {
            panic!("a validation error");
        };
        assert_eq!(message, "Deepening level must be between 0 and 3");

        for level in [json!("2"), json!(1.5), json!(true), json!(null)] {
            let ToolError::Validation(message) =
                asked_level(Some(&level)).expect_err("not an integer fails")
            else {
                panic!("a validation error");
            };
            assert_eq!(message, "Deepening level must be an integer", "{level}");
        }
    }

    #[test]
    fn the_document_name_is_validated_unless_it_is_absent_or_empty() {
        assert_eq!(document_name(None), Ok(None));
        assert_eq!(document_name(Some(&json!(""))), Ok(None));
        assert_eq!(
            document_name(Some(&json!("  "))),
            Ok(None),
            "a blank name validates to empty text, which filters nothing"
        );
        assert_eq!(
            document_name(Some(&json!(" Report "))),
            Ok(Some("Report".to_owned()))
        );

        for name in [json!(null), json!(5), json!(["a"])] {
            let error = document_name(Some(&name)).expect_err("not text fails");
            assert_eq!(
                error,
                ToolError::Validation("Document name must be a non-empty string".to_owned()),
                "{name}"
            );
        }
    }

    #[test]
    fn the_arguments_of_a_retrieval_are_validated_in_the_order_of_v0_2_1() {
        // Every argument is invalid; one at a time is made valid, and each call names
        // the first invalid one (criterion 4.3).
        let mut dataset_ids = json!([5]);
        let mut arguments = json!({
            "query": "", "deepening_level": 4, "document_name": 5, "page": 0,
            "page_size": 0, "similarity_threshold": 2.0, "top_k": 0,
        });
        assert_eq!(
            failure_of(&dataset_ids, &options(arguments.clone())),
            "Validation Error: Dataset ID must be a non-empty string"
        );
        dataset_ids = json!(["ds1"]);
        assert_eq!(
            failure_of(&dataset_ids, &options(arguments.clone())),
            "Validation Error: Query must be a non-empty string"
        );
        let steps = [
            (
                "query",
                json!("a query"),
                "Deepening level must be between 0 and 3",
            ),
            (
                "deepening_level",
                json!(1),
                "Document name must be a non-empty string",
            ),
            (
                "document_name",
                json!("report"),
                "Page must be a positive integer starting from 1",
            ),
            ("page", json!(1), "Page size must be a positive integer"),
            (
                "page_size",
                json!(10),
                "Similarity threshold must be between 0.0 and 1.0",
            ),
            (
                "similarity_threshold",
                json!(0.5),
                "top_k must be a positive integer",
            ),
        ];
        for (name, value, next) in steps {
            arguments[name] = value;
            let text = failure_of(&dataset_ids, &options(arguments.clone()));
            assert_eq!(
                text,
                format!("Validation Error: {next}"),
                "after {name} was fixed"
            );
        }
        arguments["top_k"] = json!(10);
        let _ = ask_retrieval(&dataset_ids, &options(arguments)).expect("every argument is valid");
    }

    #[test]
    fn an_absent_optional_argument_gets_its_default_and_is_not_validated() {
        let asked =
            ask_retrieval(&json!(["ds1"]), &options(json!({"query": "a query"}))).expect("valid");
        assert_eq!(
            asked.request,
            RetrievalRequest::new(vec!["ds1".to_owned()], "a query".to_owned()),
            "the defaults of Table 3"
        );
        assert_eq!(asked.level, 0);

        let asked = ask_retrieval(
            &json!(["ds1"]),
            &options(json!({
                "query": "a query", "similarity_threshold": 0, "top_k": 5, "page": 2,
                "page_size": 20, "document_name": " report ", "deepening_level": 2,
            })),
        )
        .expect("valid");
        assert_eq!(asked.request.similarity_threshold, 0.0, "criterion 8.2");
        assert_eq!(asked.request.top_k, 5);
        assert_eq!(asked.request.page, 2);
        assert_eq!(asked.request.page_size, 20);
        assert_eq!(asked.request.document_name.as_deref(), Some("report"));
        assert_eq!(asked.level, 2);

        // A present `null` is an argument of the wrong type, like any other value.
        for (name, message) in [
            ("page", "Page must be a positive integer starting from 1"),
            ("page_size", "Page size must be a positive integer"),
            (
                "similarity_threshold",
                "Similarity threshold must be a number",
            ),
            ("top_k", "top_k must be a positive integer"),
            ("deepening_level", "Deepening level must be an integer"),
        ] {
            let mut arguments = json!({"query": "a query"});
            arguments[name] = Value::Null;
            assert_eq!(
                failure_of(&json!(["ds1"]), &options(arguments)),
                format!("Validation Error: {message}"),
                "{name}"
            );
        }
    }

    #[test]
    fn datasets_found_pairs_each_name_as_it_came_with_its_id_in_order() {
        let found = datasets_found(
            &json!([" Legal ", "Finance 2024", "Legal"]),
            &["ds2".to_owned(), "ds1".to_owned()],
        );
        assert_eq!(
            found,
            json!([
                {"name": " Legal ", "id": "ds2"},
                {"name": "Finance 2024", "id": "ds1"},
            ]),
            "as far as both go, and the names untrimmed"
        );
    }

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
