//! The dataset name resolution of the RAGFlow client against the fake (task 2.4).

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use serde_json::{Value, json};

use fake_ragflow::{FakeRagflow, Instance};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
const DATASETS: &str = "/api/v1/datasets";

/// A client for the base URL, called with [`KEY`].
fn client(base_url: &str) -> RagflowClient {
    RagflowClient::new(base_url, KEY, None).expect("the client is built")
}

/// Fills the dataset cache of the client with the datasets the fake serves now, and forgets
/// the request that took.
async fn fill_the_cache(client: &RagflowClient, fake: &FakeRagflow) {
    client.list_datasets().await.expect("the fake answers");
    fake.clear_requests();
}

/// The query strings of the recorded dataset listings, oldest first.
fn listings(fake: &FakeRagflow) -> Vec<String> {
    fake.requests_to("GET", DATASETS)
        .into_iter()
        .map(|request| request.query.unwrap_or_default())
        .collect()
}

/// The names as a list of text, as the tool layer passes it.
fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// The name and the cached names of a not-found error.
fn not_found(error: &ToolError) -> (&str, &[String]) {
    let ToolError::DatasetNotFound { name, available } = error else {
        panic!("a not-found error, got {error:?}");
    };
    (name, available)
}

/// An instance with the datasets given as `(id, name)`, and nothing else.
fn instance(datasets: &[(&str, &str)]) -> Instance {
    Instance {
        datasets: entries(datasets),
        ..Instance::default()
    }
}

/// A page of the dataset listing that holds the datasets given as `(id, name)`.
fn page(datasets: &[(&str, &str)]) -> Value {
    json!({"code": 0, "data": entries(datasets), "total": datasets.len()})
}

/// The datasets given as `(id, name)`, as the listing returns them.
fn entries(datasets: &[(&str, &str)]) -> Vec<Value> {
    datasets
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect()
}

#[tokio::test]
async fn finds_a_cached_dataset_by_its_exact_name_without_a_request() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;

    let dataset_id = client
        .find_dataset_by_name("Demo KB")
        .await
        .expect("the name is cached");

    assert_eq!(
        dataset_id, "ds1",
        "the ID of the dataset with that exact name"
    );
    assert!(listings(&fake).is_empty(), "a cached name costs no request");
}

#[tokio::test]
async fn finds_a_cached_dataset_in_any_letter_case() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;

    let dataset_id = client
        .find_dataset_by_name("dEmO kb")
        .await
        .expect("the cache pays no attention to letter case");
    assert_eq!(dataset_id, "ds1", "the name in other letters");

    let dataset_id = client
        .find_dataset_by_name("LEGAL")
        .await
        .expect("the cache pays no attention to letter case");
    assert_eq!(dataset_id, "ds2", "the name in capitals");

    assert!(listings(&fake).is_empty(), "both were cache hits");
}

#[tokio::test]
async fn lists_the_datasets_once_on_a_miss_and_finds_the_name_after_it() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;
    client.cache().clear();

    let dataset_id = client
        .find_dataset_by_name("demo kb")
        .await
        .expect("the listing refills the cache");

    assert_eq!(dataset_id, "ds1", "found by the lookup after the listing");
    assert_eq!(
        listings(&fake),
        ["page=1&page_size=100"],
        "exactly one refresh on a miss"
    );
    assert_eq!(
        client.cache().get_all_names(),
        ["demo kb", "legal"],
        "the cache holds the datasets of the listing again"
    );

    let dataset_id = client
        .find_dataset_by_name("legal")
        .await
        .expect("cached since the listing");
    assert_eq!(dataset_id, "ds2");
    assert_eq!(listings(&fake).len(), 1, "the next lookup reads the cache");
}

#[tokio::test]
async fn takes_the_fuzzy_match_after_the_listing_does_not_help() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;
    client.cache().clear();

    // The listing brings back "Demo KB"; "Demo" is not that name, but it is part of it.
    let dataset_id = client
        .find_dataset_by_name("Demo")
        .await
        .expect("a fuzzy match");
    assert_eq!(
        dataset_id, "ds1",
        "the cached name contains the requested one"
    );
    assert_eq!(
        listings(&fake).len(),
        1,
        "one listing before the fuzzy match"
    );

    // The other direction: the requested name contains the cached one.
    let dataset_id = client
        .find_dataset_by_name("DEMO KB, second edition")
        .await
        .expect("a fuzzy match");
    assert_eq!(
        dataset_id, "ds1",
        "the requested name contains the cached one"
    );
    assert_eq!(
        listings(&fake).len(),
        2,
        "the second lookup listed the datasets once"
    );
}

