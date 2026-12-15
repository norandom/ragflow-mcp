//! The retrieval request and the document filter.
//!
//! [`RagflowClient::retrieval_query`] sends one retrieval as the tools ask for it
//! (criteria 6.1 to 6.7). [`RetrievalRequest`] holds the arguments, and
//! [`RetrievalRequest::new`] gives them the defaults of Table 3 of the requirements. A
//! document name is resolved in the first dataset by [`RagflowClient::find_document_by_name`],
//! and the answer of RAGFlow comes back as received, with `metadata.document_filtering` when
//! a name was resolved.
//!
//! Reranking is left out of this release (criterion 8.24, design decision 26): the body of
//! a retrieval holds neither `rerank_id` nor `rerank_candidates_count`. An answer whose
//! `code` is other than 0 fails the call with the message of RAGFlow (criterion 6.9). The
//! rules reranking had, criteria 6.10 to 6.14, are withdrawn in the requirements; the client
//! code that implemented them is in the history of `main` (commit `3679d59`).

use reqwest::Method;
use serde_json::{Value, json};

use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::ragflow::listing::{id_prefix, reported_code};
use crate::ragflow::lookup::{DocumentMatchResult, MatchStatus};
use crate::validation::redact;

/// The path of the retrieval endpoint (criterion 6.1).
const RETRIEVAL: &str = "/api/v1/retrieval";
/// The default of `top_k` (Table 3 of the requirements).
const DEFAULT_TOP_K: i64 = 1024;
/// The default of `similarity_threshold` (Table 3 of the requirements).
const DEFAULT_SIMILARITY_THRESHOLD: f64 = 0.2;
/// The default of `page` (Table 3 of the requirements).
const DEFAULT_PAGE: i64 = 1;
/// The default of `page_size` (Table 3 of the requirements).
const DEFAULT_PAGE_SIZE: i64 = 10;

/// A retrieval as the tools ask for it (criteria 1.9 and 6.1 to 6.5).
///
/// [`RetrievalRequest::new`] applies the defaults of Table 3 of the requirements; the
/// caller sets the arguments it was given on top of them. The caller validates: the IDs,
/// the query and the document name are text as the validators of [`crate::validation`]
/// return them, and `document_name` is `None` or empty when the call asks for no filter.
#[derive(Debug, Clone, PartialEq)]
pub struct RetrievalRequest {
    /// The IDs of the datasets to search.
    pub dataset_ids: Vec<String>,
    /// The question.
    pub query: String,
    /// The size of the pool of vector candidates.
    pub top_k: i64,
    /// Chunks below this score are left out.
    pub similarity_threshold: f64,
    /// The page, counted from 1.
    pub page: i64,
    /// The number of chunks in a page.
    pub page_size: i64,
    /// The document to filter by, resolved in the first dataset. `None` or empty text for
    /// no filter.
    pub document_name: Option<String>,
}

impl RetrievalRequest {
    /// A retrieval over `dataset_ids` with the defaults of Table 3 of the requirements
    /// (criterion 1.9): `top_k` 1024, `similarity_threshold` 0.2, `page` 1, `page_size` 10
    /// and no document filter.
    #[must_use]
    pub fn new(dataset_ids: Vec<String>, query: String) -> Self {
        Self {
            dataset_ids,
            query,
            top_k: DEFAULT_TOP_K,
            similarity_threshold: DEFAULT_SIMILARITY_THRESHOLD,
            page: DEFAULT_PAGE,
            page_size: DEFAULT_PAGE_SIZE,
            document_name: None,
        }
    }
}

