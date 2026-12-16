//! The 28 scenarios of the tests of v0.2.1 (`tests/test_server.py`), by their number.
//!
//! The mapping of `research.md` gives each scenario. [`SCENARIOS`] maps each number to
//! the Rust test that keeps it, with the same outcome (criterion 10.1): a test of the
//! layer the scenario belongs to, or one of the six here that had no test of their own.
//! Scenario 11 is replaced by the provider tests of task 3.3 in `tests/deepening_llm.rs`.

#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use serde_json::json;

use fake_ragflow::FakeRagflow;
use ragflow_claude_mcp::ragflow::RagflowClient;
use ragflow_claude_mcp::ragflow::retrieval::RetrievalRequest;

/// A made-up key that is long enough for the configuration.
const KEY: &str = "test-key-0123456789";
const DATASETS: &str = "/api/v1/datasets";
const RETRIEVAL: &str = "/api/v1/retrieval";

/// Each test of v0.2.1 by its number in the mapping of `research.md`: what its scenario
/// keeps, the file of the Rust test, and the test or tests that keep it.
const SCENARIOS: [(u8, &str, &str, &str); 28] = [
    (
        1,
        "the client keeps the URL, the key and the cache",
        "tests/parity.rs",
        "the_client_keeps_the_url_the_key_and_the_cache_scenario_1",
    ),
    (
        2,
        "one page without a total fills the cache, which a lookup reads in any case",
        "tests/parity.rs",
        "one_page_without_a_total_fills_the_cache_scenario_2",
    ),
    (
        3,
        "two pages of 30 with a total of 60 give 60 after two requests",
        "tests/ragflow_listing.rs",
        "follows_the_pages_until_the_total_is_reached",
    ),
    (
        4,
        "an exact name gives the ID of its dataset",
        "tests/ragflow_lookup.rs",
        "finds_a_cached_dataset_by_its_exact_name_without_a_request",
    ),
    (
        5,
        "an unknown name gives the not-found error",
        "tests/ragflow_lookup.rs",
        "fails_with_the_cached_names_when_no_step_matches",
    ),
    (
        6,
        "the chunks of a retrieval come back",
        "tests/parity.rs",
        "the_chunks_of_a_retrieval_come_back_scenario_6",
    ),
    (
        7,
        "the body of a retrieval carries both dataset IDs",
        "tests/ragflow_retrieval.rs",
        "sends_the_arguments_it_was_given_and_both_datasets",
    ),
    (
        8,
        "a cleared cache is refilled by a lookup",
        "tests/ragflow_lookup.rs",
        "lists_the_datasets_once_on_a_miss_and_finds_the_name_after_it",
    ),
    (
        9,
        "the error of an empty cache carries the name and no list of names",
        "tests/ragflow_lookup.rs",
        "omits_the_names_when_the_cache_is_empty",
    ),
    (
        10,
        "an empty listing leaves the cache as it was",
        "tests/ragflow_lookup.rs",
        "keeps_the_cache_when_the_listing_brings_no_dataset",
    ),
    (
        11,
        "replaced by the provider tests of task 3.3",
        "tests/deepening_llm.rs",
        "sends_one_request_to_the_endpoint_with_the_key_of_the_provider \
         sends_the_model_name_as_written_to_openrouter_with_its_headers \
         sends_neither_site_header_without_a_site_url \
         keeps_the_key_of_ragflow_away_from_the_provider \
         names_the_missing_key_and_the_unknown_provider \
         fails_the_call_when_the_provider_answers_with_an_error_or_closes \
         sends_nothing_once_the_deadline_has_passed \
         reads_the_settings_again_after_an_invalid_configuration_and_keeps_them_after_a_valid_one \
         reads_the_provider_from_the_settings",
    ),
    (
        12,
        "a result comes back when deepening cannot run",
        "tests/deepening_loop.rs",
        "a_result_comes_back_when_the_loop_cannot_run_scenario_12",
    ),
    (
        13,
        "level 2 without a provider gives the standard result unchanged",
        "tests/deepening_loop.rs",
        "a_provider_that_is_not_configured_gives_the_standard_result_unchanged_scenario_13",
    ),
    (
        14,
        "both Cloudflare headers go with the request",
        "tests/parity.rs",
        "both_cloudflare_headers_go_with_the_request_scenario_14",
    ),
    (
        15,
        "neither Cloudflare header goes without a token",
        "tests/parity.rs",
        "neither_cloudflare_header_goes_without_a_token_scenario_15",
    ),
    (
        16,
        "the first page is asked for with page=1 and page_size=100",
        "tests/parity.rs",
        "the_first_page_is_asked_for_with_page_1_and_page_size_100_scenario_16",
    ),
    (
        17,
        "a failure of the transport propagates",
        "tests/ragflow_listing.rs",
        "fails_with_the_error_of_the_transport",
    ),
    (
        18,
        "a response without `code` gives an empty result and leaves the cache",
        "tests/ragflow_listing.rs",
        "gives_an_empty_result_and_leaves_the_cache_for_a_page_without_a_code",
    ),
    (
        19,
        "the environment wins over the file",
        "tests/tools.rs",
        "an_environment_variable_wins_over_the_settings_file",
    ),
    (
        20,
        "the values of the file are used",
        "tests/tools.rs",
        "the_settings_file_gives_what_the_environment_does_not",
    ),
    (
        21,
        "missing settings give the configuration message",
        "tests/tools.rs",
        "without_settings_every_tool_answers_the_configuration_error",
    ),
    (
        22,
        "one client, and the file is read once",
        "tests/tools.rs",
        "one_client_is_kept_and_the_settings_are_read_once",
    ),
    (
        23,
        "OpenRouter settings lead to deepening metadata",
        "tests/deepening_loop.rs",
        "openrouter_configured_gives_a_report_scenario_23",
    ),
    (
        24,
        "OpenRouter without a key falls back, without metadata",
        "tests/deepening_loop.rs",
        "openrouter_without_a_key_falls_back_without_a_report_scenario_24",
    ),
    (
        25,
        "OpenAI settings lead to deepening metadata",
        "tests/deepening_loop.rs",
        "openai_configured_gives_a_report_scenario_25",
    ),
    (
        26,
        "a missing file is not an error",
        "src/config.rs",
        "a_missing_file_leaves_the_environment",
    ),
    (
        27,
        "a file that is not JSON gives the configuration error",
        "src/config.rs",
        "a_file_that_is_not_json_fails_naming_the_path",
    ),
    (
        28,
        "the file is parsed",
        "src/config.rs",
        "a_file_with_every_key_is_read",
    ),
];

