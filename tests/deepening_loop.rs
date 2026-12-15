//! The loop of query deepening against the fakes (task 3.3): the levels of Table 8 with
//! their pass limits (criterion 7.3), the early stop, the failures that end the loop
//! (criterion 7.9), the same options and document filter for every retrieval (criterion
//! 7.10), the report under `metadata.deepening` (criteria 7.11 and 7.12), the fallbacks of
//! criteria 7.1, 7.2 and 7.14, the time budget (criterion 7.15) and the repeats of a
//! failed provider call (criterion 8.29).

#[path = "fake_provider.rs"]
mod fake_provider;
#[path = "fake_ragflow.rs"]
mod fake_ragflow;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fake_provider::common::Reply as ProviderReply;
use fake_provider::{FakeProvider, Step};
use fake_ragflow::FakeRagflow;
use fake_ragflow::common::Reply;
use ragflow_claude_mcp::config::SettingsSource;
use ragflow_claude_mcp::deepening::llm::ProviderSlot;
use ragflow_claude_mcp::deepening::{deepen, retrieval_with_deepening};
use ragflow_claude_mcp::error::ToolError;
use ragflow_claude_mcp::ragflow::RagflowClient;
use ragflow_claude_mcp::ragflow::retrieval::RetrievalRequest;
use serde_json::{Value, json};

const RAGFLOW_KEY: &str = "test-key-0123456789";
const OPENAI_KEY: &str = "sk-test-0123456789";
const OPENROUTER_KEY: &str = "sk-or-v1-0123456789";
/// A path whose directory does not exist, so that no settings file is read.
const NO_FILE: &str = "tests/fixtures/no-such-directory/config.json";
/// The retrieval endpoint.
const RETRIEVAL: &str = "/api/v1/retrieval";
/// The question of the call.
const QUERY: &str = "What is the revenue?";
/// The query the fake provider refines the question to.
const REFINED: &str = "revenue of Acme in fiscal year 2024";
/// A budget that a call to the fakes keeps easily.
const LATER: Duration = Duration::from_secs(30);

/// The analysis of a pass that asks for a refinement.
const REFINE: &str = r#"{"missing_aspects": ["the fiscal year"], "ambiguous_terms": [], "result_quality": "good", "refinement_needed": true}"#;
/// The analysis of a pass that asks for no refinement.
const ENOUGH: &str = r#"{"missing_aspects": [], "ambiguous_terms": [], "result_quality": "excellent", "refinement_needed": false}"#;

/// Settings in memory, which a test can change between two calls.
struct MemorySource {
    variables: Mutex<Vec<(&'static str, &'static str)>>,
}

impl SettingsSource for MemorySource {
    fn env(&self, key: &str) -> Option<String> {
        self.variables
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| (*value).to_owned())
    }

    fn file_path(&self) -> PathBuf {
        PathBuf::from(NO_FILE)
    }
}

/// The settings of a running server with the given deepening settings on top.
fn source(variables: &[(&'static str, &'static str)]) -> Arc<MemorySource> {
    let mut all = vec![
        ("RAGFLOW_BASE_URL", "http://ragflow.internal:9380"),
        ("RAGFLOW_API_KEY", RAGFLOW_KEY),
    ];
    all.extend_from_slice(variables);
    Arc::new(MemorySource {
        variables: Mutex::new(all),
    })
}

/// The fake RAGFlow, the fake provider, a client of the first and a slot whose provider
/// talks to the second, with the deepening settings given.
struct Rig {
    ragflow: FakeRagflow,
    provider: FakeProvider,
    client: RagflowClient,
    settings: Arc<MemorySource>,
    slot: ProviderSlot,
}

impl Rig {
    /// With the demo instance of RAGFlow and OpenAI configured.
    fn start() -> Self {
        Self::with_settings(&[("OPENAI_API_KEY", OPENAI_KEY)])
    }

    /// With the demo instance of RAGFlow and the given deepening settings.
    fn with_settings(variables: &[(&'static str, &'static str)]) -> Self {
        let ragflow = FakeRagflow::start();
        let provider = FakeProvider::start();
        let client = RagflowClient::new(&ragflow.base_url(), RAGFLOW_KEY, None)
            .expect("the client is built");
        let settings = source(variables);
        let slot = ProviderSlot::with_api_base(settings.clone(), &provider.base_url());
        Self {
            ragflow,
            provider,
            client,
            settings,
            slot,
        }
    }