impl RagflowClient {
    /// Sends one retrieval and gives the answer of RAGFlow as received, with
    /// `metadata.document_filtering` when a document name was given (criteria 6.1 to 6.7).
    ///
    /// The body holds `question`, `dataset_ids`, `top_k`, `similarity_threshold`, `page` and
    /// `page_size`, in that order, with the values of `request` as they are, and nothing
    /// else: reranking is left out of this release, so the body holds no `rerank_id` and no
    /// `rerank_candidates_count` (criterion 8.24). A document name that is not empty is
    /// resolved in the first dataset: one match or several add `document_ids` with the best
    /// match, and `not_found` and `error` add none; every outcome puts the match result under
    /// `metadata.document_filtering` of the answer. A best match without an ID that is text
    /// fails the call before a request (criterion 8.22). An answer whose `code` is other
    /// than 0 fails the call with the message of RAGFlow (criterion 6.9).
    ///
    /// # Errors
    ///
    /// - The errors of [`Self::find_document_by_name`] and of [`Self::request`].
    /// - [`ToolError::Other`] with `Document '{document name}' in dataset {dataset ID} has
    ///   no text ID to filter on` when the best match has no ID that is text; no request is
    ///   sent (criterion 8.22).
    /// - [`ToolError::Api`] with `Invalid response format from RAGFlow API` for an answer
    ///   that is JSON but not an object (criterion 6.6).
    /// - [`ToolError::Api`] with `RAGFlow returned code {code}: {message}` for an answer
    ///   whose `code` is other than 0 (criterion 6.9).
    /// - [`ToolError::Api`] with `Retrieval query failed: {detail}` when the answer holds a
    ///   `metadata` that is not an object, which v0.2.1 fails on too (criterion 8.23).
    pub async fn retrieval_query(&self, request: &RetrievalRequest) -> Result<Value, ToolError> {
        let mut body = body_of(request);
        let datasets = request.dataset_ids.join(",");
        let datasets_shown: String = datasets.chars().take(50).collect();
        let length = request.query.chars().count();
        tracing::info!(
            "Executing retrieval query for datasets [{datasets_shown}...] with {length} char query"
        );

        // v0.2.1 resolves the name in the first dataset. A call without a dataset ID does
        // not come here through the tools, whose validators reject it; it sends no filter.
        let document_match = if let Some(name) = request
            .document_name
            .as_deref()
            .filter(|name| !name.is_empty())
            && let Some(primary_dataset_id) = request.dataset_ids.first()
        {
            Some(
                self.filter_document(&mut body, primary_dataset_id, name)
                    .await?,
            )
        } else {
            None
        };

        let mut result = self
            .request(Method::POST, RETRIEVAL, Some(&body), &[])
            .await?;
        if !result.is_object() {
            return Err(ToolError::Api(
                "Invalid response format from RAGFlow API".to_owned(),
            ));
        }
        // RAGFlow reports an error of the application itself with HTTP 200. v0.2.1 handed
        // that body to the client as a result, which is how a broken rerank model went
        // unnoticed (criterion 8.10).
        if let Some(detail) = reported_code(&result) {
            tracing::error!("Retrieval query failed: {}", redact(&detail));
            return Err(ToolError::Api(detail));
        }
        if let Some(matched) = document_match
            && let Some(entries) = result.as_object_mut()
        {
            // v0.2.1 adds `metadata` when the answer has none, and fails on one that is
            // not an object.
            let metadata = entries.entry("metadata").or_insert_with(|| json!({}));
            let Some(fields) = metadata.as_object_mut() else {
                let detail = "metadata of the answer is not an object";
                tracing::error!("Unexpected error in retrieval query: {}", redact(detail));
                return Err(ToolError::Api(format!("Retrieval query failed: {detail}")));
            };
            let filtering = serde_json::to_value(&matched)
                .map_err(|error| ToolError::Other(format!("Retrieval query failed: {error}")))?;
            fields.insert("document_filtering".to_owned(), filtering);
        }
        Ok(result)
    }

