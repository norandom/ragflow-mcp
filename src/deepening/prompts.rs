//! The two questions of a pass and what is made of their answers.
//!
//! The questions are those of the DSPy signatures of v0.2.1 (`dspy/deepening.py`, lines 14
//! to 50): the field names and their descriptions are the same, the wording of DSPy's prompts
//! is not ported. Each question is a [`Prompt`]: the system message lists the fields, the
//! user message holds the inputs, and the JSON schema of the answer goes with the request.
//! [`content_summary`] and [`key_context`] build the inputs of the analysis and of the
//! refinement from a retrieval response (criteria 7.4 to 7.7), as v0.2.1 builds them.
//! [`Analysis::parse`] and [`Refinement::parse`] turn an answer into typed values and refuse
//! an answer that is not a JSON object or lacks a field (criterion 7.8).

use serde_json::{Map, Value, json};

use crate::deepening::llm::kind;
use crate::deepening::{Prompt, ProviderError};

/// How many chunks the summary shows (criterion 7.5).
const SUMMARY_CHUNKS: usize = 5;
/// How many characters of a chunk the summary shows; a longer chunk is followed by `...`
/// (criterion 7.5).
const SNIPPET_CHARACTERS: usize = 300;
/// How many chunks the context joins (criterion 7.7).
const CONTEXT_CHUNKS: usize = 3;
/// How many characters the context holds (criterion 7.7).
const CONTEXT_CHARACTERS: usize = 500;
/// The line between two results of the summary (criterion 7.5).
const BETWEEN_RESULTS: &str = "\n---\n";
/// What follows a snippet that was cut (criterion 7.5).
const CUT_MARK: &str = "...";
/// The summary when the retrieval has no chunks (criterion 7.6).
pub const NO_RESULTS: &str = "No results found";
/// The summary when no chunk has content (criterion 7.6).
pub const NO_CONTENT: &str = "No content found in results";
/// The context when there is nothing to take it from (criterion 7.7).
pub const NO_CONTEXT: &str = "No context available";

/// What the analysis is asked (`AnalyzeSearchResults`).
const ANALYSIS_INSTRUCTION: &str =
    "Analyze search results to identify what information is missing or unclear";
const ANALYSIS_INPUTS: [Field; 3] = [
    field(
        "original_query",
        Kind::Text,
        "The user's original search query",
    ),
    field(
        "search_results",
        Kind::Text,
        "Summary of top search results from RAGFlow",
    ),
    field("result_count", Kind::Integer, "Number of results found"),
];
const ANALYSIS_OUTPUTS: [Field; 4] = [
    field(
        "missing_aspects",
        Kind::List,
        "What aspects of the query aren't well covered in results",
    ),
    field(
        "ambiguous_terms",
        Kind::List,
        "Terms that might need clarification or expansion",
    ),
    field(
        "result_quality",
        Kind::Text,
        "Assessment of result quality: 'excellent', 'good', 'poor', or 'insufficient'",
    ),
    field(
        "refinement_needed",
        Kind::Boolean,
        "Whether query refinement would likely improve results",
    ),
];

/// What the refinement is asked (`RefineQuery`).
const REFINEMENT_INSTRUCTION: &str = "Generate a refined search query based on gap analysis";
const REFINEMENT_INPUTS: [Field; 4] = [
    field(
        "original_query",
        Kind::Text,
        "The user's original search query",
    ),
    field(
        "missing_aspects",
        Kind::List,
        "Information gaps identified in initial results",
    ),
    field(
        "context_from_results",
        Kind::Text,
        "Key themes and context from initial results",
    ),
    field(
        "refinement_iteration",
        Kind::Integer,
        "Which iteration of refinement (1, 2, 3, etc.)",
    ),
];
const REFINEMENT_OUTPUTS: [Field; 3] = [
    field(
        "refined_query",
        Kind::Text,
        "Improved query targeting missing information",
    ),
    field(
        "refinement_reasoning",
        Kind::Text,
        "Explanation of why this refinement should work better",
    ),
    field(
        "expected_improvement",
        Kind::Text,
        "What specific improvements are expected",
    ),
];
/// What the refinement is told from the second pass on (design, `prompts.rs`).
const LATER_PASS_NOTE: &str = "\n\nThe missing aspects are what the previous search left open.";

