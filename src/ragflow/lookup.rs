//! Dataset and document name resolution.
//!
//! [`RagflowClient::find_dataset_by_name`] resolves one dataset name in the three steps of
//! criterion 5.1: the dataset cache, one dataset listing and the same lookup again, and a
//! fuzzy match. [`RagflowClient::find_datasets_by_names`] resolves several names in order
//! (criterion 5.4), and [`RagflowClient::resolve_dataset_name`] gives the by-name tools the
//! refresh and retry of criterion 5.5.
//!
//! [`RagflowClient::find_document_by_name`] matches the documents of a dataset against a
//! document name and ranks the matches (criteria 5.8 to 5.11); the result is a
//! [`DocumentMatchResult`].

use std::cmp::Ordering;

use serde::Serialize;
use serde_json::Value;

use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::ragflow::listing::{code_is_zero, id_prefix, number, shown, truthy};
use crate::validation::redact;

impl RagflowClient {
    /// Resolves a dataset name to its ID, in three steps (criterion 5.1): a lookup in the
    /// dataset cache that pays no attention to letter case; when that misses, one dataset
    /// listing, which refreshes the cache, and the same lookup; then a fuzzy match. A
    /// listing that fails is logged as an error, and the fuzzy match still runs, as in v0.2.1.
    ///
    /// The fuzzy rule takes the first cached name, in the order the names were cached, that
    /// contains the requested name or is contained by it, ignoring case (criterion 5.2).
    ///
    /// The caller gives the name as validated text.
    ///
    /// # Errors
    ///
    /// [`ToolError::DatasetNotFound`] when no step matches. Its text names the cached
    /// datasets (criterion 5.3).
    pub async fn find_dataset_by_name(&self, name: &str) -> Result<String, ToolError> {
        // A cache hit is the common path.
        if let Some(dataset_id) = self.cached_id(name) {
            return Ok(dataset_id);
        }

        // A miss refreshes the cache once, and the lookup runs again.
        tracing::info!("Dataset '{name}' not found in cache, refreshing...");
        match self.list_datasets().await {
            Ok(_) => {
                if let Some(dataset_id) = self.cached_id(name) {
                    return Ok(dataset_id);
                }
            }
            Err(error) => {
                tracing::error!(
                    "Failed to refresh dataset cache: {}",
                    redact(&error.to_string())
                );
            }
        }

        // The last try is a fuzzy match against the names the cache holds.
        let available_names = self.cache().get_all_names();
        let name_lower = name.to_lowercase();
        let matched = available_names.iter().find(|available_name| {
            name_lower.contains(available_name.as_str()) || available_name.contains(&name_lower)
        });
        if let Some(matched_name) = matched
            && let Some(dataset_id) = self.cache().get_dataset_id(matched_name)
        {
            tracing::info!("Found fuzzy match for '{name}' -> '{matched_name}'");
            return Ok(dataset_id);
        }

        let shown: Vec<&str> = available_names
            .iter()
            .take(10)
            .map(String::as_str)
            .collect();
        tracing::warn!(
            "No dataset found for '{name}'. Available datasets: {:?}",
            shown
        );
        Err(ToolError::DatasetNotFound {
            name: name.to_owned(),
            available: available_names,
        })
    }

    /// Resolves each dataset name to its ID with [`Self::find_dataset_by_name`], in the order
    /// of `names` (criterion 5.4). The caller validates the whole list first and gives the
    /// names as validated text.
    ///
    /// # Errors
    ///
    /// The error of the first name that no step matches. The names after it are not
    /// resolved, so the call fails (criterion 5.4).
    pub async fn find_datasets_by_names(&self, names: &[String]) -> Result<Vec<String>, ToolError> {
        let mut dataset_ids = Vec::with_capacity(names.len());
        for name in names {
            let dataset_id = self.find_dataset_by_name(name).await?;
            if !dataset_id.is_empty() {
                dataset_ids.push(dataset_id);
            }
        }
        Ok(dataset_ids)
    }

    /// Resolves a dataset name for a by-name tool (criterion 5.5):
    /// [`Self::find_dataset_by_name`] and, when no step matches, one dataset listing, which
    /// refreshes the cache, and the same lookup again.
    ///
    /// # Errors
    ///
    /// The error of the listing when the refresh fails. [`ToolError::DatasetNotFound`] when
    /// the lookup after the refresh does not find the name either.
    pub async fn resolve_dataset_name(&self, name: &str) -> Result<String, ToolError> {
        match self.find_dataset_by_name(name).await {
            Ok(dataset_id) => Ok(dataset_id),
            Err(ToolError::DatasetNotFound { .. }) => {
                tracing::info!("Dataset '{name}' not found, refreshing cache...");
                self.list_datasets().await?;
                self.find_dataset_by_name(name).await
            }
            Err(error) => Err(error),
        }
    }

