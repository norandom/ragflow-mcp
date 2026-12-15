//! Dataset and document pagination.
//!
//! [`RagflowClient::list_datasets`] reads the pages of the dataset listing one after the
//! other, as v0.2.1 does, until one of the conditions of criterion 3.7 ends the listing, and
//! refreshes the dataset cache with what it collected (criterion 5.7).
//!
//! [`RagflowClient::list_documents`] reads the pages of the document listing of a dataset
//! the same way, until one of the conditions of criterion 3.9 ends the listing, and
//! [`RagflowClient::get_document_chunks`] returns the chunks of a document as received, and
//! fails the call for an answer whose `code` is other than 0, with ``reported_code``, as
//! the retrieval does (criterion 6.9).

use reqwest::Method;
use serde_json::Value;

use crate::error::ToolError;
use crate::ragflow::RagflowClient;
use crate::validation::redact;

/// Items asked for on a page of a listing. v0.2.1 asks for 100, which cuts the number of
/// requests to an instance that answers with about 30 entries a page.
const PAGE_SIZE: &str = "100";
/// The path of the dataset listing.
const DATASETS: &str = "/api/v1/datasets";
/// The last page of the dataset listing that is read; the listing ends after it
/// (criterion 3.7).
const LAST_DATASET_PAGE: u64 = 200;
/// The last page of the document listing that is read; the listing ends after it
/// (criterion 3.9).
const LAST_DOCUMENT_PAGE: u64 = 1000;

impl RagflowClient {
    /// Lists every dataset of the instance and refreshes the dataset cache with the names
    /// and IDs it found (criterion 5.7).
    ///
    /// The pages are asked for with `page` from 1 and `page_size` 100. The listing ends at
    /// the first of these (criterion 3.7): a page whose `code` is not 0, a page whose `data`
    /// is not an array, an empty page, a number of collected datasets that reaches the
    /// `total` of the first page, and the 201st page. A `total` missing from the first page
    /// counts as 0, which ends the listing after that page (criterion 3.8).
    ///
    /// A page that ends the listing through its `code` or its `data` is logged as an error,
    /// and the datasets collected so far come back under `code` 0 instead of failing the call
    /// (criterion 3.11): `{"code": 0, "data": [dataset, ...], "total": <number of items>}`,
    /// every dataset as received.
    ///
    /// # Errors
    ///
    /// - [`ToolError::Api`] with `Invalid response format from datasets API` for an answer
    ///   that is JSON but not an object (criterion 3.12).
    /// - [`ToolError::Api`] with `Failed to list datasets: total is not a number` for a
    ///   `total` that is neither a number nor missing, once a dataset was collected from the
    ///   first page. v0.2.1 fails the listing with an API error for it too.
    /// - The errors of [`Self::request`]. A failed listing leaves the cache as it was.
    pub async fn list_datasets(&self) -> Result<Value, ToolError> {
        let mut datasets: Vec<Value> = Vec::new();
        let mut page: u64 = 1;
        // The `total` of the first page, read once; `None` until a page passed its checks.
        let mut first_total: Option<Value> = None;

        loop {
            let page_number = page.to_string();
            let result = self
                .request(
                    Method::GET,
                    DATASETS,
                    None,
                    &[("page", &page_number), ("page_size", PAGE_SIZE)],
                )
                .await?;
            if !result.is_object() {
                return Err(ToolError::Api(
                    "Invalid response format from datasets API".to_owned(),
                ));
            }
            if !code_is_zero(result.get("code")) {
                tracing::error!(
                    "Failed to list datasets: code={}, message={}",
                    shown(result.get("code"), "null"),
                    redact(&shown(result.get("message"), "Unknown error"))
                );
                break;
            }
            let page_items: &[Value] = match result.get("data") {
                // A page without `data` is an empty page, as v0.2.1 reads it.
                None => &[],
                Some(Value::Array(items)) => items,
                // v0.2.1 logs this one at WARNING; criterion 3.11 asks for an error.
                Some(_) => {
                    tracing::error!("Invalid data format on page {page}");
                    break;
                }
            };
            if first_total.is_none() {
                let total = result.get("total").cloned().unwrap_or(Value::from(0));
                if let Some(count) = number(&total).filter(|count| *count != 0.0) {
                    tracing::info!("Fetching {count} datasets across multiple pages...");
                }
                first_total = Some(total);
            }
            if page_items.is_empty() {
                break;
            }
            datasets.extend_from_slice(page_items);
            if let Some(total) = &first_total {
                match number(total) {
                    Some(count) if datasets.len() as f64 >= count => break,
                    Some(_) => {}
                    // v0.2.1 fails the listing for a `total` it cannot compare with a count.
                    None => {
                        return Err(ToolError::Api(
                            "Failed to list datasets: total is not a number".to_owned(),
                        ));
                    }
                }
            }
            if page > LAST_DATASET_PAGE {
                tracing::warn!(
                    "Reached maximum page limit ({LAST_DATASET_PAGE}) for datasets listing"
                );
                break;
            }
            page += 1;
        }

        if datasets.is_empty() {
            tracing::info!("No datasets found in RAGFlow instance");
        } else {
            let entries = cached_entries(&datasets);
            if entries.is_empty() {
                tracing::warn!("No valid datasets found in API response");
            } else {
                self.cache.set_datasets(entries);
                tracing::info!(
                    "Dataset cache updated with {} datasets",
                    self.cache.stats().size
                );
            }
        }
        let total = datasets.len();
        Ok(serde_json::json!({ "code": 0, "data": datasets, "total": total }))
    }