#[tokio::test]
async fn takes_the_first_fuzzy_match_in_caching_order() {
    let fake = FakeRagflow::serving(instance(&[("z1", "Zebra"), ("a1", "Apple")]));
    let client = client(&fake.base_url());

    // Both cached names hold an "e"; "zebra" was cached first and comes last in the alphabet.
    let dataset_id = client
        .find_dataset_by_name("e")
        .await
        .expect("a fuzzy match");
    assert_eq!(
        dataset_id, "z1",
        "the first cached name wins, not the first of the alphabet"
    );

    let dataset_id = client
        .find_dataset_by_name("APP")
        .await
        .expect("a fuzzy match");
    assert_eq!(
        dataset_id, "a1",
        "the only cached name that holds the requested one"
    );
}

#[tokio::test]
async fn matches_a_cached_name_that_the_requested_one_contains() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    // "demo kb" is part of the requested name, and the requested name is not part of it.
    let dataset_id = client
        .find_dataset_by_name("the demo kb")
        .await
        .expect("a fuzzy match");
    assert_eq!(
        dataset_id, "ds1",
        "the requested name contains the cached one"
    );
}

#[tokio::test]
async fn asks_for_the_listing_when_the_cached_id_is_empty() {
    let fake = FakeRagflow::serving(instance(&[("", "Hollow"), ("ds2", "Legal")]));
    let client = client(&fake.base_url());

    let dataset_id = client
        .find_dataset_by_name("Hollow")
        .await
        .expect("v0.2.1 gives the empty ID");
    assert_eq!(
        dataset_id, "",
        "an empty ID is no hit, and the fuzzy match gives it back"
    );
    assert_eq!(
        listings(&fake),
        ["page=1&page_size=100"],
        "the lookup went on to the listing"
    );

    let dataset_ids = client
        .find_datasets_by_names(&names(&["Hollow", "Legal"]))
        .await
        .expect("both names resolve");
    assert_eq!(dataset_ids, ["ds2"], "the empty ID is left out of the list");
    assert_eq!(
        listings(&fake).len(),
        2,
        "the lookup of the empty ID lists the datasets once more; a cached name costs none"
    );
}

#[tokio::test]
async fn goes_on_to_the_fuzzy_match_when_the_listing_fails() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;
    fake.fail_with_status("GET", DATASETS, 500);

    let dataset_id = client
        .find_dataset_by_name("demo")
        .await
        .expect("the fuzzy match still runs");
    assert_eq!(
        dataset_id, "ds1",
        "a name the cache held before the failed listing"
    );
    assert_eq!(
        listings(&fake).len(),
        1,
        "the failed listing was asked for once"
    );

    let error = client
        .find_dataset_by_name("Nothing here")
        .await
        .expect_err("no step matches");
    assert!(
        matches!(error, ToolError::DatasetNotFound { .. }),
        "the error of the listing does not fail the lookup: {error:?}"
    );
}

#[tokio::test]
async fn fails_with_the_cached_names_when_no_step_matches() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;

    let error = client
        .find_dataset_by_name("Non-existent Dataset")
        .await
        .expect_err("no step matches");

    let (name, available) = not_found(&error);
    assert_eq!(name, "Non-existent Dataset", "the requested name");
    assert_eq!(
        available.to_vec(),
        ["demo kb", "legal"],
        "the cached names, lower-cased, in caching order"
    );
    assert_eq!(
        error.tool_text(),
        "Dataset 'Non-existent Dataset' not found. Available datasets: ['demo kb', 'legal']",
        "the not-found message of v0.2.1"
    );
    assert_eq!(
        listings(&fake),
        ["page=1&page_size=100"],
        "one listing before the lookup fails"
    );
}

#[tokio::test]
async fn names_every_cached_dataset_in_the_not_found_error() {
    let fake = FakeRagflow::serving(Instance {
        datasets: (0..12)
            .map(|n| json!({"id": format!("ds{n}"), "name": format!("Dataset {n}")}))
            .collect(),
        ..Instance::default()
    });
    let client = client(&fake.base_url());

    let error = client
        .find_dataset_by_name("Nothing here")
        .await
        .expect_err("no step matches");

    let (_, available) = not_found(&error);
    assert_eq!(
        available.len(),
        12,
        "the error names every cached dataset, not only the ten of the log line"
    );
    assert!(
        available.contains(&"dataset 11".to_owned()),
        "the last one too"
    );
}

