//! The tools of the server as an MCP client sees them through a session: `initialize`
//! (criterion 1.3), `tools/list` against the recording of v0.2.1 (criterion 1.2, with
//! the approved changes 8.9 and 8.24), and `tools/call` against the fakes (task 4.2): the
//! calls of v0.2.1 that `record_tool_text.py` recorded are replayed, with the answers
//! they gave and the requests they made, and the rules of the handlers that a replay
//! does not reach. Since task 4.3 the client is the one that the first tool call builds
//! from the settings: the scenarios of v0.2.1 on the settings run through the session,
//! and the errors at that boundary too.

#[path = "fake_provider.rs"]
mod fake_provider;
#[path = "fake_ragflow.rs"]
mod fake_ragflow;
#[path = "session.rs"]
mod session;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fake_provider::FakeProvider;
use fake_ragflow::common::Reply;
use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::deepening::llm::ProviderSlot;
use ragflow_claude_mcp::mcp::SharedState;
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolRequestParams, ErrorCode, PaginatedRequestParams};
use rmcp::service::ServiceError;
use serde_json::{Map, Value, json};

use session::{MemorySettings, call, call_json};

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

/// A settings file for a test, in the scratch directory of the integration tests and
/// removed when it is dropped.
struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    /// A JSON object with the entries given.
    fn write(name: &str, entries: &[(&str, &str)]) -> Self {
        let object: Map<String, Value> = entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), json!(value)))
            .collect();
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("settings-{name}.json"));
        std::fs::write(
            &path,
            serde_json::to_vec(&object).expect("the settings serialize"),
        )
        .expect("the settings file is written");
        Self { path }
    }

    /// Where the file is.
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SettingsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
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

/// The reply an override of a recorded case stands for: a body that is JSON, a status
/// without a body, a body that is not JSON (`text`), or a connection that closes
/// without an answer (`close`).
fn reply_of(r#override: &Value) -> Reply {
    let status =
        u16::try_from(r#override["status"].as_u64().unwrap_or(200)).expect("a status of HTTP");
    if r#override["close"].as_bool().unwrap_or(false) {
        return Reply::close_connection();
    }
    if let Value::String(text) = &r#override["text"] {
        return Reply::text(status, text);
    }
    match &r#override["body"] {
        Value::Null => Reply::text(status, ""),
        body => Reply::json(status, body),
    }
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
    let mut routes: Vec<(String, String, Vec<Reply>)> = Vec::new();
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
        let reply = if is_override {
            reply_of(route)
        } else {
            Reply::json(200, &route["body"])
        };
        match routes.iter_mut().find(|(m, p, _)| m == method && p == path) {
            Some((_, _, replies)) => replies.push(reply),
            None => routes.push((method.to_owned(), path.to_owned(), vec![reply])),
        }
    }
    for (method, path, replies) in &routes {
        fake.script_replies(method, path, replies);
    }
    fake
}

/// The state of a server on the fake, with the chat sessions the case sets up.
/// The shared state a recorded case runs on. A case with a `setup` of settings (its
/// environment or its settings file) gets exactly those; any other gets RAGFlow at the
/// fake with the key of the tests. A `setup.active_sessions` adds chat sessions.
fn state_for(ragflow: &FakeRagflow, case: &Value) -> Arc<SharedState> {
    let setup = &case["setup"];
    let has_settings = setup["env"].is_object() || setup["config_file"].is_string();
    let mut settings = if has_settings {
        MemorySettings::new()
    } else {
        MemorySettings::new()
            .with("RAGFLOW_BASE_URL", &ragflow.base_url())
            .with("RAGFLOW_API_KEY", KEY)
    };
    if let Some(environment) = setup["env"].as_object() {
        for (key, value) in environment {
            settings.set(key, value.as_str().expect("a value of the environment"));
        }
    }
    if let Some(file) = setup["config_file"].as_str() {
        settings = settings.in_file(file);
    }
    let mut state = SharedState::new(Arc::new(settings));
    if let Some(sessions) = setup["active_sessions"].as_object() {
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
    /// The first request of v0.2.1 only: its HTTP client sends a request a second time
    /// when the server closes the connection without an answer, and the port does not.
    WithoutTheRetry,
}

/// Checks that the fake took the requests the case says v0.2.1 sent, as [`Sent`] gives
/// them for the port.
fn check_requests(ragflow: &FakeRagflow, case: &Value, sent: Sent) {
    let name = case["name"].as_str().expect("a case has a name");
    let expected = case["requests"].as_array().cloned().unwrap_or_default();
    let expected: &[Value] = match sent {
        Sent::WithoutTheRetry => expected.first().map_or(&[], std::slice::from_ref),
        _ => &expected,
    };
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
    for (taken, expected) in taken.iter().zip(expected) {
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
                Sent::Same | Sent::Nothing | Sent::WithoutTheRetry => {}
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

/// Whether an answer holds characters outside ASCII: v0.2.1 writes them as `\uXXXX`
/// escapes inside its JSON, so its text is ASCII where the answer is not.
fn non_ascii(text: &str) -> bool {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => serde_json::to_string(&value).is_ok_and(|json| !json.is_ascii()),
        Err(_) => !text.is_ascii(),
    }
}

/// Whether two answers of a tool are the same: the same text, or, where the text has
/// characters outside ASCII, the same JSON. v0.2.1 escapes them and the port writes UTF-8
/// (criterion 8.5).
fn same_answer(port: &str, other: &str) -> bool {
    port == other
        || match (
            serde_json::from_str::<Value>(port),
            serde_json::from_str::<Value>(other),
        ) {
            (Ok(port), Ok(other)) => port == other,
            _ => false,
        }
}

/// Whether the port sent exactly the requests of the case as v0.2.1 sent them.
fn sent_as_recorded(ragflow: &FakeRagflow, case: &Value) -> bool {
    let recorded = case["requests"].as_array().cloned().unwrap_or_default();
    let taken = ragflow.requests();
    taken.len() == recorded.len()
        && taken.iter().zip(&recorded).all(|(taken, recorded)| {
            taken.method == recorded["method"].as_str().unwrap_or_default()
                && taken.path == recorded["path"].as_str().unwrap_or_default()
                && taken.query.as_deref().unwrap_or("") == recorded["query"].as_str().unwrap_or("")
                && recorded.get("body").is_none_or(|body| {
                    taken
                        .body_json()
                        .is_some_and(|taken| taken == *body && keys(&taken) == keys(body))
                })
        })
}

/// The answer of a call as the client end of the SDK gives it, without what [`call`]
/// checks: its one text item with the flag of the protocol, or the error of the protocol.
async fn raw_call(
    session: &session::Session,
    tool: &str,
    arguments: Option<Map<String, Value>>,
) -> Result<(String, bool), McpError> {
    let request = match arguments {
        Some(arguments) => CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments),
        None => CallToolRequestParams::new(tool.to_owned()),
    };
    let result = match session.client().call_tool(request).await {
        Ok(result) => result,
        Err(ServiceError::McpError(error)) => return Err(error),
        Err(failure) => panic!("{tool}: the SDK failed: {failure:?}"),
    };
    let mut texts: Vec<String> = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.clone()))
        .collect();
    match texts.len() {
        1 => Ok((texts.remove(0), result.is_error == Some(true))),
        count => panic!("{tool}: {count} content items, one is due"),
    }
}

