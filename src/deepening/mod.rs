//! Query deepening: `retrieval_with_deepening` and its metadata.
//!
//! A provider answers the two questions of a pass. [`Prompt`] is one of these questions and
//! [`Provider`] is what answers it; [`llm`] is the provider the release talks to, configured
//! from the settings, and [`prompts`] holds the questions and the inputs they get from a
//! retrieval. The loop is here: [`retrieval_with_deepening`] retrieves with the original
//! query and then runs the passes of the level that was asked for, as far as the time
//! budget allows, and puts what it did under `metadata.deepening` of the answer. The
//! combined result of level 3 comes with task 3.4.

pub mod llm;
pub mod prompts;

use std::fmt;
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::deepening::llm::ProviderSlot;
use crate::deepening::prompts::{Analysis, Refinement, analysis_prompt, refinement_prompt};
use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::ragflow::retrieval::RetrievalRequest;
use crate::validation::{redact, validate_query};

/// The time budget of a deepening: for the whole tool call, counted from the start of the
/// first retrieval (criterion 7.15; design decision 18).
pub const BUDGET: Duration = Duration::from_secs(60);
/// The most passes a level asks for (Table 8 of the requirements).
const MAX_PASSES: u8 = 3;

/// One question to the provider, sent as one chat-completion request.
///
/// The system message carries the field list of the schema, the user message the inputs of
/// the question. The provider answers with a JSON object that follows the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    /// The system message.
    pub system: String,
    /// The user message.
    pub user: String,
    /// The name of the schema, which the request carries with it.
    pub schema_name: String,
    /// The JSON schema of the answer, sent as the response format of the request.
    pub schema: Value,
}

/// Why a call to the provider gave no answer that can be used (criteria 7.8 and 7.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// The deadline of the call passed before the answer came (criterion 7.15).
    Deadline,
    /// The provider could not be reached or answered with an error. The text says what
    /// happened.
    Call(String),
    /// The answer came but cannot be used: it is not a JSON object, or it is one without a
    /// field of the question or with a field of another type. The text says what is wrong.
    Answer(String),
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Deadline => f.write_str("the call ended at its deadline"),
            Self::Call(text) => write!(f, "the call failed: {text}"),
            Self::Answer(text) => write!(f, "the answer cannot be used: {text}"),
        }
    }
}

/// A chat-completion provider that answers a [`Prompt`] with a JSON object.
///
/// The trait returns its future with an explicit `Send` bound, so that a function awaiting a
/// provider can itself run on a task that needs `Send`; for the same reason it is used as a
/// generic parameter and not as a trait object.
pub trait Provider {
    /// Sends `prompt` as one chat-completion request and returns the answer as a JSON object.
    /// A request that is repeated because it failed is still one call.
    ///
    /// The call ends at `deadline` at the latest: a call still running then is cancelled, and
    /// a call whose deadline has passed sends nothing (criterion 7.15). The deadline comes
    /// from the caller, who holds the budget of the whole tool call.
    ///
    /// # Errors
    ///
    /// - [`ProviderError::Deadline`] when the deadline passed.
    /// - [`ProviderError::Call`] when the request failed or the provider answered with an
    ///   error.
    /// - [`ProviderError::Answer`] when the answer is not a JSON object.
    fn complete_json(
        &self,
        prompt: &Prompt,
        deadline: Instant,
    ) -> impl Future<Output = Result<Value, ProviderError>> + Send + '_;
}

/// Runs the retrieval `request` with query deepening of `level` (criteria 7.1 to 7.3, 7.9
/// to 7.12, 7.14 and 7.15).
///
/// Level 0 runs the standard retrieval and makes no call to the provider (criterion 7.1).
/// From level 1 on the provider comes from `slot`: when it is not configured or its
/// configuration is invalid, the reason is logged and the standard retrieval comes back
/// without `metadata.deepening` (criteria 7.2 and 7.14). Otherwise [`deepen`] runs the loop
/// with the budget of [`BUDGET`].
///
/// # Errors
///
/// - As [`deepen`]: only a failure of the first retrieval fails the call.
pub async fn retrieval_with_deepening(
    client: &RagflowClient,
    slot: &ProviderSlot,
    request: &RetrievalRequest,
    level: u8,
) -> Result<Value, ToolError> {
    if level == 0 {
        return client.retrieval_query(request).await;
    }
    let provider = match slot.provider() {
        Ok(provider) => provider,
        Err(error) => {
            // The message of Table 7 goes to the log, and the call goes on as a standard
            // retrieval (criterion 7.14).
            tracing::error!("Query deepening is not available: {}", redact(&error.0));
            tracing::info!("Falling back to standard retrieval");
            return client.retrieval_query(request).await;
        }
    };
    deepen(client, provider.as_ref(), request, level, BUDGET).await
}