/// The source of a file the list names, as the compiler reads it.
fn source(file: &str) -> &'static str {
    match file {
        "src/config.rs" => include_str!("../src/config.rs"),
        "tests/deepening_llm.rs" => include_str!("deepening_llm.rs"),
        "tests/deepening_loop.rs" => include_str!("deepening_loop.rs"),
        "tests/parity.rs" => include_str!("parity.rs"),
        "tests/ragflow_listing.rs" => include_str!("ragflow_listing.rs"),
        "tests/ragflow_lookup.rs" => include_str!("ragflow_lookup.rs"),
        "tests/ragflow_retrieval.rs" => include_str!("ragflow_retrieval.rs"),
        "tests/tools.rs" => include_str!("tools.rs"),
        other => panic!("{other} is not a file of the list"),
    }
}

/// A client for the base URL, called with [`KEY`].
fn client(base_url: &str, cf_access: Option<&(String, String)>) -> RagflowClient {
    RagflowClient::new(base_url, KEY, cf_access).expect("the client is built")
}

#[test]
fn the_list_maps_each_number_from_1_to_28_to_a_test() {
    for (index, &(number, _, file, tests)) in SCENARIOS.iter().enumerate() {
        assert_eq!(
            usize::from(number),
            index + 1,
            "the numbers stand in their order"
        );
        let text = source(file);
        for test in tests.split_whitespace() {
            let at = text
                .find(&format!("fn {test}()"))
                .unwrap_or_else(|| panic!("{file} has no function {test}"));
            let before = text[..at].trim_end();
            // `async fn` has the attribute before the `async`.
            let before = before.strip_suffix("async").unwrap_or(before);
            let before = before.trim_end();
            let attribute = before
                .rsplit('\n')
                .next()
                .expect("a line before the function");
            assert!(
                attribute.trim_start().starts_with("#[") && attribute.contains("test"),
                "{file}: {test} is not a test, `{attribute}` stands before it"
            );
        }
    }
}