/// The answer the port gives where it differs from the recording of v0.2.1.
#[derive(Clone, Copy)]
enum Port {
    /// The text v0.2.1 answered, as text or, where it has characters outside ASCII, as
    /// the same JSON (criterion 8.5).
    Recorded,
    /// The text the case gives in `difference.expected`, where the recording holds it as
    /// the port gives it. A recording that describes the answer instead (`{code}`,
    /// `{path}`, a note in parentheses) has the text in [`Port::Text`].
    Expected,
    /// A text of [`DIFFERENCES`]: the message of the rule of the port, where the recording
    /// holds none (criterion 4.7).
    Text(&'static str),
    /// The start of the text: a message of a library of the port follows it, without a URL
    /// (criteria 8.17 and 8.18).
    Start(&'static str),
    /// The answer of the call with the defaults, the case `defaults` of
    /// `ragflow_retrieval.json`: an argument the SDK of v0.2.1 rejected is one the port
    /// leaves out (8.24) or takes as 0 (8.20).
    OfTheCallWithTheDefaults,
    /// An error of the protocol and no text: the SDK answers a call to a tool the server
    /// does not expose (criterion 8.8).
    ProtocolError,
}

/// The requests the port sends where they differ from those of v0.2.1.
#[derive(Clone, Copy)]
enum RequestRule {
    /// What [`Sent`] makes of the requests of the case.
    OfTheCase(Sent),
    /// Those of the call with the defaults: a call the SDK of v0.2.1 rejected has none.
    OfTheCallWithTheDefaults,
}

/// A difference between the port and v0.2.1 that Requirement 8 approves.
struct Difference {
    file: &'static str,
    case: &'static str,
    /// The criterion of Requirement 8 that approves the difference.
    criterion: &'static str,
    answer: Port,
    requests: RequestRule,
}

/// Every difference between the port and the recordings of v0.2.1: the only mismatches
/// the differential test allows, each with the criterion that approves it. A case that
/// differs without an entry here fails the test, and so does an entry whose difference
/// the port no longer makes. Four cases of `error_api` hold no `difference` in their
/// recording although they differ: v0.2.1 answers the message of its HTTP library, with
/// the URL, and sends the request a second time.
const DIFFERENCES: [Difference; 39] = [
    Difference {
        file: "error_api",
        case: "chunks-closed-connection",
        criterion: "8.17",
        answer: Port::Start("API Error: Failed to connect to RAGFlow API: "),
        requests: RequestRule::OfTheCase(Sent::WithoutTheRetry),
    },
    Difference {
        file: "error_api",
        case: "datasets-closed-connection",
        criterion: "8.17",
        answer: Port::Start("API Error: Failed to connect to RAGFlow API: "),
        requests: RequestRule::OfTheCase(Sent::WithoutTheRetry),
    },
    Difference {
        file: "error_api",
        case: "datasets-total-is-not-a-number",
        criterion: "8.15",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Same),
    },
    Difference {
        file: "error_api",
        case: "documents-closed-connection",
        criterion: "8.17",
        answer: Port::Start("API Error: Failed to connect to RAGFlow API: "),
        requests: RequestRule::OfTheCase(Sent::WithoutTheRetry),
    },
    Difference {
        file: "error_api",
        case: "documents-total-is-not-a-number",
        criterion: "8.15",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Same),
    },
    Difference {
        file: "error_api",
        case: "retrieval-closed-connection",
        criterion: "8.17",
        answer: Port::Start("API Error: Failed to connect to RAGFlow API: "),
        requests: RequestRule::OfTheCase(Sent::WithoutTheRetry),
    },
    Difference {
        file: "error_configuration",
        case: "file-is-not-an-object",
        criterion: "8.18",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "error_configuration",
        case: "file-is-not-json",
        criterion: "8.18",
        answer: Port::Start(
            "Configuration Error: Invalid JSON in tests/fixtures/v0.2.1/config/broken.json: ",
        ),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "error_other",
        case: "key-is-not-text",
        criterion: "8.18",
        answer: Port::Text(
            "Configuration Error: RAGFLOW_API_KEY in tests/fixtures/v0.2.1/config/key_number.json must be a string",
        ),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "error_other",
        case: "url-is-not-text",
        criterion: "8.18",
        answer: Port::Text(
            "Configuration Error: RAGFLOW_BASE_URL in tests/fixtures/v0.2.1/config/url_number.json must be a string",
        ),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "error_validation",
        case: "unknown-tool",
        criterion: "8.8",
        answer: Port::ProtocolError,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "ragflow_get_chunks",
        case: "error-body-returned-as-a-result",
        criterion: "8.10",
        answer: Port::Text(
            "API Error: RAGFlow returned code 102: you don't own the document doc_summary_docx",
        ),
        requests: RequestRule::OfTheCase(Sent::Same),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "error-body-returned-as-a-result",
        criterion: "8.10",
        answer: Port::Text("API Error: RAGFlow returned code 102: `dataset_ids` is required."),
        requests: RequestRule::OfTheCase(Sent::Same),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "non-ascii-text",
        criterion: "8.5",
        answer: Port::Recorded,
        requests: RequestRule::OfTheCase(Sent::Same),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "query-left-empty-by-the-cleaning",
        criterion: "8.4",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "rerank-with-a-large-page",
        criterion: "8.24",
        answer: Port::Recorded,
        requests: RequestRule::OfTheCase(Sent::WithoutRerank),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "rerank-with-a-model",
        criterion: "8.24",
        answer: Port::Recorded,
        requests: RequestRule::OfTheCase(Sent::WithoutRerank),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "rerank-with-a-model-and-a-failed-call",
        criterion: "8.24",
        answer: Port::Text(
            "API Error: RAGFlow returned code 100: UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")",
        ),
        requests: RequestRule::OfTheCase(Sent::WithoutRerank),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "rerank-with-page-two",
        criterion: "8.24",
        answer: Port::Recorded,
        requests: RequestRule::OfTheCase(Sent::WithoutRerank),
    },
    Difference {
        file: "ragflow_retrieval",
        case: "threshold-zero-sends-the-default",
        criterion: "8.2",
        answer: Port::Recorded,
        requests: RequestRule::OfTheCase(Sent::ThresholdZero),
    },
    Difference {
        file: "ragflow_retrieval_by_name",
        case: "rerank-with-a-model-and-a-failed-call",
        criterion: "8.24",
        answer: Port::Text(
            "API Error: RAGFlow returned code 100: UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")",
        ),
        requests: RequestRule::OfTheCase(Sent::WithoutRerank),
    },
    Difference {
        file: "sdk_input_validation",
        case: "chunks-without-a-document-id",
        criterion: "8.19",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "documents-by-name-without-a-dataset-name",
        criterion: "8.19",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "documents-with-a-dataset-id-that-is-a-number",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Dataset ID must be a non-empty string"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "documents-without-a-dataset-id",
        criterion: "8.19",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "reset-without-a-dataset-id",
        criterion: "8.19",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-by-name-with-dataset-names-that-are-a-string",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Dataset names must be a list"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-boolean-threshold",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Similarity threshold must be a number"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-dataset-id-that-is-a-number",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Dataset ID must be a non-empty string"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-deepening-level-above-three",
        criterion: "8.20",
        answer: Port::Text("Validation Error: Deepening level must be between 0 and 3"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-deepening-level-below-zero",
        criterion: "8.20",
        answer: Port::OfTheCallWithTheDefaults,
        requests: RequestRule::OfTheCallWithTheDefaults,
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-deepening-level-that-is-a-string",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Deepening level must be an integer"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-null-document-name",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Document name must be a non-empty string"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-page-that-is-a-string",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Page must be a positive integer starting from 1"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-query-that-is-a-number",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Query must be a non-empty string"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-a-threshold-that-is-a-string",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Similarity threshold must be a number"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-dataset-ids-that-are-a-string",
        criterion: "8.7",
        answer: Port::Text("Validation Error: Dataset IDs must be a list"),
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-with-use-rerank-as-a-string",
        criterion: "8.7",
        answer: Port::OfTheCallWithTheDefaults,
        requests: RequestRule::OfTheCallWithTheDefaults,
    },
    Difference {
        file: "sdk_input_validation",
        case: "retrieval-without-a-query",
        criterion: "8.19",
        answer: Port::Expected,
        requests: RequestRule::OfTheCase(Sent::Nothing),
    },
];