/// The loop of deepening: the retrieval with the original query, then up to as many passes
/// as `level` asks for (Table 8), all within `budget` counted from the start of the first
/// retrieval (criterion 7.15).
///
/// A pass asks the provider for an analysis of the current results; when it says that no
/// refinement is needed, the loop stops. Otherwise the pass asks for a refined query and
/// retrieves again with it, with the same datasets, options and document filter as the
/// first retrieval (criterion 7.10). A provider call that fails, hits the budget or gives an
/// answer that cannot be used, a refined query that fails the validation of a query, a
/// re-search that fails, and the budget that runs out all end the loop, which gives the
/// result of the last search that succeeded with the entries of the log written so far
/// (criterion 7.9). The answer carries `metadata.deepening` (criteria 7.11 and 7.12). At
/// level 3 the result is the one of the last search, until the combined result of task 3.4.
///
/// `budget` is [`BUDGET`] in the release; a test gives a shorter one. The provider is a
/// generic parameter so that the loop can run on a task that needs `Send`.
///
/// # Errors
///
/// - [`ToolError::Connection`] with `Failed to connect to RAGFlow API: the retrieval ran
///   past the time budget of the deepening` when the first retrieval did not end within
///   the budget.
/// - The errors of [`RagflowClient::retrieval_query`] when the first retrieval fails: only
///   that failure fails the call (criterion 7.9).
/// - [`ToolError::Api`] with `Retrieval query failed: metadata of the answer is not an
///   object` when the answer of the last search holds a `metadata` that is not an object
///   and so cannot carry the report of the deepening.
pub async fn deepen<P>(
    client: &RagflowClient,
    provider: &P,
    request: &RetrievalRequest,
    level: u8,
    budget: Duration,
) -> Result<Value, ToolError>
where
    P: Provider + Sync,
{
    let deadline = Instant::now() + budget;
    // The first retrieval, with the original query. Its failure is the only one that fails
    // the call (criterion 7.9). It does not start once the budget has run out (criterion
    // 7.15).
    if Instant::now() >= deadline {
        return Err(budget_error());
    }
    let mut current = match search(client, request, deadline).await {
        Searched::Answered(response) => response,
        Searched::Failed(error) => return Err(error),
        Searched::OutOfBudget => return Err(budget_error()),
    };
    let mut run = Run::new(&request.query, level);
    for pass in 1..=passes(level) {
        tracing::info!("Starting deepening pass {pass}");
        match one_pass(
            client, provider, request, &mut run, &current, pass, deadline,
        )
        .await
        {
            Some(response) => current = response,
            None => break,
        }
    }
    tracing::info!(
        "Query deepening completed. {} searches ran.",
        run.queries_used.len()
    );
    attach(&mut current, run.metadata())?;
    Ok(current)
}

/// The passes a level asks for: one, two or three (Table 8), and three at the most.
fn passes(level: u8) -> u8 {
    level.min(MAX_PASSES)
}

