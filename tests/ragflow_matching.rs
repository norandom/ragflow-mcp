//! The document name matching of the RAGFlow client against the fake (task 2.5).

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::collections::BTreeMap;

use serde_json::{Value, json};

use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;
use ragflow_claude_mcp::ragflow::lookup::{DocumentMatchResult, MatchStatus};

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
/// The document listing of the dataset `ds1`.
const DOCUMENTS: &str = "/api/v1/datasets/ds1/documents";
/// The query string of the first page of a listing.
const FIRST_PAGE: &str = "page=1&page_size=100";

/// A client for the base URL, called with [`KEY`].
fn client(base_url: &str) -> RagflowClient {
    RagflowClient::new(base_url, KEY, None).expect("the client is built")
}

/// A fake that serves the documents of the dataset `ds1` and nothing else.
fn serving(documents: Vec<Value>) -> FakeRagflow {
    FakeRagflow::serving(Instance {
        documents: BTreeMap::from([("ds1".to_owned(), documents)]),
        ..Instance::default()
    })
}

/// The query strings of the recorded requests to the document listing, oldest first.
fn listings(fake: &FakeRagflow) -> Vec<String> {
    fake.requests_to("GET", DOCUMENTS)
        .into_iter()
        .map(|request| request.query.unwrap_or_default())
        .collect()
}

/// The names of the matches, the best first.
fn names(result: &DocumentMatchResult) -> Vec<&str> {
    result
        .matches
        .iter()
        .map(|matched| matched.name.as_str())
        .collect()
}

/// The result of a status that has no match.
fn without_matches(status: MatchStatus) -> DocumentMatchResult {
    DocumentMatchResult {
        status,
        document_id: None,
        document_name: None,
        matches: Vec::new(),
    }
}

#[tokio::test]
async fn finds_one_document_of_the_demo_instance_after_one_listing() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "REPORT")
        .await
        .expect("the fake answers");

    assert_eq!(
        serde_json::to_value(&result).expect("a match result serializes"),
        json!({
            "status": "single_match",
            "document_id": "doc1",
            "document_name": "secret-report.pdf",
            "matches": [{"id": "doc1", "name": "secret-report.pdf", "score": 30.1, "size": 7,
                         "create_time": 1_728_897_061_948_u64, "update_time": 1_728_897_061_948_u64}]
        })
    );
    assert_eq!(listings(&fake), [FIRST_PAGE], "one listing of the dataset");

    // The other document: contained, with an `update_time` and a word that looks recent.
    let result = client
        .find_document_by_name("ds1", "summary")
        .await
        .expect("the fake answers");
    assert_eq!(result.matches[0].score, 35.1);
}