/// The files of `tests/fixtures/v0.2.1` that hold neither a tool list nor tool results:
/// the recordings of the other recorders, which unit tests replay.
const NOT_TOOL_RESULTS: [&str; 4] = [
    "deepening_inputs.json",
    "document_match.json",
    "not_found_messages.json",
    "validation.json",
];

/// Every recording of calls of v0.2.1 in `tests/fixtures/v0.2.1`, read when the test
/// runs, so that a file recorded later is replayed too: the name of the file without
/// its ending, and its cases.
fn recordings() -> Vec<(String, Vec<Value>)> {
    let mut names: Vec<String> = std::fs::read_dir("tests/fixtures/v0.2.1")
        .expect("the folder of the recordings of v0.2.1")
        .map(|entry| {
            entry
                .expect("an entry of the folder")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".json"))
        .collect();
    names.sort();
    for other in NOT_TOOL_RESULTS {
        assert!(
            names.iter().any(|name| name == other),
            "{other} is one of the recordings: a file that is renamed is not left out by accident"
        );
    }
    names
        .iter()
        .filter(|name| {
            name.ends_with(".json")
                && *name != "tools_list.json"
                && !NOT_TOOL_RESULTS.contains(&name.as_str())
        })
        .map(|name| {
            let text = std::fs::read_to_string(format!("tests/fixtures/v0.2.1/{name}"))
                .unwrap_or_else(|_| panic!("{name}: the file is read"));
            let cases: Vec<Value> = serde_json::from_str(&text)
                .unwrap_or_else(|_| panic!("{name}: a recording of calls is JSON"));
            assert!(
                cases.iter().all(|case| {
                    case["tool"].is_string() && case["name"].is_string() && case["text"].is_string()
                }),
                "{name}: a recording of calls holds the tool, the name and the text of each"
            );
            (name.trim_end_matches(".json").to_owned(), cases)
        })
        .collect()
}

#[tokio::test]
async fn every_tool_answers_what_v0_2_1_answered_except_what_requirement_8_approves() {
    let mut replayed = Vec::new();
    let mut differences = Vec::new();
    let mut called: BTreeSet<String> = BTreeSet::new();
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

            called.insert(tool.to_owned());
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
    let eight: BTreeSet<String> = RECORDED_CALLS
        .iter()
        .map(|(file, _)| file)
        .filter(|file| file.starts_with("ragflow_"))
        .map(|file| (*file).to_owned())
        .collect();
    assert_eq!(
        called, eight,
        "each of the eight tools is called through the session"
    );
}

/// The criteria of Requirement 8 under which the tool list of the port may differ from
/// the recording of v0.2.1.
const TOOL_LIST_DIFFERENCES: [&str; 2] = ["8.9", "8.24"];

