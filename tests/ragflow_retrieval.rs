//! The retrieval of the RAGFlow client against the fake (tasks 2.6 and 2.7), and a replay of
//! the calls that v0.2.1's `ragflow_retrieval` tool made when `record_tool_text.py` recorded
//! them.

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::collections::BTreeMap;

use serde_json::{Value, json};

use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;
use ragflow_claude_mcp::ragflow::retrieval::RetrievalRequest;
use ragflow_claude_mcp::validation::{
    validate_dataset_ids, validate_document_name, validate_page, validate_page_size,
    validate_query, validate_similarity_threshold, validate_top_k,
};

const KEY: &str = "test-key-0123456789";
/// The document listing of the dataset `ds1`.
const DOCUMENTS: &str = "/api/v1/datasets/ds1/documents";
/// The query string of the first page of a listing.
const FIRST_PAGE: &str = "page=1&page_size=100";
/// The retrieval endpoint.
const RETRIEVAL: &str = "/api/v1/retrieval";
/// The default reranking model of v0.2.1.
const MODEL: &str = "rerank-multilingual-v3.0";
/// The keys of criterion 6.1, in their order.
const KEYS: [&str; 6] = [
    "question",
    "dataset_ids",
    "top_k",
    "similarity_threshold",
    "page",
    "page_size",
];
/// The calls of v0.2.1 to `ragflow_retrieval`, with the requests they made.
const RECORDED: &str = include_str!("fixtures/v0.2.1/ragflow_retrieval.json");
/// The answers of RAGFlow the recording ran against: the response set of the Python suite.
const RESPONSES: &str = include_str!("fixtures/ragflow/documented_v1x.json");
/// The answer of RAGFlow to a reranked retrieval whose rerank model has a base URL without
/// a protocol.
const FAILED_RERANK: &str = include_str!("fixtures/ragflow/retrieval_rerank_failed.json");
/// The failure bodies that the HTTP API reference of RAGFlow documents, sent with HTTP 200.
const ERRORS: &str = include_str!("fixtures/ragflow/documented_v1x_errors.json");
/// The hint of criterion 6.13, for `MODEL`.
const HINT: &str = "Check the base URL of rerank model 'rerank-multilingual-v3.0' in RAGFlow: it must start with http:// or https://.";

/// A client of the fake without a default reranking model.
fn client(base_url: &str) -> RagflowClient {
    RagflowClient::new(base_url, KEY, None).expect("the client is built")
}

/// A client of the fake that reranks with `MODEL` when a retrieval asks for it.
fn reranking_client(base_url: &str) -> RagflowClient {
    client(base_url).with_default_rerank(Some(MODEL.to_owned()))
}

/// An answer of RAGFlow to a retrieval: two passages.
fn answer() -> Value {
    json!({
        "code": 0,
        "data": {
            "total": 2,
            "chunks": [
                {"id": "chk_1", "document_id": "doc1", "content": "Passage 1: Müller café",
                 "similarity": 0.9669436601210759},
                {"id": "chk_2", "document_id": "doc1", "content": "Passage 2",
                 "similarity": 0.87},
            ],
            "doc_aggs": {},
        },
    })
}

/// A document with an ID, a name and an `update_time`.
fn document(id: &str, name: &str, update_time: i64) -> Value {
    json!({"id": id, "name": name, "update_time": update_time})
}

/// A fake that serves the documents of the dataset `ds1` and answers a retrieval with
/// `answer`.
fn serving(documents: Vec<Value>, answer: &Value) -> FakeRagflow {
    let fake = FakeRagflow::serving(Instance {
        documents: BTreeMap::from([("ds1".to_owned(), documents)]),
        ..Instance::default()
    });
    fake.script("POST", RETRIEVAL, std::slice::from_ref(answer));
    fake
}

/// A retrieval over `ds1` with the question of the recorded calls.
fn a_request() -> RetrievalRequest {
    RetrievalRequest::new(vec!["ds1".to_owned()], "What is the revenue?".to_owned())
}

