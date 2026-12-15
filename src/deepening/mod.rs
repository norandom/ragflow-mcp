//! Query deepening: `retrieval_with_deepening` and its metadata.
//!
//! A provider answers the two questions of a pass. [`Prompt`] is one of these questions and
//! [`Provider`] is what answers it; [`llm`] is the provider the release talks to, configured
//! from the settings. The questions themselves come with [`prompts`], the loop that asks
//! them with task 3.3 and the combined result of level 3 with task 3.4.

pub mod llm;
pub mod prompts;

use std::fmt;
use std::future::Future;

use serde_json::Value;
use tokio::time::Instant;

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