    /// Finds the documents of the dataset whose name holds `document_name` or is held by it,
    /// ignoring letter case, and ranks them: by score, then by `update_time`, the best first
    /// (criteria 5.8 to 5.11). One match gives `single_match`, several give
    /// `multiple_matches` with all of them, so that the caller can ask for a more specific
    /// name, and none give `not_found`. The status is `error` when the documents could not
    /// be listed or two matches of equal score hold `update_time` values that cannot be
    /// ordered together (criterion 5.10); a result with that status has no matches.
    ///
    /// The caller gives the ID and the name as validated text.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::list_documents`], which v0.2.1 raises too. A listing that ends
    /// on a page with a `code` other than 0 is not one of them: what was collected before
    /// that page comes back under `code` 0 (criterion 3.11) and is matched.
    pub async fn find_document_by_name(
        &self,
        dataset_id: &str,
        document_name: &str,
    ) -> Result<DocumentMatchResult, ToolError> {
        let listing = self.list_documents(dataset_id).await?;
        match_documents(&listing, dataset_id, document_name)
    }

    /// The ID of the dataset cached under `name`, when that ID is not empty: v0.2.1 treats
    /// an empty ID as a miss in the two lookups.
    fn cached_id(&self, name: &str) -> Option<String> {
        self.cache()
            .get_dataset_id(name)
            .filter(|dataset_id| !dataset_id.is_empty())
    }
}

/// The result of [`RagflowClient::find_document_by_name`], in the shape of criterion 5.11.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentMatchResult {
    /// What the matching came to (criterion 5.9).
    pub status: MatchStatus,
    /// The ID of the best match, as the listing reported it. Absent when there is no match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_id: Option<Value>,
    /// The name of the best match. Absent when there is no match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_name: Option<String>,
    /// Every match, the best first. Empty for `not_found` and `error`.
    pub matches: Vec<DocumentMatch>,
}

impl DocumentMatchResult {
    /// A result without matches and without a best match.
    fn without_matches(status: MatchStatus) -> Self {
        Self {
            status,
            document_id: None,
            document_name: None,
            matches: Vec::new(),
        }
    }
}

/// What matching a document name came to (criterion 5.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchStatus {
    /// Exactly one document matches.
    SingleMatch,
    /// Several documents match; the first of the matches is the best one.
    MultipleMatches,
    /// No document matches.
    NotFound,
    /// The documents could not be listed, a document name is not text, or two matches of
    /// equal score hold `update_time` values that cannot be ordered together (criterion 5.10).
    Error,
}

/// One document that matches a document name (criterion 5.11).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentMatch {
    /// The `id` of the document, as the listing reported it; `null` when it is absent.
    pub id: Value,
    /// The `name` of the document.
    pub name: String,
    /// The score of the match by Table 6 of the requirements.
    pub score: f64,
    /// The `size` of the document; 0 when absent.
    pub size: Value,
    /// The `create_time` of the document; empty text when absent.
    pub create_time: Value,
    /// The `update_time` of the document; empty text when absent.
    pub update_time: Value,
}

/// The words of Table 6 that make a document name look recent.
const RECENT: [&str; 5] = ["2024", "2023", "latest", "current", "new"];