/// The kind of a field of a signature, as DSPy declares it.
#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Boolean,
    /// A list of texts.
    List,
}

impl Kind {
    /// The kind as the field list names it.
    fn name(self) -> &'static str {
        match self {
            Self::Text => "string",
            Self::Integer => "integer",
            Self::Boolean => "boolean",
            Self::List => "array of strings",
        }
    }

    /// The property of a field of this kind in the JSON schema of an answer.
    fn property(self, description: &str) -> Value {
        let description = description.to_owned();
        match self {
            Self::Text => json!({ "type": "string", "description": description }),
            Self::Integer => json!({ "type": "integer", "description": description }),
            Self::Boolean => json!({ "type": "boolean", "description": description }),
            Self::List => json!({
                "type": "array",
                "items": { "type": "string" },
                "description": description
            }),
        }
    }
}

/// A field of a signature, as DSPy declares it: its name, its kind and its description.
struct Field {
    name: &'static str,
    kind: Kind,
    description: &'static str,
}

const fn field(name: &'static str, kind: Kind, description: &'static str) -> Field {
    Field {
        name,
        kind,
        description,
    }
}

/// The chunks of a retrieval response (criterion 7.4): `data.chunks` when `data` is an
/// object, and `data` when `data` is an array. A response of any other shape has no chunks.
#[must_use]
pub fn chunks(response: &Value) -> &[Value] {
    let Some(data) = response.get("data") else {
        return &[];
    };
    match data {
        Value::Array(items) => items,
        Value::Object(_) => data
            .get("chunks")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

/// The content of a chunk as v0.2.1 reads it: `content_with_weight`, else `content`, where
/// the second counts only when the first is absent. Only text counts, and only when it is
/// not empty.
fn content(chunk: &Value) -> Option<&str> {
    chunk
        .as_object()?
        .get("content_with_weight")
        .or_else(|| chunk.get("content"))?
        .as_str()
        .filter(|text| !text.is_empty())
}

/// The first `count` characters of `text`, followed by [`CUT_MARK`] when something was cut.
fn cut(text: &str, count: usize) -> String {
    let mut shown: String = text.chars().take(count).collect();
    if text.chars().count() > count {
        shown.push_str(CUT_MARK);
    }
    shown
}

/// The summary of a retrieval for the analysis (criterion 7.5): the content of the first five
/// chunks, cut to 300 characters and followed by `...` when longer, each as `Result {n}:`
/// with the position of the chunk, joined by a line holding `---`.
///
/// The summary is [`NO_RESULTS`] when there are no chunks and [`NO_CONTENT`] when no chunk has
/// content (criterion 7.6). This is what `extract_content_summary` of v0.2.1 builds.
#[must_use]
pub fn content_summary(response: &Value) -> String {
    let items = chunks(response);
    if items.is_empty() {
        return NO_RESULTS.to_owned();
    }
    let snippets: Vec<String> = items
        .iter()
        .take(SUMMARY_CHUNKS)
        .enumerate()
        .filter_map(|(index, chunk)| {
            content(chunk)
                .map(|text| format!("Result {}: {}", index + 1, cut(text, SNIPPET_CHARACTERS)))
        })
        .collect();
    if snippets.is_empty() {
        return NO_CONTENT.to_owned();
    }
    snippets.join(BETWEEN_RESULTS)
}

/// The context of a retrieval for the refinement (criterion 7.7): the content of the first
/// three chunks joined by one space, cut to 500 characters.
///
/// The context is [`NO_CONTEXT`] when there is nothing to take it from. This is what
/// `extract_key_context` of v0.2.1 builds.
#[must_use]
pub fn key_context(response: &Value) -> String {
    let texts: Vec<&str> = chunks(response)
        .iter()
        .take(CONTEXT_CHUNKS)
        .filter_map(content)
        .collect();
    if texts.is_empty() {
        return NO_CONTEXT.to_owned();
    }
    texts.join(" ").chars().take(CONTEXT_CHARACTERS).collect()
}

/// The fields of the list, one per line, with their kind and their description.
fn listed(fields: &[Field]) -> String {
    fields
        .iter()
        .map(|field| {
            format!(
                "- `{}` ({}): {}",
                field.name,
                field.kind.name(),
                field.description
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The system message of a question: what it is asked, the fields it gets, and the fields of
/// the answer, which describe the schema that goes with the request.
fn system_message(instruction: &str, inputs: &[Field], outputs: &[Field]) -> String {
    format!(
        "{instruction}\n\nInput fields:\n{}\n\nAnswer with one JSON object with these fields:\n{}",
        listed(inputs),
        listed(outputs)
    )
}

/// The JSON schema of an answer: an object with the fields of the signature and no other.
fn schema(fields: &[Field]) -> Value {
    json!({
        "type": "object",
        "properties": fields
            .iter()
            .map(|field| (field.name.to_owned(), field.kind.property(field.description)))
            .collect::<Map<String, Value>>(),
        "required": fields.iter().map(|field| field.name).collect::<Vec<_>>(),
        "additionalProperties": false,
    })
}

/// The question of the analysis of a pass (criterion 7.5): the original query, the number of
/// chunks of the retrieval and their summary.
#[must_use]
pub fn analysis_prompt(original_query: &str, response: &Value) -> Prompt {
    Prompt {
        system: system_message(ANALYSIS_INSTRUCTION, &ANALYSIS_INPUTS, &ANALYSIS_OUTPUTS),
        user: format!(
            "original_query: {original_query}\nresult_count: {}\nsearch_results:\n{}",
            chunks(response).len(),
            content_summary(response)
        ),
        schema_name: "analysis".to_owned(),
        schema: schema(&ANALYSIS_OUTPUTS),
    }
}

/// The question of the refinement of a pass (criterion 7.7): the original query, the missing
/// aspects of the analysis, the number of the pass and the context of the retrieval.
///
/// From the second pass on, the refinement is told that the missing aspects are what the
/// previous search left open (design, `prompts.rs`).
#[must_use]
pub fn refinement_prompt(
    original_query: &str,
    missing_aspects: &[String],
    pass: u8,
    response: &Value,
) -> Prompt {
    let mut user = format!(
        "original_query: {original_query}\nmissing_aspects: {}\nrefinement_iteration: {pass}\ncontext_from_results:\n{}",
        json!(missing_aspects),
        key_context(response)
    );
    if pass > 1 {
        user.push_str(LATER_PASS_NOTE);
    }
    Prompt {
        system: system_message(
            REFINEMENT_INSTRUCTION,
            &REFINEMENT_INPUTS,
            &REFINEMENT_OUTPUTS,
        ),
        user,
        schema_name: "refinement".to_owned(),
        schema: schema(&REFINEMENT_OUTPUTS),
    }
}

/// The answer of the analysis of a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    /// What aspects of the query aren't well covered in results.
    pub missing_aspects: Vec<String>,
    /// Terms that might need clarification or expansion.
    pub ambiguous_terms: Vec<String>,
    /// Assessment of result quality: 'excellent', 'good', 'poor', or 'insufficient'.
    pub result_quality: String,
    /// Whether query refinement would likely improve results.
    pub refinement_needed: bool,
}

impl Analysis {
    /// Parses the answer of the analysis.
    ///
    /// # Errors
    ///
    /// - [`ProviderError::Answer`] when the answer is not a JSON object, when a field of the
    ///   signature is missing, or when a field has another type than the signature says
    ///   (criterion 7.8). The text says which.
    pub fn parse(answer: Value) -> Result<Self, ProviderError> {
        Ok(Self {
            missing_aspects: text_list(&answer, "missing_aspects")?,
            ambiguous_terms: text_list(&answer, "ambiguous_terms")?,
            result_quality: text(&answer, "result_quality")?.to_owned(),
            refinement_needed: boolean(&answer, "refinement_needed")?,
        })
    }
}

/// The answer of the refinement of a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refinement {
    /// Improved query targeting missing information.
    pub refined_query: String,
    /// Explanation of why this refinement should work better.
    pub refinement_reasoning: String,
    /// What specific improvements are expected.
    pub expected_improvement: String,
}

impl Refinement {
    /// Parses the answer of the refinement.
    ///
    /// # Errors
    ///
    /// - [`ProviderError::Answer`] when the answer is not a JSON object or when a field of
    ///   the signature is missing (criterion 7.8). The text says which.
    pub fn parse(answer: Value) -> Result<Self, ProviderError> {
        Ok(Self {
            refined_query: text(&answer, "refined_query")?.to_owned(),
            refinement_reasoning: text(&answer, "refinement_reasoning")?.to_owned(),
            expected_improvement: text(&answer, "expected_improvement")?.to_owned(),
        })
    }
}

/// The field `name` of the answer, which the signature asks for.
///
/// # Errors
///
/// - [`ProviderError::Answer`] when the answer is not a JSON object, and when the field is
///   missing.
fn required<'a>(answer: &'a Value, name: &str) -> Result<&'a Value, ProviderError> {
    if !answer.is_object() {
        return Err(ProviderError::Answer(format!(
            "it is {}, not an object",
            kind(answer)
        )));
    }
    answer
        .get(name)
        .ok_or_else(|| ProviderError::Answer(format!("the field `{name}` is missing")))
}

/// The field `name` of the answer as text.
///
/// # Errors
///
/// - [`ProviderError::Answer`] as [`required`], and when the field is not a string.
fn text<'a>(answer: &'a Value, name: &str) -> Result<&'a str, ProviderError> {
    let value = required(answer, name)?;
    value.as_str().ok_or_else(|| {
        ProviderError::Answer(format!(
            "the field `{name}` is {}, not a string",
            kind(value)
        ))
    })
}

