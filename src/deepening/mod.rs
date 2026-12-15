//! Query deepening: `retrieval_with_deepening` and its metadata.
//!
//! A provider answers the two questions of a pass. [`Prompt`] is one of these questions and
//! [`Provider`] is what answers it; [`llm`] is the provider the release talks to, configured
//! from the settings, and [`prompts`] holds the questions and the inputs they get from a
//! retrieval. The loop is here: [`retrieval_with_deepening`] retrieves with the original
//! query and then runs the passes of the level that was asked for, as far as the time
//! budget allows, and puts what it did under `metadata.deepening` of the answer. At
//! level 3 the answer is the combined result of every search that succeeded
//! ([`combine_searches`]).

pub mod llm;
pub mod prompts;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::deepening::llm::ProviderSlot;
use crate::deepening::prompts::{Analysis, Refinement, analysis_prompt, chunks, refinement_prompt};
use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::ragflow::retrieval::RetrievalRequest;
use crate::validation::{redact, validate_query};

/// The time budget of a deepening: for the whole tool call, counted from the start of the
/// first retrieval (criterion 7.15; design decision 18).
pub const BUDGET: Duration = Duration::from_secs(60);
/// The most passes a level asks for (Table 8 of the requirements).
const MAX_PASSES: u8 = 3;
/// The level whose result combines every search of the call (Table 8 of the requirements).
const COMBINED_LEVEL: u8 = 3;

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
/// to 7.12, 7.14, 7.15 and 7.17).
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
/// level 3, when more than one search succeeded, the answer is the combined result of them
/// all ([`combine_searches`], criterion 7.17), built without a call to the provider, also
/// when the budget ended the loop early; otherwise it is the answer of the last search.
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
    // The answers of the searches that succeeded, in their order: the combined result of
    // level 3 is built from them (criterion 7.17).
    let mut succeeded = vec![current.clone()];
    let mut run = Run::new(&request.query, level);
    for pass in 1..=passes(level) {
        tracing::info!("Starting deepening pass {pass}");
        match one_pass(
            client, provider, request, &mut run, &current, pass, deadline,
        )
        .await
        {
            Some(response) => {
                current = response;
                succeeded.push(current.clone());
            }
            None => break,
        }
    }
    tracing::info!(
        "Query deepening completed. {} searches ran.",
        run.queries_used.len()
    );
    if level >= COMBINED_LEVEL && succeeded.len() > 1 {
        // Built without a call to the provider, also when the budget ended the loop early
        // (criterion 7.17); one search alone leaves its answer as it is.
        let found = collected(&succeeded);
        run.merged(found.len());
        current = combined(current, &found, page_size(request));
        tracing::info!(
            "Combined {} chunks from the {} searches that succeeded",
            found.len(),
            succeeded.len()
        );
    }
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
    /// The number of chunks the combined result holds before the cut, when the answer
    /// combines several searches (criterion 7.17); `None` when the answer is that of one
    /// search.
    combined: Option<usize>,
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
            combined: None,
        }
    }

    /// Notes that a re-search with `query` was sent.
    fn sent(&mut self, query: String) {
        self.queries_used.push(query);
    }

    /// Notes that the answer combines the searches that succeeded and holds
    /// `unique_chunks` chunks before the cut.
    fn merged(&mut self, unique_chunks: usize) {
        self.combined = Some(unique_chunks);
    }

    /// `metadata.deepening`: the keys of criterion 7.11 in the order it lists them, with
    /// `unique_chunks` after `searches_run` when the answer combines several searches.
    fn metadata(&self) -> Value {
        let mut report = json!({
            "original_query": self.original_query,
            "final_query": self.final_query,
            "queries_used": self.queries_used,
            "deepening_level": self.level,
            "refinement_log": self.log,
            "merged": self.combined.is_some(),
            "searches_run": self.queries_used.len(),
        });
        if let Some(unique_chunks) = self.combined {
            report["unique_chunks"] = json!(unique_chunks);
        }
        report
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

/// The combined result of level 3 (criterion 7.17): the answer of the last search with
/// the chunks of every search that succeeded in place of its own.
///
/// `responses` holds the answers of the searches that succeeded, in their order, and the
/// last one is the one the result is built on: every field of it stays as RAGFlow sent
/// it, except its chunks, wherever criterion 7.4 looks for them, and the `total` next to
/// them. The list holds each chunk once: a chunk that several searches found stays in the
/// copy with the highest `similarity`; the chunks are ordered by `similarity`, highest
/// first, a chunk without a numeric `similarity` last, and chunks of equal `similarity`
/// in the order of their discovery; then the list is cut to `page_size`. The `total` is
/// set to the number of chunks before the cut, and an answer without a `total` gets
/// none. The function makes no call, so the result is built the same way when the budget
/// ended deepening early.
///
/// An empty `responses` gives `Value::Null`.
#[must_use]
pub fn combine_searches(responses: &[Value], page_size: u64) -> Value {
    let Some(last) = responses.last() else {
        return Value::Null;
    };
    combined(last.clone(), &collected(responses), page_size)
}

/// The chunks of every search together, before the cut: each chunk once and in the order
/// of [`combine_searches`].
///
/// A chunk is one that several searches found by its `id`. The copy with the higher
/// `similarity` stays, where the chunk was first found; the sort is stable, so chunks of
/// equal `similarity` keep the order of their discovery.
fn collected(responses: &[Value]) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    // Where the chunk of an `id` is in `found`.
    let mut seen: HashMap<&Value, usize> = HashMap::new();
    for response in responses {
        for chunk in chunks(response) {
            let Some(id) = identity(chunk) else {
                found.push(chunk.clone());
                continue;
            };
            match seen.get(id).copied() {
                Some(at) => {
                    if higher(chunk, &found[at]) {
                        found[at] = chunk.clone();
                    }
                }
                None => {
                    seen.insert(id, found.len());
                    found.push(chunk.clone());
                }
            }
        }
    }
    found.sort_by(order);
    found
}