/// Matches the documents of a document listing, as [`RagflowClient::list_documents`]
/// returns it, against `document_name` (criteria 5.8 to 5.11). `dataset_id` is the dataset
/// that was listed, for the log lines of v0.2.1.
///
/// # Errors
///
/// [`ToolError::Api`] with `Invalid response format from documents API` for a listing that
/// is not an object.
fn match_documents(
    listing: &Value,
    dataset_id: &str,
    document_name: &str,
) -> Result<DocumentMatchResult, ToolError> {
    if !listing.is_object() {
        return Err(ToolError::Api(
            "Invalid response format from documents API".to_owned(),
        ));
    }
    if !code_is_zero(listing.get("code")) || listing.get("data").is_none() {
        tracing::error!(
            "Failed to list documents for dataset {}...: {}",
            id_prefix(dataset_id),
            redact(&shown(listing.get("message"), "Unknown error"))
        );
        return Ok(DocumentMatchResult::without_matches(MatchStatus::Error));
    }
    // v0.2.1 reads the documents with `data.get('docs', [])`, which fails on anything else.
    let Some(data) = listing.get("data").and_then(Value::as_object) else {
        return Ok(unexpected(
            document_name,
            "`data` of the document listing is not an object",
        ));
    };
    let documents: &[Value] = match data.get("docs") {
        None => &[],
        Some(Value::Array(documents)) => documents,
        Some(_) => {
            tracing::warn!(
                "Invalid documents data format for dataset {}...",
                id_prefix(dataset_id)
            );
            return Ok(DocumentMatchResult::without_matches(MatchStatus::Error));
        }
    };

    let requested_lower = document_name.to_lowercase();
    let mut matches = Vec::new();
    for document in documents {
        // v0.2.1 leaves out a document that is not an object or has no `name`.
        let Some(entries) = document.as_object() else {
            continue;
        };
        let Some(raw_name) = entries.get("name") else {
            continue;
        };
        // It reads every name as text; one that is not text fails the whole match.
        let Some(name) = raw_name.as_str() else {
            return Ok(unexpected(document_name, "a document name is not text"));
        };
        let name_lower = name.to_lowercase();
        if requested_lower.contains(&name_lower) || name_lower.contains(&requested_lower) {
            // A field the document does not hold gets the value of criterion 5.11.
            let field = |key: &str, absent: Value| entries.get(key).cloned().unwrap_or(absent);
            matches.push(DocumentMatch {
                id: field("id", Value::Null),
                name: name.to_owned(),
                score: match_score(&name_lower, &requested_lower, entries.get("update_time")),
                size: field("size", Value::from(0)),
                create_time: field("create_time", Value::String(String::new())),
                update_time: field("update_time", Value::String(String::new())),
            });
        }
    }

    if matches.is_empty() {
        tracing::warn!(
            "Document '{document_name}' not found in dataset {}...",
            id_prefix(dataset_id)
        );
        return Ok(DocumentMatchResult::without_matches(MatchStatus::NotFound));
    }

    // The best score first. This sort is stable, so matches of equal scores keep the order
    // of the listing until the step after it.
    matches.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));

    // Matches of one score go by `update_time`, the latest first (criterion 5.10). v0.2.1
    // compares `update_time` only between matches of equal score, and its sort fails when
    // two of them hold values that cannot be ordered together. Which pairs a sort happens
    // to compare is a detail of its algorithm, so every score is checked before its matches
    // are sorted.
    let mut rest = matches.as_mut_slice();
    while !rest.is_empty() {
        let equal = 1 + rest[1..]
            .iter()
            .take_while(|matched| matched.score == rest[0].score)
            .count();
        let group = &mut rest[..equal];
        if cannot_be_ordered(group) {
            return Ok(unexpected(
                document_name,
                "two matches of equal score hold `update_time` values that cannot be ordered",
            ));
        }
        group.sort_by(|a, b| {
            update_time_order(&b.update_time, &a.update_time).unwrap_or(Ordering::Equal)
        });
        rest = &mut rest[equal..];
    }

    let status = if matches.len() == 1 {
        MatchStatus::SingleMatch
    } else {
        let first_names: Vec<&str> = matches
            .iter()
            .take(3)
            .map(|matched| matched.name.as_str())
            .collect();
        tracing::info!("Multiple documents match '{document_name}': {first_names:?}...");
        MatchStatus::MultipleMatches
    };
    Ok(DocumentMatchResult {
        status,
        document_id: Some(matches[0].id.clone()),
        document_name: Some(matches[0].name.clone()),
        matches,
    })
}

/// The `error` result for what v0.2.1 catches as an unexpected exception, logged as it
/// logs it.
fn unexpected(document_name: &str, detail: &str) -> DocumentMatchResult {
    tracing::error!(
        "Unexpected error finding document '{document_name}': {}",
        redact(detail)
    );
    DocumentMatchResult::without_matches(MatchStatus::Error)
}

/// The score of a document name by Table 6 of the requirements, added in the order of v0.2.1:
/// one of the four tiers for the name, 0.1 for an `update_time` that is present and not
/// empty, and 5 for a name that holds a word that makes it look recent. Both names are
/// lower-cased.
fn match_score(
    document_name_lower: &str,
    requested_lower: &str,
    update_time: Option<&Value>,
) -> f64 {
    let mut score = if document_name_lower == requested_lower {
        100.0
    } else if document_name_lower.starts_with(requested_lower) {
        50.0
    } else if document_name_lower.contains(requested_lower) {
        30.0
    } else if requested_lower.contains(document_name_lower) {
        20.0
    } else {
        0.0
    };
    // What v0.2.1 reads as true in `if update_time:`; a missing one is empty text.
    if update_time.is_some_and(truthy) {
        score += 0.1;
    }
    if RECENT.iter().any(|word| document_name_lower.contains(word)) {
        score += 5.0;
    }
    score
}