// v0.2.1 looks at its server object; here the URL and the key are what the one request
// of a listing goes with, and the cache is the one the listing fills.
#[tokio::test]
async fn the_client_keeps_the_url_the_key_and_the_cache_scenario_1() {
    let fake = FakeRagflow::start();
    fake.require_bearer(KEY);
    let client = client(&fake.base_url(), None);

    client.list_datasets().await.expect("the fake answers");

    let requests = fake.requests();
    assert_eq!(requests.len(), 1, "one page, asked for at the base URL");
    assert_eq!(requests[0].path, DATASETS);
    assert_eq!(
        client.cache().get_dataset_id("Demo KB").as_deref(),
        Some("ds1")
    );
    assert_eq!(
        client.cache().stats().size,
        2,
        "the datasets of the listing"
    );
}

#[tokio::test]
async fn one_page_without_a_total_fills_the_cache_scenario_2() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url(), None);
    // The answer of the test of v0.2.1: three datasets, and no `total`.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": [
            {"id": "dataset1", "name": "Test Dataset 1"},
            {"id": "dataset2", "name": "Quant Literature"},
            {"id": "dataset3", "name": "Test Dataset 3"},
        ]})],
    );

    let result = client.list_datasets().await.expect("the fake answers");

    assert_eq!(result["code"], 0);
    assert_eq!(result["data"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        client.cache().get_dataset_id("Test Dataset 1").as_deref(),
        Some("dataset1")
    );
    assert_eq!(
        client.cache().get_dataset_id("Quant Literature").as_deref(),
        Some("dataset2")
    );

    // A lookup pays no attention to the case of the name and costs no request.
    let dataset_id = client
        .find_dataset_by_name("QUANT LITERATURE")
        .await
        .expect("the name is cached");
    assert_eq!(dataset_id, "dataset2");
    assert_eq!(fake.requests().len(), 1, "the listing is the only request");
}

#[tokio::test]
async fn the_chunks_of_a_retrieval_come_back_scenario_6() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url(), None);
    // The answer of the test of v0.2.1.
    fake.script(
        "POST",
        RETRIEVAL,
        &[json!({"code": 0, "data": {"chunks": [
            {"content": "Test chunk about volatility", "score": 0.9},
            {"content": "Another relevant chunk", "score": 0.8},
        ]}})],
    );
    let request = RetrievalRequest::new(vec!["test_dataset".to_owned()], "test query".to_owned());

    let result = client
        .retrieval_query(&request)
        .await
        .expect("the fake answers");

    assert_eq!(result["code"], 0);
    assert_eq!(result["data"]["chunks"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn both_cloudflare_headers_go_with_the_request_scenario_14() {
    let fake = FakeRagflow::start();
    let token = (
        "test-client-id.access".to_owned(),
        "test-client-secret".to_owned(),
    );
    let client = client(&fake.base_url(), Some(&token));

    client.list_datasets().await.expect("the fake answers");

    let request = &fake.requests()[0];
    assert_eq!(
        request.header("cf-access-client-id"),
        Some("test-client-id.access")
    );
    assert_eq!(
        request.header("cf-access-client-secret"),
        Some("test-client-secret")
    );
}

#[tokio::test]
async fn neither_cloudflare_header_goes_without_a_token_scenario_15() {
    let fake = FakeRagflow::start();
    let client = client(&fake.base_url(), None);

    client.list_datasets().await.expect("the fake answers");

    let request = &fake.requests()[0];
    assert_eq!(request.header("cf-access-client-id"), None);
    assert_eq!(request.header("cf-access-client-secret"), None);
}

#[tokio::test]
async fn the_first_page_is_asked_for_with_page_1_and_page_size_100_scenario_16() {
    let fake = FakeRagflow::start();
    // The answer of the test of v0.2.1: one dataset, so one page.
    fake.script(
        "GET",
        DATASETS,
        &[json!({"code": 0, "data": [{"id": "test", "name": "Test Dataset"}], "total": 1})],
    );
    let token = (
        "test-client-id.access".to_owned(),
        "test-client-secret".to_owned(),
    );
    let client = client(&fake.base_url(), Some(&token));

    let result = client.list_datasets().await.expect("the fake answers");

    assert_eq!(result["code"], 0);
    assert_eq!(result["data"].as_array().map(Vec::len), Some(1));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].query.as_deref(),
        Some("page=1&page_size=100"),
        "the parameters of the first page, as v0.2.1 sends them"
    );
    assert_eq!(
        requests[0].header("cf-access-client-id"),
        Some("test-client-id.access"),
        "the headers are still the ones of the token after the call"
    );
}
