//! The dataset and document listings of the RAGFlow client against the fake (tasks 2.2,
//! 2.3 and 2.7).

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use serde_json::{Value, json};

use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
const DATASETS: &str = "/api/v1/datasets";
/// The document listing of the demo dataset `ds1`.
const DOCUMENTS: &str = "/api/v1/datasets/ds1/documents";
/// The chunks of the demo document `doc1` of `ds1`.
const CHUNKS: &str = "/api/v1/datasets/ds1/documents/doc1/chunks";
/// The query string of the first page of a listing.
const FIRST_PAGE: &str = "page=1&page_size=100";

/// A client for the base URL, called with [`KEY`].
fn client(base_url: &str) -> RagflowClient {
    RagflowClient::new(base_url, KEY, None).expect("the client is built")
}

/// The datasets numbered `from` up to `to`: `Dataset {n}` with the ID `d{n}`.
fn datasets(from: usize, to: usize) -> Vec<Value> {
    (from..to)
        .map(|n| json!({"id": format!("d{n}"), "name": format!("Dataset {n}")}))
        .collect()
}

/// A page of the listing: `code` 0, the datasets and the `total` of the instance.
fn page(from: usize, to: usize, total: usize) -> Value {
    json!({"code": 0, "data": datasets(from, to), "total": total})
}

/// The empty result of a listing that collected nothing.
fn nothing() -> Value {
    json!({"code": 0, "data": [], "total": 0})
}

/// The query strings of the recorded requests to the dataset listing, oldest first.
fn queries(fake: &FakeRagflow) -> Vec<String> {
    fake.requests_to("GET", DATASETS)
        .into_iter()
        .map(|request| request.query.unwrap_or_default())
        .collect()
}

/// Documents numbered `from` up to `to`: `Document {n}.pdf` with the ID `doc{n}`.
fn documents(from: usize, to: usize) -> Vec<Value> {
    (from..to)
        .map(|n| json!({"id": format!("doc{n}"), "name": format!("Document {n}.pdf")}))
        .collect()
}

/// A page of the document listing: `code` 0 and the documents under `data.docs`, with
/// `data.total` when it is given.
fn document_page(from: usize, to: usize, total: Option<usize>) -> Value {
    match total {
        Some(total) => json!({"code": 0, "data": {"docs": documents(from, to), "total": total}}),
        None => json!({"code": 0, "data": {"docs": documents(from, to)}}),
    }
}

/// The result of a document listing that collected the documents: the shape of Table 1.
fn listed(documents: Vec<Value>) -> Value {
    let total = documents.len();
    json!({"code": 0, "data": {"docs": documents, "total": total}})
}

/// The query strings of the recorded requests to the document listing, oldest first.
fn document_queries(fake: &FakeRagflow) -> Vec<String> {
    fake.requests_to("GET", DOCUMENTS)
        .into_iter()
        .map(|request| request.query.unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn lists_the_instance_in_one_request_and_caches_its_datasets() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let result = client.list_datasets().await.expect("the fake answers");

    let demo = Instance::demo().datasets;
    assert_eq!(result, json!({"code": 0, "data": demo, "total": 2}));
    // The keys in the order of Table 1, and every dataset as received.
    let keys: Vec<&str> = result
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["code", "data", "total"]);
    assert_eq!(result["data"][0], Instance::demo().datasets[0]);
    assert_eq!(queries(&fake), [FIRST_PAGE]);
    assert_eq!(
        client.cache().get_dataset_id("Demo KB").as_deref(),
        Some("ds1")
    );
    assert_eq!(
        client.cache().get_dataset_id("legal").as_deref(),
        Some("ds2")
    );
}