/// The differential test against v0.2.1 (criterion 10.4): the tool list and every tool
/// result the port gives for the recordings of `tests/fixtures/v0.2.1`, against what
/// v0.2.1 answered for them. A difference is allowed only where [`DIFFERENCES`] lists it
/// with the criterion of Requirement 8 that approves it.
#[tokio::test]
async fn the_tool_list_and_every_tool_result_are_those_of_v0_2_1_except_what_requirement_8_approves()
 {
    assert!(
        DIFFERENCES
            .windows(2)
            .all(|pair| (pair[0].file, pair[0].case) < (pair[1].file, pair[1].case)),
        "DIFFERENCES is in the order of the files and of the cases, without a double entry"
    );

    // The tool list: that of v0.2.1 as parsed JSON, with the changes Requirement 8
    // approves.
    let recorded: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/fixtures/v0.2.1/tools_list.json")
            .expect("the file is read"),
    )
    .expect("tools_list.json is JSON");
    let approved = recorded["approved_changes"]
        .as_array()
        .expect("the changes Requirement 8 approves");
    assert!(
        approved.iter().all(|change| TOOL_LIST_DIFFERENCES
            .contains(&change["criterion"].as_str().unwrap_or_default())),
        "an approved change to the tool list the test does not know: {approved:?}"
    );
    let mut expected = recorded["tools"]
        .as_array()
        .expect("a list of tools")
        .clone();
    for tool in &mut expected {
        let schema = tool.get_mut("inputSchema").expect("a tool has a schema");
        let properties = schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .expect("an object of properties");
        // 8.24: `use_rerank` is left out of both retrieval tools.
        properties.shift_remove("use_rerank");
        // 8.9: the description of `deepening_level` as criterion 7.19 gives it.
        if let Some(level) = properties.get_mut("deepening_level") {
            let change = approved
                .iter()
                .find(|change| change["criterion"] == "8.9")
                .expect("8.9 is recorded");
            level["description"] = change["text"].clone();
        }
    }
    let session = session::open(Arc::new(session::state("http://127.0.0.1:9"))).await;
    let listed: Vec<Value> = session
        .client()
        .list_all_tools()
        .await
        .expect("tools/list answered")
        .iter()
        .map(|tool| serde_json::to_value(tool).expect("a tool serializes"))
        .collect();
    assert_eq!(
        listed, expected,
        "the tool list of the port is that of v0.2.1 as parsed JSON, with the changes Requirement 8 approves ({TOOL_LIST_DIFFERENCES:?})"
    );

    // Every recorded call.
    let recordings = recordings();
    let files: Vec<&str> = recordings.iter().map(|(file, _)| file.as_str()).collect();
    for file in RECORDED_CALLS.iter().map(|(file, _)| *file).chain([
        "error_api",
        "error_configuration",
        "error_other",
    ]) {
        assert!(files.contains(&file), "{file}: a recording is missing");
    }
    let defaults = recordings
        .iter()
        .find(|(file, _)| file == "ragflow_retrieval")
        .expect("ragflow_retrieval.json is recorded")
        .1
        .iter()
        .find(|case| case["name"] == "defaults")
        .expect("the call with the defaults");

    let mut replayed = 0usize;
    let mut seen = BTreeSet::new();
    for (file, cases) in &recordings {
        for case in cases {
            let name = case["name"].as_str().expect("a case has a name");
            let tool = case["tool"].as_str().expect("a case names its tool");
            let recorded = case["text"].as_str().expect("the tool text");
            let place = format!("{file}/{name}");
            let listed = DIFFERENCES
                .iter()
                .find(|difference| difference.file == file.as_str() && difference.case == name);
            match (listed, case.get("difference")) {
                (Some(difference), Some(approved)) => assert_eq!(
                    approved["criterion"], difference.criterion,
                    "{place}: the criterion that approves the difference"
                ),
                (Some(_), None) => {}
                (None, Some(approved)) => {
                    panic!(
                        "{place}: a difference of v0.2.1 that the test does not list: {approved}"
                    )
                }
                (None, None) => {}
            }

            let ragflow = fake_for(case);
            let session = session::open(state_for(&ragflow, case)).await;
            let (text, flagged) = match raw_call(
                &session,
                tool,
                case["arguments"].as_object().cloned(),
            )
            .await
            {
                Ok(answer) => answer,
                Err(error)
                    if matches!(
                        listed.map(|difference| difference.answer),
                        Some(Port::ProtocolError)
                    ) =>
                {
                    assert_eq!(
                        (error.code, error.message.as_ref()),
                        (ErrorCode::INVALID_PARAMS, "tool not found"),
                        "{place}: the SDK answers a call to a tool it does not expose"
                    );
                    assert!(
                        ragflow.requests().is_empty(),
                        "{place}: nothing reaches RAGFlow"
                    );
                    seen.insert((file.as_str(), name));
                    replayed += 1;
                    continue;
                }
                Err(error) => panic!(
                    "{place}: the port answers an error of the protocol where v0.2.1 answered text: {error:?}"
                ),
            };
            assert!(
                !flagged,
                "{place}: the port does not flag a call as failed; a failed call is text (Table 2)"
            );

            let text_differs = match listed.map(|difference| difference.answer) {
                None => {
                    assert_eq!(text, recorded, "{place}: the text of v0.2.1");
                    false
                }
                Some(Port::Recorded) => {
                    if non_ascii(recorded) {
                        assert!(
                            same_answer(&text, recorded),
                            "{place}: the same JSON as v0.2.1, written as UTF-8 (8.5)"
                        );
                    } else {
                        assert_eq!(text, recorded, "{place}: the text of v0.2.1");
                    }
                    text != recorded
                }
                Some(Port::Expected) => {
                    let expected = case["difference"]["expected"].as_str().unwrap_or_else(|| {
                        panic!("{place}: the recording gives no text the port is due")
                    });
                    assert_eq!(
                        text, expected,
                        "{place}: the text the recording gives the port"
                    );
                    true
                }
                Some(Port::Text(expected)) => {
                    assert_eq!(
                        text, expected,
                        "{place}: the message of the rule of the port"
                    );
                    true
                }
                Some(Port::Start(start)) => {
                    assert!(text.starts_with(start), "{place}: {text}");
                    assert!(
                        text.len() > start.len(),
                        "{place}: a message of a library follows"
                    );
                    assert!(
                        !text.contains("127.0.0.1"),
                        "{place}: the detail names no URL"
                    );
                    true
                }
                Some(Port::OfTheCallWithTheDefaults) => {
                    assert_eq!(
                        text,
                        defaults["text"].as_str().expect("the tool text"),
                        "{place}: the answer of the call with the defaults"
                    );
                    true
                }
                Some(Port::ProtocolError) => panic!(
                    "{place}: the SDK answered a call to a tool it does not expose, as v0.2.1 does (8.8)"
                ),
            };
            let (reference, sent) = match listed.map(|difference| difference.requests) {
                Some(RequestRule::OfTheCallWithTheDefaults) => (defaults, Sent::Same),
                Some(RequestRule::OfTheCase(sent)) => (case, sent),
                None => (case, Sent::Same),
            };
            check_requests(&ragflow, reference, sent);
            let differs = text_differs
                || !sent_as_recorded(&ragflow, case)
                || flagged != (case["is_error"] == true);
            if let Some(difference) = listed {
                assert!(
                    differs,
                    "{place}: {} is listed, but the port answers and sends as v0.2.1 does",
                    difference.criterion
                );
                seen.insert((file.as_str(), name));
            } else {
                assert!(
                    !differs,
                    "{place}: a difference from v0.2.1 that the test does not list"
                );
            }
            replayed += 1;
        }
    }
    assert!(
        replayed >= 139,
        "every recorded call is replayed (139 on 2026-12-16): {replayed}"
    );
    let unseen: Vec<(&str, &str)> = DIFFERENCES
        .iter()
        .map(|difference| (difference.file, difference.case))
        .filter(|key| !seen.contains(key))
        .collect();
    assert!(
        unseen.is_empty(),
        "entries of DIFFERENCES whose difference the port no longer makes: {unseen:?}"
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
async fn each_row_of_table_2_is_answered_as_one_text_item_through_the_session() {
    // A retrieval whose body carries a `code` other than 0 (criterion 6.9), and a
    // document listing whose best match of "Summary" has a number as its ID (8.22).
    let ragflow = FakeRagflow::start();
    ragflow.send_code(
        "POST",
        "/api/v1/retrieval",
        102,
        "`dataset_ids` is required.",
    );
    ragflow.script(
        "GET",
        "/api/v1/datasets/ds1/documents",
        &[json!({
            "code": 0,
            "data": {
                "docs": [
                    {"id": 7, "name": "Q4 2024 summary.docx", "update_time": 2},
                    {"id": "d3", "name": "Q4 2024 summary.pdf", "update_time": 1},
                ],
                "total": 2,
            },
        })],
    );
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;

    // Invalid argument.
    assert_eq!(
        call(&session, "ragflow_list_documents", None).await,
        "Validation Error: Dataset ID must be a non-empty string"
    );
    // Dataset not found: the message alone.
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Missing"], "query": "a query"})
        )
        .await,
        "Dataset 'Missing' not found. Available datasets: ['demo kb', 'legal']"
    );
    // RAGFlow API error.
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query"})
        )
        .await,
        "API Error: RAGFlow returned code 102: `dataset_ids` is required."
    );
    // Any other failure: no retrieval is sent for it.
    let retrievals = ragflow.requests_to("POST", "/api/v1/retrieval").len();
    assert_eq!(
        call_json(
            &session,
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query", "document_name": "Summary"})
        )
        .await,
        "Error: Document 'Q4 2024 summary.docx' in dataset ds1 has no text ID to filter on"
    );
    assert_eq!(
        ragflow.requests_to("POST", "/api/v1/retrieval").len(),
        retrievals,
        "the retrieval of the filter is not sent"
    );

    // Configuration error: the server has no settings.
    let no_settings =
        session::open(Arc::new(SharedState::new(Arc::new(MemorySettings::new())))).await;
    assert_eq!(
        call(&no_settings, "ragflow_list_datasets", None).await,
        MISSING
    );
}