/// Whether two matches of one score hold `update_time` values that cannot be ordered
/// together (criterion 5.10): values of two kinds, or two values of the kind the criterion
/// names no order for. A value alone in its score gives no pair, as in the sort of v0.2.1.
fn cannot_be_ordered(matches: &[DocumentMatch]) -> bool {
    let Some((first, others)) = matches.split_first() else {
        return false;
    };
    let first_kind = update_time_kind(&first.update_time);
    let two_kinds = others
        .iter()
        .any(|matched| update_time_kind(&matched.update_time) != first_kind);
    let twice_unnamed = first_kind == UpdateKind::Other && !others.is_empty();
    two_kinds || twice_unnamed
}

/// What two `update_time` values have to be to be ordered together (criterion 5.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateKind {
    /// A number; a boolean counts as one.
    Number,
    /// Text, which an absent value is, as empty text.
    Text,
    /// An explicit null: equal to another null and to nothing else.
    Null,
    /// An array or an object, for which the criterion names no order.
    Other,
}

/// The kind of an `update_time` value of a match.
fn update_time_kind(value: &Value) -> UpdateKind {
    match value {
        Value::Number(_) | Value::Bool(_) => UpdateKind::Number,
        Value::String(_) => UpdateKind::Text,
        Value::Null => UpdateKind::Null,
        Value::Array(_) | Value::Object(_) => UpdateKind::Other,
    }
}

/// How two `update_time` values of matches of equal score order against each other, the
/// first against the second, as v0.2.1 compares them (criterion 5.10): two numbers
/// numerically, a boolean counting as a number, and two integers exactly; two texts by
/// character order, an absent value being empty text; two nulls as equal. `None` for any
/// other pairing, which the server reports as the status `error`.
fn update_time_order(first: &Value, second: &Value) -> Option<Ordering> {
    if let (Some(first), Some(second)) = (integer(first), integer(second)) {
        return Some(first.cmp(&second));
    }
    if let (Some(first), Some(second)) = (number(first), number(second)) {
        return first.partial_cmp(&second);
    }
    match (first, second) {
        (Value::String(first), Value::String(second)) => Some(first.cmp(second)),
        (Value::Null, Value::Null) => Some(Ordering::Equal),
        _ => None,
    }
}