#[tokio::test]
async fn stops_after_one_page_without_a_total() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    let first = json!({"code": 0, "data": [
        {"id": "dataset1", "name": "Test Dataset 1"},
        {"id": "dataset2", "name": "Quant Literature"},
        {"id": "dataset3", "name": "Test Dataset 3"},
    ]});
    fake.script("GET", DATASETS, &[first.clone(), page(3, 5, 5)]);

    let result = client.list_datasets().await.expect("the fake answers");

    assert_eq!(
        result,
        json!({"code": 0, "data": first["data"], "total": 3})
    );
    // A missing `total` is 0, so the listing ends after the first page.
    assert_eq!(queries(&fake), [FIRST_PAGE]);
    let cache = client.cache();
    assert_eq!(
        cache.get_dataset_id("Test Dataset 1").as_deref(),
        Some("dataset1")
    );
    assert_eq!(
        cache.get_dataset_id("quant literature").as_deref(),
        Some("dataset2")
    );
    assert_eq!(cache.get_dataset_id("Dataset 3"), None);
}

#[tokio::test]
async fn follows_the_pages_until_the_total_is_reached() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    // The instance answers 30 entries a page although 100 are asked for.
    fake.script(
        "GET",
        DATASETS,
        &[page(0, 30, 60), page(30, 60, 60), page(60, 90, 60)],
    );

    let result = client.list_datasets().await.expect("the fake answers");

    assert_eq!(result["total"], 60);
    let data = result["data"].as_array().expect("data is an array");
    assert_eq!(data.len(), 60);
    assert_eq!(data[0]["id"], "d0");
    assert_eq!(data[59]["id"], "d59");
    assert_eq!(
        queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"],
        "the third page is not asked for"
    );
}

#[tokio::test]
async fn stops_at_an_empty_page() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fake.script(
        "GET",
        DATASETS,
        &[page(0, 2, 5), page(0, 0, 5), page(2, 5, 5)],
    );

    let result = client.list_datasets().await.expect("the fake answers");

    assert_eq!(
        result,
        json!({"code": 0, "data": datasets(0, 2), "total": 2})
    );
    assert_eq!(queries(&fake), [FIRST_PAGE, "page=2&page_size=100"]);
}

#[tokio::test]
async fn stops_after_the_201st_page() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    // An instance that answers every page in full, with a `total` no listing can reach.
    fake.script("GET", DATASETS, &[page(0, 100, 1_000_000_000)]);

    let result = client.list_datasets().await.expect("the fake answers");

    let asked = queries(&fake);
    assert_eq!(asked.len(), 201, "pages 1 to 201 and no other");
    assert_eq!(asked[0], FIRST_PAGE);
    assert_eq!(asked[200], "page=201&page_size=100");
    assert_eq!(result["total"], 20_100);
    assert_eq!(result["data"].as_array().map(Vec::len), Some(20_100));
}

#[tokio::test]
async fn returns_what_was_collected_when_a_page_ends_the_listing_with_its_code() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fake.script(
        "GET",
        DATASETS,
        &[
            page(0, 2, 5),
            json!({"code": 102, "message": "No permission"}),
        ],
    );

    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");

    assert_eq!(
        result,
        json!({"code": 0, "data": datasets(0, 2), "total": 2})
    );
    assert_eq!(queries(&fake), [FIRST_PAGE, "page=2&page_size=100"]);
    assert_eq!(
        client.cache().get_dataset_id("Dataset 0").as_deref(),
        Some("d0")
    );

    // A `code` on the first page gives the empty result.
    fake.clear_requests();
    fake.send_code("GET", DATASETS, 100, "Dataset service is down");
    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");
    assert_eq!(result, nothing());
    assert_eq!(queries(&fake), [FIRST_PAGE]);
    assert_eq!(client.cache().stats().size, 2, "nothing was added");
}