    /// Makes a retrieval answer with the passage of each marker, one per search in their
    /// order; the last one again.
    fn answer_retrievals(&self, markers: &[&str]) {
        let bodies: Vec<Value> = markers.iter().map(|marker| answer(marker)).collect();
        self.ragflow.script("POST", RETRIEVAL, &bodies);
    }

    /// The questions of the retrievals the fake RAGFlow got, oldest first.
    fn questions(&self) -> Vec<String> {
        self.ragflow
            .requests_to("POST", RETRIEVAL)
            .iter()
            .map(|request| {
                request.body_json().expect("a JSON body")["question"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// The bodies of the retrievals the fake RAGFlow got, oldest first.
    fn retrieval_bodies(&self) -> Vec<Value> {
        self.ragflow
            .requests_to("POST", RETRIEVAL)
            .iter()
            .map(|request| request.body_json().expect("a JSON body"))
            .collect()
    }

    /// The bodies of the requests the fake provider got, oldest first.
    fn provider_bodies(&self) -> Vec<Value> {
        self.provider
            .requests()
            .iter()
            .map(|request| request.body_json().expect("a JSON body"))
            .collect()
    }

    /// The names of the schemas the fake provider was asked for, oldest first.
    fn schemas(&self) -> Vec<String> {
        self.provider_bodies()
            .iter()
            .map(|body| {
                body["response_format"]["json_schema"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }
}

/// An answer of RAGFlow to a retrieval: one passage that says which search it came from.
fn answer(marker: &str) -> Value {
    json!({
        "code": 0,
        "data": {
            "total": 1,
            "chunks": [{
                "id": "chk_1",
                "document_id": "doc1",
                "content": format!("Passage of the {marker} search"),
                "similarity": 0.9,
            }],
            "doc_aggs": {},
        },
    })
}

/// A retrieval of `ds1` with the question of the call.
fn a_request() -> RetrievalRequest {
    RetrievalRequest::new(vec!["ds1".to_owned()], QUERY.to_owned())
}

/// A refinement of the question to `query`.
fn refinement_answer(query: &str) -> String {
    json!({
        "refined_query": query,
        "refinement_reasoning": "the year is missing",
        "expected_improvement": "chunks that name the year",
    })
    .to_string()
}

/// The report of a deepening of the call (criterion 7.11).
fn report(final_query: &str, queries_used: &[&str], level: u8, log: &[Value]) -> Value {
    json!({
        "original_query": QUERY,
        "final_query": final_query,
        "queries_used": queries_used,
        "deepening_level": level,
        "refinement_log": log,
        "merged": false,
        "searches_run": queries_used.len(),
    })
}

/// `report` of the combined result of level 3: `merged` is true, and the report counts
/// the chunks of the result before the cut (criterion 7.11).
fn merged_report(
    final_query: &str,
    queries_used: &[&str],
    level: u8,
    log: &[Value],
    unique_chunks: usize,
) -> Value {
    let mut merged = report(final_query, queries_used, level, log);
    merged["merged"] = json!(true);
    merged["unique_chunks"] = json!(unique_chunks);
    merged
}

/// An answer of RAGFlow to a retrieval whose `data.chunks` are `chunks`.
fn answer_with(chunks: Vec<Value>) -> Value {
    json!({
        "code": 0,
        "data": {"total": chunks.len(), "chunks": chunks, "doc_aggs": {}},
    })
}

/// A chunk of the search `search`, with an `id` and a `similarity`.
fn passage(id: &str, similarity: f64, search: &str) -> Value {
    json!({
        "id": id,
        "similarity": similarity,
        "content": format!("Passage of the {search} search"),
    })
}

/// The entry of an analysis in the log (criterion 7.12).
fn analysis(pass: u8, needed: bool) -> Value {
    json!({
        "iteration": pass,
        "stage": "analysis",
        "result_quality": if needed { "good" } else { "excellent" },
        "missing_aspects": if needed { vec!["the fiscal year"] } else { vec![] },
        "refinement_needed": needed,
    })
}

/// The entry of a refinement in the log (criterion 7.12).
fn refinement(pass: u8, query: &str) -> Value {
    json!({
        "iteration": pass,
        "stage": "refinement",
        "refined_query": query,
        "reasoning": "the year is missing",
        "expected_improvement": "chunks that name the year",
    })
}

/// `answer` with the report under its `metadata`.
fn with_report(mut answer: Value, report: &Value) -> Value {
    answer["metadata"] = json!({ "deepening": report });
    answer
}

/// A finished message of the fake provider with that content.
fn content(text: &str) -> Step {
    Step::Content(text.to_owned())
}

/// The text of a value that is text, or empty.
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The keys of an object, in their order.
fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

/// A refinement of the question as the fake provider gives it, parsed back for a check of
/// the log.
/// A way to make the fake provider fail or answer something that cannot be used.
type Failure = fn(&FakeProvider);

#[tokio::test]
async fn a_result_comes_back_when_the_loop_cannot_run_scenario_12() {
    // The third element is how many requests the call takes: a call that answers 5xx is
    // repeated three times (criterion 8.29), the other failures end it after one request.
    let cases: [(&str, Failure, usize); 5] = [
        (
            "an error status",
            |fake| fake.fail_with(500, "overloaded"),
            4,
        ),
        ("a closed connection", |fake| fake.close_connection(), 1),
        ("an array", |fake| fake.set_answers(&[r#"[]"#]), 1),
        (
            "an object without a field",
            |fake| {
                fake.set_answers(&[
                    r#"{"missing_aspects": [], "ambiguous_terms": [], "result_quality": "good"}"#,
                ])
            },
            1,
        ),
        (
            "a field of another type",
            |fake| {
                fake.set_answers(&[
                    r#"{"missing_aspects": "the year", "ambiguous_terms": [], "result_quality": "good", "refinement_needed": true}"#,
                ])
            },
            1,
        ),
    ];
    for (what, make_fail, requests) in cases {
        let rig = Rig::start();
        rig.answer_retrievals(&["first"]);
        make_fail(&rig.provider);

        let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 2)
            .await
            .expect("a result comes back");

        assert_eq!(
            result,
            with_report(answer("first"), &report(QUERY, &[QUERY], 2, &[])),
            "{what}: the result of the first search, with the log so far"
        );
        assert_eq!(
            rig.schemas(),
            vec!["analysis"; requests],
            "{what}: the loop ends"
        );
        assert_eq!(rig.questions(), [QUERY], "{what}: no re-search");
    }
}

#[tokio::test]
async fn a_failing_call_in_a_pass_ends_the_loop_with_the_entries_so_far() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second"]);
    rig.provider.script(vec![
        content(REFINE),
        Step::Failure(ProviderReply::text(500, "overloaded")),
    ]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 3)
        .await
        .expect("the results in hand");

    assert_eq!(
        result,
        with_report(
            answer("first"),
            &report(QUERY, &[QUERY], 3, &[analysis(1, true)])
        ),
        "the analysis is in the log, the refinement that failed is not, and nothing was searched again"
    );
    // The refinement answers 500, so the library repeats it three times (criterion 8.29),
    // and the loop ends after the call has failed, as it does after one request.
    assert_eq!(
        rig.schemas(),
        [
            "analysis",
            "refinement",
            "refinement",
            "refinement",
            "refinement"
        ]
    );
    assert_eq!(
        rig.questions(),
        [QUERY],
        "no re-search without a refined query"
    );
}

#[tokio::test]
async fn a_call_the_library_repeats_counts_as_one_call() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second"]);
    rig.provider.script(vec![
        Step::Failure(ProviderReply::text(
            429,
            r#"{"error": {"message": "slow down", "type": "rate_limit_error"}}"#,
        )),
        Step::Failure(ProviderReply::text(
            429,
            r#"{"error": {"message": "slow down", "type": "rate_limit_error"}}"#,
        )),
        content(REFINE),
        content(&refinement_answer(REFINED)),
    ]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                1,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the report counts two calls, although the analysis was sent three times"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "analysis", "analysis", "refinement"]
    );
    assert_eq!(rig.questions(), [QUERY, REFINED], "one re-search");
}

#[tokio::test]
async fn a_refined_query_that_fails_the_validation_of_a_query_ends_the_loop_before_a_research() {
    // No searchable character, too short, and empty.
    for invalid in ["?", "x", ""] {
        let rig = Rig::start();
        rig.answer_retrievals(&["first", "second"]);
        rig.provider
            .set_answers(&[REFINE, &refinement_answer(invalid)]);

        let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 2)
            .await
            .expect("the results in hand");

        assert_eq!(
            result,
            with_report(
                answer("first"),
                &report(
                    QUERY,
                    &[QUERY],
                    2,
                    &[analysis(1, true), refinement(1, invalid)]
                )
            ),
            "{invalid:?}: the refinement is in the log, the query is not used"
        );
        assert_eq!(rig.questions(), [QUERY], "{invalid:?}: never sent");
        assert_eq!(
            rig.schemas(),
            ["analysis", "refinement"],
            "{invalid:?}: the loop ends"
        );
    }
}

#[tokio::test]
async fn a_research_that_fails_ends_the_loop_with_the_results_of_the_search_before() {
    let failures: [(&str, Reply); 3] = [
        ("an error status", Reply::text(500, "")),
        ("a closed connection", Reply::close_connection()),
        (
            "a body that reports a code",
            Reply::json(200, &json!({"code": 100, "message": "no such dataset"})),
        ),
    ];
    for (what, reply) in failures {
        let rig = Rig::start();
        rig.ragflow.script_replies(
            "POST",
            RETRIEVAL,
            &[Reply::json(200, &answer("first")), reply],
        );
        rig.provider
            .set_answers(&[REFINE, &refinement_answer(REFINED)]);

        let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 3)
            .await
            .expect("the results in hand");

        assert_eq!(
            result,
            with_report(
                answer("first"),
                &report(
                    QUERY,
                    &[QUERY, REFINED],
                    3,
                    &[analysis(1, true), refinement(1, REFINED)]
                )
            ),
            "{what}: the result of the search before, with the search that failed counted"
        );
        assert_eq!(rig.questions(), [QUERY, REFINED], "{what}");
        assert_eq!(
            rig.schemas(),
            ["analysis", "refinement"],
            "{what}: the loop ends"
        );
    }
}

#[tokio::test]
async fn a_provider_that_hangs_past_the_budget_ends_deepening_with_the_results_of_the_last_search_that_succeeded()
 {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second", "third"]);
    rig.provider.script(vec![
        content(REFINE),
        content(&refinement_answer(REFINED)),
        Step::Failure(ProviderReply::hang()),
    ]);
    let provider = rig.slot.provider().expect("configured");

    let started = Instant::now();
    let result = deepen(
        &rig.client,
        provider.as_ref(),
        &a_request(),
        2,
        Duration::from_secs(1),
    )
    .await
    .expect("the results in hand");

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the budget ends the call that hangs"
    );
    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                2,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the results of the last search that succeeded, with the entries written so far"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "refinement", "analysis"],
        "the call that hung was the third, and none came after the budget"
    );
    assert_eq!(
        rig.questions(),
        [QUERY, REFINED],
        "no re-search once the budget has run out"
    );
}

#[tokio::test]
async fn a_research_that_hangs_past_the_budget_is_cancelled_and_the_loop_ends_with_the_results_in_hand()
 {
    let rig = Rig::start();
    rig.ragflow.script_replies(
        "POST",
        RETRIEVAL,
        &[Reply::json(200, &answer("first")), Reply::hang()],
    );
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);
    let provider = rig.slot.provider().expect("configured");

    let started = Instant::now();
    let result = deepen(
        &rig.client,
        provider.as_ref(),
        &a_request(),
        2,
        Duration::from_millis(300),
    )
    .await
    .expect("the results in hand");

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the budget cancels the re-search that hangs"
    );
    assert_eq!(
        result,
        with_report(
            answer("first"),
            &report(
                QUERY,
                &[QUERY, REFINED],
                2,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the results of the search before; the re-search that was cancelled is counted"
    );
    assert_eq!(rig.schemas(), ["analysis", "refinement"], "the loop ends");
    assert_eq!(rig.questions(), [QUERY, REFINED]);
}

#[tokio::test]
async fn a_first_retrieval_that_fails_fails_the_call_and_makes_no_call_to_the_provider() {
    let rig = Rig::start();
    rig.ragflow.fail_with_status("POST", RETRIEVAL, 500);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);

    let error = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect_err("the call fails");

    assert_eq!(
        error,
        ToolError::Api("RAGFlow API error: Internal Server Error".to_owned())
    );
    assert!(
        rig.provider.requests().is_empty(),
        "no call to the provider"
    );
    assert_eq!(rig.questions(), [QUERY], "one retrieval");
}

#[tokio::test]
async fn a_first_retrieval_that_would_start_after_the_budget_is_not_sent() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first"]);
    rig.provider.set_answers(&[ENOUGH]);
    let provider = rig.slot.provider().expect("configured");

    let error = deepen(
        &rig.client,
        provider.as_ref(),
        &a_request(),
        1,
        Duration::ZERO,
    )
    .await
    .expect_err("no time left");

    assert_eq!(
        error,
        ToolError::Connection(
            "Failed to connect to RAGFlow API: the retrieval ran past the time budget of the deepening"
                .to_owned()
        )
    );
    assert!(
        rig.ragflow.requests().is_empty(),
        "nothing starts once the budget has run out"
    );
    assert!(rig.provider.requests().is_empty());
}

#[tokio::test]
async fn a_first_retrieval_that_hangs_past_the_budget_is_cancelled_and_fails_the_call() {
    let rig = Rig::start();
    rig.ragflow.hang_on("POST", RETRIEVAL);
    rig.provider.set_answers(&[ENOUGH]);
    let provider = rig.slot.provider().expect("configured");

    let started = Instant::now();
    let error = deepen(
        &rig.client,
        provider.as_ref(),
        &a_request(),
        1,
        Duration::from_millis(300),
    )
    .await
    .expect_err("the budget cancels the retrieval that hangs");

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the budget cancels the first retrieval that hangs"
    );
    assert_eq!(
        error,
        ToolError::Connection(
            "Failed to connect to RAGFlow API: the retrieval ran past the time budget of the deepening"
                .to_owned()
        )
    );
    assert!(
        rig.provider.requests().is_empty(),
        "no call to the provider without results"
    );
}

