//! The tools of the server as an MCP client sees them through a session: `initialize`
//! (criterion 1.3), `tools/list` against the recording of v0.2.1 (criterion 1.2, with
//! the approved changes 8.9 and 8.24), and `tools/call` against the fakes (task 4.2): the
//! calls of v0.2.1 that `record_tool_text.py` recorded are replayed, with the answers
//! they gave and the requests they made, and the rules of the handlers that a replay
//! does not reach.

#[path = "fake_provider.rs"]
mod fake_provider;
#[path = "fake_ragflow.rs"]
mod fake_ragflow;
#[path = "session.rs"]
mod session;

use std::path::PathBuf;
use std::sync::Arc;

use fake_provider::FakeProvider;
use fake_ragflow::common::Reply;
use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::config::SettingsSource;
use ragflow_claude_mcp::deepening::llm::ProviderSlot;
use ragflow_claude_mcp::mcp::SharedState;
use ragflow_claude_mcp::ragflow::RagflowClient;
use rmcp::model::{CallToolRequestParams, PaginatedRequestParams};
use serde_json::{Map, Value, json};

/// The key of RAGFlow the client of a state sends; the fake does not ask for it.
const KEY: &str = "test-key-0123456789";
/// The key of the provider in a state whose deepening runs.
const OPENAI_KEY: &str = "sk-test-0123456789";
/// The answer sets of RAGFlow that the recordings ran against.
const RESPONSE_SETS: [(&str, &str); 4] = [
    (
        "documented_v1x.json",
        include_str!("fixtures/ragflow/documented_v1x.json"),
    ),
    (
        "documented_v1x_errors.json",
        include_str!("fixtures/ragflow/documented_v1x_errors.json"),
    ),
    (
        "captured_2026-12-15.json",
        include_str!("fixtures/ragflow/captured_2026-12-15.json"),
    ),
    (
        "retrieval_rerank_failed.json",
        include_str!("fixtures/ragflow/retrieval_rerank_failed.json"),
    ),
];
/// The calls of v0.2.1: to the eight tools, and those that end in a validation error or
/// in a dataset not found, as `record_tool_text.py` recorded them.
const RECORDED_CALLS: [(&str, &str); 10] = [
    (
        "ragflow_list_datasets",
        include_str!("fixtures/v0.2.1/ragflow_list_datasets.json"),
    ),
    (
        "ragflow_list_documents",
        include_str!("fixtures/v0.2.1/ragflow_list_documents.json"),
    ),
    (
        "ragflow_get_chunks",
        include_str!("fixtures/v0.2.1/ragflow_get_chunks.json"),
    ),
    (
        "ragflow_list_sessions",
        include_str!("fixtures/v0.2.1/ragflow_list_sessions.json"),
    ),
    (
        "ragflow_reset_session",
        include_str!("fixtures/v0.2.1/ragflow_reset_session.json"),
    ),
    (
        "ragflow_retrieval",
        include_str!("fixtures/v0.2.1/ragflow_retrieval.json"),
    ),
    (
        "ragflow_retrieval_by_name",
        include_str!("fixtures/v0.2.1/ragflow_retrieval_by_name.json"),
    ),
    (
        "ragflow_list_documents_by_name",
        include_str!("fixtures/v0.2.1/ragflow_list_documents_by_name.json"),
    ),
    (
        "error_validation",
        include_str!("fixtures/v0.2.1/error_validation.json"),
    ),
    (
        "error_not_found",
        include_str!("fixtures/v0.2.1/error_not_found.json"),
    ),
];
/// The analysis of a pass that asks for no refinement.
const ENOUGH: &str = r#"{"missing_aspects": [], "ambiguous_terms": [], "result_quality": "excellent", "refinement_needed": false}"#;

/// The `tools/list` of v0.2.1 as `record_tool_text.py` recorded it: the answer as it was,
/// and apart from it the changes that Requirement 8 approves.
const RECORDED: &str = include_str!("fixtures/v0.2.1/tools_list.json");

/// The keys of an object, in their order.
fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

/// The names of the tools of a list, in their order.
fn names(tools: &[Value]) -> Vec<&str> {
    tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool has a name"))
        .collect()
}