#[tokio::test]
async fn a_tool_result_holds_text_outside_ascii_as_utf8() {
    // Approved change 8.5: v0.2.1 writes characters outside ASCII as `\uXXXX` escapes. The
    // answer of the recorded case holds `Müller café`; the replay compares it as JSON, which
    // the escapes would pass too, so the text itself is read here.
    const CALLS: &str = include_str!("fixtures/v0.2.1/ragflow_retrieval.json");
    let cases: Vec<Value> = serde_json::from_str(CALLS).expect("the recorded calls are JSON");
    let case = cases
        .iter()
        .find(|case| case["name"] == "non-ascii-text")
        .expect("the case is recorded");
    let recorded = utf8_text(case["text"].as_str().expect("the recorded text"));
    assert!(
        non_ascii(&recorded),
        "the recorded answer holds characters outside ASCII"
    );

    let ragflow = fake_for(case);
    let tool = case["tool"].as_str().expect("the tool of the case");
    let session = session::open(state_for(&ragflow, case)).await;

    let text = call_json(&session, tool, case["arguments"].clone()).await;

    assert!(
        text.contains("Müller café"),
        "the characters themselves, not their escapes: {text}"
    );
    assert!(
        !text.contains("\\u"),
        "no character is written as an escape: {text}"
    );
}

#[tokio::test]
async fn every_api_error_of_v0_2_1_is_answered_with_its_text_through_the_session() {
    const CALLS: &str = include_str!("fixtures/v0.2.1/error_api.json");
    let cases: Vec<Value> = serde_json::from_str(CALLS).expect("the recording is JSON");
    let mut answered = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().expect("a case has a name");
        let tool = case["tool"].as_str().expect("a case names its tool");
        let recorded = case["text"].as_str().expect("the tool text");
        let (expected, is_start, sent) = match name {
            // v0.2.1 fails with the text of a Python type error (approved change 8.15).
            "datasets-total-is-not-a-number" | "documents-total-is-not-a-number" => (
                case["difference"]["expected"]
                    .as_str()
                    .expect("the text of the port")
                    .to_owned(),
                false,
                Sent::Same,
            ),
            // The detail of a connection error is the text of the HTTP library, without
            // the URL (approved change 8.17), and v0.2.1 sends the request a second time.
            "datasets-closed-connection"
            | "documents-closed-connection"
            | "chunks-closed-connection"
            | "retrieval-closed-connection" => (
                "API Error: Failed to connect to RAGFlow API: ".to_owned(),
                true,
                Sent::WithoutTheRetry,
            ),
            _ if case.get("difference").is_some() => {
                panic!(
                    "{name}: a difference the test does not know: {}",
                    case["difference"]
                )
            }
            _ => (recorded.to_owned(), false, Sent::Same),
        };
        let ragflow = fake_for(case);
        let session = session::open(state_for(&ragflow, case)).await;

        let text = call_json(&session, tool, case["arguments"].clone()).await;

        if is_start {
            assert!(text.starts_with(&expected), "{name}: {text}");
            assert!(
                !text.contains("127.0.0.1"),
                "{name}: the detail names no URL"
            );
        } else {
            assert_eq!(text, expected, "{name}: the answer");
        }
        check_requests(&ragflow, case, sent);
        answered.push(name.to_owned());
    }

    assert_eq!(
        answered.len(),
        26,
        "every recorded call of the API row of Table 2"
    );
}