#[tokio::test]
async fn level_0_makes_no_call_to_the_provider() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first"]);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 0)
        .await
        .expect("the standard result");

    assert_eq!(
        result,
        answer("first"),
        "the standard result, without a report"
    );
    assert!(
        rig.provider.requests().is_empty(),
        "no call to the provider"
    );
    assert_eq!(rig.questions(), [QUERY], "one retrieval");
}

#[tokio::test]
async fn level_1_runs_one_pass_with_two_calls_and_no_third() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second"]);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                1,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the re-search of the pass, with its report"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "refinement"],
        "two calls per pass at most"
    );
    assert_eq!(rig.questions(), [QUERY, REFINED], "two retrievals");
    assert_eq!(rig.retrieval_bodies()[1]["question"], REFINED);
    assert!(
        text(&rig.provider_bodies()[1]["messages"][1]["content"])
            .contains("Passage of the first search"),
        "the refinement gets the context of the results in hand"
    );
}

#[tokio::test]
async fn level_2_runs_a_second_pass_when_the_second_analysis_still_reports_missing_aspects() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second", "third"]);
    let by_region = "revenue of Acme in 2024 by region";
    rig.provider.set_answers(&[
        REFINE,
        &refinement_answer(REFINED),
        REFINE,
        &refinement_answer(by_region),
    ]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 2)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("third"),
            &report(
                by_region,
                &[QUERY, REFINED, by_region],
                2,
                &[
                    analysis(1, true),
                    refinement(1, REFINED),
                    analysis(2, true),
                    refinement(2, by_region),
                ]
            )
        ),
        "the last re-search, with the report of both passes"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "refinement", "analysis", "refinement"],
        "four calls at level 2 at most"
    );
    assert_eq!(
        rig.questions(),
        [QUERY, REFINED, by_region],
        "three searches at level 2 at most"
    );
    let bodies = rig.provider_bodies();
    assert!(
        text(&bodies[2]["messages"][1]["content"]).contains("Passage of the second search"),
        "the second analysis examines the results of the first re-search"
    );
    assert!(
        text(&bodies[3]["messages"][1]["content"]).contains("the previous search left open")
            && !text(&bodies[1]["messages"][1]["content"])
                .contains("the previous search left open"),
        "from the second pass on the refinement is told what the missing aspects are"
    );
}