#[tokio::test]
async fn returns_what_was_collected_when_the_data_is_not_an_array() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    for data in [
        json!({"id": "ds_finance", "name": "Finance 2024"}),
        json!(null),
        json!("ds_finance"),
        json!(5),
    ] {
        fake.script(
            "GET",
            DATASETS,
            &[json!({"code": 0, "data": data, "total": 1})],
        );
        fake.clear_requests();
        let result = client
            .list_datasets()
            .await
            .expect("a listing, not a failure");
        assert_eq!(result, nothing(), "data = {data}");
        assert_eq!(queries(&fake), [FIRST_PAGE], "data = {data}");
    }

    // A page without `data` is an empty page.
    fake.script("GET", DATASETS, &[json!({"code": 0, "total": 1})]);
    fake.clear_requests();
    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");
    assert_eq!(result, nothing());
    assert_eq!(queries(&fake), [FIRST_PAGE]);

    // After a good page, what that page collected comes back.
    fake.script(
        "GET",
        DATASETS,
        &[page(0, 2, 5), json!({"code": 0, "data": {}, "total": 5})],
    );
    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");
    assert_eq!(
        result,
        json!({"code": 0, "data": datasets(0, 2), "total": 2})
    );

    assert_eq!(
        client.cache().stats().size,
        2,
        "only the two datasets of the last listing"
    );
}

#[tokio::test]
async fn gives_an_empty_result_and_leaves_the_cache_for_a_page_without_a_code() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    // The response of scenario 18: datasets, but no `code`.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"data": [{"id": "ds_finance", "name": "Finance 2024"}]})],
    );

    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");

    assert_eq!(result, nothing());
    assert_eq!(queries(&fake), [FIRST_PAGE]);
    assert_eq!(client.cache().stats().size, 0, "the cache stays empty");

    // What was cached before an empty instance stays.
    let fake = FakeRagflow::serving(Instance::default());
    let client = RagflowClient::new(&fake.base_url(), KEY, None).expect("the client is built");
    client
        .cache()
        .set_datasets([("Legal".to_owned(), "ds_legal".to_owned())]);
    let result = client
        .list_datasets()
        .await
        .expect("a listing, not a failure");
    assert_eq!(result, nothing());
    assert_eq!(queries(&fake), [FIRST_PAGE]);
    let cache = client.cache();
    assert_eq!(cache.get_dataset_id("Legal").as_deref(), Some("ds_legal"));
    assert_eq!(cache.stats().size, 1);
}

#[tokio::test]
async fn fails_when_the_listing_response_is_not_an_object() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    for body in [json!([]), json!("text"), json!(5), json!(null)] {
        fake.script("GET", DATASETS, &[body]);
        fake.clear_requests();
        let error = client.list_datasets().await.expect_err("not an object");
        assert_eq!(
            error,
            ToolError::Api("Invalid response format from datasets API".to_owned())
        );
        assert_eq!(queries(&fake), [FIRST_PAGE]);
    }

    assert_eq!(
        client.cache().stats().size,
        0,
        "a failed listing caches nothing"
    );
}

#[tokio::test]
async fn fails_for_a_total_that_is_not_a_number() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": datasets(0, 1), "total": "1"})],
    );

    let error = client
        .list_datasets()
        .await
        .expect_err("a count cannot be compared with text");

    assert_eq!(
        error,
        ToolError::Api("Failed to list datasets: total is not a number".to_owned())
    );
    assert_eq!(
        error.tool_text(),
        "API Error: Failed to list datasets: total is not a number"
    );
    assert_eq!(
        client.cache().stats().size,
        0,
        "a failed listing caches nothing"
    );

    // Nothing is compared on an empty page, so its `total` does not matter.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": [], "total": "1"})],
    );
    let result = client.list_datasets().await.expect("an empty listing");
    assert_eq!(result, nothing());
}