#[tokio::test]
async fn initialize_reports_the_name_the_version_and_the_two_capabilities() {
    let session = session::open(Arc::new(session::state("http://127.0.0.1:9"))).await;

    let info = session.client().peer_info().expect("initialize answered");
    let answer = serde_json::to_value(info.as_ref()).expect("the answer serializes");

    assert_eq!(
        answer["serverInfo"],
        json!({"name": "ragflow-mcp", "version": env!("CARGO_PKG_VERSION")}),
        "the server name and the crate version as the server version"
    );
    assert_eq!(
        answer["capabilities"],
        json!({"tools": {"listChanged": true}, "logging": {}}),
        "the tools capability with change notifications enabled and the logging capability,\
         and no other"
    );
}

#[tokio::test]
async fn tools_list_is_the_one_of_v0_2_1_except_for_what_requirement_8_approves() {
    let session = session::open(Arc::new(session::state("http://127.0.0.1:9"))).await;
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording is JSON");
    let approved = &recorded["approved_changes"][0];
    assert_eq!(
        approved["criterion"], "8.9",
        "the recording names the one approved change to the list"
    );
    let recorded = recorded["tools"].as_array().expect("a list of tools");

    let tools: Vec<Value> = session
        .client()
        .list_all_tools()
        .await
        .expect("tools/list answered")
        .iter()
        .map(|tool| serde_json::to_value(tool).expect("a tool serializes"))
        .collect();

    assert_eq!(tools.len(), 8, "exactly eight tools");
    assert_eq!(
        names(&tools),
        names(recorded),
        "the names of v0.2.1, in its order"
    );

    for (tool, recorded) in tools.iter().zip(recorded) {
        let name = tool["name"].as_str().expect("a tool has a name");
        assert_eq!(tool["name"], recorded["name"], "{name}");
        assert_eq!(
            tool["description"], recorded["description"],
            "{name}: the description"
        );

        // The schema of v0.2.1 as the port gives it: without `use_rerank` (8.24), and with
        // the description of `deepening_level` that criterion 7.19 gives (8.9).
        let mut expected = recorded["inputSchema"].clone();
        let properties = expected["properties"].as_object_mut().expect("an object");
        properties.shift_remove("use_rerank");
        if let Some(level) = properties.get_mut("deepening_level") {
            level["description"] = approved["text"].clone();
        }
        let schema = &tool["inputSchema"];
        assert_eq!(schema, &expected, "{name}: the input schema");
        assert_eq!(
            keys(schema),
            keys(&expected),
            "{name}: the keywords of the schema, in the order of v0.2.1"
        );
        assert_eq!(
            keys(&schema["properties"]),
            keys(&expected["properties"]),
            "{name}: the properties, in the order of v0.2.1"
        );
        let listed = schema["properties"].as_object().expect("an object");
        let recorded = expected["properties"].as_object().expect("an object");
        for (property, listed) in listed.iter() {
            assert_eq!(
                keys(listed),
                keys(&recorded[property]),
                "{name}.{property}: the type, the description, and bounds on deepening_level only"
            );
        }
    }
}

#[tokio::test]
async fn a_cursor_in_tools_list_changes_nothing_as_in_v0_2_1() {
    let session = session::open(Arc::new(session::state("http://127.0.0.1:9"))).await;
    let mut request = PaginatedRequestParams::default();
    request.cursor = Some("a cursor that a client kept".to_owned());

    let page = session
        .client()
        .list_tools(Some(request))
        .await
        .expect("tools/list answered");

    assert_eq!(page.next_cursor, None, "one page, with no next one");
    assert_eq!(
        page.tools
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<Vec<_>>(),
        [
            "ragflow_list_datasets",
            "ragflow_list_documents",
            "ragflow_get_chunks",
            "ragflow_list_sessions",
            "ragflow_reset_session",
            "ragflow_retrieval",
            "ragflow_retrieval_by_name",
            "ragflow_list_documents_by_name",
        ],
        "the list as without a cursor"
    );
}

/// Settings in memory for the provider of a deepening.
struct MemorySource {
    variables: Vec<(&'static str, &'static str)>,
}