/// The keys of an object, in their order.
fn keys(value: &Value) -> Vec<String> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect()
}

/// The keys of criterion 6.1, in their order, and `extra` after them.
fn keys_with(extra: &[&str]) -> Vec<String> {
    KEYS.iter()
        .chain(extra.iter())
        .map(|key| (*key).to_owned())
        .collect()
}

/// The JSON bodies of the retrievals the fake recorded, oldest first.
fn bodies(fake: &FakeRagflow) -> Vec<Value> {
    fake.requests_to("POST", RETRIEVAL)
        .into_iter()
        .map(|request| request.body_json().expect("the body is JSON"))
        .collect()
}

/// The first body of a retrieval, and its keys in their order.
fn first_body(fake: &FakeRagflow) -> Value {
    let bodies = bodies(fake);
    assert_eq!(bodies.len(), 1, "one retrieval was sent");
    bodies.into_iter().next().expect("one body")
}

#[tokio::test]
async fn sends_the_defaults_of_table_3_in_the_fixed_order() {
    let fake = serving(vec![], &answer());

    let result = client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect("the retrieval answers");

    let body = first_body(&fake);
    assert_eq!(keys(&body), KEYS);
    assert_eq!(
        body,
        json!({
            "question": "What is the revenue?",
            "dataset_ids": ["ds1"],
            "top_k": 1024,
            "similarity_threshold": 0.2,
            "page": 1,
            "page_size": 10,
        })
    );
    // One request, and no listing: nothing is asked for beyond the retrieval.
    let sent = fake.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].path, RETRIEVAL);
    assert_eq!(sent[0].query, None);
    assert_eq!(sent[0].header("content-type"), Some("application/json"));
    assert_eq!(
        result,
        answer(),
        "the answer as received, with nothing added"
    );
}

#[tokio::test]
async fn sends_the_arguments_it_was_given_and_both_datasets() {
    let fake = serving(vec![], &answer());
    let mut request = RetrievalRequest::new(
        vec!["ds1".to_owned(), "ds2".to_owned()],
        "What is the revenue?".to_owned(),
    );
    request.top_k = 30;
    request.similarity_threshold = 0.5;
    request.page = 2;
    request.page_size = 5;

    client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    let body = first_body(&fake);
    assert_eq!(keys(&body), KEYS);
    assert_eq!(
        body,
        json!({
            "question": "What is the revenue?",
            "dataset_ids": ["ds1", "ds2"],
            "top_k": 30,
            "similarity_threshold": 0.5,
            "page": 2,
            "page_size": 5,
        })
    );
}

#[tokio::test]
async fn sends_a_threshold_of_zero_as_zero() {
    let fake = serving(vec![], &answer());
    let mut request = a_request();
    request.similarity_threshold = 0.0;

    client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    // Approved change 8.2: v0.2.1 sends the default, 0.2.
    assert_eq!(first_body(&fake)["similarity_threshold"], json!(0.0));
}

#[tokio::test]
async fn adds_rerank_id_only_for_true_with_a_model() {
    // True, with a model: the model follows the six keys.
    let fake = serving(vec![], &answer());
    let mut request = a_request();
    request.use_rerank = true;
    reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");
    let body = first_body(&fake);
    assert_eq!(keys(&body), keys_with(&["rerank_id"]));
    assert_eq!(body["rerank_id"], MODEL);

    // False, with a model: nothing.
    let fake = serving(vec![], &answer());
    reranking_client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect("the retrieval answers");
    assert_eq!(keys(&first_body(&fake)), KEYS);
    // True, without a model: the call fails before a request, see
    // `refuses_reranking_without_a_model_before_any_request`.
}