#[tokio::test]
async fn level_2_stops_after_the_second_pass_when_its_analysis_asks_for_no_refinement() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second"]);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED), ENOUGH]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 2)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                2,
                &[
                    analysis(1, true),
                    refinement(1, REFINED),
                    analysis(2, false)
                ]
            )
        ),
        "the second pass asks for no refinement, so the loop stops early"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "refinement", "analysis"],
        "the second pass ends with its analysis"
    );
    assert_eq!(rig.questions(), [QUERY, REFINED], "two retrievals");
}

#[tokio::test]
async fn level_3_runs_at_most_three_passes_and_four_searches() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second", "third", "fourth"]);
    let by_region = "revenue of Acme in 2024 by region";
    let by_product = "revenue of Acme in 2024 by region and product";
    rig.provider.set_answers(&[
        REFINE,
        &refinement_answer(REFINED),
        REFINE,
        &refinement_answer(by_region),
        REFINE,
        &refinement_answer(by_product),
    ]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 3)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("first"),
            &merged_report(
                by_product,
                &[QUERY, REFINED, by_region, by_product],
                3,
                &[
                    analysis(1, true),
                    refinement(1, REFINED),
                    analysis(2, true),
                    refinement(2, by_region),
                    analysis(3, true),
                    refinement(3, by_product),
                ],
                1
            )
        ),
        "the combined result of four searches that all found one chunk, with the report of three passes"
    );
    assert_eq!(
        rig.schemas(),
        [
            "analysis",
            "refinement",
            "analysis",
            "refinement",
            "analysis",
            "refinement"
        ],
        "six calls per call at most"
    );
    assert_eq!(
        rig.questions(),
        [QUERY, REFINED, by_region, by_product],
        "four searches at most"
    );
    assert_eq!(result["metadata"]["deepening"]["merged"], true);
}