#[tokio::test]
async fn omits_the_names_when_the_cache_is_empty() {
    let fake = FakeRagflow::serving(Instance::default());
    let client = client(&fake.base_url());

    let error = client
        .find_dataset_by_name("Quant Literature")
        .await
        .expect_err("an empty instance has no dataset");

    let (name, available) = not_found(&error);
    assert_eq!(name, "Quant Literature", "the requested name");
    assert!(available.is_empty(), "no cached name to list");
    assert_eq!(
        error.tool_text(),
        "Dataset 'Quant Literature' not found",
        "the list of names appears only when it is not empty"
    );
}

#[tokio::test]
async fn keeps_the_cache_when_the_listing_brings_no_dataset() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;
    fake.serve(Instance::default());

    client.list_datasets().await.expect("the fake answers");

    assert_eq!(
        client.cache().stats().size,
        2,
        "a listing without datasets leaves the cache as it was"
    );
    assert_eq!(
        client.cache().get_dataset_id("Demo KB").as_deref(),
        Some("ds1"),
        "the entry is still there"
    );
    let dataset_id = client
        .find_dataset_by_name("demo kb")
        .await
        .expect("still cached");
    assert_eq!(dataset_id, "ds1");
    assert_eq!(
        listings(&fake).len(),
        1,
        "the lookup of a cached name costs no request"
    );
}

#[tokio::test]
async fn resolves_several_names_in_order() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let dataset_ids = client
        .find_datasets_by_names(&names(&["Legal", "Demo KB"]))
        .await
        .expect("both names resolve");

    assert_eq!(dataset_ids, ["ds2", "ds1"], "in the order of the names");
    assert_eq!(
        listings(&fake).len(),
        1,
        "one listing for the first miss; the second name is cached by then"
    );
}

#[tokio::test]
async fn stops_at_the_first_name_that_no_step_matches() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;

    let error = client
        .find_datasets_by_names(&names(&["Demo KB", "Missing", "Never seen"]))
        .await
        .expect_err("one missing name fails the list");

    let (name, _) = not_found(&error);
    assert_eq!(name, "Missing", "the error names the first missing name");
    assert_eq!(
        listings(&fake).len(),
        1,
        "the names after the missing one are not resolved"
    );
}

#[tokio::test]
async fn resolves_for_a_by_name_tool_with_one_refresh_and_retry() {
    let fake = FakeRagflow::serving(instance(&[("ds1", "Demo KB")]));
    let client = client(&fake.base_url());

    // The listing inside the lookup brings nothing; the refresh of the tool brings both.
    fake.script(
        "GET",
        DATASETS,
        &[
            json!({"code": 0, "data": [], "total": 0}),
            page(&[("ds1", "Demo KB"), ("ds2", "Legal")]),
        ],
    );

    let dataset_id = client
        .resolve_dataset_name("Legal")
        .await
        .expect("the retry finds the name");

    assert_eq!(dataset_id, "ds2", "found by the lookup after the refresh");
    assert_eq!(
        listings(&fake).len(),
        2,
        "one listing in the lookup and one for the refresh"
    );
}

#[tokio::test]
async fn refreshes_not_when_the_first_lookup_matches_by_fuzzy() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let dataset_id = client
        .resolve_dataset_name("Demo")
        .await
        .expect("a fuzzy match in the first lookup");

    assert_eq!(dataset_id, "ds1", "the fuzzy match of the first lookup");
    assert_eq!(listings(&fake).len(), 1, "no refresh after a match");
}

#[tokio::test]
async fn lists_the_datasets_three_times_before_a_by_name_tool_fails() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());

    let error = client
        .resolve_dataset_name("Missing")
        .await
        .expect_err("no dataset of that name");

    let (name, available) = not_found(&error);
    assert_eq!(name, "Missing", "the requested name");
    assert_eq!(
        available.to_vec(),
        ["demo kb", "legal"],
        "the names the refresh brought"
    );
    assert_eq!(
        listings(&fake).len(),
        3,
        "one in each lookup and one for the refresh, as v0.2.1 does"
    );
}

#[tokio::test]
async fn fails_a_by_name_tool_with_the_error_of_a_failed_refresh() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url());
    fill_the_cache(&client, &fake).await;
    fake.fail_with_status("GET", DATASETS, 500);

    let error = client
        .resolve_dataset_name("Nothing here")
        .await
        .expect_err("the refresh fails");

    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Internal Server Error".to_owned()),
        "the error of the listing, not the not-found error"
    );
    assert_eq!(
        listings(&fake).len(),
        2,
        "one in the lookup, whose failure is logged, and one for the refresh"
    );
}
