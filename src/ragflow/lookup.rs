//! Dataset and document name resolution.
//!
//! [`RagflowClient::find_dataset_by_name`] resolves one dataset name in the three steps of
//! criterion 5.1: the dataset cache, one dataset listing and the same lookup again, and a
//! fuzzy match. [`RagflowClient::find_datasets_by_names`] resolves several names in order
//! (criterion 5.4), and [`RagflowClient::resolve_dataset_name`] gives the by-name tools the
//! refresh and retry of criterion 5.5.

use crate::error::ToolError;
use crate::ragflow::RagflowClient;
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

    /// The ID of the dataset cached under `name`, when that ID is not empty: v0.2.1 treats
    /// an empty ID as a miss in the two lookups.
    fn cached_id(&self, name: &str) -> Option<String> {
        self.cache()
            .get_dataset_id(name)
            .filter(|dataset_id| !dataset_id.is_empty())
    }
}