/// How a pass ended: with a re-search that answered, or with the end of the loop.
///
/// The function returns the answer of the re-search, or `None` when the loop ends: because
/// the analysis asked for no refinement, which it logs itself, or because something failed,
/// which is logged where it happens (criterion 7.9).
async fn one_pass<P>(
    client: &RagflowClient,
    provider: &P,
    request: &RetrievalRequest,
    run: &mut Run,
    current: &Value,
    pass: u8,
    deadline: Instant,
) -> Option<Value>
where
    P: Provider,
{
    // The analysis of the current results (criterion 7.5).
    let answer = ask(
        provider,
        &analysis_prompt(&run.original_query, current),
        pass,
        deadline,
    )
    .await?;
    let analysis = match Analysis::parse(answer) {
        Ok(analysis) => analysis,
        Err(error) => return ends(pass, &error),
    };
    run.log.push(analysis_entry(pass, &analysis));
    if !analysis.refinement_needed {
        tracing::info!("Refinement not needed at pass {pass}, stopping");
        return None;
    }

    // The refinement (criterion 7.7).
    let answer = ask(
        provider,
        &refinement_prompt(
            &run.original_query,
            &analysis.missing_aspects,
            pass,
            current,
        ),
        pass,
        deadline,
    )
    .await?;
    let refinement = match Refinement::parse(answer) {
        Ok(refinement) => refinement,
        Err(error) => return ends(pass, &error),
    };
    run.log.push(refinement_entry(pass, &refinement));

    // The refined query is a query of the call: it passes the validation of a query or the
    // loop ends, and no request is sent.
    let refined = match validate_query(&Value::String(refinement.refined_query)) {
        Ok(query) => query,
        Err(error) => {
            tracing::warn!(
                "Deepening ends at pass {pass}: the refined query is not a valid query: {}",
                redact(&error.tool_text())
            );
            return None;
        }
    };

    // The re-search, with everything else as the first retrieval (criterion 7.10). It does
    // not start once the budget has run out (criterion 7.15).
    if Instant::now() >= deadline {
        tracing::warn!("Deepening ends at pass {pass}: the budget has run out");
        return None;
    }
    let again = RetrievalRequest {
        query: refined.clone(),
        ..request.clone()
    };
    run.sent(refined.clone());
    match search(client, &again, deadline).await {
        Searched::Answered(response) => {
            run.final_query = refined;
            Some(response)
        }
        Searched::Failed(_) => {
            // retrieval_query logged the error.
            tracing::error!("Deepening ends at pass {pass}: the re-search failed");
            None
        }
        Searched::OutOfBudget => {
            tracing::warn!("Deepening ends at pass {pass}: the re-search ran past the budget");
            None
        }
    }
}

/// Asks the provider one question of pass `pass`: the answer, or `None` when the loop ends
/// because the budget has run out or the call failed (criteria 7.9 and 7.15).
async fn ask<P>(provider: &P, prompt: &Prompt, pass: u8, deadline: Instant) -> Option<Value>
where
    P: Provider,
{
    if Instant::now() >= deadline {
        tracing::warn!("Deepening ends at pass {pass}: the budget has run out");
        return None;
    }
    match provider.complete_json(prompt, deadline).await {
        Ok(answer) => Some(answer),
        Err(error) => ends(pass, &error),
    }
}

/// Logs why the loop ends at pass `pass`, and ends it.
fn ends(pass: u8, error: &ProviderError) -> Option<Value> {
    let text = redact(&error.to_string());
    if *error == ProviderError::Deadline {
        tracing::warn!("Deepening ends at pass {pass}: {text}");
    } else {
        tracing::error!("Deepening ends at pass {pass}: {text}");
    }
    None
}

/// What a retrieval of the deepening gave.
enum Searched {
    /// RAGFlow answered.
    Answered(Value),
    /// RAGFlow was not reached or answered with an error; `retrieval_query` logged it.
    Failed(ToolError),
    /// The retrieval was still running when the budget ran out, which cancelled it.
    OutOfBudget,
}

/// One retrieval of the deepening under the budget (criterion 7.15).
async fn search(client: &RagflowClient, request: &RetrievalRequest, deadline: Instant) -> Searched {
    match timeout_at(deadline, client.retrieval_query(request)).await {
        Ok(Ok(response)) => Searched::Answered(response),
        Ok(Err(error)) => Searched::Failed(error),
        Err(_) => Searched::OutOfBudget,
    }
}

/// The failure of the first retrieval when it did not end within the budget: the form of a
/// connection error of the transport, whose timeout is one too.
fn budget_error() -> ToolError {
    ToolError::Connection(
        "Failed to connect to RAGFlow API: the retrieval ran past the time budget of the deepening"
            .to_owned(),
    )
}