/// The field `name` of the answer as a boolean.
///
/// # Errors
///
/// - [`ProviderError::Answer`] as [`required`], and when the field is not a boolean.
fn boolean(answer: &Value, name: &str) -> Result<bool, ProviderError> {
    let value = required(answer, name)?;
    value.as_bool().ok_or_else(|| {
        ProviderError::Answer(format!(
            "the field `{name}` is {}, not a boolean",
            kind(value)
        ))
    })
}

/// The field `name` of the answer as a list of texts.
///
/// # Errors
///
/// - [`ProviderError::Answer`] as [`required`], when the field is not an array, and when an item
///   of the field is not a string.
fn text_list(answer: &Value, name: &str) -> Result<Vec<String>, ProviderError> {
    let value = required(answer, name)?;
    let Some(items) = value.as_array() else {
        return Err(ProviderError::Answer(format!(
            "the field `{name}` is {}, not an array",
            kind(value)
        )));
    };
    items
        .iter()
        .map(|item| {
            item.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                ProviderError::Answer(format!(
                    "the field `{name}` holds {}, not a string",
                    kind(item)
                ))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `record_deepening_inputs.py` recorded from v0.2.1, one case per line.
    const RECORDING: &str = include_str!("../../tests/fixtures/v0.2.1/deepening_inputs.json");

    /// A retrieval response whose `data` is the list given.
    fn retrieval(items: Value) -> Value {
        json!({ "code": 0, "data": items })
    }

    fn aspects() -> Vec<String> {
        vec!["the price".to_owned(), "the date".to_owned()]
    }

    #[test]
    fn chunks_come_from_data_chunks_for_an_object_and_from_data_for_a_list() {
        let list = json!([{"id": "a"}, {"id": "b"}]);
        let expected = list.as_array().map(Vec::as_slice).expect("an array");
        assert_eq!(chunks(&json!({ "data": list })), expected);
        assert_eq!(
            chunks(&json!({ "data": { "chunks": list, "total": 2 } })),
            expected
        );
        for without in [
            json!({}),
            json!(null),
            json!({ "data": null }),
            json!({ "data": {} }),
            json!({ "data": { "chunks": "none" } }),
            json!({ "data": "none" }),
        ] {
            assert!(chunks(&without).is_empty(), "{without}");
        }
    }

    #[test]
    fn the_summary_shows_five_chunks_at_most_under_their_position() {
        let response = retrieval(json!([
            { "content_with_weight": "one" },
            {},
            { "content": "three" },
            { "content_with_weight": "", "content": "four" },
            { "content": "five" },
            { "content": "six" }
        ]));
        assert_eq!(
            content_summary(&response),
            "Result 1: one\n---\nResult 3: three\n---\nResult 5: five"
        );
    }

    #[test]
    fn the_summary_cuts_a_chunk_at_300_characters_and_follows_the_cut_with_dots() {
        let summary = |times: usize, text: &str| {
            content_summary(&retrieval(
                json!([{ "content_with_weight": text.repeat(times) }]),
            ))
        };
        assert_eq!(summary(299, "a"), format!("Result 1: {}", "a".repeat(299)));
        assert_eq!(summary(300, "a"), format!("Result 1: {}", "a".repeat(300)));
        assert_eq!(
            summary(301, "a"),
            format!("Result 1: {}...", "a".repeat(300))
        );
        // Characters are counted, not bytes.
        assert_eq!(
            summary(301, "\u{e9}"),
            format!("Result 1: {}...", "\u{e9}".repeat(300))
        );
        assert_eq!(
            summary(300, "\u{1D11E}"),
            format!("Result 1: {}", "\u{1D11E}".repeat(300))
        );
    }

    #[test]
    fn the_summary_takes_content_with_weight_and_only_then_content() {
        let summary = |chunk: Value| content_summary(&retrieval(json!([chunk])));
        assert_eq!(
            summary(json!({ "content_with_weight": "weight", "content": "plain" })),
            "Result 1: weight"
        );
        assert_eq!(summary(json!({ "content": "plain" })), "Result 1: plain");
        // The second field counts only when the first is absent, not when it is empty or null.
        for weight in [json!(""), json!(null), json!(0), json!(false)] {
            assert_eq!(
                summary(json!({ "content_with_weight": weight, "content": "plain" })),
                NO_CONTENT,
                "weight {weight}"
            );
        }
        // Whitespace is content.
        assert_eq!(
            summary(json!({ "content_with_weight": " " })),
            "Result 1:  "
        );
    }

    #[test]
    fn the_summary_falls_back_to_the_two_texts_of_the_specification() {
        for without in [
            json!({}),
            json!(null),
            json!({ "data": null }),
            json!({ "data": [] }),
            json!({ "data": {} }),
        ] {
            assert_eq!(content_summary(&without), "No results found", "{without}");
        }
        let response = retrieval(json!([
            { "id": "c" },
            { "content_with_weight": "", "content": "plain" },
            "text",
            7,
            null
        ]));
        assert_eq!(content_summary(&response), "No content found in results");
    }

    #[test]
    fn the_context_takes_500_characters_of_three_chunks_joined_by_a_space() {
        let response = retrieval(json!([
            { "content_with_weight": "a".repeat(250) },
            { "content": "b".repeat(250) },
            {},
            { "content_with_weight": "c".repeat(250) }
        ]));
        // 250, a space and 249 of the second chunk: nothing marks the cut.
        assert_eq!(
            key_context(&response),
            format!("{} {}", "a".repeat(250), "b".repeat(249))
        );
        // Chunks without content are left out, and the fourth chunk plays no part.
        assert_eq!(
            key_context(&retrieval(json!([
                { "content_with_weight": "one" },
                {},
                { "content": "three" },
                { "content": "four" }
            ]))),
            "one three"
        );
        // 299, a space and 200 characters: 500 exactly, nothing is cut.
        assert_eq!(
            key_context(&retrieval(json!([
                { "content_with_weight": "\u{e9}".repeat(299) },
                { "content_with_weight": "\u{f6}".repeat(200) }
            ]))),
            format!("{} {}", "\u{e9}".repeat(299), "\u{f6}".repeat(200))
        );
    }

    #[test]
    fn the_context_falls_back_when_there_is_nothing_to_take_it_from() {
        for without in [
            json!({}),
            json!({ "data": [] }),
            json!({ "data": [{ "id": "c" }] }),
            json!({ "data": [{ "content": "" }, { "content_with_weight": null }] }),
        ] {
            assert_eq!(key_context(&without), "No context available", "{without}");
        }
    }

    #[test]
    fn the_recorded_inputs_of_v0_2_1_give_the_same_texts() {
        let mut cases = 0;
        for line in RECORDING.lines() {
            let case: Value = serde_json::from_str(line).expect("a recorded case");
            let name = case["case"].as_str().expect("the name of the case");
            let expected = case["summary"].as_str().expect("the recorded summary");
            assert_eq!(
                content_summary(&case["response"]),
                expected,
                "summary of {name}"
            );
            let expected = case["context"].as_str().expect("the recorded context");
            assert_eq!(
                key_context(&case["response"]),
                expected,
                "context of {name}"
            );
            cases += 1;
        }
        assert_eq!(cases, 33);
    }

    #[test]
    fn a_valid_analysis_parses() {
        let answer = json!({
            "missing_aspects": ["the price", "the date of release"],
            "ambiguous_terms": [],
            "result_quality": "good",
            "refinement_needed": true
        });
        assert_eq!(
            Analysis::parse(answer).expect("a valid answer"),
            Analysis {
                missing_aspects: vec!["the price".to_owned(), "the date of release".to_owned()],
                ambiguous_terms: Vec::new(),
                result_quality: "good".to_owned(),
                refinement_needed: true,
            }
        );
    }

    #[test]
    fn an_analysis_that_is_not_an_object_or_lacks_a_field_is_rejected() {
        let valid = json!({
            "missing_aspects": ["the price"],
            "ambiguous_terms": [],
            "result_quality": "good",
            "refinement_needed": false
        });
        let without = |name: &str| {
            let mut answer = valid.clone();
            answer.as_object_mut().expect("an object").remove(name);
            answer
        };
        let with = |name: &str, value: Value| {
            let mut answer = valid.clone();
            answer[name] = value;
            answer
        };
        for (answer, text) in [
            (json!([1, 2]), "the answer cannot be used: it is an array, not an object".to_owned()),
            (json!("text"), "the answer cannot be used: it is a string, not an object".to_owned()),
            (json!(null), "the answer cannot be used: it is null, not an object".to_owned()),
            (without("missing_aspects"), "the answer cannot be used: the field `missing_aspects` is missing".to_owned()),
            (without("ambiguous_terms"), "the answer cannot be used: the field `ambiguous_terms` is missing".to_owned()),
            (without("result_quality"), "the answer cannot be used: the field `result_quality` is missing".to_owned()),
            (without("refinement_needed"), "the answer cannot be used: the field `refinement_needed` is missing".to_owned()),
            (with("missing_aspects", json!("the price")), "the answer cannot be used: the field `missing_aspects` is a string, not an array".to_owned()),
            (with("missing_aspects", json!(["the price", 1])), "the answer cannot be used: the field `missing_aspects` holds a number, not a string".to_owned()),
            (with("result_quality", json!(4)), "the answer cannot be used: the field `result_quality` is a number, not a string".to_owned()),
            (with("refinement_needed", json!("yes")), "the answer cannot be used: the field `refinement_needed` is a string, not a boolean".to_owned()),
        ] {
            assert_eq!(
                Analysis::parse(answer).expect_err("rejected").to_string(),
                text
            );
        }
    }

    #[test]
    fn a_valid_refinement_parses() {
        let answer = json!({
            "refined_query": "RAGFlow price 2026",
            "refinement_reasoning": "The results do not name the price.",
            "expected_improvement": "A page with the pricing."
        });
        assert_eq!(
            Refinement::parse(answer).expect("a valid answer"),
            Refinement {
                refined_query: "RAGFlow price 2026".to_owned(),
                refinement_reasoning: "The results do not name the price.".to_owned(),
                expected_improvement: "A page with the pricing.".to_owned(),
            }
        );
    }

    #[test]
    fn a_refinement_that_is_an_array_a_string_or_an_object_without_a_field_is_rejected() {
        let valid = json!({
            "refined_query": "RAGFlow price 2026",
            "refinement_reasoning": "The results do not name the price.",
            "expected_improvement": "A page with the pricing."
        });
        let mut without = valid.clone();
        without
            .as_object_mut()
            .expect("an object")
            .remove("expected_improvement");
        for (answer, text) in [
            (
                json!(["refined"]),
                "the answer cannot be used: it is an array, not an object",
            ),
            (
                json!("RAGFlow price 2026"),
                "the answer cannot be used: it is a string, not an object",
            ),
            (
                without,
                "the answer cannot be used: the field `expected_improvement` is missing",
            ),
        ] {
            assert_eq!(
                Refinement::parse(answer).expect_err("rejected").to_string(),
                text
            );
        }
    }

    #[test]
    fn the_analysis_prompt_lists_the_fields_of_the_signature_and_holds_the_inputs() {
        let response = retrieval(json!([
            { "content_with_weight": "a" },
            { "content": "b" },
            {}
        ]));
        let prompt = analysis_prompt("what is RAGFlow?", &response);
        assert_eq!(prompt.schema_name, "analysis");
        assert_eq!(
            prompt.system,
            concat!(
                "Analyze search results to identify what information is missing or unclear\n\n",
                "Input fields:\n",
                "- `original_query` (string): The user's original search query\n",
                "- `search_results` (string): Summary of top search results from RAGFlow\n",
                "- `result_count` (integer): Number of results found\n\n",
                "Answer with one JSON object with these fields:\n",
                "- `missing_aspects` (array of strings): What aspects of the query aren't well covered in results\n",
                "- `ambiguous_terms` (array of strings): Terms that might need clarification or expansion\n",
                "- `result_quality` (string): Assessment of result quality: 'excellent', 'good', 'poor', or 'insufficient'\n",
                "- `refinement_needed` (boolean): Whether query refinement would likely improve results"
            )
        );
        assert_eq!(
            prompt.user,
            "original_query: what is RAGFlow?\nresult_count: 3\nsearch_results:\nResult 1: a\n---\nResult 2: b"
        );
    }

    #[test]
    fn the_refinement_prompt_lists_the_fields_of_the_signature_and_holds_the_inputs() {
        let response =
            retrieval(json!([{ "content": "first" }, { "content_with_weight": "second" }]));
        let prompt = refinement_prompt("what is RAGFlow?", &aspects(), 1, &response);
        assert_eq!(prompt.schema_name, "refinement");
        assert_eq!(
            prompt.system,
            concat!(
                "Generate a refined search query based on gap analysis\n\n",
                "Input fields:\n",
                "- `original_query` (string): The user's original search query\n",
                "- `missing_aspects` (array of strings): Information gaps identified in initial results\n",
                "- `context_from_results` (string): Key themes and context from initial results\n",
                "- `refinement_iteration` (integer): Which iteration of refinement (1, 2, 3, etc.)\n\n",
                "Answer with one JSON object with these fields:\n",
                "- `refined_query` (string): Improved query targeting missing information\n",
                "- `refinement_reasoning` (string): Explanation of why this refinement should work better\n",
                "- `expected_improvement` (string): What specific improvements are expected"
            )
        );
        let inputs = |pass: u8| {
            format!(
                "original_query: what is RAGFlow?\nmissing_aspects: [\"the price\",\"the date\"]\nrefinement_iteration: {pass}\ncontext_from_results:\nfirst second"
            )
        };
        assert_eq!(prompt.user, inputs(1));
        // From the second pass on, the refinement is told what the missing aspects are.
        let note = "\n\nThe missing aspects are what the previous search left open.";
        assert_eq!(
            refinement_prompt("what is RAGFlow?", &aspects(), 2, &response).user,
            format!("{}{note}", inputs(2))
        );
        assert_eq!(
            refinement_prompt("what is RAGFlow?", &aspects(), 3, &response).user,
            format!("{}{note}", inputs(3))
        );
        assert!(
            refinement_prompt("q", &[], 1, &response)
                .user
                .contains("missing_aspects: []\n")
        );
    }

    #[test]
    fn the_schemas_require_the_fields_of_the_signature_and_no_other() {
        assert_eq!(
            analysis_prompt("q", &json!({})).schema,
            json!({
                "type": "object",
                "properties": {
                    "missing_aspects": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "What aspects of the query aren't well covered in results"
                    },
                    "ambiguous_terms": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Terms that might need clarification or expansion"
                    },
                    "result_quality": {
                        "type": "string",
                        "description": "Assessment of result quality: 'excellent', 'good', 'poor', or 'insufficient'"
                    },
                    "refinement_needed": {
                        "type": "boolean",
                        "description": "Whether query refinement would likely improve results"
                    }
                },
                "required": ["missing_aspects", "ambiguous_terms", "result_quality", "refinement_needed"],
                "additionalProperties": false
            })
        );
        assert_eq!(
            refinement_prompt("q", &aspects(), 1, &json!({})).schema,
            json!({
                "type": "object",
                "properties": {
                    "refined_query": {
                        "type": "string",
                        "description": "Improved query targeting missing information"
                    },
                    "refinement_reasoning": {
                        "type": "string",
                        "description": "Explanation of why this refinement should work better"
                    },
                    "expected_improvement": {
                        "type": "string",
                        "description": "What specific improvements are expected"
                    }
                },
                "required": ["refined_query", "refinement_reasoning", "expected_improvement"],
                "additionalProperties": false
            })
        );
    }
}