#[tokio::test]
async fn fails_with_the_error_of_the_transport() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    fake.fail_with_status("GET", DATASETS, 500);
    let error = client
        .list_datasets()
        .await
        .expect_err("a status other than 200");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Internal Server Error".to_owned())
    );

    fake.send_invalid_body("GET", DATASETS);
    let error = client
        .list_datasets()
        .await
        .expect_err("a body that is not JSON");
    assert_eq!(
        error,
        ToolError::Api("Invalid JSON response from RAGFlow API".to_owned())
    );

    fake.close_connection_on("GET", DATASETS);
    let error = client
        .list_datasets()
        .await
        .expect_err("a closed connection");
    assert!(matches!(error, ToolError::Connection(_)), "{error:?}");

    assert_eq!(
        client.cache().stats().size,
        0,
        "a failed listing caches nothing"
    );
}

#[tokio::test]
async fn overwrites_the_entries_of_the_listing_and_keeps_the_others() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    client.cache().set_datasets([
        ("Demo KB".to_owned(), "stale-id".to_owned()),
        ("Old".to_owned(), "old-id".to_owned()),
    ]);

    client.list_datasets().await.expect("the fake answers");

    let cache = client.cache();
    assert_eq!(
        cache.get_dataset_id("Demo KB").as_deref(),
        Some("ds1"),
        "overwritten"
    );
    assert_eq!(
        cache.get_dataset_id("Legal").as_deref(),
        Some("ds2"),
        "added"
    );
    assert_eq!(
        cache.get_dataset_id("old").as_deref(),
        Some("old-id"),
        "kept"
    );
    assert_eq!(cache.stats().size, 3);
}

#[tokio::test]
async fn keeps_every_entry_and_caches_those_with_a_name_and_an_id_as_text() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    client
        .cache()
        .set_datasets([("Old".to_owned(), "old-id".to_owned())]);
    let entries = json!([
        {"id": "ds_finance", "name": "Finance 2024"},
        {"id": "ds_orphan"},
        {"name": "Nameless"},
        {"id": 7, "name": "Numeric ID"},
        {"id": "ds_none", "name": null},
        "a string in the list",
    ]);
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": entries.clone(), "total": 6})],
    );

    let result = client.list_datasets().await.expect("the fake answers");

    // The listing keeps every entry as received; the cache takes the valid ones only.
    assert_eq!(result, json!({"code": 0, "data": entries, "total": 6}));
    let cache = client.cache();
    assert_eq!(cache.stats().size, 2);
    assert_eq!(
        cache.get_dataset_id("finance 2024").as_deref(),
        Some("ds_finance")
    );
    assert_eq!(cache.get_dataset_id("old").as_deref(), Some("old-id"));

    // A listing without one valid name and ID leaves the cache as it was.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": [{"id": "ds_orphan"}, "text"], "total": 2})],
    );
    let result = client.list_datasets().await.expect("the fake answers");
    assert_eq!(result["total"], 2);
    assert_eq!(cache.stats().size, 2);
    assert_eq!(
        cache.get_dataset_id("finance 2024").as_deref(),
        Some("ds_finance")
    );

    // Of two datasets with one name, the later one wins, as in v0.2.1.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": [{"id": "a", "name": "Same"}, {"id": "b", "name": "Same"}]})],
    );
    client.list_datasets().await.expect("the fake answers");
    assert_eq!(cache.get_dataset_id("same").as_deref(), Some("b"));
}

#[tokio::test]
async fn lists_the_documents_of_a_dataset_in_one_request() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    let demo = Instance::demo().documents["ds1"].clone();
    assert_eq!(result, listed(demo.clone()));
    // The keys in the order of Table 1, and every document as received.
    let keys: Vec<&str> = result["data"]
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["docs", "total"]);
    assert_eq!(result["data"]["docs"][0], demo[0]);
    assert_eq!(document_queries(&fake), [FIRST_PAGE]);
}

#[tokio::test]
async fn stops_when_the_collected_documents_reach_the_total() {
    // The recorded case "two-pages": one document a page, and `total` 2 on both pages.
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[document_page(0, 1, Some(2)), document_page(1, 2, Some(2))],
    );
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 2)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"]
    );
}