/// The value as the integer v0.2.1 compares exactly: a number written as an integer, and
/// a boolean as 1 or 0. `None` for anything else, a number with a fraction included.
fn integer(value: &Value) -> Option<i128> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from)),
        Value::Bool(true) => Some(1),
        Value::Bool(false) => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use serde_json::{Value, json};

    use super::{
        DocumentMatch, DocumentMatchResult, MatchStatus, match_documents, match_score,
        update_time_order,
    };
    use crate::error::ToolError;

    /// A dataset ID with more than the ten characters a log line shows.
    const DATASET: &str = "ds1-abcdefghij";

    /// What `find_document_by_name` of v0.2.1 answers, case by case:
    /// `document_match.json` in `tests/fixtures/v0.2.1`, recorded from the code of commit
    /// ed6c753.
    const RECORDED: &str = include_str!("../../tests/fixtures/v0.2.1/document_match.json");

    /// A document listing that holds the documents, in the shape `list_documents` returns.
    fn listing(documents: Vec<Value>) -> Value {
        json!({"code": 0, "data": {"docs": documents, "total": documents.len()}})
    }

    /// The documents matched against `name`.
    fn matched(documents: Vec<Value>, name: &str) -> DocumentMatchResult {
        match_documents(&listing(documents), DATASET, name).expect("a listing that is an object")
    }

    /// Documents named `Report {n}` with the ID `doc{n}`, with the `update_time` values
    /// given, in that order. They all match `report` in the same tier, and their scores are
    /// equal when their values count as true together, or as false together.
    fn tied(update_times: &[Value]) -> Vec<Value> {
        update_times
            .iter()
            .enumerate()
            .map(|(n, update_time)| {
                json!({"id": format!("doc{n}"), "name": format!("Report {n}"), "update_time": update_time})
            })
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

    /// The scores of the matches, the best first.
    fn scores(result: &DocumentMatchResult) -> Vec<f64> {
        result.matches.iter().map(|matched| matched.score).collect()
    }

    /// The result of the status `error`: no match and no best match.
    fn error_result() -> DocumentMatchResult {
        DocumentMatchResult::without_matches(MatchStatus::Error)
    }

    #[test]
    fn scores_each_tier_of_table_6_on_its_own() {
        // No `update_time` and no word of a recent name: the tier alone.
        assert_eq!(match_score("q4 report", "q4 report", None), 100.0);
        assert_eq!(match_score("q4 report.pdf", "q4 report", None), 50.0);
        assert_eq!(match_score("the q4 report today", "q4 report", None), 30.0);
        assert_eq!(match_score("report", "q4 report", None), 20.0);
        // A name that does not match at all; the match rule keeps it out before this.
        assert_eq!(match_score("other", "q4 report", None), 0.0);
        // The first tier that holds gives the points.
        assert_eq!(match_score("report.pdf", "report.pdf", None), 100.0);
    }

    #[test]
    fn adds_the_points_of_the_other_two_rows_of_table_6() {
        // An `update_time` that is present and not empty.
        assert_eq!(
            match_score(
                "q4 report",
                "q4 report",
                Some(&json!(1_728_897_061_948_u64))
            ),
            100.1
        );
        // A word that makes the name look recent.
        assert_eq!(match_score("q4 2024 report", "q4 2024 report", None), 105.0);
        // Both rows, added in the order of v0.2.1.
        assert_eq!(
            match_score(
                "q4 2024 report",
                "q4 2024 report",
                Some(&json!("yesterday"))
            ),
            105.1
        );
        assert_eq!(
            match_score("q4 report.pdf", "q4 report", Some(&json!(true))),
            50.1
        );
        for word in ["2024", "2023", "latest", "current", "new"] {
            assert_eq!(match_score(word, word, Some(&json!(1))), 105.1, "{word}");
        }
        // The word may sit inside another one.
        assert_eq!(match_score("a renewal", "renewal", Some(&json!(1))), 35.1);
    }

    #[test]
    fn reads_update_time_as_true_or_false_as_v0_2_1_does() {
        for value in [
            json!(0),
            json!(0.0),
            json!(""),
            json!(false),
            json!(null),
            json!([]),
            json!({}),
        ] {
            assert_eq!(
                match_score("q4 report", "q4 report", Some(&value)),
                100.0,
                "{value} is empty"
            );
        }
        for value in [
            json!(1),
            json!(-1),
            json!(0.5),
            json!("0"),
            json!(true),
            json!([0]),
            json!({"a": 1}),
        ] {
            assert_eq!(
                match_score("q4 report", "q4 report", Some(&value)),
                100.1,
                "{value} is not empty"
            );
        }
        assert_eq!(
            match_score("q4 report", "q4 report", None),
            100.0,
            "a missing one"
        );
    }

    #[test]
    fn matches_in_any_letter_case_in_both_directions_and_ranks_by_score() {
        let documents = vec![
            json!({"id": "d1", "name": "Secret-Report.PDF"}),
            json!({"id": "d2", "name": "Annual report"}),
            json!({"id": "d3", "name": "Report 2024 final"}),
            json!({"id": "d4", "name": "rep"}),
            json!({"id": "d5", "name": "Other notes"}),
            json!({"id": "d6", "name": "REPORT"}),
        ];

        let result = matched(documents, "report");

        assert_eq!(result.status, MatchStatus::MultipleMatches);
        // Exact, 100; prefix and the 5 of `2024`; contained, 30, twice in listing order;
        // and the requested name contains the last one, 20.
        assert_eq!(
            names(&result),
            [
                "REPORT",
                "Report 2024 final",
                "Secret-Report.PDF",
                "Annual report",
                "rep",
            ]
        );
        assert_eq!(scores(&result), [100.0, 55.0, 30.0, 30.0, 20.0]);
        assert_eq!(result.document_id, Some(json!("d6")));
        assert_eq!(result.document_name, Some("REPORT".to_owned()));
    }

    #[test]
    fn leaves_out_a_document_that_is_not_an_object_or_has_no_name() {
        let documents = vec![
            json!("notes.pdf"),
            json!(null),
            json!({"id": "d1"}),
            json!({"id": "d2", "name": "Notes.pdf"}),
        ];

        let result = matched(documents, "notes");

        assert_eq!(result.status, MatchStatus::SingleMatch);
        assert_eq!(names(&result), ["Notes.pdf"]);
    }

    #[test]
    fn gives_the_status_error_when_a_document_name_is_not_text() {
        // After a match, as v0.2.1 reads every name.
        let documents = vec![
            json!({"id": "d1", "name": "Notes"}),
            json!({"id": "d2", "name": 7}),
        ];
        assert_eq!(matched(documents, "notes"), error_result());
        let documents = vec![json!({"id": "d2", "name": null})];
        assert_eq!(matched(documents, "notes"), error_result());
        // Also when nothing matches.
        let documents = vec![json!({"id": "d2", "name": ["Notes"]})];
        assert_eq!(matched(documents, "zzz"), error_result());
    }

    #[test]
    fn carries_the_fields_of_criterion_5_11() {
        let documents = vec![
            json!({"id": "doc1", "name": "Notes", "size": 12, "create_time": 1_700_000_000_000_u64,
                   "update_time": 1_700_000_000_001_u64, "chunk_count": 3}),
            json!({"name": "notes.bak"}),
            // Its explicit nulls give no points and no tie with the match before it.
            json!({"name": "my notes.old", "id": "doc3", "size": null, "create_time": null,
                   "update_time": null}),
        ];

        let result = matched(documents, "Notes");

        assert_eq!(result.status, MatchStatus::MultipleMatches);
        // As received; `chunk_count` is not one of the match.
        assert_eq!(
            result.matches[0],
            DocumentMatch {
                id: json!("doc1"),
                name: "Notes".to_owned(),
                score: 100.1,
                size: json!(12),
                create_time: json!(1_700_000_000_000_u64),
                update_time: json!(1_700_000_000_001_u64),
            }
        );
        // Absent: `id` null, `size` 0, the times empty text.
        assert_eq!(
            result.matches[1],
            DocumentMatch {
                id: Value::Null,
                name: "notes.bak".to_owned(),
                score: 50.0,
                size: json!(0),
                create_time: json!(""),
                update_time: json!(""),
            }
        );
        // Present, as received.
        assert_eq!(
            result.matches[2],
            DocumentMatch {
                id: json!("doc3"),
                name: "my notes.old".to_owned(),
                score: 30.0,
                size: Value::Null,
                create_time: Value::Null,
                update_time: Value::Null,
            }
        );
    }

    #[test]
    fn breaks_a_tie_by_numeric_update_time_highest_first() {
        let result = matched(
            tied(&[
                json!(100),
                json!(1_735_689_600_000_u64),
                json!(1_700_000_000_000_u64),
                json!(100.5),
                json!(true),
                json!(100.0),
            ]),
            "report",
        );

        // A boolean counts as a number; 100 and 100.0 are equal, so they keep their order.
        assert_eq!(
            names(&result),
            [
                "Report 1", "Report 2", "Report 3", "Report 0", "Report 5", "Report 4"
            ]
        );
    }

    #[test]
    fn breaks_a_tie_by_text_update_time_by_character_order() {
        let result = matched(
            tied(&[
                json!("2024-12-31"),
                json!("2025-01-02"),
                json!("abc"),
                json!("0"),
            ]),
            "report",
        );

        assert_eq!(
            names(&result),
            ["Report 2", "Report 1", "Report 0", "Report 3"]
        );
    }

    #[test]
    fn keeps_the_listing_order_between_two_missing_update_times() {
        // Absent, which is empty text, next to an empty text.
        let documents = vec![
            json!({"id": "doc0", "name": "Report 0"}),
            json!({"id": "doc1", "name": "Report 1", "update_time": ""}),
            json!({"id": "doc2", "name": "Report 2"}),
        ];
        assert_eq!(
            names(&matched(documents, "report")),
            ["Report 0", "Report 1", "Report 2"]
        );

        // Two explicit nulls are equal too.
        let result = matched(tied(&[Value::Null, Value::Null]), "report");
        assert_eq!(names(&result), ["Report 0", "Report 1"]);
    }

    #[test]
    fn compares_update_times_only_as_criterion_5_10_allows() {
        use Ordering::{Equal, Greater, Less};

        // Two numbers, a boolean counting as a number.
        assert_eq!(update_time_order(&json!(2), &json!(10)), Some(Less));
        assert_eq!(update_time_order(&json!(1.5), &json!(1)), Some(Greater));
        assert_eq!(update_time_order(&json!(true), &json!(1)), Some(Equal));
        assert_eq!(update_time_order(&json!(false), &json!(0.0)), Some(Equal));
        assert_eq!(update_time_order(&json!(-1), &json!(false)), Some(Less));
        // Two integers exactly, also where a double holds no unit: 2^53+3 and 2^53+5 are
        // one double.
        let big = 2_u64.pow(53);
        assert_eq!(
            update_time_order(&json!(big + 3), &json!(big + 5)),
            Some(Less)
        );
        assert_eq!(
            update_time_order(&json!(u64::MAX), &json!(-1)),
            Some(Greater)
        );
        // An integer and the same number with a fraction.
        assert_eq!(update_time_order(&json!(100), &json!(100.0)), Some(Equal));
        // Two texts by character order; an absent value is empty text.
        assert_eq!(update_time_order(&json!("b"), &json!("a")), Some(Greater));
        assert_eq!(update_time_order(&json!(""), &json!("")), Some(Equal));
        assert_eq!(update_time_order(&json!("a"), &json!("")), Some(Greater));
        // Two nulls are equal.
        assert_eq!(update_time_order(&Value::Null, &Value::Null), Some(Equal));
        // Every other pairing cannot be ordered.
        for (first, second) in [
            (json!(1), json!("1")),
            (json!("1"), json!(1)),
            (json!(1), json!("")),
            (json!(""), json!(1)),
            (Value::Null, json!(1)),
            (json!(1), Value::Null),
            (Value::Null, json!("")),
            (json!(""), Value::Null),
            (Value::Null, json!(false)),
            (json!([1]), json!([2])),
            (json!({}), json!({})),
            (json!([1]), json!(1)),
        ] {
            assert_eq!(
                update_time_order(&first, &second),
                None,
                "{first} and {second}"
            );
        }
    }

    #[test]
    fn gives_the_status_error_when_update_times_cannot_be_ordered_at_equal_scores() {
        // A number next to text, and text next to a number.
        for pair in [[json!(1), json!("x")], [json!("x"), json!(1)]] {
            assert_eq!(matched(tied(&pair), "report"), error_result(), "{pair:?}");
        }
        // A number next to a missing value, in both orders. 0 and false give no points, so
        // the scores stay equal.
        for value in [json!(0), json!(false)] {
            let missing = json!({"id": "doc0", "name": "Report 0"});
            let present = json!({"id": "doc1", "name": "Report 1", "update_time": value});
            assert_eq!(
                matched(vec![missing.clone(), present.clone()], "report"),
                error_result(),
                "{value} after a missing value"
            );
            assert_eq!(
                matched(vec![present, missing], "report"),
                error_result(),
                "{value} before a missing value"
            );
        }
        // An explicit null next to a missing value.
        let documents = vec![
            json!({"id": "doc0", "name": "Report 0"}),
            json!({"id": "doc1", "name": "Report 1", "update_time": null}),
        ];
        assert_eq!(matched(documents, "report"), error_result());
        // Values that criterion 5.10 does not name.
        for pair in [
            [json!([1]), json!([2])],
            [json!({}), json!({})],
            [json!({"a": 1}), json!("x")],
            [json!({"a": 1}), json!({"b": 1})],
        ] {
            assert_eq!(matched(tied(&pair), "report"), error_result(), "{pair:?}");
        }
        // Another score between the two changes nothing, in both orders: the sort of v0.2.1
        // fails on such a pair as well.
        for documents in [
            vec![
                json!({"id": "a", "name": "report", "update_time": 1}),
                json!({"id": "b", "name": "report.pdf", "update_time": 2}),
                json!({"id": "c", "name": "REPORT", "update_time": "later"}),
            ],
            vec![
                json!({"id": "a", "name": "report", "update_time": "later"}),
                json!({"id": "b", "name": "report.pdf", "update_time": 2}),
                json!({"id": "c", "name": "REPORT", "update_time": 1}),
            ],
        ] {
            assert_eq!(matched(documents, "report"), error_result());
        }
        // A value of such a kind alone in its score gives no pair.
        let documents = vec![
            json!({"id": "a", "name": "report", "update_time": [1]}),
            json!({"id": "b", "name": "report.pdf", "update_time": 2}),
        ];
        assert_eq!(
            names(&matched(documents, "report")),
            ["report", "report.pdf"]
        );
    }

    #[test]
    fn orders_integers_exactly_as_v0_2_1_does() {
        // 2^53+3 and 2^53+5 are one double; the larger integer is still first.
        let big = 2_u64.pow(53);
        let documents = tied(&[json!(big + 3), json!(big + 5)]);
        assert_eq!(
            names(&matched(documents, "report")),
            ["Report 1", "Report 0"]
        );

        let documents = tied(&[json!(-5), json!(-1)]);
        assert_eq!(
            names(&matched(documents, "report")),
            ["Report 1", "Report 0"]
        );
    }

    #[test]
    fn compares_no_update_times_between_matches_of_different_scores() {
        let documents = vec![
            json!({"id": "a", "name": "report", "update_time": 1}),
            json!({"id": "b", "name": "report.pdf", "update_time": "later"}),
        ];

        let result = matched(documents, "report");

        assert_eq!(names(&result), ["report", "report.pdf"]);
    }

    #[test]
    fn gives_one_match_the_best_match_and_no_match_nothing() {
        let documents = vec![
            json!({"id": "doc1", "name": "Notes.pdf"}),
            json!({"name": "Other"}),
        ];
        let result = matched(documents, "notes");
        assert_eq!(result.status, MatchStatus::SingleMatch);
        assert_eq!(result.document_id, Some(json!("doc1")));
        assert_eq!(result.document_name, Some("Notes.pdf".to_owned()));
        assert_eq!(names(&result), ["Notes.pdf"]);

        let result = matched(vec![json!({"id": "doc1", "name": "Other"})], "notes");
        assert_eq!(
            result,
            DocumentMatchResult::without_matches(MatchStatus::NotFound)
        );
        let result = matched(vec![], "notes");
        assert_eq!(
            result,
            DocumentMatchResult::without_matches(MatchStatus::NotFound)
        );
    }

    #[test]
    fn serializes_to_the_shape_of_criterion_5_11() {
        let result = matched(vec![json!({"id": "doc1", "name": "Notes"})], "notes");

        let serialized = serde_json::to_value(&result).expect("a match result serializes");

        assert_eq!(
            serialized,
            json!({
                "status": "single_match",
                "document_id": "doc1",
                "document_name": "Notes",
                "matches": [{"id": "doc1", "name": "Notes", "score": 100.0, "size": 0,
                             "create_time": "", "update_time": ""}]
            })
        );
        // The keys in the order of v0.2.1.
        let keys = |value: &Value| -> Vec<String> {
            value
                .as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect()
        };
        assert_eq!(
            keys(&serialized),
            ["status", "document_id", "document_name", "matches"]
        );
        assert_eq!(
            keys(&serialized["matches"][0]),
            ["id", "name", "score", "size", "create_time", "update_time"]
        );

        // Without a match there is no best match.
        let result = DocumentMatchResult::without_matches(MatchStatus::NotFound);
        assert_eq!(
            serde_json::to_value(&result).expect("a match result serializes"),
            json!({"status": "not_found", "matches": []})
        );
        let result = DocumentMatchResult::without_matches(MatchStatus::Error);
        assert_eq!(
            serde_json::to_value(&result).expect("a match result serializes"),
            json!({"status": "error", "matches": []})
        );
    }

    #[test]
    fn gives_the_status_error_for_a_listing_that_reports_a_code_or_no_usable_data() {
        for listing in [
            json!({"code": 102, "message": "Dataset not found"}),
            json!({"code": "0", "data": {"docs": []}}),
            json!({"data": {"docs": []}}),
            json!({"code": 0}),
            json!({"code": 0, "data": null}),
            json!({"code": 0, "data": []}),
            json!({"code": 0, "data": "none"}),
            json!({"code": 0, "data": {"docs": "none"}}),
            json!({"code": 0, "data": {"docs": null}}),
            json!({"code": 0, "data": {"docs": {}}}),
        ] {
            let result =
                match_documents(&listing, DATASET, "notes").expect("a listing that is an object");
            assert_eq!(result, error_result(), "{listing}");
        }

        // v0.2.1 counts 0.0 and false as the code 0.
        for listing in [
            json!({"code": 0.0, "data": {}}),
            json!({"code": false, "data": {"docs": []}}),
        ] {
            let result =
                match_documents(&listing, DATASET, "notes").expect("a listing that is an object");
            assert_eq!(
                result,
                DocumentMatchResult::without_matches(MatchStatus::NotFound),
                "{listing}"
            );
        }
    }

    #[test]
    fn fails_a_listing_that_is_not_an_object() {
        let error = match_documents(&json!([]), DATASET, "notes").expect_err("not an object");

        assert_eq!(
            error,
            ToolError::Api("Invalid response format from documents API".to_owned())
        );
    }

    #[test]
    fn answers_what_v0_2_1_answered() {
        let cases: Vec<Value> = RECORDED
            .lines()
            .map(|line| serde_json::from_str(line).expect("a case is JSON"))
            .collect();
        assert!(cases.len() >= 51, "a case was lost: {}", cases.len());
        for case in &cases {
            let note = case["case"].as_str().expect("a note is text");
            let name = case["name"].as_str().expect("a name is text");
            if let Some(error) = case.get("error") {
                // v0.2.1 raises, so the call fails there.
                let answered =
                    match_documents(&case["listing"], DATASET, name).expect_err("v0.2.1 raises");
                assert_eq!(
                    answered,
                    ToolError::Api(
                        error["message"]
                            .as_str()
                            .expect("a message is text")
                            .to_owned()
                    ),
                    "{note}"
                );
            } else {
                let answered =
                    match_documents(&case["listing"], DATASET, name).expect("v0.2.1 answers");
                assert_eq!(
                    serde_json::to_value(&answered).expect("a match result serializes"),
                    case["result"],
                    "{note}: the name {name}"
                );
            }
        }
    }
}