#[tokio::test]
async fn refuses_reranking_without_a_model_before_any_request() {
    // Criterion 6.10, approved change 8.11: v0.2.1 sends the retrieval without `rerank_id`
    // (the recorded case "rerank-without-a-model", which sets the model to empty text). A
    // document name would be resolved first, so the request asks for one: nothing is sent.
    let documents = vec![document("doc1", "Revenue notes.pdf", 1)];
    for default_rerank in [None, Some(String::new())] {
        let fake = serving(documents.clone(), &answer());
        let mut request = a_request();
        request.use_rerank = true;
        request.document_name = Some("Revenue notes.pdf".to_owned());
        let error = client(&fake.base_url())
            .with_default_rerank(default_rerank)
            .retrieval_query(&request)
            .await
            .expect_err("reranking needs a model");
        assert_eq!(
            error,
            ToolError::Configuration(
                "RAGFLOW_DEFAULT_RERANK is not set; set it to a rerank model configured in RAGFlow"
                    .to_owned()
            )
        );
        assert!(fake.requests().is_empty(), "no listing and no retrieval");
    }
}

#[tokio::test]
async fn refuses_reranking_for_another_page_before_any_request() {
    // Criterion 6.11, approved change 8.11: v0.2.1 sends the retrieval for page 2 (the
    // recorded case "rerank-with-page-two").
    let fake = serving(vec![], &answer());
    let mut request = a_request();
    request.use_rerank = true;
    request.page = 2;
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("reranking needs page 1");
    assert_eq!(
        error,
        ToolError::Validation("Reranking supports page 1 only".to_owned())
    );
    assert!(bodies(&fake).is_empty(), "no retrieval is sent");

    // Without reranking, the page is asked for as before.
    let fake = serving(vec![], &answer());
    let mut request = a_request();
    request.page = 2;
    reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");
    assert_eq!(first_body(&fake)["page"], json!(2));

    // Both refusals hold for a call without a model and for page 2: the missing model is
    // reported, as criterion 6.10 comes before criterion 6.11.
    let fake = serving(vec![], &answer());
    request.use_rerank = true;
    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("reranking needs a model");
    assert_eq!(
        error,
        ToolError::Configuration(
            "RAGFLOW_DEFAULT_RERANK is not set; set it to a rerank model configured in RAGFlow"
                .to_owned()
        )
    );
    assert!(fake.requests().is_empty(), "no retrieval is sent");
}

#[tokio::test]
async fn sends_rerank_candidates_count_for_a_large_page() {
    // Criterion 6.12, approved change 8.12: v0.2.1 sends nothing, and RAGFlow rejects the
    // call with its default of 64 candidates (the recorded case "rerank-with-a-large-page",
    // with 100 there). A reranked answer that worked passes through as received.
    let fake = serving(vec![], &answer());
    let mut request = a_request();
    request.use_rerank = true;
    request.page_size = 80;
    let result = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("a working reranked response passes through");
    assert_eq!(result, answer());
    let body = first_body(&fake);
    assert_eq!(
        keys(&body),
        keys_with(&["rerank_id", "rerank_candidates_count"])
    );
    assert_eq!(body["rerank_candidates_count"], json!(80));

    // 64 is the default of RAGFlow, and a large page without reranking is not reranked.
    for (use_rerank, page_size, expected) in [
        (true, 64, keys_with(&["rerank_id"])),
        (
            false,
            80,
            KEYS.iter().map(|key| (*key).to_owned()).collect(),
        ),
    ] {
        let fake = serving(vec![], &answer());
        let mut request = a_request();
        request.use_rerank = use_rerank;
        request.page_size = page_size;
        reranking_client(&fake.base_url())
            .retrieval_query(&request)
            .await
            .expect("the retrieval answers");
        assert_eq!(
            keys(&first_body(&fake)),
            expected,
            "rerank {use_rerank}, page_size {page_size}"
        );
    }
}