impl SettingsSource for MemorySource {
    fn env(&self, key: &str) -> Option<String> {
        self.variables
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| (*value).to_owned())
    }

    fn file_path(&self) -> PathBuf {
        PathBuf::from("tests/fixtures/no-such-directory/config.json")
    }
}

/// The arguments of a call as the client sends them.
fn arguments(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .cloned()
        .expect("the arguments are an object")
}

/// Calls the tool with the arguments, or without any, and gives its one text item.
///
/// A failed call is content too, which the SDK does not flag: v0.2.1 answers so, and
/// the port answers the same (Table 2).
async fn call(
    session: &session::Session,
    tool: &str,
    arguments: Option<Map<String, Value>>,
) -> String {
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
async fn call_json(session: &session::Session, tool: &str, arguments: Value) -> String {
    call(session, tool, Some(self::arguments(arguments))).await
}

/// The response set a recorded case names in `ragflow.responses`.
fn response_set(case: &Value) -> &'static str {
    let named = case["ragflow"]["responses"]
        .as_str()
        .expect("a case names its response set");
    let (_, set) = RESPONSE_SETS
        .iter()
        .find(|(name, _)| *name == named)
        .unwrap_or_else(|| panic!("{named}: no response set of this name is replayed"));
    set
}

/// A fake that answers a recorded case as the stand-in of the recorder did: every route
/// of its response set with its bodies in turn, except that the overrides of the case
/// replace a route as a whole.
fn fake_for(case: &Value) -> FakeRagflow {
    let responses: Value =
        serde_json::from_str(response_set(case)).expect("the response set is JSON");
    let overrides = case["ragflow"]["overrides"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let replaced: Vec<(&str, &str)> = overrides
        .iter()
        .map(|r#override| {
            (
                r#override["method"].as_str().unwrap_or_default(),
                r#override["path"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let fake = FakeRagflow::serving(Instance::default());
    // Every route with its bodies in turn: those of the response set, and then the
    // overrides of the case, which replace a route as a whole.
    let mut routes: Vec<(String, String, Vec<Value>)> = Vec::new();
    let routes_of_set = responses["routes"]
        .as_array()
        .expect("the routes")
        .iter()
        .map(|route| (route, false));
    let routes_of_case = overrides.iter().map(|route| (route, true));
    for (route, is_override) in routes_of_set.chain(routes_of_case) {
        let method = route["method"].as_str().expect("a method");
        let path = route["path"].as_str().expect("a path");
        if !is_override && replaced.contains(&(method, path)) {
            continue;
        }
        match routes.iter_mut().find(|(m, p, _)| m == method && p == path) {
            Some((_, _, bodies)) => bodies.push(route["body"].clone()),
            None => routes.push((
                method.to_owned(),
                path.to_owned(),
                vec![route["body"].clone()],
            )),
        }
    }
    for (method, path, bodies) in &routes {
        fake.script(method, path, bodies);
    }
    fake
}

/// The state of a server on the fake, with the chat sessions the case sets up.
fn state_for(ragflow: &FakeRagflow, case: &Value) -> Arc<SharedState> {
    let mut state = session::state(&ragflow.base_url());
    if let Some(sessions) = case["setup"]["active_sessions"].as_object() {
        for (dataset_id, chat_id) in sessions {
            state = state.with_session(dataset_id.clone(), chat_id.as_str().expect("a chat ID"));
        }
    }
    Arc::new(state)
}

/// What the port sends for a recorded case: the requests of v0.2.1, or none, or those
/// of v0.2.1 with what an approved change makes different.
#[derive(Clone, Copy)]
enum Sent {
    /// The requests of v0.2.1 as they were.
    Same,
    /// Nothing, where v0.2.1 sent the requests of the case.
    Nothing,
    /// The requests of v0.2.1 with neither `rerank_id` nor `rerank_candidates_count`
    /// (criterion 8.24).
    WithoutRerank,
    /// The requests of v0.2.1 with a `similarity_threshold` of 0 (criterion 8.2).
    ThresholdZero,
}

/// Checks that the fake took the requests the case says v0.2.1 sent, as [`Sent`] gives
/// them for the port.
fn check_requests(ragflow: &FakeRagflow, case: &Value, sent: Sent) {
    let name = case["name"].as_str().expect("a case has a name");
    let expected = case["requests"].as_array().cloned().unwrap_or_default();
    let taken = ragflow.requests();
    if matches!(sent, Sent::Nothing) {
        assert!(taken.is_empty(), "{name}: the port sends nothing");
        return;
    }
    assert_eq!(
        taken.len(),
        expected.len(),
        "{name}: as many requests as v0.2.1 sent"
    );
    for (taken, expected) in taken.iter().zip(&expected) {
        assert_eq!(
            taken.method,
            expected["method"].as_str().unwrap_or_default(),
            "{name}"
        );
        assert_eq!(
            taken.path,
            expected["path"].as_str().unwrap_or_default(),
            "{name}"
        );
        assert_eq!(
            taken.query.as_deref().unwrap_or(""),
            expected["query"].as_str().unwrap_or(""),
            "{name}: the query string"
        );
        if let Some(body) = expected.get("body") {
            let mut body = body.clone();
            match sent {
                Sent::ThresholdZero => body["similarity_threshold"] = json!(0.0),
                Sent::WithoutRerank => {
                    if let Some(object) = body.as_object_mut() {
                        object.shift_remove("rerank_id");
                        object.shift_remove("rerank_candidates_count");
                    }
                }
                Sent::Same | Sent::Nothing => {}
            }
            let taken_body = taken.body_json().expect("the body is JSON");
            assert_eq!(taken_body, body, "{name}: the body");
            assert_eq!(
                keys(&taken_body),
                keys(&body),
                "{name}: the keys in the order of v0.2.1"
            );
        }
    }
}

/// The text of a case with characters outside ASCII as the port writes it: the JSON of
/// v0.2.1 with its escapes undone, pretty-printed (criterion 8.5).
fn utf8_text(recorded: &str) -> String {
    let value: Value = serde_json::from_str(recorded).expect("the tool text is JSON");
    serde_json::to_string_pretty(&value).expect("a value serializes")
}

#[tokio::test]
async fn every_tool_answers_what_v0_2_1_answered_except_what_requirement_8_approves() {
    let mut replayed = Vec::new();
    let mut differences = Vec::new();
    for (file, calls) in RECORDED_CALLS {
        let cases: Vec<Value> =
            serde_json::from_str(calls).unwrap_or_else(|_| panic!("{file}: the recording is JSON"));
        for case in &cases {
            let name = case["name"].as_str().expect("a case has a name");
            let tool = case["tool"].as_str().expect("a case names its tool");
            let recorded_text = case["text"].as_str().expect("the tool text");
            // What the port answers and sends for a case whose answer differs, with the
            // criterion that approves the difference. A difference the test does not
            // know fails here, so one cannot slip by.
            let (expected, sent) = match (file, name) {
                // The SDK answers a call to a tool the server does not expose (8.8).
                ("error_validation", "unknown-tool") => continue,
                (_, "threshold-zero-sends-the-default") => (recorded_text.to_owned(), Sent::ThresholdZero),
                (_, "query-left-empty-by-the-cleaning") => (
                    "Validation Error: Query contains no searchable characters".to_owned(),
                    Sent::Nothing,
                ),
                (_, "non-ascii-text") => (utf8_text(recorded_text), Sent::Same),
                ("ragflow_get_chunks", "error-body-returned-as-a-result") => (
                    "API Error: RAGFlow returned code 102: you don't own the document doc_summary_docx"
                        .to_owned(),
                    Sent::Same,
                ),
                (_, "error-body-returned-as-a-result") => (
                    "API Error: RAGFlow returned code 102: `dataset_ids` is required.".to_owned(),
                    Sent::Same,
                ),
                (
                    _,
                    "rerank-with-a-model" | "rerank-with-page-two" | "rerank-with-a-large-page",
                ) => (recorded_text.to_owned(), Sent::WithoutRerank),
                (_, "rerank-with-a-model-and-a-failed-call") => (
                    "API Error: RAGFlow returned code 100: UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")"
                        .to_owned(),
                    Sent::WithoutRerank,
                ),
                _ if case.get("difference").is_some() => {
                    panic!("{name}: a difference the test does not know: {}", case["difference"])
                }
                _ => (recorded_text.to_owned(), Sent::Same),
            };
            if case.get("difference").is_some() {
                differences.push(name.to_owned());
            }

            let ragflow = fake_for(case);
            let session = session::open(state_for(&ragflow, case)).await;

            let text = call_json(&session, tool, case["arguments"].clone()).await;

            assert_eq!(text, expected, "{name}: the answer");
            if name == "non-ascii-text" {
                assert!(
                    text.contains("Müller café"),
                    "criterion 8.5: UTF-8, and not the escapes of v0.2.1"
                );
            }
            check_requests(&ragflow, case, sent);
            replayed.push(name.to_owned());
        }
    }

    assert_eq!(
        replayed.len(),
        87,
        "every recorded call is replayed but the one to a tool the server does not expose"
    );
    assert_eq!(
        differences,
        [
            "error-body-returned-as-a-result",
            "threshold-zero-sends-the-default",
            "query-left-empty-by-the-cleaning",
            "rerank-with-a-model",
            "rerank-with-a-model-and-a-failed-call",
            "rerank-with-page-two",
            "rerank-with-a-large-page",
            "non-ascii-text",
            "error-body-returned-as-a-result",
            "rerank-with-a-model-and-a-failed-call",
        ],
        "the cases with an approved difference, each known to the test, in the order of the files"
    );
}

#[tokio::test]
async fn a_missing_or_mistyped_argument_is_a_failed_call_before_any_request() {
    let ragflow = FakeRagflow::start();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;

    // A required argument that is missing is validated as `null` (criterion 4.8).
    assert_eq!(
        call(&session, "ragflow_list_documents", None).await,
        "Validation Error: Dataset ID must be a non-empty string"
    );
    assert_eq!(
        call_json(&session, "ragflow_get_chunks", json!({"dataset_id": "ds1"})).await,
        "Validation Error: Document ID must be a non-empty string"
    );
    assert_eq!(
        call(&session, "ragflow_reset_session", None).await,
        "Validation Error: Dataset ID must be a non-empty string"
    );
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"]})
        )
        .await,
        "Validation Error: Query must be a non-empty string"
    );
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"query": "a query"})
        )
        .await,
        "Validation Error: Dataset names must be a list"
    );
    assert_eq!(
        call_json(&session, "ragflow_list_documents_by_name", json!({})).await,
        "Validation Error: Dataset name must be a non-empty string"
    );

    // An argument of the wrong JSON type fails with the message of its rule (criterion 4.7).
    let cases = [
        (
            "ragflow_list_documents",
            json!({"dataset_id": 5}),
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "ragflow_get_chunks",
            json!({"dataset_id": "ds1", "document_id": ["doc1"]}),
            "Validation Error: Document ID must be a non-empty string",
        ),
        (
            "ragflow_reset_session",
            json!({"dataset_id": "ds1\n"}),
            "Validation Error: Dataset ID contains invalid characters",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": "ds1", "query": "a query"}),
            "Validation Error: Dataset IDs must be a list",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": [5], "query": "a query"}),
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": 7}),
            "Validation Error: Query must be a non-empty string",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "document_name": null}),
            "Validation Error: Document name must be a non-empty string",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "page": "2"}),
            "Validation Error: Page must be a positive integer starting from 1",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "page_size": null}),
            "Validation Error: Page size must be a positive integer",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "similarity_threshold": true}),
            "Validation Error: Similarity threshold must be a number",
        ),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "top_k": 1.5}),
            "Validation Error: top_k must be a positive integer",
        ),
        (
            "ragflow_retrieval_by_name",
            json!({"dataset_names": "Demo KB", "query": "a query"}),
            "Validation Error: Dataset names must be a list",
        ),
        (
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Demo KB", 5], "query": "a query"}),
            "Validation Error: Dataset name must be a non-empty string",
        ),
        (
            "ragflow_list_documents_by_name",
            json!({"dataset_name": "x".repeat(201)}),
            "Validation Error: Dataset name too long (max 200 characters)",
        ),
    ];
    for (tool, arguments, expected) in cases {
        assert_eq!(
            call_json(&session, tool, arguments).await,
            expected,
            "{tool}: {expected}"
        );
    }

    assert!(
        ragflow.requests().is_empty(),
        "nothing reaches RAGFlow while an argument fails"
    );
}