#[tokio::test]
async fn follows_the_pages_of_the_instance_until_the_total_is_reached() {
    let mut instance = Instance::default();
    instance
        .documents
        .insert("ds1".to_owned(), documents(0, 150));
    let fake = FakeRagflow::serving(instance);
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 150)));
    // 100 documents on the first page and 50 on the second.
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"]
    );
}

#[tokio::test]
async fn reads_the_total_from_the_top_level_when_data_holds_none() {
    // The recorded case "total-at-the-top-level".
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[json!({"code": 0, "data": {"docs": documents(0, 1)}, "total": 1})],
    );
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 1)));
    assert_eq!(document_queries(&fake), [FIRST_PAGE]);
}

#[tokio::test]
async fn prefers_the_total_inside_data_over_the_top_level() {
    // v0.2.1 reads `data.total or total`.
    let fake = FakeRagflow::start();
    let both = |from: usize| json!({"code": 0, "data": {"docs": documents(from, from + 1), "total": 2}, "total": 1});
    fake.script("GET", DOCUMENTS, &[both(0), both(1)]);
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 2)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"]
    );
}

#[tokio::test]
async fn goes_on_to_an_empty_page_while_the_total_is_unknown() {
    // No `total` on any page (criterion 3.10): the empty third page ends the listing.
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[
            document_page(0, 1, None),
            document_page(1, 2, None),
            document_page(0, 0, None),
        ],
    );
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 2)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100", "page=3&page_size=100"]
    );
}

#[tokio::test]
async fn reads_a_total_of_zero_inside_data_as_the_total_of_the_top_level() {
    // v0.2.1 reads `data.total or total`, and 0 gives way.
    let with_top = |from: usize| json!({"code": 0, "data": {"docs": documents(from, from + 1), "total": 0}, "total": 2});
    let fake = FakeRagflow::start();
    fake.script("GET", DOCUMENTS, &[with_top(0), with_top(1)]);
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(documents(0, 2)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"]
    );

    // Without a `total` at the top level, 0 inside `data` is unknown: on to an empty page.
    let without_top = |from: usize, to: usize| json!({"code": 0, "data": {"docs": documents(from, to), "total": 0}});
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[without_top(0, 1), without_top(1, 2), without_top(0, 0)],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(documents(0, 2)));
    assert_eq!(document_queries(&fake).len(), 3);
}

#[tokio::test]
async fn reads_the_total_from_the_first_page_only() {
    // Criterion 3.9: the count is compared with the `total` of the first page, whatever a
    // later page says.
    let later =
        |from: usize| json!({"code": 0, "data": {"docs": documents(from, from + 1), "total": 1}});
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[
            document_page(0, 1, Some(3)),
            later(1),
            document_page(2, 3, Some(3)),
        ],
    );
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 3)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100", "page=3&page_size=100"]
    );
}

#[tokio::test]
async fn stops_after_the_1001st_page() {
    // One document a page and no `total`: only the page limit ends the listing.
    let pages: Vec<Value> = (0..1001).map(|n| document_page(n, n + 1, None)).collect();
    let fake = FakeRagflow::start();
    fake.script("GET", DOCUMENTS, &pages);
    let client = client(&fake.base_url());

    let result = client
        .list_documents("ds1")
        .await
        .expect("the fake answers");

    assert_eq!(result, listed(documents(0, 1001)));
    let queries = document_queries(&fake);
    assert_eq!(queries.len(), 1001);
    assert_eq!(queries[1000], "page=1001&page_size=100");
}

#[tokio::test]
async fn returns_what_was_collected_when_a_page_ends_the_document_listing_with_its_code() {
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[
            document_page(0, 1, Some(3)),
            // v0.2.1 stops at the code before it reads the documents of the page.
            json!({"code": 102, "message": "Dataset not found", "data": {"docs": documents(1, 3), "total": 3}}),
        ],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(documents(0, 1)));
    assert_eq!(
        document_queries(&fake),
        [FIRST_PAGE, "page=2&page_size=100"]
    );

    // The recorded case "page-ends-the-loop-with-a-code": nothing collected, under code 0.
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[json!({"code": 102, "message": "you don't own the dataset ds1"})],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(vec![]));
    assert_eq!(document_queries(&fake), [FIRST_PAGE]);
}

