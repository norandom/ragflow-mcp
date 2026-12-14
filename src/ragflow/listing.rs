//! Dataset and document pagination.
//!
//! [`RagflowClient::list_datasets`] reads the pages of the dataset listing one after the
//! other, as v0.2.1 does, until one of the conditions of criterion 3.7 ends the listing, and
//! refreshes the dataset cache with what it collected (criterion 5.7).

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
const LAST_PAGE: u64 = 200;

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
            if page > LAST_PAGE {
                tracing::warn!("Reached maximum page limit ({LAST_PAGE}) for datasets listing");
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
}

/// Whether the `code` of a page is the 0 a listing goes on with: the number 0, also written
/// `0.0`, or `false`. v0.2.1 compares with `== 0`, which counts all three as 0.
fn code_is_zero(code: Option<&Value>) -> bool {
    matches!(code, Some(Value::Bool(false))) || code.and_then(number) == Some(0.0)
}

/// The value as the number v0.2.1 compares a count with: a number as it is, `true` as 1 and
/// `false` as 0. `None` for anything else, which v0.2.1 cannot compare.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        _ => None,
    }
}

/// A value of a page as text for a log line: text as it is, anything else as JSON, and
/// `missing` when the page does not hold it.
fn shown(value: Option<&Value>, missing: &str) -> String {
    match value {
        None => missing.to_owned(),
        Some(value) => value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned),
    }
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

    use super::{cached_entries, code_is_zero, number};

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
}