    /// Lists every document of a dataset.
    ///
    /// The pages are asked for with `page` from 1 and `page_size` 100. The listing ends at
    /// the first of these (criterion 3.9): a page whose `code` is not 0, a page whose `data`
    /// is not an object or whose `data.docs` is not an array, an empty page, a number of
    /// collected documents that reaches the `total` of the first page, and the 1001st page.
    /// That `total` is read from `data.total` and else from the top level; missing on both
    /// levels, it is unknown, so that the listing goes on to an empty page (criterion 3.10).
    ///
    /// A page that ends the listing through its `code`, `data` or `docs` is logged as an
    /// error, and the documents collected so far come back under `code` 0 instead of failing
    /// the call (criterion 3.11): `{"code": 0, "data": {"docs": [document, ...], "total":
    /// <number of items>}}`, every document as received.
    ///
    /// The caller gives the ID as validated text.
    ///
    /// # Errors
    ///
    /// - [`ToolError::Api`] with `Invalid response format from documents API` for an answer
    ///   that is JSON but not an object (criterion 3.12).
    /// - [`ToolError::Api`] with `Failed to list documents: total is not a number` for a
    ///   `total` that is neither a number nor missing, once a document was collected from
    ///   the first page. v0.2.1 fails the listing with an API error for it too.
    /// - The errors of [`Self::request`].
    pub async fn list_documents(&self, dataset_id: &str) -> Result<Value, ToolError> {
        let endpoint = format!("/api/v1/datasets/{dataset_id}/documents");
        let mut documents: Vec<Value> = Vec::new();
        let mut page: u64 = 1;
        // The `total` of the first page, read once; `None` until a page passed its checks.
        let mut first_total: Option<Value> = None;

        loop {
            let page_number = page.to_string();
            let result = self
                .request(
                    Method::GET,
                    &endpoint,
                    None,
                    &[("page", &page_number), ("page_size", PAGE_SIZE)],
                )
                .await?;
            if !result.is_object() {
                return Err(ToolError::Api(
                    "Invalid response format from documents API".to_owned(),
                ));
            }
            if !code_is_zero(result.get("code")) {
                tracing::error!(
                    "Failed to list documents: code={}, message={}",
                    shown(result.get("code"), "null"),
                    redact(&shown(result.get("message"), "Unknown error"))
                );
                break;
            }
            // A page without `data` is an empty page, as v0.2.1 reads it.
            let data = match result.get("data") {
                None => None,
                Some(data @ Value::Object(_)) => Some(data),
                // v0.2.1 logs this one at WARNING; criterion 3.11 asks for an error.
                Some(_) => {
                    tracing::error!("Invalid data format on page {page}");
                    break;
                }
            };
            let page_items: &[Value] = match data.and_then(|data| data.get("docs")) {
                None => &[],
                Some(Value::Array(items)) => items,
                Some(_) => {
                    tracing::error!("Invalid docs format on page {page}");
                    break;
                }
            };
            if first_total.is_none() {
                first_total = Some(documents_total(&result));
            }
            if page_items.is_empty() {
                break;
            }
            documents.extend_from_slice(page_items);
            if let Some(total) = &first_total {
                match number(total) {
                    // Unknown: the listing goes on to an empty page (criterion 3.10).
                    None if total.is_null() => {}
                    Some(count) if (documents.len() as f64) >= count => break,
                    Some(_) => {}
                    // v0.2.1 fails the listing for a `total` it cannot compare with a count.
                    None => {
                        return Err(ToolError::Api(
                            "Failed to list documents: total is not a number".to_owned(),
                        ));
                    }
                }
            }
            if page > LAST_DOCUMENT_PAGE {
                tracing::warn!(
                    "Reached maximum page limit ({LAST_DOCUMENT_PAGE}) for documents listing"
                );
                break;
            }
            page += 1;
        }

        tracing::info!(
            "Retrieved {} documents for dataset {}...",
            documents.len(),
            id_prefix(dataset_id)
        );
        let total = documents.len();
        Ok(serde_json::json!({ "code": 0, "data": { "docs": documents, "total": total } }))
    }