    /// Resolves `document_name` in the dataset `dataset_id`, adds `document_ids` to `body`
    /// when a document was found (criteria 6.2 and 6.5), and gives the match result for
    /// the metadata.
    ///
    /// # Errors
    ///
    /// - [`ToolError::Other`] with `Document '{document name}' in dataset {dataset ID} has
    ///   no text ID to filter on` when the best match has no ID that is text (criterion
    ///   8.22); nothing is added to `body` then.
    async fn filter_document(
        &self,
        body: &mut Value,
        dataset_id: &str,
        document_name: &str,
    ) -> Result<DocumentMatchResult, ToolError> {
        let matched = self
            .find_document_by_name(dataset_id, document_name)
            .await?;
        // Criterion 8.22: v0.2.1 fails on such an ID in its log line, with the text of a
        // Python type error; the port fails the call with a clear text and sends no request.
        if matches!(
            matched.status,
            MatchStatus::SingleMatch | MatchStatus::MultipleMatches
        ) && !matches!(matched.document_id, Some(Value::String(_)))
        {
            let name = matched.document_name.as_deref().unwrap_or("");
            let detail =
                format!("Document '{name}' in dataset {dataset_id} has no text ID to filter on");
            tracing::error!("Retrieval query failed: {}", redact(&detail));
            return Err(ToolError::Other(detail));
        }
        let best_name = matched.document_name.as_deref().unwrap_or("");
        // A found document has an ID that is text (criterion 8.22), cut as the log line of
        // v0.2.1 cuts it.
        let best_id = matched
            .document_id
            .as_ref()
            .and_then(Value::as_str)
            .map_or("", id_prefix);
        let dataset = id_prefix(dataset_id);
        match matched.status {
            MatchStatus::SingleMatch => {
                body["document_ids"] = json!([matched.document_id.clone()]);
                tracing::info!(
                    "Filtering results to document '{best_name}' (ID: {best_id}...) in dataset {dataset}...)"
                );
            }
            MatchStatus::MultipleMatches => {
                body["document_ids"] = json!([matched.document_id.clone()]);
                tracing::info!(
                    "Multiple documents match '{document_name}'. Using best match: '{best_name}' (ID: {best_id}...)"
                );
            }
            MatchStatus::NotFound | MatchStatus::Error => {
                tracing::warn!(
                    "Document '{document_name}' not found in dataset {dataset}..., proceeding without filtering"
                );
            }
        }
        Ok(matched)
    }
}

/// The body of a retrieval: the keys of criterion 6.1 in their order, before the filter
/// is added.
fn body_of(request: &RetrievalRequest) -> Value {
    json!({
        "question": request.query,
        "dataset_ids": request.dataset_ids,
        "top_k": request.top_k,
        "similarity_threshold": request.similarity_threshold,
        "page": request.page,
        "page_size": request.page_size,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{RetrievalRequest, body_of};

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
    fn new_applies_the_defaults_of_table_3() {
        let request =
            RetrievalRequest::new(vec!["ds1".to_owned()], "What is the revenue?".to_owned());

        assert_eq!(request.top_k, 1024);
        assert_eq!(request.similarity_threshold, 0.2);
        assert_eq!(request.page, 1);
        assert_eq!(request.page_size, 10);
        assert!(request.document_name.is_none());
    }

    #[test]
    fn the_body_holds_the_keys_in_the_fixed_order() {
        let request = RetrievalRequest::new(
            vec!["ds1".to_owned(), "ds2".to_owned()],
            "What is the revenue?".to_owned(),
        );

        let body = body_of(&request);

        assert_eq!(
            keys(&body),
            [
                "question",
                "dataset_ids",
                "top_k",
                "similarity_threshold",
                "page",
                "page_size",
            ]
        );
        assert_eq!(
            body,
            json!({
                "question": "What is the revenue?",
                "dataset_ids": ["ds1", "ds2"],
                "top_k": 1024,
                "similarity_threshold": 0.2,
                "page": 1,
                "page_size": 10,
            })
        );
    }

    #[test]
    fn sends_the_values_of_the_request_as_they_are() {
        let mut request = RetrievalRequest::new(vec!["ds1".to_owned()], "question".to_owned());

        // Approved change 8.2: v0.2.1 sends the default 0.2 for a threshold of 0.
        request.similarity_threshold = 0.0;
        assert_eq!(body_of(&request)["similarity_threshold"], json!(0.0));

        request.top_k = 30;
        request.similarity_threshold = 0.5;
        request.page = 2;
        request.page_size = 5;
        assert_eq!(
            body_of(&request),
            json!({
                "question": "question",
                "dataset_ids": ["ds1"],
                "top_k": 30,
                "similarity_threshold": 0.5,
                "page": 2,
                "page_size": 5,
            })
        );
    }
}