#[tokio::test]
async fn returns_what_was_collected_when_the_data_is_not_an_object() {
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[document_page(0, 1, Some(3)), json!({"code": 0, "data": []})],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(documents(0, 1)));

    // The recorded case "data-is-not-an-object": nothing collected.
    let fake = FakeRagflow::start();
    fake.script("GET", DOCUMENTS, &[json!({"code": 0, "data": []})]);
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(vec![]));
}

#[tokio::test]
async fn returns_what_was_collected_when_the_docs_are_not_an_array() {
    let not_a_list = json!({"code": 0, "data": {"docs": "Q4 2024 summary.docx"}});
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[document_page(0, 1, Some(3)), not_a_list.clone()],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(documents(0, 1)));

    // The recorded case "docs-is-not-a-list": nothing collected.
    let fake = FakeRagflow::start();
    fake.script("GET", DOCUMENTS, &[not_a_list]);
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(vec![]));
}

#[tokio::test]
async fn gives_the_empty_result_for_an_empty_dataset() {
    // The recorded case "empty-dataset".
    let fake = FakeRagflow::start();
    fake.script(
        "GET",
        DOCUMENTS,
        &[json!({"code": 0, "data": {"docs": [], "total": 0}})],
    );
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(vec![]));
    assert_eq!(document_queries(&fake), [FIRST_PAGE]);

    // A page without `data` at all is an empty page too, as v0.2.1 reads it.
    let fake = FakeRagflow::start();
    fake.script("GET", DOCUMENTS, &[json!({"code": 0})]);
    let result = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect("the fake answers");
    assert_eq!(result, listed(vec![]));
    assert_eq!(document_queries(&fake), [FIRST_PAGE]);
}

#[tokio::test]
async fn fails_when_the_document_listing_response_is_not_an_object() {
    for body in [json!([]), json!("documents")] {
        let fake = FakeRagflow::start();
        fake.script("GET", DOCUMENTS, &[body]);
        let error = client(&fake.base_url())
            .list_documents("ds1")
            .await
            .expect_err("not an object");
        assert_eq!(
            error,
            ToolError::Api("Invalid response format from documents API".to_owned())
        );
        assert_eq!(document_queries(&fake), [FIRST_PAGE]);
    }
}

#[tokio::test]
async fn fails_for_a_document_total_that_is_not_a_number() {
    // Inside `data` and at the top level: v0.2.1 can compare a count with neither.
    let pages = [
        json!({"code": 0, "data": {"docs": documents(0, 1), "total": "many"}}),
        json!({"code": 0, "data": {"docs": documents(0, 1)}, "total": [1]}),
    ];
    for page in pages {
        let fake = FakeRagflow::start();
        fake.script("GET", DOCUMENTS, &[page]);
        let error = client(&fake.base_url())
            .list_documents("ds1")
            .await
            .expect_err("not a number");
        assert_eq!(
            error,
            ToolError::Api("Failed to list documents: total is not a number".to_owned())
        );
        assert_eq!(document_queries(&fake), [FIRST_PAGE]);
    }
}

#[tokio::test]
async fn fails_with_the_error_of_the_transport_for_documents_and_chunks() {
    let fake = FakeRagflow::start();
    fake.fail_with_status("GET", DOCUMENTS, 500);
    let error = client(&fake.base_url())
        .list_documents("ds1")
        .await
        .expect_err("status 500");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Internal Server Error".to_owned())
    );

    // A dataset the instance does not hold answers 404 with a body.
    let error = client(&fake.base_url())
        .list_documents("ds9")
        .await
        .expect_err("unknown dataset");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Not Found".to_owned())
    );

    fake.send_invalid_body("GET", CHUNKS);
    let error = client(&fake.base_url())
        .get_document_chunks("ds1", "doc1")
        .await
        .expect_err("not JSON");
    assert_eq!(
        error,
        ToolError::Api("Invalid JSON response from RAGFlow API".to_owned())
    );
}