    /// Requests the chunks of a document and returns the answer as received, whatever its
    /// shape (criterion 3.13): the documented
    /// `{"code": 0, "data": {"chunks": [...], "doc": {...}, "total": n}}` as well as a body
    /// that is not an object. An answer whose `code` is other than 0 fails the call with
    /// the message of RAGFlow (criterion 6.9); v0.2.1 returned it as a result (criterion
    /// 8.10).
    ///
    /// The caller gives both IDs as validated text.
    ///
    /// # Errors
    ///
    /// - The errors of [`Self::request`].
    /// - [`ToolError::Api`] with `RAGFlow returned code {code}: {message}` for an answer
    ///   whose `code` is other than 0 (criterion 6.9).
    pub async fn get_document_chunks(
        &self,
        dataset_id: &str,
        document_id: &str,
    ) -> Result<Value, ToolError> {
        let endpoint = format!("/api/v1/datasets/{dataset_id}/documents/{document_id}/chunks");
        let result = self.request(Method::GET, &endpoint, None, &[]).await?;
        if let Some(detail) = reported_code(&result) {
            tracing::error!("Failed to get document chunks: {}", redact(&detail));
            return Err(ToolError::Api(detail));
        }
        Ok(result)
    }
}

/// The failure of an answer that carries a `code` other than 0, as the retrieval and the
/// chunks report it (criterion 6.9): `RAGFlow returned code {code}: {message}`, with the
/// code and the message as [`shown`] gives them, and without `: {message}` when the answer
/// holds no message. `None` for an answer without a `code` or with a `code` that is 0.
pub(super) fn reported_code(result: &Value) -> Option<String> {
    let code = result.get("code")?;
    if code_is_zero(Some(code)) {
        return None;
    }
    let mut detail = format!("RAGFlow returned code {}", shown(Some(code), ""));
    let message = shown(result.get("message"), "");
    if !message.is_empty() {
        detail.push_str(": ");
        detail.push_str(&message);
    }
    Some(detail)
}

/// Whether the `code` of a page is the 0 a listing goes on with: the number 0, also written
/// `0.0`, or `false`. v0.2.1 compares with `== 0`, which counts all three as 0.
pub(super) fn code_is_zero(code: Option<&Value>) -> bool {
    matches!(code, Some(Value::Bool(false))) || code.and_then(number) == Some(0.0)
}

/// The value as the number v0.2.1 compares a count with: a number as it is, `true` as 1 and
/// `false` as 0. `None` for anything else, which v0.2.1 cannot compare.
pub(super) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        _ => None,
    }
}

/// A value of a page as text for a log line: text as it is, anything else as JSON, and
/// `missing` when the page does not hold it.
pub(super) fn shown(value: Option<&Value>, missing: &str) -> String {
    match value {
        None => missing.to_owned(),
        Some(value) => value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned),
    }
}