/// What a deepening did, for `metadata.deepening` (criteria 7.11 and 7.12).
#[derive(Debug)]
struct Run {
    /// The query of the call.
    original_query: String,
    /// The query of the search whose results come back.
    final_query: String,
    /// The query of every search that was sent, in their order: the first one and each
    /// re-search, whether or not it answered.
    queries_used: Vec<String>,
    /// The level that was asked for.
    level: u8,
    /// One entry per completed analysis and one per completed refinement.
    log: Vec<Value>,
}

impl Run {
    /// The run of a call with `original_query` at `level`, before its first pass.
    fn new(original_query: &str, level: u8) -> Self {
        Self {
            original_query: original_query.to_owned(),
            final_query: original_query.to_owned(),
            queries_used: vec![original_query.to_owned()],
            level,
            log: Vec::new(),
        }
    }

    /// Notes that a re-search with `query` was sent.
    fn sent(&mut self, query: String) {
        self.queries_used.push(query);
    }

    /// `metadata.deepening`: the keys of criterion 7.11 in the order it lists them. The
    /// result combines several searches from task 3.4 on, so `merged` is false here and
    /// `unique_chunks` does not come.
    fn metadata(&self) -> Value {
        json!({
            "original_query": self.original_query,
            "final_query": self.final_query,
            "queries_used": self.queries_used,
            "deepening_level": self.level,
            "refinement_log": self.log,
            "merged": false,
            "searches_run": self.queries_used.len(),
        })
    }
}

/// The entry of a completed analysis in the log (criterion 7.12).
fn analysis_entry(pass: u8, analysis: &Analysis) -> Value {
    json!({
        "iteration": pass,
        "stage": "analysis",
        "result_quality": analysis.result_quality,
        "missing_aspects": analysis.missing_aspects,
        "refinement_needed": analysis.refinement_needed,
    })
}

/// The entry of a completed refinement in the log (criterion 7.12).
fn refinement_entry(pass: u8, refinement: &Refinement) -> Value {
    json!({
        "iteration": pass,
        "stage": "refinement",
        "refined_query": refinement.refined_query,
        "reasoning": refinement.refinement_reasoning,
        "expected_improvement": refinement.expected_improvement,
    })
}

