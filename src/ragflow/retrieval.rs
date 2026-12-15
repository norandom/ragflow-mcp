//! The retrieval request, the document filter and the handling of reranking.
//!
//! [`RagflowClient::retrieval_query`] sends one retrieval as the tools ask for it
//! (criteria 6.1 to 6.7). [`RetrievalRequest`] holds the arguments, and
//! [`RetrievalRequest::new`] gives them the defaults of Table 3 of the requirements. A
//! document name is resolved in the first dataset by [`RagflowClient::find_document_by_name`],
//! and the answer of RAGFlow comes back as received, with `metadata.document_filtering` when
//! a name was resolved.
//!
//! Reranking follows criteria 6.9 to 6.14: a retrieval that asks for it needs a default
//! reranking model and `page` 1, or it fails before a request is sent; a `page_size` above
//! 64 sends `rerank_candidates_count`; an answer whose `code` is other than 0 fails the
//! call, with a hint when the message of a reranked call reports a URL without protocol;
//! and a failed reranked call is not retried.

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
/// The number of rerank candidates RAGFlow takes by default; a reranked retrieval with a
/// larger `page_size` names its own (criterion 6.12).
const DEFAULT_RERANK_CANDIDATES: i64 = 64;
/// The wordings of a message of RAGFlow that report a URL without protocol, as HTTP clients
/// write it for a rerank model whose base URL has none (criterion 6.13, research.md 2.6).
const URL_WITHOUT_PROTOCOL: [&str; 2] = [
    "missing an 'http://' or 'https://' protocol",
    "No scheme supplied",
];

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
    /// Whether to send the default reranking model as `rerank_id` (criterion 6.3).
    pub use_rerank: bool,
    /// The document to filter by, resolved in the first dataset. `None` or empty text for
    /// no filter.
    pub document_name: Option<String>,
}

impl RetrievalRequest {
    /// A retrieval over `dataset_ids` with the defaults of Table 3 of the requirements
    /// (criterion 1.9): `top_k` 1024, `similarity_threshold` 0.2, `page` 1, `page_size` 10,
    /// no reranking and no document filter.
    #[must_use]
    pub fn new(dataset_ids: Vec<String>, query: String) -> Self {
        Self {
            dataset_ids,
            query,
            top_k: DEFAULT_TOP_K,
            similarity_threshold: DEFAULT_SIMILARITY_THRESHOLD,
            page: DEFAULT_PAGE,
            page_size: DEFAULT_PAGE_SIZE,
            use_rerank: false,
            document_name: None,
        }
    }
}

impl RagflowClient {
    /// Sends one retrieval and gives the answer of RAGFlow as received, with
    /// `metadata.document_filtering` when a document name was given (criteria 6.1 to 6.7).
    ///
    /// The body holds `question`, `dataset_ids`, `top_k`, `similarity_threshold`, `page` and
    /// `page_size`, in that order, with the values of `request` as they are. A document
    /// name that is not empty is resolved in the first dataset: one match or several add
    /// `document_ids` with the best match, and `not_found` and `error` add none; every
    /// outcome puts the match result under `metadata.document_filtering` of the answer. A
    /// best match without an ID that is text fails the call before a request (criterion
    /// 8.22). `rerank_id` follows when `use_rerank` is set and the client has a default
    /// reranking model ([`Self::with_default_rerank`]), with `rerank_candidates_count`
    /// after it for a `page_size` above 64 (criterion 6.12).
    ///
    /// Reranking that is asked for without a model, or for a `page` other than 1, fails
    /// before any request is sent (criteria 6.10 and 6.11). An answer whose `code` is
    /// other than 0 fails the call with the message of RAGFlow, and the text of a reranked
    /// call whose message reports a URL without protocol ends with the hint of criterion
    /// 6.13; the call is not retried without reranking (criteria 6.9 and 6.14).
    ///
    /// # Errors
    ///
    /// - [`ToolError::Configuration`] with `RAGFLOW_DEFAULT_RERANK is not set; set it to a
    ///   rerank model configured in RAGFlow` when `use_rerank` is set and no default
    ///   reranking model is configured; no request is sent (criterion 6.10).
    /// - [`ToolError::Validation`] with `Reranking supports page 1 only` when `use_rerank`
    ///   is set and `page` is not 1; no request is sent (criterion 6.11).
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
        // The rules of reranking come first, so that a call they refuse sends no request
        // at all, not even the listing of a document filter (criteria 6.10 and 6.11).
        let rerank_model = self.rerank_model_for(request)?;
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
        if let Some(model) = rerank_model {
            body["rerank_id"] = json!(model);
            // RAGFlow takes 64 candidates by default, which does not cover a larger page
            // (criterion 6.12).
            if request.page_size > DEFAULT_RERANK_CANDIDATES {
                body["rerank_candidates_count"] = json!(request.page_size);
            }
        }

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
        // unnoticed (criterion 8.10). A failed reranked call is not retried (criterion 6.14).
        if let Some(mut detail) = reported_code(&result) {
            // The hint is for a reranked call only: its message is the one that can be
            // about the rerank model (criterion 6.13).
            if let Some(model) = rerank_model
                && reports_url_without_protocol(&result["message"])
            {
                detail.push_str(&format!(
                    " Check the base URL of rerank model '{model}' in RAGFlow: it must start with http:// or https://."
                ));
            }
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

    /// The reranking model that a retrieval which asks for reranking sends as `rerank_id`
    /// (criterion 6.3), after the rules that hold before a request is sent.
    ///
    /// # Errors
    ///
    /// - [`ToolError::Configuration`] with `RAGFLOW_DEFAULT_RERANK is not set; set it to a
    ///   rerank model configured in RAGFlow` when no model is configured; an empty name
    ///   counts as none, because v0.2.1 reads an empty setting as no model (criterion
    ///   6.10).
    /// - [`ToolError::Validation`] with `Reranking supports page 1 only` for a `page` other
    ///   than 1 (criterion 6.11).
    fn rerank_model_for(&self, request: &RetrievalRequest) -> Result<Option<&str>, ToolError> {
        if !request.use_rerank {
            return Ok(None);
        }
        let Some(model) = self
            .default_rerank
            .as_deref()
            .filter(|model| !model.is_empty())
        else {
            let detail =
                "RAGFLOW_DEFAULT_RERANK is not set; set it to a rerank model configured in RAGFlow";
            tracing::error!("Cannot rerank: {detail}");
            return Err(ToolError::Configuration(detail.to_owned()));
        };
        if request.page != DEFAULT_PAGE {
            tracing::warn!(
                "Cannot rerank page {}: reranking supports page 1 only",
                request.page
            );
            return Err(ToolError::Validation(
                "Reranking supports page 1 only".to_owned(),
            ));
        }
        Ok(Some(model))
    }
}

/// Whether a message of RAGFlow reports a URL without protocol (criterion 6.13): text that
/// holds one of the wordings of [`URL_WITHOUT_PROTOCOL`]. A message that is not text
/// reports nothing.
fn reports_url_without_protocol(message: &Value) -> bool {
    message.as_str().is_some_and(|message| {
        URL_WITHOUT_PROTOCOL
            .iter()
            .any(|wording| message.contains(wording))
    })
}

/// The body of a retrieval: the keys of criterion 6.1 in their order, before the filter
/// and the reranking model are added.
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
        assert!(!request.use_rerank);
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