#[tokio::test]
async fn fails_the_call_when_the_answer_reports_a_code() {
    // Criterion 6.9, approved change 8.10: v0.2.1 returns the error body as a result (the
    // recorded case "error-body-returned-as-a-result", against the documented failure
    // bodies of the response set).
    let fake = fake_with_responses(ERRORS);
    let error = client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect_err("RAGFlow reports an error");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow returned code 102: `dataset_ids` is required.".to_owned())
    );

    // A code of 0 in another writing, and an answer without a code, are results as before.
    for answer in [
        json!({"code": 0.0, "data": {"chunks": [], "total": 0}}),
        json!({"data": {"chunks": [], "total": 0}}),
    ] {
        let fake = FakeRagflow::start();
        fake.script("POST", RETRIEVAL, std::slice::from_ref(&answer));
        let result = client(&fake.base_url())
            .retrieval_query(&a_request())
            .await
            .expect("the code is not other than 0");
        assert_eq!(result, answer);
    }
}

#[tokio::test]
async fn fails_a_reranked_call_on_the_reported_failure_and_ends_with_the_hint() {
    // Criteria 6.9, 6.13 and 6.14; approved change 8.10. The answer is the response set
    // `retrieval_rerank_failed.json`: the rerank model has a base URL without a protocol
    // (the recorded case "rerank-with-a-model-and-a-failed-call").
    let fake = fake_with_responses(FAILED_RERANK);
    let mut request = a_request();
    request.use_rerank = true;
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the rerank model cannot be called");
    assert_eq!(
        error,
        ToolError::Api(format!(
            "RAGFlow returned code 100: UnsupportedProtocol('Request URL is missing an 'http://' or 'https://' protocol.') {HINT}"
        ))
    );
    // One retrieval, with the model: a failed reranked call is not retried without it.
    let sent = bodies(&fake);
    assert_eq!(sent.len(), 1, "no second request after a failed rerank");
    assert_eq!(keys(&sent[0]), keys_with(&["rerank_id"]));

    // The wording of another HTTP client gets the hint too.
    let fake = FakeRagflow::start();
    fake.send_code("POST", RETRIEVAL, 100, "InvalidURL('No scheme supplied')");
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the rerank model cannot be called");
    assert_eq!(
        error,
        ToolError::Api(format!(
            "RAGFlow returned code 100: InvalidURL('No scheme supplied') {HINT}"
        ))
    );

    // A call that was not reranked gets the message without the hint: only a reranked
    // call is about the rerank model.
    let fake = fake_with_responses(FAILED_RERANK);
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect_err("RAGFlow reports an error");
    assert_eq!(
        error,
        ToolError::Api(
            "RAGFlow returned code 100: UnsupportedProtocol('Request URL is missing an 'http://' or 'https://' protocol.')"
                .to_owned()
        )
    );

    // A reranked call whose message is about something else gets no hint either, ...
    let fake = fake_with_responses(ERRORS);
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("RAGFlow reports an error");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow returned code 102: `dataset_ids` is required.".to_owned())
    );

    // ... nor one whose message is not text, which comes as JSON.
    let fake = FakeRagflow::start();
    fake.script(
        "POST",
        RETRIEVAL,
        &[json!({"code": 100, "message": {"error": "No scheme supplied"}})],
    );
    let error = reranking_client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("RAGFlow reports an error");
    assert_eq!(
        error,
        ToolError::Api(r#"RAGFlow returned code 100: {"error":"No scheme supplied"}"#.to_owned())
    );
}

#[tokio::test]
async fn sends_nothing_of_a_filter_for_an_empty_document_name() {
    let fake = serving(vec![document("doc1", "Revenue notes.pdf", 1)], &answer());
    let mut request = a_request();
    request.document_name = Some(String::new());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    assert!(
        fake.requests_to("GET", DOCUMENTS).is_empty(),
        "the documents are not listed"
    );
    assert_eq!(keys(&first_body(&fake)), KEYS, "no document_ids");
    assert_eq!(result, answer(), "no metadata");
}