#[tokio::test]
async fn by_name_tools_validate_the_names_first_and_the_query_after_the_resolution() {
    // The names are validated before any is resolved (criterion 5.4), and the query of a
    // retrieval by name after the names are resolved, as v0.2.1 does: one listing
    // reaches RAGFlow before the query fails.
    let ragflow = FakeRagflow::start();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;

    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Demo KB", 5], "query": "a query"})
        )
        .await,
        "Validation Error: Dataset name must be a non-empty string"
    );
    assert!(ragflow.requests().is_empty(), "no name was resolved");

    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Demo KB"], "query": "<>"})
        )
        .await,
        "Validation Error: Query contains no searchable characters"
    );
    assert_eq!(
        ragflow.requests().len(),
        1,
        "the listing that resolved the name"
    );

    // A dataset ID that RAGFlow reports and that fails its rule is refused as the client
    // of v0.2.1 refuses it, before anything else is asked for.
    let ragflow = FakeRagflow::serving(Instance {
        datasets: vec![json!({"id": "not an id", "name": "Odd"})],
        ..Instance::default()
    });
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;
    assert_eq!(
        call_json(
            &session,
            "ragflow_list_documents_by_name",
            json!({"dataset_name": "Odd"})
        )
        .await,
        "Validation Error: Dataset ID contains invalid characters"
    );
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Odd"], "query": "a query"})
        )
        .await,
        "Validation Error: Dataset ID contains invalid characters"
    );
    assert_eq!(ragflow.requests().len(), 1, "the listing alone");
    assert!(
        ragflow.requests_to("POST", "/api/v1/retrieval").is_empty(),
        "no retrieval is sent with an ID that fails its rule"
    );
}