#[tokio::test]
async fn level_3_combines_the_chunks_of_every_search_into_the_answer_of_the_last_one() {
    let rig = Rig::start();
    rig.ragflow.script(
        "POST",
        RETRIEVAL,
        &[
            answer_with(vec![passage("a", 0.9, "first"), passage("b", 0.5, "first")]),
            answer_with(vec![
                passage("c", 0.95, "second"),
                passage("a", 0.8, "second"),
            ]),
            answer_with(vec![
                json!({"id": "d", "content": "Passage of the third search"}),
            ]),
        ],
    );
    let by_region = "revenue of Acme in 2024 by region";
    rig.provider.set_answers(&[
        REFINE,
        &refinement_answer(REFINED),
        REFINE,
        &refinement_answer(by_region),
        ENOUGH,
    ]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 3)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer_with(vec![
                passage("c", 0.95, "second"),
                passage("a", 0.9, "first"),
                passage("b", 0.5, "first"),
                json!({"id": "d", "content": "Passage of the third search"}),
            ]),
            &merged_report(
                by_region,
                &[QUERY, REFINED, by_region],
                3,
                &[
                    analysis(1, true),
                    refinement(1, REFINED),
                    analysis(2, true),
                    refinement(2, by_region),
                    analysis(3, false),
                ],
                4
            )
        ),
        "the last answer with the chunks of the three searches: each once, in the copy with the higher similarity, by similarity, a chunk without one last"
    );
    assert_eq!(
        rig.schemas(),
        [
            "analysis",
            "refinement",
            "analysis",
            "refinement",
            "analysis"
        ],
        "no call to the provider builds the combined result"
    );
}