/// What makes a chunk one that several searches found: its `id`. A chunk that is not an
/// object, or whose `id` is missing or `null`, is never a repeat of another.
fn identity(chunk: &Value) -> Option<&Value> {
    chunk.as_object()?.get("id").filter(|id| !id.is_null())
}

/// The `similarity` of a chunk when it is a number.
fn similarity(chunk: &Value) -> Option<f64> {
    chunk.get("similarity")?.as_f64()
}

/// Whether the copy `chunk` of a chunk takes the place of the copy `kept` of it: by a
/// higher `similarity` only, so a copy without one never does.
fn higher(chunk: &Value, kept: &Value) -> bool {
    match (similarity(chunk), similarity(kept)) {
        (Some(found), Some(before)) => found > before,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The order of the combined list (criterion 7.17): by `similarity`, highest first; a
/// chunk without a numeric `similarity` last; chunks of equal `similarity` in the order
/// of their discovery, which the stable sort keeps.
fn order(first: &Value, second: &Value) -> Ordering {
    match (similarity(first), similarity(second)) {
        (Some(one), Some(two)) => two.partial_cmp(&one).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The answer of the last search as the combined result: `found` takes the place of its
/// chunks, wherever criterion 7.4 looks for them, cut to `page_size`, and the `total`
/// next to the chunks, when the answer has one, counts the chunks before the cut.
///
/// The documented shape keeps its `chunks` key, and `data.total` is its `total`. For a
/// `data` array the `total` is the one at the top level. An answer whose `data` is
/// neither an object nor an array has no place for the list, so `data` becomes an object
/// with the list as its `chunks`.
fn combined(last: Value, found: &[Value], page_size: u64) -> Value {
    let keep = found
        .len()
        .min(usize::try_from(page_size).unwrap_or(usize::MAX));
    let kept = Value::Array(found[..keep].to_vec());
    let before_cut = json!(found.len());
    let mut answer = last;
    if let Some(data) = answer.get_mut("data").and_then(Value::as_object_mut) {
        data.insert("chunks".to_owned(), kept);
        if let Some(total) = data.get_mut("total") {
            *total = before_cut;
        }
        return answer;
    }
    let Some(fields) = answer.as_object_mut() else {
        // Not an object, so there is nothing to put the list into.
        return answer;
    };
    let data = if fields.get("data").is_some_and(Value::is_array) {
        kept
    } else {
        json!({ "chunks": kept })
    };
    fields.insert("data".to_owned(), data);
    if let Some(total) = fields.get_mut("total") {
        *total = before_cut;
    }
    answer
}

/// The `page_size` of the call as a number of chunks. The validation of a tool lets only
/// 1 to 100 through; a negative one cuts the list to nothing.
fn page_size(request: &RetrievalRequest) -> u64 {
    u64::try_from(request.page_size).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{
        BUDGET, Run, analysis_entry, attach, combine_searches, page_size, passes, refinement_entry,
    };
    use crate::deepening::prompts::{Analysis, Refinement};
    use crate::error::ToolError;
    use crate::ragflow::retrieval::RetrievalRequest;

    /// The keys of an object, in their order.
    fn keys(value: &Value) -> Vec<&str> {
        value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect()
    }

    /// A chunk of the search `search` with an `id` and a `similarity`.
    fn chunk(id: &str, similarity: f64, search: &str) -> Value {
        json!({"id": id, "similarity": similarity, "search": search})
    }

    /// An answer of RAGFlow whose `data.chunks` are `items`, in the documented shape.
    fn answer(items: &[Value]) -> Value {
        json!({
            "code": 0,
            "data": {"total": items.len(), "chunks": items, "doc_aggs": {}},
        })
    }

    /// The `id`s of the chunks of `value`, in their order; empty text where a chunk has
    /// none.
    fn ids(value: &Value) -> Vec<&str> {
        super::chunks(value)
            .iter()
            .map(|item| item["id"].as_str().unwrap_or_default())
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

    #[test]
    fn a_chunk_found_by_two_searches_appears_once_in_the_copy_with_the_higher_similarity() {
        let first = answer(&[chunk("a", 0.4, "first"), chunk("b", 0.5, "first")]);
        let second = answer(&[chunk("a", 0.8, "second")]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(
            result["data"]["chunks"],
            json!([
                {"id": "a", "similarity": 0.8, "search": "second"},
                {"id": "b", "similarity": 0.5, "search": "first"},
            ]),
            "once, in the copy with the higher similarity, and ordered by it"
        );
    }

    #[test]
    fn a_later_copy_with_a_lower_similarity_does_not_take_the_place_of_the_one_found_first() {
        let first = answer(&[chunk("a", 0.8, "first")]);
        let second = answer(&[chunk("a", 0.4, "second")]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(ids(&result), ["a"]);
        assert_eq!(result["data"]["chunks"][0]["search"], "first");
    }

    #[test]
    fn copies_of_a_chunk_of_equal_similarity_keep_the_one_found_first() {
        let first = answer(&[chunk("a", 0.5, "first")]);
        let second = answer(&[chunk("a", 0.5, "second")]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(ids(&result), ["a"]);
        assert_eq!(result["data"]["chunks"][0]["search"], "first");
    }

    #[test]
    fn chunks_without_an_id_are_all_kept() {
        let without = json!({"content": "no id"});
        let null_id = json!({"id": null, "content": "a null id"});
        let first = answer(&[without.clone(), without]);
        let second = answer(&[json!({"content": "no id"}), null_id.clone(), null_id]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(result["data"]["chunks"].as_array().map(Vec::len), Some(5));
    }

    #[test]
    fn a_chunk_without_a_numeric_similarity_sorts_last() {
        let none = json!({"id": "none", "content": "no similarity"});
        let text = json!({"id": "text", "similarity": "0.9"});
        let first = answer(&[none, text, chunk("low", 0.1, "first")]);
        let second = answer(&[chunk("high", 0.99, "second")]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(ids(&result), ["high", "low", "none", "text"]);
    }

    #[test]
    fn chunks_of_equal_similarity_keep_the_order_of_discovery() {
        let first = answer(&[
            chunk("x", 0.5, "first"),
            chunk("y", 0.7, "first"),
            chunk("z", 0.5, "first"),
        ]);
        let second = answer(&[chunk("w", 0.7, "second"), chunk("v", 0.9, "second")]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(ids(&result), ["v", "y", "w", "x", "z"]);
    }

    #[test]
    fn the_list_is_cut_to_the_page_size_and_total_counts_the_chunks_before_the_cut() {
        let first = answer(&[
            chunk("a", 0.1, "first"),
            chunk("b", 0.9, "first"),
            chunk("c", 0.5, "first"),
        ]);
        let second = answer(&[chunk("d", 0.7, "second"), chunk("e", 0.3, "second")]);

        let result = combine_searches(&[first, second], 3);

        assert_eq!(ids(&result), ["b", "d", "c"]);
        assert_eq!(result["data"]["total"], 5, "the chunks before the cut");
    }

    #[test]
    fn an_answer_without_a_total_gets_none() {
        let first = answer(&[chunk("a", 0.5, "first")]);
        let last = json!({
            "code": 0,
            "data": {"chunks": [chunk("b", 0.9, "last")], "doc_aggs": {}},
        });

        let result = combine_searches(&[first, last], 10);

        assert_eq!(keys(&result["data"]), ["chunks", "doc_aggs"]);
    }

    #[test]
    fn chunks_are_read_from_data_chunks_and_from_a_data_array() {
        let mut object = answer(&[chunk("a", 0.5, "first")]);
        object["total"] = json!(99);
        let list = json!({"code": 0, "total": 99, "data": [chunk("b", 0.9, "second")]});

        let on_the_list = combine_searches(&[object.clone(), list.clone()], 10);
        assert_eq!(
            on_the_list,
            json!({
                "code": 0,
                "total": 2,
                "data": [
                    {"id": "b", "similarity": 0.9, "search": "second"},
                    {"id": "a", "similarity": 0.5, "search": "first"},
                ],
            }),
            "a `data` array is the list, and the `total` at the top level counts"
        );

        let on_the_object = combine_searches(&[list, object], 10);
        assert_eq!(ids(&on_the_object), ["b", "a"]);
        assert_eq!(on_the_object["data"]["total"], 2);
        assert_eq!(
            on_the_object["total"], 99,
            "a `total` that is not next to the chunks is not touched"
        );
    }

    #[test]
    fn every_other_field_of_the_last_answer_is_kept() {
        let first = answer(&[chunk("a", 0.5, "first")]);
        let last = json!({
            "code": 0,
            "message": "ok",
            "data": {
                "doc_aggs": {"doc1": 1},
                "total": 1,
                "chunks": [chunk("b", 0.9, "last")],
            },
            "metadata": {"document_filtering": {"status": "not_found"}},
        });

        let result = combine_searches(&[first, last], 10);

        assert_eq!(keys(&result), ["code", "message", "data", "metadata"]);
        assert_eq!(keys(&result["data"]), ["doc_aggs", "total", "chunks"]);
        assert_eq!(ids(&result), ["b", "a"]);
        assert_eq!(result["data"]["total"], 2);
        assert_eq!(result["message"], "ok");
        assert_eq!(result["data"]["doc_aggs"], json!({"doc1": 1}));
        assert_eq!(
            result["metadata"],
            json!({"document_filtering": {"status": "not_found"}})
        );
    }

    #[test]
    fn a_last_answer_whose_data_is_neither_an_object_nor_an_array_gets_the_documented_shape() {
        let first = answer(&[chunk("a", 0.5, "first"), chunk("b", 0.8, "first")]);
        for data in [json!(null), json!("none"), json!(7)] {
            let last = json!({"code": 0, "data": data, "total": 1});

            let result = combine_searches(&[first.clone(), last], 10);

            assert_eq!(keys(&result), ["code", "data", "total"]);
            assert_eq!(ids(&result), ["b", "a"]);
            assert_eq!(keys(&result["data"]), ["chunks"]);
            assert_eq!(result["total"], 2);
        }

        let result = combine_searches(&[first, json!({"code": 0})], 10);

        assert_eq!(keys(&result), ["code", "data"]);
        assert_eq!(ids(&result), ["b", "a"]);
    }

    #[test]
    fn one_answer_gives_its_own_chunks() {
        let only = answer(&[chunk("b", 0.9, "only"), chunk("a", 0.5, "only")]);

        let result = combine_searches(std::slice::from_ref(&only), 10);

        assert_eq!(result, only);
    }

    #[test]
    fn a_copy_with_a_similarity_takes_the_place_of_one_without_and_not_the_other_way() {
        let first = answer(&[
            json!({"id": "a", "content": "none"}),
            chunk("b", 0.5, "first"),
        ]);
        let second = answer(&[
            chunk("a", 0.3, "second"),
            json!({"id": "b", "content": "none"}),
        ]);

        let result = combine_searches(&[first, second], 10);

        assert_eq!(
            result["data"]["chunks"],
            json!([
                {"id": "b", "similarity": 0.5, "search": "first"},
                {"id": "a", "similarity": 0.3, "search": "second"},
            ]),
            "for a the copy with the similarity stays; for b the one found first does"
        );
    }

    #[test]
    fn the_page_size_of_a_call_counts_chunks_and_a_negative_one_nothing() {
        let mut request = RetrievalRequest::new(vec!["ds1".to_owned()], "a query".to_owned());
        request.page_size = 7;
        assert_eq!(page_size(&request), 7);

        request.page_size = -1;
        assert_eq!(page_size(&request), 0);
    }

    #[test]
    fn no_answer_gives_null() {
        assert_eq!(combine_searches(&[], 10), Value::Null);
    }

    #[test]
    fn a_last_answer_that_is_not_an_object_comes_back_as_it_is() {
        let first = answer(&[chunk("a", 0.5, "first")]);

        let result = combine_searches(&[first, json!([])], 10);

        assert_eq!(result, json!([]));
    }

    #[test]
    fn the_report_of_a_combined_answer_counts_its_chunks_after_searches_run() {
        let mut run = Run::new("original", 3);
        run.sent("first refined".to_owned());
        run.merged(7);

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
                "unique_chunks",
            ]
        );
        assert_eq!(report["merged"], true);
        assert_eq!(report["searches_run"], 2);
        assert_eq!(report["unique_chunks"], 7);
    }
}