#[tokio::test]
async fn an_argument_the_sdk_of_v0_2_1_rejects_is_a_failed_call_of_the_port() {
    // The calls of v0.2.1 that its SDK rejects before the tool runs, with `Input
    // validation error: ...` and the error flag of the protocol. The port answers each
    // as a failed call of Table 2 with the message of its rule, and not with a protocol
    // error (criteria 4.7 and 4.8, approved change 8.19).
    const CALLS: &str = include_str!("fixtures/v0.2.1/sdk_input_validation.json");
    const FAILED: [(&str, &str); 16] = [
        (
            "documents-without-a-dataset-id",
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "documents-with-a-dataset-id-that-is-a-number",
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "chunks-without-a-document-id",
            "Validation Error: Document ID must be a non-empty string",
        ),
        (
            "reset-without-a-dataset-id",
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "retrieval-without-a-query",
            "Validation Error: Query must be a non-empty string",
        ),
        (
            "retrieval-with-dataset-ids-that-are-a-string",
            "Validation Error: Dataset IDs must be a list",
        ),
        (
            "retrieval-with-a-dataset-id-that-is-a-number",
            "Validation Error: Dataset ID must be a non-empty string",
        ),
        (
            "retrieval-with-a-query-that-is-a-number",
            "Validation Error: Query must be a non-empty string",
        ),
        (
            "retrieval-with-a-null-document-name",
            "Validation Error: Document name must be a non-empty string",
        ),
        (
            "retrieval-with-a-page-that-is-a-string",
            "Validation Error: Page must be a positive integer starting from 1",
        ),
        (
            "retrieval-with-a-threshold-that-is-a-string",
            "Validation Error: Similarity threshold must be a number",
        ),
        (
            "retrieval-with-a-boolean-threshold",
            "Validation Error: Similarity threshold must be a number",
        ),
        (
            "retrieval-with-a-deepening-level-that-is-a-string",
            "Validation Error: Deepening level must be an integer",
        ),
        (
            "retrieval-with-a-deepening-level-above-three",
            "Validation Error: Deepening level must be between 0 and 3",
        ),
        (
            "retrieval-by-name-with-dataset-names-that-are-a-string",
            "Validation Error: Dataset names must be a list",
        ),
        (
            "documents-by-name-without-a-dataset-name",
            "Validation Error: Dataset name must be a non-empty string",
        ),
    ];
    let cases: Vec<Value> = serde_json::from_str(CALLS).expect("the recording is JSON");
    let retrievals: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/v0.2.1/ragflow_retrieval.json"))
            .expect("the recording is JSON");
    let defaults = retrievals
        .iter()
        .find(|case| case["name"] == "defaults")
        .expect("the call with the defaults");

    let mut answered = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().expect("a case has a name");
        let tool = case["tool"].as_str().expect("a case names its tool");
        let recorded = case["text"].as_str().expect("the tool text");
        assert!(
            recorded.starts_with("Input validation error: "),
            "{name}: the SDK of v0.2.1 rejected the call"
        );
        assert_eq!(case["is_error"], true, "{name}: as a failed call");
        let ragflow = fake_for(case);
        let session = session::open(state_for(&ragflow, case)).await;

        let text = call_json(&session, tool, case["arguments"].clone()).await;

        if let Some((_, expected)) = FAILED.iter().find(|(failed, _)| *failed == name) {
            assert_eq!(
                text, *expected,
                "{name}: the message of the rule of the port"
            );
            check_requests(&ragflow, case, Sent::Nothing);
        } else {
            // A call that still sends `use_rerank` runs a retrieval without reranking
            // (8.24), and a deepening level below 0 runs a standard retrieval (criteria
            // 4.6 and 8.20): the answer and the requests of the call with the defaults.
            assert!(
                matches!(
                    name,
                    "retrieval-with-use-rerank-as-a-string"
                        | "retrieval-with-a-deepening-level-below-zero"
                ),
                "{name}: a case the test does not know"
            );
            assert_eq!(
                text,
                defaults["text"].as_str().expect("the tool text"),
                "{name}: a standard retrieval"
            );
            check_requests(&ragflow, defaults, Sent::Same);
        }
        answered.push(name.to_owned());
    }

    assert_eq!(answered.len(), 18, "every call the SDK of v0.2.1 rejects");
}