#[tokio::test]
async fn the_combined_list_is_cut_to_the_page_size_of_the_call() {
    let rig = Rig::start();
    rig.ragflow.script(
        "POST",
        RETRIEVAL,
        &[
            answer_with(vec![passage("a", 0.9, "first")]),
            answer_with(vec![
                passage("b", 0.8, "second"),
                passage("c", 0.7, "second"),
            ]),
        ],
    );
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED), ENOUGH]);
    let mut request = a_request();
    request.page_size = 2;

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &request, 3)
        .await
        .expect("deepened");

    assert_eq!(
        result["data"]["chunks"],
        json!([passage("a", 0.9, "first"), passage("b", 0.8, "second")])
    );
    assert_eq!(result["data"]["total"], 3, "the chunks before the cut");
    assert_eq!(result["metadata"]["deepening"]["unique_chunks"], 3);
}

#[tokio::test]
async fn level_3_combines_the_searches_in_hand_when_the_budget_ends_the_loop_early() {
    let rig = Rig::start();
    rig.ragflow.script(
        "POST",
        RETRIEVAL,
        &[
            answer_with(vec![passage("a", 0.9, "first")]),
            answer_with(vec![passage("b", 0.8, "second")]),
        ],
    );
    rig.provider.script(vec![
        content(REFINE),
        content(&refinement_answer(REFINED)),
        Step::Failure(ProviderReply::hang()),
    ]);
    let provider = rig.slot.provider().expect("configured");

    let result = deepen(
        &rig.client,
        provider.as_ref(),
        &a_request(),
        3,
        Duration::from_secs(1),
    )
    .await
    .expect("the results in hand");

    assert_eq!(
        result,
        with_report(
            answer_with(vec![
                passage("a", 0.9, "first"),
                passage("b", 0.8, "second")
            ]),
            &merged_report(
                REFINED,
                &[QUERY, REFINED],
                3,
                &[analysis(1, true), refinement(1, REFINED)],
                2
            )
        ),
        "the combined result of the two searches in hand, with the entries written so far"
    );
    assert_eq!(
        rig.schemas(),
        ["analysis", "refinement", "analysis"],
        "the third call hung, and none came after the budget"
    );
}