#[tokio::test]
async fn a_by_name_tool_fails_with_the_error_of_a_failed_refresh() {
    // After a miss the by-name tools refresh the cache once; when that listing fails,
    // the call fails with its error (criterion 5.5).
    let failing_refresh = || {
        let ragflow = FakeRagflow::serving(Instance::default());
        let page = json!({"code": 0, "data": [{"id": "ds1", "name": "Demo KB"}], "total": 1});
        ragflow.script_replies(
            "GET",
            "/api/v1/datasets",
            &[Reply::json(200, &page), Reply::text(500, "")],
        );
        ragflow
    };

    let ragflow = failing_refresh();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Missing"], "query": "a query"})
        )
        .await,
        "API Error: RAGFlow API error: Internal Server Error"
    );
    assert_eq!(
        ragflow.requests().len(),
        2,
        "the listing of the lookup, then the refresh that failed"
    );

    let ragflow = failing_refresh();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;
    assert_eq!(
        call_json(
            &session,
            "ragflow_list_documents_by_name",
            json!({"dataset_name": "Missing"})
        )
        .await,
        "API Error: RAGFlow API error: Internal Server Error"
    );
    assert_eq!(ragflow.requests().len(), 2);
}

#[tokio::test]
async fn deepening_levels_follow_criterion_4_6_through_the_session() {
    let ragflow = FakeRagflow::start();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;
    let ask = |deepening_level| json!({"dataset_ids": ["ds1"], "query": "Passage one", "deepening_level": deepening_level});

    assert_eq!(
        call_json(&session, "ragflow_retrieval", ask(json!(4))).await,
        "Validation Error: Deepening level must be between 0 and 3"
    );
    for level in [json!("2"), json!(1.5), json!(true), json!(null)] {
        assert_eq!(
            call_json(&session, "ragflow_retrieval", ask(level.clone())).await,
            "Validation Error: Deepening level must be an integer",
            "{level}"
        );
    }
    assert!(ragflow.requests().is_empty(), "nothing reaches RAGFlow");

    // 0 and below run a standard retrieval, with no report of a deepening.
    for level in [json!(0), json!(-1)] {
        let text = call_json(&session, "ragflow_retrieval", ask(level.clone())).await;
        let result: Value = serde_json::from_str(&text).expect("the result is JSON");
        assert!(
            result.get("metadata").is_none(),
            "{level}: a standard retrieval"
        );
    }
    assert_eq!(ragflow.requests().len(), 2);
}