#[tokio::test]
async fn returns_the_chunks_of_a_document_as_received() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let result = client
        .get_document_chunks("ds1", "doc1")
        .await
        .expect("the fake answers");

    let demo = Instance::demo();
    assert_eq!(
        result,
        json!({
            "code": 0,
            "data": {
                "chunks": demo.chunks["ds1"]["doc1"],
                "doc": {"id": "doc1"},
                "total": 3,
            }
        })
    );
    // The keys of the documented answer, in their order, and no query string.
    let keys: Vec<&str> = result["data"]
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["chunks", "doc", "total"]);
    let requests = fake.requests_to("GET", CHUNKS);
    assert_eq!(requests.len(), 1);
    assert!(requests[0].query.is_none(), "no query string");
}

#[tokio::test]
async fn keeps_every_field_of_the_chunks() {
    // Fields that no documented shape holds, nested ones too, in the order they came in.
    let body = json!({
        "code": 0,
        "data": {
            "chunks": [
                {
                    "id": "chk_1",
                    "zeta_field": {"nested": [1, 2]},
                    "content": "Total revenue grew by 12 percent.",
                    "alpha_field": null,
                    "available": true,
                    "important_keywords": ["revenue"],
                    "positions": [1]
                }
            ],
            "doc": {"id": "doc1", "future_field": "kept"},
            "total": 1
        },
        "extra_top": {"kept": true}
    });
    let fake = FakeRagflow::start();
    fake.script("GET", CHUNKS, std::slice::from_ref(&body));
    let client = client(&fake.base_url());

    let result = client
        .get_document_chunks("ds1", "doc1")
        .await
        .expect("the fake answers");

    assert_eq!(result, body);
    // Serialized again, the answer is the text of the body: the field order is kept.
    assert_eq!(
        serde_json::to_string(&result).expect("JSON"),
        serde_json::to_string(&body).expect("JSON")
    );
}

#[tokio::test]
async fn returns_the_chunks_answer_whatever_its_shape() {
    // The recorded case "body-is-not-an-object": the tool that calls the client decides
    // what such a body means for the caller.
    let fake = FakeRagflow::start();
    fake.script("GET", CHUNKS, &[json!([])]);
    let result = client(&fake.base_url())
        .get_document_chunks("ds1", "doc1")
        .await
        .expect("the fake answers");
    assert_eq!(result, json!([]));
}

#[tokio::test]
async fn fails_the_call_when_the_chunks_answer_reports_a_code() {
    // The recorded case "error-body-returned-as-a-result": v0.2.1 returned the error body
    // as a result. The port fails the call with the message of RAGFlow (criteria 6.9 and
    // 8.10).
    let fake = FakeRagflow::start();
    fake.send_code("GET", CHUNKS, 102, "you don't own the document doc1");
    let error = client(&fake.base_url())
        .get_document_chunks("ds1", "doc1")
        .await
        .expect_err("RAGFlow reports an error");
    assert_eq!(
        error,
        ToolError::Api("RAGFlow returned code 102: you don't own the document doc1".to_owned())
    );
    assert_eq!(fake.requests_to("GET", CHUNKS).len(), 1);

    // A code of 0 in another writing is the answer of a call that worked.
    let body = json!({"code": 0.0, "data": {"chunks": [], "doc": {}, "total": 0}});
    let fake = FakeRagflow::start();
    fake.script("GET", CHUNKS, std::slice::from_ref(&body));
    let result = client(&fake.base_url())
        .get_document_chunks("ds1", "doc1")
        .await
        .expect("the code is 0");
    assert_eq!(result, body);
}