#[tokio::test]
async fn the_loop_stops_when_the_first_analysis_asks_for_no_refinement() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first"]);
    rig.provider.set_answers(&[ENOUGH]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 3)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("first"),
            &report(QUERY, &[QUERY], 3, &[analysis(1, false)])
        ),
        "the early stop: the results of the first search, with one entry in the log"
    );
    assert_eq!(rig.schemas(), ["analysis"], "one call");
    assert_eq!(rig.questions(), [QUERY], "one search");
}

#[tokio::test]
async fn a_provider_that_is_not_configured_gives_the_standard_result_unchanged_scenario_13() {
    let settings: [Vec<(&str, &str)>; 2] = [
        vec![],
        vec![("PROVIDER", "Acme"), ("OPENAI_API_KEY", OPENAI_KEY)],
    ];
    for variables in settings {
        let rig = Rig::with_settings(&variables);
        rig.answer_retrievals(&["first"]);
        rig.provider
            .set_answers(&[REFINE, &refinement_answer(REFINED)]);

        let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 2)
            .await
            .expect("the standard result");

        assert_eq!(
            result,
            answer("first"),
            "{variables:?}: the standard result, unchanged: no report"
        );
        assert!(
            rig.provider.requests().is_empty(),
            "{variables:?}: no call to the provider"
        );
        assert_eq!(rig.questions(), [QUERY], "{variables:?}: one retrieval");
    }
}

#[tokio::test]
async fn openrouter_without_a_key_falls_back_without_a_report_scenario_24() {
    let settings: [Vec<(&str, &str)>; 2] = [
        vec![
            ("PROVIDER", "openrouter"),
            ("DSPY_MODEL", "openai/gpt-4o-mini"),
            ("OPENAI_API_KEY", OPENAI_KEY),
        ],
        vec![
            ("PROVIDER", "openrouter"),
            ("DSPY_MODEL", "openai/gpt-4o-mini"),
            ("OPENROUTER_API_KEY", ""),
        ],
    ];
    for variables in settings {
        let rig = Rig::with_settings(&variables);
        rig.answer_retrievals(&["first"]);
        rig.provider
            .set_answers(&[REFINE, &refinement_answer(REFINED)]);

        let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
            .await
            .expect("the standard result");

        assert_eq!(
            result,
            answer("first"),
            "{variables:?}: the standard result, without a report"
        );
        assert!(
            rig.provider.requests().is_empty(),
            "{variables:?}: the key of OpenAI opens no OpenRouter, and an empty key is none"
        );
        assert_eq!(rig.questions(), [QUERY]);
    }
}

#[tokio::test]
async fn openrouter_configured_gives_a_report_scenario_23() {
    let rig = Rig::with_settings(&[
        ("PROVIDER", "OpenRouter"),
        ("DSPY_MODEL", "openai/gpt-4o-mini"),
        ("OPENROUTER_API_KEY", OPENROUTER_KEY),
        ("OPENROUTER_SITE_URL", "https://example.test"),
    ]);
    rig.answer_retrievals(&["first", "second"]);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                1,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the settings of OpenRouter run the loop"
    );
    let requests = rig.provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {OPENROUTER_KEY}").as_str())
    );
    assert_eq!(
        requests[0].header("http-referer"),
        Some("https://example.test")
    );
    assert_eq!(requests[0].header("x-title"), Some("RAGFlow MCP Server"));
    assert_eq!(
        rig.provider_bodies()[0]["model"],
        "openai/gpt-4o-mini",
        "the name as the setting holds it goes to OpenRouter"
    );
}

#[tokio::test]
async fn openai_configured_gives_a_report_scenario_25() {
    let rig = Rig::with_settings(&[
        ("DSPY_MODEL", "openai/gpt-4o-mini"),
        ("OPENAI_API_KEY", OPENAI_KEY),
    ]);
    rig.answer_retrievals(&["first", "second"]);
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED)]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("deepened");

    assert_eq!(
        result,
        with_report(
            answer("second"),
            &report(
                REFINED,
                &[QUERY, REFINED],
                1,
                &[analysis(1, true), refinement(1, REFINED)]
            )
        ),
        "the settings of OpenAI run the loop"
    );
    let requests = rig.provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {OPENAI_KEY}").as_str())
    );
    assert_eq!(requests[0].header("http-referer"), None);
    assert_eq!(requests[0].header("x-title"), None);
    assert_eq!(
        rig.provider_bodies()[0]["model"],
        "gpt-4o-mini",
        "OpenAI gets the name without openai/"
    );
}