#[tokio::test]
async fn a_retrieval_at_level_one_runs_the_deepening_and_reports_it() {
    let ragflow = FakeRagflow::start();
    let provider = FakeProvider::start();
    provider.set_answer(ENOUGH);
    let settings = Arc::new(MemorySource {
        variables: vec![
            ("RAGFLOW_BASE_URL", "http://ragflow.internal:9380"),
            ("RAGFLOW_API_KEY", KEY),
            ("OPENAI_API_KEY", OPENAI_KEY),
        ],
    });
    let state = SharedState::new(
        RagflowClient::new(&ragflow.base_url(), KEY, None).expect("the client is built"),
        ProviderSlot::with_api_base(settings, &provider.base_url()),
    );
    let session = session::open(Arc::new(state)).await;

    let text = call_json(
        &session,
        "ragflow_retrieval",
        json!({"dataset_ids": ["ds1"], "query": "Passage one", "deepening_level": 1}),
    )
    .await;

    let result: Value = serde_json::from_str(&text).expect("the result is JSON");
    let report = &result["metadata"]["deepening"];
    assert_eq!(report["deepening_level"], 1, "{text}");
    assert_eq!(report["searches_run"], 1);
    assert_eq!(
        report["refinement_log"].as_array().map(Vec::len),
        Some(1),
        "the analysis that asked for no refinement"
    );
    assert_eq!(
        ragflow.requests().len(),
        1,
        "one retrieval, and no search again"
    );
    assert_eq!(provider.requests().len(), 1, "one call to the provider");

    // Level 0 makes no call to the provider and adds no report (criterion 7.1).
    let text = call_json(
        &session,
        "ragflow_retrieval",
        json!({"dataset_ids": ["ds1"], "query": "Passage one", "deepening_level": 0}),
    )
    .await;
    let result: Value = serde_json::from_str(&text).expect("the result is JSON");
    assert!(result.get("metadata").is_none(), "a standard retrieval");
    assert_eq!(provider.requests().len(), 1, "still the one call");
}