/// The `total` a document listing compares its count with, read from a page as v0.2.1
/// reads it from the first one: `data.total`, or else the `total` of the top level when
/// `data.total` is missing or counts as false, which 0 does. Missing on both levels is
/// unknown.
fn documents_total(result: &Value) -> Value {
    result
        .get("data")
        .and_then(|data| data.get("total"))
        .filter(|total| truthy(total))
        .or_else(|| result.get("total"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Whether v0.2.1 reads the value as true in `a or b`: anything but `null`, `false`, 0, an
/// empty text, an empty array and an empty object.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(entries) => !entries.is_empty(),
    }
}

/// The first ten characters of an ID, as v0.2.1 writes them into a log line.
pub(super) fn id_prefix(id: &str) -> &str {
    let end = id
        .char_indices()
        .nth(10)
        .map_or(id.len(), |(index, _)| index);
    &id[..end]
}

/// The names and IDs a listing puts into the cache: those of every dataset that holds both
/// as text. A dataset without them stays in the listing and out of the cache.
fn cached_entries(datasets: &[Value]) -> Vec<(String, String)> {
    datasets
        .iter()
        .filter_map(|dataset| {
            let name = dataset.get("name")?.as_str()?.to_owned();
            let id = dataset.get("id")?.as_str()?.to_owned();
            Some((name, id))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{cached_entries, code_is_zero, documents_total, number, reported_code};

    #[test]
    fn reports_an_answer_whose_code_is_not_zero_with_its_code_and_message() {
        // Text comes as it is, and anything else as JSON.
        assert_eq!(
            reported_code(&json!({"code": 102, "message": "`dataset_ids` is required."}))
                .as_deref(),
            Some("RAGFlow returned code 102: `dataset_ids` is required.")
        );
        assert_eq!(
            reported_code(&json!({"code": 100, "message": "UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")"}))
                .as_deref(),
            Some("RAGFlow returned code 100: UnsupportedProtocol(\"Request URL is missing an 'http://' or 'https://' protocol.\")")
        );
        assert_eq!(
            reported_code(&json!({"code": "102", "message": {"detail": "none"}})).as_deref(),
            Some(r#"RAGFlow returned code 102: {"detail":"none"}"#)
        );
        // Without a message, the text stops at the code.
        for answer in [json!({"code": 102}), json!({"code": 102, "message": ""})] {
            assert_eq!(
                reported_code(&answer).as_deref(),
                Some("RAGFlow returned code 102"),
                "{answer}"
            );
        }
        // A code of 0, in either writing, and an answer without a code are no failure.
        for answer in [
            json!({"code": 0, "message": "nothing"}),
            json!({"code": 0.0}),
            json!({"data": {"chunks": []}}),
            json!([]),
        ] {
            assert_eq!(reported_code(&answer), None, "{answer}");
        }
    }

    #[test]
    fn counts_the_number_zero_and_false_as_the_code_of_a_good_page() {
        for code in [json!(0), json!(0.0), json!(-0.0), json!(false)] {
            assert!(code_is_zero(Some(&code)), "{code} is 0 for v0.2.1");
        }
        for code in [
            json!(null),
            json!(1),
            json!(-1),
            json!("0"),
            json!(true),
            json!([]),
            json!({}),
        ] {
            assert!(!code_is_zero(Some(&code)), "{code} is not 0");
        }
        assert!(!code_is_zero(None), "a page without `code`");
    }

    #[test]
    fn reads_a_total_as_the_number_v0_2_1_compares_with() {
        assert_eq!(number(&json!(60)), Some(60.0));
        assert_eq!(number(&json!(60.5)), Some(60.5));
        assert_eq!(number(&json!(-5)), Some(-5.0));
        assert_eq!(number(&json!(true)), Some(1.0));
        assert_eq!(number(&json!(false)), Some(0.0));
        for total in [json!("60"), json!(null), json!([60]), json!({"count": 60})] {
            assert_eq!(number(&total), None, "{total} is not a number");
        }
    }

    #[test]
    fn caches_a_dataset_that_holds_its_name_and_id_as_text() {
        let datasets = [
            json!({"id": "ds1", "name": "Finance"}),
            json!({"id": "ds2"}),
            json!({"name": "Legal"}),
            json!({"id": 7, "name": "Numeric"}),
            json!({"id": "ds3", "name": null}),
            json!("a string in the list"),
            json!(null),
        ];

        assert_eq!(
            cached_entries(&datasets),
            vec![("Finance".to_owned(), "ds1".to_owned())]
        );
    }

    #[test]
    fn reads_the_total_of_a_document_page_as_v0_2_1_does() {
        // Inside `data`, and else at the top level.
        assert_eq!(documents_total(&json!({"data": {"total": 60}})), json!(60));
        assert_eq!(
            documents_total(&json!({"data": {"docs": []}, "total": 1})),
            json!(1)
        );
        // Inside `data` wins over the top level.
        assert_eq!(
            documents_total(&json!({"data": {"total": 2}, "total": 1})),
            json!(2)
        );
        // A value that counts as false inside `data` gives way to the top level; 0 does.
        for false_value in [
            json!(0),
            json!(0.0),
            json!(false),
            json!(""),
            json!(null),
            json!([]),
            json!({}),
        ] {
            let page = json!({"data": {"total": false_value}, "total": 5});
            assert_eq!(
                documents_total(&page),
                json!(5),
                "{false_value} inside `data`"
            );
        }
        // Missing on both levels is unknown, also behind a `total` of 0.
        for page in [
            json!({}),
            json!({"data": {}}),
            json!({"data": []}),
            json!({"data": {"total": 0}}),
            json!({"total": null}),
        ] {
            assert_eq!(documents_total(&page), json!(null), "{page}");
        }
    }
}
