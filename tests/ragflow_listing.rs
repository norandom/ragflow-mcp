//! The dataset listing of the RAGFlow client against the fake (task 2.2).

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use serde_json::{Value, json};

use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
const DATASETS: &str = "/api/v1/datasets";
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