#[tokio::test]
async fn ranks_several_matches_by_score_and_then_by_update_time() {
    let fake = serving(vec![
        json!({"id": "d1", "name": "summary-old.docx", "update_time": 1000}),
        json!({"id": "d2", "name": "Summary.PDF", "update_time": 5000}),
        json!({"id": "d3", "name": "summary", "update_time": 10}),
        json!({"id": "d4", "name": "Q4 2024 summary", "update_time": 9000}),
        json!({"id": "d5", "name": "summary"}),
        json!({"id": "d6", "name": "summ", "update_time": 7}),
        json!({"id": "d7", "name": "other.pdf", "update_time": 9999}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "Summary")
        .await
        .expect("the fake answers");

    assert_eq!(result.status, MatchStatus::MultipleMatches);
    // Exact with an `update_time`, 100.1, and without one, 100; the prefix 50.1 twice, the
    // later `update_time` first; contained with `2024`, 35.1; and the requested name
    // contains the last one, 20.1.
    let ids: Vec<&str> = result
        .matches
        .iter()
        .filter_map(|matched| matched.id.as_str())
        .collect();
    assert_eq!(ids, ["d3", "d5", "d2", "d1", "d4", "d6"]);
    assert_eq!(
        names(&result),
        [
            "summary",
            "summary",
            "Summary.PDF",
            "summary-old.docx",
            "Q4 2024 summary",
            "summ",
        ]
    );
    assert_eq!(result.document_id, Some(json!("d3")));
    assert_eq!(result.document_name, Some("summary".to_owned()));
}

#[tokio::test]
async fn reports_not_found_when_no_name_matches() {
    let fake = serving(vec![
        json!({"id": "doc1", "name": "Notes.pdf"}),
        json!({"id": "doc2", "name": "Other"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "zzz")
        .await
        .expect("a listing without a match is no error");

    assert_eq!(result, without_matches(MatchStatus::NotFound));
    assert_eq!(
        serde_json::to_value(&result).expect("a match result serializes"),
        json!({"status": "not_found", "matches": []})
    );
    assert_eq!(listings(&fake), [FIRST_PAGE], "the dataset was listed once");
}

#[tokio::test]
async fn breaks_a_tie_by_numeric_update_times_of_the_listing() {
    let fake = serving(vec![
        json!({"id": "a", "name": "Report A", "update_time": 1_728_897_061_948_u64}),
        json!({"id": "b", "name": "report b", "update_time": 1_735_689_600_000_u64}),
        json!({"id": "c", "name": "REPORT C", "update_time": 1_735_689_600_000.5}),
        json!({"id": "d", "name": "Report D", "update_time": true}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "report")
        .await
        .expect("the fake answers");

    // All four are prefixes with an `update_time`; the highest number is first and the
    // boolean counts as the number 1.
    assert_eq!(
        names(&result),
        ["REPORT C", "report b", "Report A", "Report D"]
    );
}

#[tokio::test]
async fn breaks_a_tie_by_text_update_times_by_character_order() {
    let fake = serving(vec![
        json!({"id": "a", "name": "Report A", "update_time": "2025-01-02"}),
        json!({"id": "b", "name": "report b", "update_time": "2024-12-31"}),
        json!({"id": "c", "name": "REPORT C", "update_time": "abc"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "report")
        .await
        .expect("the fake answers");

    assert_eq!(names(&result), ["REPORT C", "Report A", "report b"]);
}

#[tokio::test]
async fn keeps_the_listing_order_between_two_missing_update_times() {
    let fake = serving(vec![
        json!({"id": "b", "name": "report two"}),
        json!({"id": "a", "name": "report one"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "report")
        .await
        .expect("the fake answers");

    assert_eq!(result.status, MatchStatus::MultipleMatches);
    assert_eq!(names(&result), ["report two", "report one"]);
    assert_eq!(result.document_id, Some(json!("b")));
}

#[tokio::test]
async fn gives_the_status_error_when_a_number_meets_a_text_update_time() {
    let fake = serving(vec![
        json!({"id": "a", "name": "report one", "update_time": 5}),
        json!({"id": "b", "name": "report two", "update_time": "5"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "report")
        .await
        .expect("a comparison that fails is no error of the call");

    assert_eq!(result, without_matches(MatchStatus::Error));
    assert_eq!(
        serde_json::to_value(&result).expect("a match result serializes"),
        json!({"status": "error", "matches": []})
    );
}

#[tokio::test]
async fn gives_the_status_error_when_a_number_meets_a_missing_update_time() {
    // 0 gives no points, so the two matches have the same score.
    let fake = serving(vec![
        json!({"id": "a", "name": "report one", "update_time": 0}),
        json!({"id": "b", "name": "report two"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "report")
        .await
        .expect("a comparison that fails is no error of the call");

    assert_eq!(result, without_matches(MatchStatus::Error));
}

#[tokio::test]
async fn gives_the_status_error_when_a_document_name_is_not_text() {
    let fake = serving(vec![
        json!({"id": "doc1", "name": "Notes.pdf"}),
        json!({"id": "doc2", "name": 5}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect("the listing succeeds");

    assert_eq!(result, without_matches(MatchStatus::Error));
}

#[tokio::test]
async fn leaves_out_documents_that_are_no_objects_or_have_no_name() {
    let fake = serving(vec![
        json!("Notes.pdf"),
        json!(null),
        json!({"id": "doc9"}),
        json!({"id": "doc1", "name": "Notes.pdf"}),
    ]);
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect("the fake answers");

    assert_eq!(result.status, MatchStatus::SingleMatch);
    assert_eq!(names(&result), ["Notes.pdf"]);
}

#[tokio::test]
async fn matches_what_the_listing_collected_before_a_page_with_a_code_other_than_0() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    let first =
        json!({"code": 0, "data": {"docs": [{"id": "doc1", "name": "Notes.pdf"}], "total": 2}});
    // The page with the code holds a document that would match.
    let second = json!({"code": 500, "message": "Database is down", "data": {"docs": [{"id": "doc2", "name": "Notes.pdf"}]}});
    fake.script("GET", DOCUMENTS, &[first, second]);

    let result = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect("a page with a code ends the listing and fails no call");

    assert_eq!(
        result.status,
        MatchStatus::SingleMatch,
        "only what was collected"
    );
    assert_eq!(names(&result), ["Notes.pdf"]);
    assert_eq!(listings(&fake), [FIRST_PAGE, "page=2&page_size=100"]);
}

#[tokio::test]
async fn reports_not_found_when_the_first_page_has_a_code_other_than_0() {
    // The listing logs the page and returns what it collected, nothing, as in v0.2.1.
    let fake = serving(vec![json!({"id": "doc1", "name": "Notes.pdf"})]);
    fake.send_code("GET", DOCUMENTS, 102, "No such dataset");
    let client = client(&fake.base_url());

    let result = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect("a page with a code fails no call");

    assert_eq!(result, without_matches(MatchStatus::NotFound));
}

#[tokio::test]
async fn fails_with_the_error_of_the_listing() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    // A status other than 200: the fake has no documents for `ds2`.
    let error = client
        .find_document_by_name("ds2", "notes")
        .await
        .expect_err("a status other than 200");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Not Found".to_owned())
    );

    // A body that is not JSON.
    fake.send_invalid_body("GET", DOCUMENTS);
    let error = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect_err("not JSON");
    assert_eq!(
        error,
        ToolError::Api("Invalid JSON response from RAGFlow API".to_owned())
    );

    // JSON that is not an object.
    fake.script("GET", DOCUMENTS, &[json!([])]);
    let error = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect_err("not an object");
    assert_eq!(
        error,
        ToolError::Api("Invalid response format from documents API".to_owned())
    );

    // A closed connection.
    fake.close_connection_on("GET", DOCUMENTS);
    let error = client
        .find_document_by_name("ds1", "notes")
        .await
        .expect_err("the connection is closed");
    assert!(
        matches!(
            &error,
            ToolError::Connection(detail)
                if detail.starts_with("Failed to connect to RAGFlow API: ")
        ),
        "{error}"
    );
}