#[tokio::test]
async fn a_call_to_a_tool_the_server_does_not_expose_is_answered_by_the_sdk() {
    // v0.2.1 answers `Validation Error: Unknown tool: no_such_tool` as a failed call;
    // the port lets the SDK answer, with an error of the protocol (criterion 8.8).
    let ragflow = FakeRagflow::start();
    let session = session::open(Arc::new(session::state(&ragflow.base_url()))).await;

    let error = session
        .client()
        .call_tool(CallToolRequestParams::new("no_such_tool".to_owned()))
        .await
        .expect_err("the SDK answers that the tool is unknown");
    let ServiceError::McpError(error) = error else {
        panic!("an error of the protocol, not a failure of the transport: {error:?}")
    };

    assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
    assert_eq!(error.message, "tool not found");
    assert!(
        ragflow.requests().is_empty(),
        "nothing reaches RAGFlow for a tool that does not exist"
    );

    // The session answers the next call.
    assert!(
        call(&session, "ragflow_list_datasets", None)
            .await
            .contains("Demo KB")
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
    let settings = Arc::new(
        MemorySettings::new()
            .with("RAGFLOW_BASE_URL", &ragflow.base_url())
            .with("RAGFLOW_API_KEY", KEY)
            .with("OPENAI_API_KEY", OPENAI_KEY),
    );
    let state = SharedState::with_provider(
        settings.clone(),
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

/// The IDs of the datasets of an answer that is the listing of the demo instance.
fn datasets_of(text: &str) -> Vec<String> {
    let result: Value = serde_json::from_str(text).expect("the answer is JSON");
    assert_eq!(result["code"], 0, "{text}");
    result["data"]
        .as_array()
        .expect("the data of the listing")
        .iter()
        .filter_map(|dataset| dataset["id"].as_str().map(str::to_owned))
        .collect()
}

/// The two datasets of the demo instance of the fake.
const DEMO_DATASETS: [&str; 2] = ["ds1", "ds2"];
/// The configuration error of criteria 2.7.
const MISSING: &str = "Configuration Error: RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables";

#[tokio::test]
async fn an_environment_variable_wins_over_the_settings_file() {
    // Scenario 19 of v0.2.1.
    let ragflow = FakeRagflow::start();
    ragflow.require_bearer("environment-key-0123456789");
    let file = SettingsFile::write(
        "environment-wins",
        &[
            ("RAGFLOW_BASE_URL", "http://127.0.0.1:9/"),
            ("RAGFLOW_API_KEY", "file-key-0123456789"),
        ],
    );
    let settings = Arc::new(
        MemorySettings::new()
            .in_file(file.path())
            .with("RAGFLOW_BASE_URL", ragflow.base_url().as_str())
            .with("RAGFLOW_API_KEY", "environment-key-0123456789")
            .with("CF_ACCESS_CLIENT_ID", "access-id")
            .with("CF_ACCESS_CLIENT_SECRET", "access-secret"),
    );
    let session = session::open(Arc::new(SharedState::new(settings))).await;

    assert_eq!(
        datasets_of(&call(&session, "ragflow_list_datasets", None).await),
        DEMO_DATASETS,
        "the fake, which asks for the key of the environment, is reached at the URL of the environment"
    );
    assert_eq!(ragflow.requests().len(), 1);
    assert_eq!(
        ragflow.requests()[0].header("cf-access-client-id"),
        Some("access-id"),
        "the Cloudflare Access token of the settings goes with the request (criterion 2.12)"
    );
    assert_eq!(
        ragflow.requests()[0].header("cf-access-client-secret"),
        Some("access-secret")
    );
}

#[tokio::test]
async fn the_settings_file_gives_what_the_environment_does_not() {
    // Scenario 20 of v0.2.1.
    let ragflow = FakeRagflow::start();
    ragflow.require_bearer("file-key-0123456789");
    let file = SettingsFile::write(
        "file-values",
        &[
            ("RAGFLOW_BASE_URL", ragflow.base_url().as_str()),
            ("RAGFLOW_API_KEY", "file-key-0123456789"),
        ],
    );
    let session = session::open(Arc::new(SharedState::new(Arc::new(
        MemorySettings::new().in_file(file.path()),
    ))))
    .await;
    assert_eq!(
        datasets_of(&call(&session, "ragflow_list_datasets", None).await),
        DEMO_DATASETS,
        "the URL and the key come from the file"
    );
    assert_eq!(
        ragflow.requests()[0].header("cf-access-client-id"),
        None,
        "and no Cloudflare Access header goes without a token (criterion 2.12)"
    );

    // A variable that is set wins over the file even when it is empty (criterion 2.6).
    let session = session::open(Arc::new(SharedState::new(Arc::new(
        MemorySettings::new()
            .in_file(file.path())
            .with("RAGFLOW_API_KEY", ""),
    ))))
    .await;
    assert_eq!(call(&session, "ragflow_list_datasets", None).await, MISSING);
    assert_eq!(
        ragflow.requests().len(),
        1,
        "nothing reached the fake for the second server"
    );
}

#[tokio::test]
async fn without_settings_every_tool_answers_the_configuration_error() {
    // Scenario 21 of v0.2.1, and criterion 2.11: every tool takes the client before it
    // looks at an argument, the session tools included.
    let ragflow = FakeRagflow::start();
    let session = session::open(Arc::new(SharedState::new(Arc::new(MemorySettings::new())))).await;

    let calls = [
        ("ragflow_list_datasets", json!({})),
        ("ragflow_list_documents", json!({})),
        (
            "ragflow_get_chunks",
            json!({"dataset_id": "ds1", "document_id": "doc1"}),
        ),
        ("ragflow_list_sessions", json!({})),
        ("ragflow_reset_session", json!({"dataset_id": "ds1"})),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["ds1"], "query": "a query"}),
        ),
        (
            "ragflow_retrieval_by_name",
            json!({"dataset_names": ["Demo KB"], "query": "a query"}),
        ),
        (
            "ragflow_list_documents_by_name",
            json!({"dataset_name": "Demo KB"}),
        ),
        // The configuration comes before the validation of an argument.
        ("ragflow_list_documents", json!({"dataset_id": "bad id"})),
        (
            "ragflow_get_chunks",
            json!({"dataset_id": "ds1", "document_id": "bad id"}),
        ),
        ("ragflow_reset_session", json!({"dataset_id": "bad id"})),
        (
            "ragflow_retrieval",
            json!({"dataset_ids": ["bad id"], "query": "a query"}),
        ),
        (
            "ragflow_retrieval_by_name",
            json!({"dataset_names": [""], "query": "a query"}),
        ),
        (
            "ragflow_list_documents_by_name",
            json!({"dataset_name": ""}),
        ),
    ];
    for (tool, arguments) in calls {
        assert_eq!(
            call_json(&session, tool, arguments).await,
            MISSING,
            "{tool}"
        );
    }

    assert!(ragflow.requests().is_empty());
}

#[tokio::test]
async fn one_client_is_kept_and_the_settings_are_read_once() {
    // Scenario 22 of v0.2.1.
    let ragflow = FakeRagflow::start();
    let settings = Arc::new(
        MemorySettings::new()
            .with("RAGFLOW_BASE_URL", ragflow.base_url().as_str())
            .with("RAGFLOW_API_KEY", KEY),
    );
    let session = session::open(Arc::new(SharedState::new(settings.clone()))).await;
    session
        .client()
        .list_all_tools()
        .await
        .expect("tools/list answered");
    assert!(
        ragflow.requests().is_empty(),
        "initialize and tools/list reach nothing"
    );
    assert_eq!(settings.reads(), 0, "and read nothing");

    let ask = json!({"dataset_names": ["Demo KB"], "query": "a query"});
    call_json(&session, "ragflow_retrieval_by_name", ask.clone()).await;
    assert_eq!(
        ragflow.requests().len(),
        2,
        "the listing that resolves the name, then the retrieval"
    );
    call_json(&session, "ragflow_retrieval_by_name", ask).await;
    assert_eq!(
        ragflow.requests().len(),
        3,
        "the second call finds the name in the cache of the same client"
    );
    assert_eq!(call(&session, "ragflow_list_sessions", None).await, "{}");
    assert_eq!(
        settings.reads(),
        1,
        "the settings were read once, for the client of the first call"
    );
}