#[tokio::test]
async fn every_retrieval_of_a_run_carries_the_same_options_and_the_same_document_filter() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second", "third"]);
    let mut request =
        RetrievalRequest::new(vec!["ds1".to_owned(), "ds2".to_owned()], QUERY.to_owned());
    request.top_k = 500;
    request.similarity_threshold = 0.3;
    request.page = 2;
    request.page_size = 5;
    request.document_name = Some("secret-report.pdf".to_owned());
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(REFINED), ENOUGH]);

    let result = retrieval_with_deepening(&rig.client, &rig.slot, &request, 2)
        .await
        .expect("deepened");

    let bodies = rig.retrieval_bodies();
    assert_eq!(bodies.len(), 2, "the first search and one re-search");
    for body in &bodies {
        assert_eq!(body["dataset_ids"], json!(["ds1", "ds2"]));
        assert_eq!(body["top_k"], 500);
        assert_eq!(body["similarity_threshold"], 0.3);
        assert_eq!(body["page"], 2);
        assert_eq!(body["page_size"], 5);
        assert_eq!(
            body["document_ids"],
            json!(["doc1"]),
            "the same document filter"
        );
    }
    assert_eq!(rig.questions(), [QUERY, REFINED]);
    assert_eq!(
        rig.ragflow
            .requests_to("GET", "/api/v1/datasets/ds1/documents")
            .len(),
        2,
        "each retrieval resolves the document name, as v0.2.1 does"
    );
    let expected = report(
        REFINED,
        &[QUERY, REFINED],
        2,
        &[
            analysis(1, true),
            refinement(1, REFINED),
            analysis(2, false),
        ],
    );
    assert_eq!(
        keys(&result["metadata"]),
        ["document_filtering", "deepening"]
    );
    assert_eq!(
        result["metadata"]["document_filtering"]["status"],
        "single_match"
    );
    assert_eq!(result["metadata"]["deepening"], expected);
    assert_eq!(result["data"], answer("second")["data"]);
}

#[tokio::test]
async fn the_settings_are_read_again_after_an_invalid_configuration() {
    let rig = Rig::with_settings(&[]);
    rig.answer_retrievals(&["first", "second"]);
    rig.provider.set_answers(&[ENOUGH]);

    let first = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("the standard result");
    assert_eq!(first, answer("first"), "without a key: the standard result");
    assert!(rig.provider.requests().is_empty());

    rig.settings
        .variables
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(("OPENAI_API_KEY", OPENAI_KEY));
    let second = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect("deepened");

    assert_eq!(
        second,
        with_report(
            answer("second"),
            &report(QUERY, &[QUERY], 1, &[analysis(1, false)])
        ),
        "the settings are read again on the next call"
    );
    assert_eq!(rig.schemas(), ["analysis"]);
}

#[tokio::test]
async fn an_answer_whose_metadata_is_not_an_object_fails_the_call() {
    let rig = Rig::start();
    let mut broken = answer("first");
    broken["metadata"] = json!("none");
    rig.ragflow.script("POST", RETRIEVAL, &[broken]);
    rig.provider.set_answers(&[ENOUGH]);

    let error = retrieval_with_deepening(&rig.client, &rig.slot, &a_request(), 1)
        .await
        .expect_err("the answer cannot carry the report");

    assert_eq!(
        error,
        ToolError::Api(
            "Retrieval query failed: metadata of the answer is not an object".to_owned()
        )
    );
}

#[tokio::test]
async fn the_research_sends_the_refined_query_as_a_query_of_the_call() {
    let rig = Rig::start();
    rig.answer_retrievals(&["first", "second"]);
    let given = "  revenue of \"Acme\" in 2024 <detail>  ";
    rig.provider
        .set_answers(&[REFINE, &refinement_answer(given)]);
    let provider = rig.slot.provider().expect("configured");

    let result = deepen(&rig.client, provider.as_ref(), &a_request(), 1, LATER)
        .await
        .expect("deepened");

    let sent = "revenue of Acme in 2024 detail";
    assert_eq!(
        rig.questions(),
        [QUERY, sent],
        "trimmed and without the characters a query loses"
    );
    assert_eq!(
        result["metadata"]["deepening"]["queries_used"],
        json!([QUERY, sent])
    );
    assert_eq!(
        result["metadata"]["deepening"]["refinement_log"][1]["refined_query"], given,
        "the log shows the query as the provider gave it"
    );
}

// PART3
