//! The tools of the server as an MCP client sees them through a session: `initialize`
//! (criterion 1.3), and `tools/list` against the recording of v0.2.1 (criterion 1.2,
//! with the approved changes 8.9 and 8.24).

#[path = "session.rs"]
mod session;

use rmcp::model::PaginatedRequestParams;
use serde_json::{Value, json};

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
    let session = session::open().await;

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
    let session = session::open().await;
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
    let session = session::open().await;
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