#[tokio::test]
async fn filters_to_the_best_match_after_resolving_the_name_in_the_first_dataset() {
    let documents = vec![
        document("d1", "Annual report.pdf", 1_704_067_200_000),
        document("d2", "Q4 2024 summary.docx", 1_735_689_600_000),
        document("d3", "Q4 2024 summary.pdf", 1_728_897_061_948),
        document("d4", "Other.pdf", 1_700_000_000_000),
    ];
    let fake = serving(documents, &answer());
    let mut request = RetrievalRequest::new(
        vec!["ds1".to_owned(), "ds2".to_owned()],
        "What is the revenue?".to_owned(),
    );
    request.document_name = Some("Summary".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    // The name is resolved in the first dataset only, with one listing.
    let listings = fake.requests_to("GET", DOCUMENTS);
    assert_eq!(listings.len(), 1, "one listing, of the first dataset");
    assert_eq!(listings[0].query.as_deref(), Some(FIRST_PAGE));
    assert_eq!(fake.requests().len(), 2, "the listing and the retrieval");
    let body = first_body(&fake);
    assert_eq!(keys(&body), keys_with(&["document_ids"]));
    // Both matches hold the name and the year 2024; the later `update_time` is the best.
    assert_eq!(body["document_ids"], json!(["d2"]));
    assert_eq!(
        result["metadata"]["document_filtering"],
        json!({
            "status": "multiple_matches",
            "document_id": "d2",
            "document_name": "Q4 2024 summary.docx",
            "matches": [
                {"id": "d2", "name": "Q4 2024 summary.docx", "score": 35.1, "size": 0,
                 "create_time": "", "update_time": 1_735_689_600_000_i64},
                {"id": "d3", "name": "Q4 2024 summary.pdf", "score": 35.1, "size": 0,
                 "create_time": "", "update_time": 1_728_897_061_948_i64},
            ],
        })
    );
    // `metadata` is added at the end of the answer; the rest is as received.
    assert_eq!(keys(&result), ["code", "data", "metadata"]);
    let mut rest = result.clone();
    rest.as_object_mut()
        .expect("an object")
        .shift_remove("metadata");
    assert_eq!(rest, answer());
}

#[tokio::test]
async fn filters_to_the_only_match() {
    let documents = vec![
        document("doc1", "Revenue notes.pdf", 1),
        document("doc2", "Other.pdf", 2),
    ];
    let fake = serving(documents, &answer());
    let mut request = a_request();
    request.document_name = Some("NOTES".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    assert_eq!(first_body(&fake)["document_ids"], json!(["doc1"]));
    assert_eq!(
        result["metadata"]["document_filtering"],
        json!({
            "status": "single_match",
            "document_id": "doc1",
            "document_name": "Revenue notes.pdf",
            "matches": [
                {"id": "doc1", "name": "Revenue notes.pdf", "score": 30.1, "size": 0,
                 "create_time": "", "update_time": 1},
            ],
        })
    );
}

#[tokio::test]
async fn sends_no_document_ids_and_still_the_match_result_when_no_document_matches() {
    // No document matches.
    let fake = serving(vec![document("doc1", "Other.pdf", 1)], &answer());
    let mut request = a_request();
    request.document_name = Some("missing".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    assert_eq!(keys(&first_body(&fake)), KEYS, "no document_ids");
    assert_eq!(
        result["metadata"]["document_filtering"],
        json!({"status": "not_found", "matches": []})
    );

    // The matching fails: no filter either, and the failure under the metadata.
    let fake = serving(vec![json!({"id": "doc1", "name": 7})], &answer());
    let mut request = a_request();
    request.document_name = Some("missing".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    assert_eq!(keys(&first_body(&fake)), KEYS, "no document_ids");
    assert_eq!(
        result["metadata"]["document_filtering"],
        json!({"status": "error", "matches": []})
    );
}

#[tokio::test]
async fn fails_before_a_retrieval_when_the_best_match_has_no_text_id() {
    // Approved change 8.22: v0.2.1 fails with the text of a Python type error.
    // One match, and the document has no ID.
    let documents = vec![
        json!({"name": "Revenue notes.pdf", "update_time": 1}),
        document("doc2", "Other.pdf", 2),
    ];
    let fake = serving(documents, &answer());
    let mut request = a_request();
    request.document_name = Some("NOTES".to_owned());

    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the matched document has no ID");

    assert_eq!(
        error,
        ToolError::Other(
            "Document 'Revenue notes.pdf' in dataset ds1 has no text ID to filter on".to_owned()
        )
    );
    assert_eq!(fake.requests_to("GET", DOCUMENTS).len(), 1, "one listing");
    assert!(bodies(&fake).is_empty(), "no retrieval is sent");

    // Several matches, and the best one has a number as its ID.
    let documents = vec![
        json!({"id": 7, "name": "Q4 2024 summary.docx", "update_time": 2}),
        document("d3", "Q4 2024 summary.pdf", 1),
    ];
    let fake = serving(documents, &answer());
    let mut request = a_request();
    request.document_name = Some("Summary".to_owned());

    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the best match has a number as its ID");

    assert_eq!(
        error,
        ToolError::Other(
            "Document 'Q4 2024 summary.docx' in dataset ds1 has no text ID to filter on".to_owned()
        )
    );
    assert_eq!(fake.requests_to("GET", DOCUMENTS).len(), 1, "one listing");
    assert!(bodies(&fake).is_empty(), "no retrieval is sent");

    // Only the best match filters: a number as the ID of another match changes nothing.
    let documents = vec![
        document("d2", "Q4 2024 summary.docx", 2),
        json!({"id": 7, "name": "Q4 2024 summary.pdf", "update_time": 1}),
    ];
    let fake = serving(documents, &answer());
    let mut request = a_request();
    request.document_name = Some("Summary".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the best match has an ID that is text");

    assert_eq!(first_body(&fake)["document_ids"], json!(["d2"]));
    assert_eq!(
        result["metadata"]["document_filtering"]["status"],
        "multiple_matches"
    );
}

#[tokio::test]
async fn keeps_the_metadata_of_the_answer_and_puts_the_filter_into_it() {
    let answer = json!({
        "code": 0,
        "metadata": {"deepening": {"level": 0}},
        "data": {"total": 0, "chunks": []},
    });
    let fake = serving(vec![document("doc1", "Notes.pdf", 1)], &answer);
    let mut request = a_request();
    request.document_name = Some("notes".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval answers");

    assert_eq!(
        keys(&result),
        ["code", "metadata", "data"],
        "`metadata` keeps its place"
    );
    assert_eq!(
        keys(&result["metadata"]),
        ["deepening", "document_filtering"]
    );
    assert_eq!(result["metadata"]["deepening"], json!({"level": 0}));
    assert_eq!(
        result["metadata"]["document_filtering"]["status"],
        "single_match"
    );
}

#[tokio::test]
async fn fails_with_the_error_of_the_listing_and_sends_no_retrieval() {
    // An API error of the listing.
    let fake = serving(vec![], &answer());
    fake.fail_with_status("GET", DOCUMENTS, 500);
    let mut request = a_request();
    request.document_name = Some("notes".to_owned());

    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the listing fails");

    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Internal Server Error".to_owned())
    );
    assert!(bodies(&fake).is_empty(), "no retrieval is sent");

    // A connection error of the listing.
    let fake = serving(vec![], &answer());
    fake.close_connection_on("GET", DOCUMENTS);
    let mut request = a_request();
    request.document_name = Some("notes".to_owned());

    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("the listing fails");

    assert!(
        matches!(error, ToolError::Connection(ref text) if text.starts_with("Failed to connect to RAGFlow API: ")),
        "a connection error, got {error:?}"
    );
    assert!(bodies(&fake).is_empty(), "no retrieval is sent");
}

#[tokio::test]
async fn goes_on_without_a_filter_when_the_listing_reports_a_code() {
    let fake = serving(vec![], &answer());
    fake.send_code("GET", DOCUMENTS, 102, "No such dataset");
    let mut request = a_request();
    request.document_name = Some("notes".to_owned());

    let result = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect("the retrieval goes on");

    assert_eq!(keys(&first_body(&fake)), KEYS, "no filter");
    assert_eq!(
        result["metadata"]["document_filtering"],
        json!({"status": "not_found", "matches": []})
    );
}

#[tokio::test]
async fn fails_when_the_answer_is_json_but_no_object() {
    let fake = FakeRagflow::serving(Instance::default());
    fake.script(
        "POST",
        RETRIEVAL,
        &[json!([]), json!("text"), json!(7), Value::Null],
    );

    for shown in ["[]", "\"text\"", "7", "null"] {
        let error = client(&fake.base_url())
            .retrieval_query(&a_request())
            .await
            .expect_err("the answer is no object");
        assert_eq!(
            error,
            ToolError::Api("Invalid response format from RAGFlow API".to_owned()),
            "the answer {shown}"
        );
    }
}

#[tokio::test]
async fn fails_when_the_metadata_of_the_answer_is_not_an_object() {
    let answer = json!({"code": 0, "metadata": "none"});
    let fake = serving(vec![document("doc1", "Notes.pdf", 1)], &answer);
    let mut request = a_request();
    request.document_name = Some("notes".to_owned());

    let error = client(&fake.base_url())
        .retrieval_query(&request)
        .await
        .expect_err("`metadata` is no object");

    assert_eq!(
        error,
        ToolError::Api(
            "Retrieval query failed: metadata of the answer is not an object".to_owned()
        )
    );
}

#[tokio::test]
async fn passes_the_failures_of_the_transport_through() {
    let fake = FakeRagflow::serving(Instance::default());
    fake.fail_with_status("POST", RETRIEVAL, 503);

    let error = client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect_err("the status is not 200");

    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Service Unavailable".to_owned())
    );

    let fake = FakeRagflow::serving(Instance::default());
    fake.send_invalid_body("POST", RETRIEVAL);

    let error = client(&fake.base_url())
        .retrieval_query(&a_request())
        .await
        .expect_err("the answer is not JSON");

    assert_eq!(
        error,
        ToolError::Api("Invalid JSON response from RAGFlow API".to_owned())
    );
}

/// The request that a handler of v0.2.1 hands to `retrieval_query` for these arguments:
/// the defaults of Table 3, and for an argument that is given what the validators of the
/// port return, as the validators of v0.2.1 do.
fn request_from(arguments: &Value) -> RetrievalRequest {
    let mut request = RetrievalRequest::new(
        validate_dataset_ids(&arguments["dataset_ids"]).expect("the IDs are valid"),
        validate_query(&arguments["query"]).expect("the query is valid"),
    );
    if let Some(page) = arguments.get("page") {
        request.page = validate_page(page).expect("the page is valid");
    }
    if let Some(page_size) = arguments.get("page_size") {
        request.page_size = validate_page_size(page_size).expect("the page size is valid");
    }
    if let Some(threshold) = arguments.get("similarity_threshold") {
        request.similarity_threshold =
            validate_similarity_threshold(threshold).expect("the threshold is valid");
    }
    if let Some(top_k) = arguments.get("top_k") {
        request.top_k = validate_top_k(top_k).expect("top_k is valid");
    }
    // The handler reads `use_rerank` as true only for the JSON value true.
    request.use_rerank = arguments.get("use_rerank") == Some(&Value::Bool(true));
    // A name that is empty is not validated and acts like an absent one; a blank one
    // validates to empty text, which sends no filter either.
    if let Some(name) = arguments
        .get("document_name")
        .filter(|name| name.as_str().is_some_and(|text| !text.is_empty()))
    {
        request.document_name = Some(validate_document_name(name).expect("the name is valid"));
    }
    request
}

/// A fake that answers as the response set does: the replies of a route in turn, the
/// last one to every further request.
fn fake_with_responses(responses: &str) -> FakeRagflow {
    let responses: Value = serde_json::from_str(responses).expect("the response set is JSON");
    let fake = FakeRagflow::serving(Instance::default());
    let mut routes: Vec<(String, String, Vec<Value>)> = Vec::new();
    for route in responses["routes"].as_array().expect("the routes") {
        let method = route["method"].as_str().expect("a method").to_owned();
        let path = route["path"].as_str().expect("a path").to_owned();
        match routes
            .iter_mut()
            .find(|(m, p, _)| *m == method && *p == path)
        {
            Some((_, _, bodies)) => bodies.push(route["body"].clone()),
            None => routes.push((method, path, vec![route["body"].clone()])),
        }
    }
    for (method, path, bodies) in &routes {
        fake.script(method, path, bodies);
    }
    fake
}

#[tokio::test]
async fn answers_what_v0_2_1_answered() {
    let cases: Vec<Value> = serde_json::from_str(RECORDED).expect("the recorded calls are JSON");
    assert!(cases.len() >= 19, "a case was lost: {}", cases.len());
    let mut replayed = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().expect("a case has a name");
        // A case with an approved difference is not replayed here: the rerank handling of
        // the port has a test of its own for criteria 8.10 to 8.12, and the other
        // differences are for the tool layer; deepening is a module of its own.
        if case.get("difference").is_some() || case["arguments"].get("deepening_level").is_some() {
            continue;
        }

        // v0.2.1 reranks with its default model unless the setup of the case says otherwise.
        let fake = fake_with_responses(RESPONSES);
        let model = case["setup"]["default_rerank"]
            .as_str()
            .filter(|model| !model.is_empty())
            .unwrap_or(MODEL)
            .to_owned();
        let client = client(&fake.base_url()).with_default_rerank(Some(model));

        let result = client
            .retrieval_query(&request_from(&case["arguments"]))
            .await
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));

        let recorded: Value = serde_json::from_str(case["text"].as_str().expect("the tool text"))
            .expect("the tool text is JSON");
        assert_eq!(result, recorded, "{name}: the answer");

        let sent = fake.requests();
        let expected = case["requests"].as_array().expect("the requests");
        assert_eq!(
            sent.len(),
            expected.len(),
            "{name}: as many requests as v0.2.1 sent"
        );
        for (sent, expected) in sent.iter().zip(expected) {
            assert_eq!(
                sent.method,
                expected["method"].as_str().unwrap_or_default(),
                "{name}"
            );
            assert_eq!(
                sent.path,
                expected["path"].as_str().unwrap_or_default(),
                "{name}"
            );
            assert_eq!(
                sent.query.as_deref().unwrap_or(""),
                expected["query"].as_str().unwrap_or(""),
                "{name}: the query string"
            );
            if let Some(body) = expected.get("body") {
                let sent_body = sent.body_json().expect("the body is JSON");
                assert_eq!(sent_body, *body, "{name}: the body");
                assert_eq!(
                    keys(&sent_body),
                    keys(body),
                    "{name}: the keys in the order of v0.2.1"
                );
            }
        }
        replayed.push(name.to_owned());
    }
    assert_eq!(
        replayed,
        [
            "defaults",
            "explicit-arguments-and-two-datasets",
            "query-cleaned",
            "document-filter-with-one-match",
            "document-filter-with-several-matches",
            "document-filter-with-equal-matches",
            "document-filter-without-a-match",
            "document-filter-with-an-empty-name",
            "document-filter-with-a-blank-name",
            "rerank-with-a-model",
        ],
        "every recorded call without an approved difference"
    );
}