#[tokio::test]
async fn the_session_tools_list_and_end_the_sessions_of_the_state() {
    let ragflow = FakeRagflow::start();
    let state = session::state(&ragflow.base_url())
        .with_session("ds1", "chat-1")
        .with_session("abc", "chat-2");
    let session = session::open(Arc::new(state)).await;

    assert_eq!(
        call(&session, "ragflow_list_sessions", None).await,
        "{\n  \"abc\": {\n    \"chat_id\": \"chat-2\",\n    \"dataset_id\": \"abc\"\n  },\n  \
         \"ds1\": {\n    \"chat_id\": \"chat-1\",\n    \"dataset_id\": \"ds1\"\n  }\n}",
        "each dataset with its chat ID and its own ID, in the order of the IDs"
    );

    // The ID is validated before the session is looked at (criterion 4.5).
    assert_eq!(
        call_json(
            &session,
            "ragflow_reset_session",
            json!({"dataset_id": "bad id"})
        )
        .await,
        "Validation Error: Dataset ID contains invalid characters"
    );
    assert_eq!(
        call_json(
            &session,
            "ragflow_reset_session",
            json!({"dataset_id": "ds1"})
        )
        .await,
        "Session reset for dataset ds1.... Old session: chat-1"
    );
    assert_eq!(
        call_json(
            &session,
            "ragflow_reset_session",
            json!({"dataset_id": "ds1"})
        )
        .await,
        "No active session found for dataset ds1..."
    );
    assert_eq!(
        call(&session, "ragflow_list_sessions", None).await,
        "{\n  \"abc\": {\n    \"chat_id\": \"chat-2\",\n    \"dataset_id\": \"abc\"\n  }\n}",
        "the other session stays"
    );

    assert!(
        ragflow.requests().is_empty(),
        "the session tools do not reach RAGFlow"
    );
}