/// Puts `deepening` under `metadata.deepening` of the answer of the last search (criterion
/// 7.11): `metadata` is added at its end when the answer has none, as the document filter
/// adds it, and an answer whose `metadata` is not an object cannot carry it.
///
/// # Errors
///
/// - [`ToolError::Api`] with `Retrieval query failed: metadata of the answer is not an
///   object` when the answer holds a `metadata` that is not an object; the port fails on
///   the same answer when a document filter was resolved (criterion 8.23).
/// - [`ToolError::Api`] with `Invalid response format from RAGFlow API` when the answer is
///   not an object, which `retrieval_query` does not let through.
fn attach(answer: &mut Value, deepening: Value) -> Result<(), ToolError> {
    let Some(entries) = answer.as_object_mut() else {
        return Err(ToolError::Api(
            "Invalid response format from RAGFlow API".to_owned(),
        ));
    };
    let metadata = entries.entry("metadata").or_insert_with(|| json!({}));
    let Some(fields) = metadata.as_object_mut() else {
        let detail = "metadata of the answer is not an object";
        tracing::error!("Unexpected error in retrieval query: {}", redact(detail));
        return Err(ToolError::Api(format!("Retrieval query failed: {detail}")));
    };
    fields.insert("deepening".to_owned(), deepening);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{BUDGET, Run, analysis_entry, attach, passes, refinement_entry};
    use crate::deepening::prompts::{Analysis, Refinement};
    use crate::error::ToolError;

    /// The keys of an object, in their order.
    fn keys(value: &Value) -> Vec<&str> {
        value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn a_level_gives_one_two_or_three_passes_and_never_more() {
        assert_eq!(passes(0), 0);
        assert_eq!(passes(1), 1);
        assert_eq!(passes(2), 2);
        assert_eq!(passes(3), 3);
        assert_eq!(passes(4), 3, "at most three passes");
    }

    #[test]
    fn the_budget_is_sixty_seconds() {
        assert_eq!(BUDGET, Duration::from_secs(60));
    }

    #[test]
    fn the_report_lists_the_keys_of_criterion_7_11_in_its_order() {
        let run = Run::new("What is the revenue?", 2);

        let report = run.metadata();

        assert_eq!(
            keys(&report),
            [
                "original_query",
                "final_query",
                "queries_used",
                "deepening_level",
                "refinement_log",
                "merged",
                "searches_run",
            ]
        );
        assert_eq!(
            report,
            json!({
                "original_query": "What is the revenue?",
                "final_query": "What is the revenue?",
                "queries_used": ["What is the revenue?"],
                "deepening_level": 2,
                "refinement_log": [],
                "merged": false,
                "searches_run": 1,
            })
        );
    }

    #[test]
    fn every_search_that_was_sent_is_listed_and_counted() {
        let mut run = Run::new("original", 3);
        // The first re-search failed: the final query stays the one before it.
        run.sent("first refined".to_owned());
        run.sent("second refined".to_owned());
        run.final_query = "second refined".to_owned();

        let report = run.metadata();

        assert_eq!(
            report["queries_used"],
            json!(["original", "first refined", "second refined"])
        );
        assert_eq!(report["final_query"], "second refined");
        assert_eq!(report["searches_run"], 3);
        assert_eq!(report["deepening_level"], 3);
    }

    #[test]
    fn the_log_entries_carry_the_fields_of_criterion_7_12() {
        let analysis = Analysis {
            missing_aspects: vec!["the fiscal year".to_owned()],
            ambiguous_terms: vec!["revenue".to_owned()],
            result_quality: "good".to_owned(),
            refinement_needed: true,
        };
        assert_eq!(
            analysis_entry(2, &analysis),
            json!({
                "iteration": 2,
                "stage": "analysis",
                "result_quality": "good",
                "missing_aspects": ["the fiscal year"],
                "refinement_needed": true,
            })
        );

        let refinement = Refinement {
            refined_query: "revenue of 2024".to_owned(),
            refinement_reasoning: "the year is missing".to_owned(),
            expected_improvement: "chunks that name the year".to_owned(),
        };
        assert_eq!(
            refinement_entry(1, &refinement),
            json!({
                "iteration": 1,
                "stage": "refinement",
                "refined_query": "revenue of 2024",
                "reasoning": "the year is missing",
                "expected_improvement": "chunks that name the year",
            })
        );
    }

    #[test]
    fn the_report_goes_under_a_metadata_added_at_the_end_of_the_answer() {
        let mut answer = json!({"code": 0, "data": {"chunks": []}});

        attach(&mut answer, json!({"original_query": "revenue"})).expect("attached");

        assert_eq!(
            answer,
            json!({
                "code": 0,
                "data": {"chunks": []},
                "metadata": {"deepening": {"original_query": "revenue"}},
            })
        );
    }

    #[test]
    fn the_report_goes_after_what_the_metadata_holds_and_keeps_its_place() {
        let mut answer = json!({
            "code": 0,
            "metadata": {"document_filtering": {"status": "single_match"}},
            "data": {},
        });

        attach(&mut answer, json!({})).expect("attached");

        assert_eq!(keys(&answer), ["code", "metadata", "data"]);
        assert_eq!(
            answer["metadata"],
            json!({
                "document_filtering": {"status": "single_match"},
                "deepening": {},
            })
        );
    }

    #[test]
    fn an_answer_whose_metadata_is_not_an_object_cannot_carry_the_report() {
        for metadata in [json!("none"), json!(null), json!([])] {
            let mut answer = json!({"code": 0, "metadata": metadata});

            assert_eq!(
                attach(&mut answer, json!({})),
                Err(ToolError::Api(
                    "Retrieval query failed: metadata of the answer is not an object".to_owned()
                ))
            );
            assert_eq!(
                answer,
                json!({"code": 0, "metadata": metadata}),
                "the answer is left as it was"
            );
        }
    }

    #[test]
    fn an_answer_that_is_not_an_object_fails_as_the_retrieval_fails_on_it() {
        let mut answer = json!([]);

        assert_eq!(
            attach(&mut answer, json!({})),
            Err(ToolError::Api(
                "Invalid response format from RAGFlow API".to_owned()
            ))
        );
    }
}