#[tokio::test]
async fn a_client_that_cannot_be_built_is_tried_again_on_the_next_call() {
    let ragflow = FakeRagflow::start();
    let settings = Arc::new(
        MemorySettings::new()
            .with("RAGFLOW_BASE_URL", ragflow.base_url().as_str())
            .with("RAGFLOW_API_KEY", "short"),
    );
    let session = session::open(Arc::new(SharedState::new(settings.clone()))).await;

    assert_eq!(
        call(&session, "ragflow_list_datasets", None).await,
        "Configuration Error: RAGFLOW_API_KEY appears to be invalid (too short)"
    );
    // The settings pass and the client cannot be built: a key with a control character
    // (criterion 8.17).
    settings.set("RAGFLOW_API_KEY", "a\nkey-0123456789");
    let text = call(&session, "ragflow_list_datasets", None).await;
    assert!(
        text.starts_with("API Error: Unexpected API error: "),
        "{text}"
    );
    assert!(
        ragflow.requests().is_empty(),
        "nothing reached the fake while the client could not be built"
    );

    settings.set("RAGFLOW_API_KEY", KEY);
    assert_eq!(
        datasets_of(&call(&session, "ragflow_list_datasets", None).await),
        DEMO_DATASETS,
        "the next call builds the client from the settings as they are then"
    );
    assert_eq!(settings.reads(), 3, "one read for each of the three calls");

    // The client stays from then on, whatever the settings say.
    settings.set("RAGFLOW_BASE_URL", "http://127.0.0.1:9/");
    settings.set("RAGFLOW_API_KEY", "");
    assert_eq!(
        datasets_of(&call(&session, "ragflow_list_datasets", None).await),
        DEMO_DATASETS
    );
    assert_eq!(settings.reads(), 3);
}

#[tokio::test]
async fn nothing_reaches_ragflow_before_the_first_tool_call() {
    // Criterion 2.13.
    let ragflow = FakeRagflow::start();
    let settings = Arc::new(
        MemorySettings::new()
            .with("RAGFLOW_BASE_URL", ragflow.base_url().as_str())
            .with("RAGFLOW_API_KEY", KEY),
    );
    let session = session::open(Arc::new(SharedState::new(settings.clone()))).await;

    let tools = session
        .client()
        .list_all_tools()
        .await
        .expect("tools/list answered");
    assert_eq!(tools.len(), 8);
    assert!(ragflow.requests().is_empty(), "nothing reached the fake");
    assert_eq!(settings.reads(), 0, "and nothing was read");

    // The first call builds the client before it looks at the argument, as the dispatcher
    // of v0.2.1 does, and an argument that fails validation still sends nothing.
    assert_eq!(
        call_json(
            &session,
            "ragflow_list_documents",
            json!({"dataset_id": "bad id"})
        )
        .await,
        "Validation Error: Dataset ID contains invalid characters"
    );
    assert_eq!(settings.reads(), 1);
    assert!(ragflow.requests().is_empty());
}

#[tokio::test]
async fn the_configuration_errors_of_v0_2_1_are_answered_as_text() {
    // The calls of v0.2.1 that end in a configuration error, with the settings they ran
    // with; each is tried again on the next call, with the same answer.
    const CALLS: [(&str, &str); 2] = [
        (
            "error_configuration",
            include_str!("fixtures/v0.2.1/error_configuration.json"),
        ),
        (
            "error_other",
            include_str!("fixtures/v0.2.1/error_other.json"),
        ),
    ];
    let ragflow = FakeRagflow::start();
    for (file, calls) in CALLS {
        let cases: Vec<Value> =
            serde_json::from_str(calls).unwrap_or_else(|_| panic!("{file}: the recording is JSON"));
        for case in &cases {
            let name = case["name"].as_str().expect("a case has a name");
            let recorded = case["text"].as_str().expect("the tool text");
            // What the port answers, and whether only the start of it is fixed: the
            // message of the JSON parser of the port follows (approved change 8.18).
            let (expected, is_prefix) = match name {
                "no-settings" | "url-without-a-scheme" | "key-too-short" => {
                    (recorded.to_owned(), false)
                }
                "file-is-not-json" => (
                    "Configuration Error: Invalid JSON in tests/fixtures/v0.2.1/config/broken.json: "
                        .to_owned(),
                    true,
                ),
                "file-is-not-an-object" => {
                    ("Configuration Error: config.json must contain a JSON object".to_owned(), false)
                }
                "url-is-not-text" => (
                    "Configuration Error: RAGFLOW_BASE_URL in tests/fixtures/v0.2.1/config/url_number.json must be a string"
                        .to_owned(),
                    false,
                ),
                "key-is-not-text" => (
                    "Configuration Error: RAGFLOW_API_KEY in tests/fixtures/v0.2.1/config/key_number.json must be a string"
                        .to_owned(),
                    false,
                ),
                other => panic!("{other}: a case the test does not know"),
            };

            let mut settings = MemorySettings::new();
            if let Some(environment) = case["setup"]["env"].as_object() {
                for (key, value) in environment {
                    settings =
                        settings.with(key, value.as_str().expect("a value of the environment"));
                }
            }
            if let Some(file) = case["setup"]["config_file"].as_str() {
                settings = settings.in_file(file);
            }
            let session = session::open(Arc::new(SharedState::new(Arc::new(settings)))).await;

            let text = call(&session, "ragflow_list_datasets", None).await;
            if is_prefix {
                assert!(text.starts_with(&expected), "{name}: {text}");
                assert!(
                    text.len() > expected.len(),
                    "{name}: the message of the parser follows"
                );
            } else {
                assert_eq!(text, expected, "{name}");
            }
            assert_eq!(
                call(&session, "ragflow_list_datasets", None).await,
                text,
                "{name}: the next call tries again and answers the same"
            );
            assert!(
                case["requests"]
                    .as_array()
                    .is_none_or(|requests| requests.is_empty()),
                "{name}: v0.2.1 sent nothing"
            );
        }
    }

    assert!(ragflow.requests().is_empty());
}
