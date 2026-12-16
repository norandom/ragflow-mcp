//! The provider of query deepening: its configuration and its chat-completion client.
//!
//! [`LlmProvider`] sends one chat-completion request per call through `async-openai` (design
//! decision 11), with the JSON schema of the question as the response format, and returns the
//! answer as a JSON object. The client of the library repeats a call that answers 429 or 5xx,
//! or whose connection cannot be made, up to three times (criterion 8.29); the deadline of
//! the call ends the repeats too. [`LlmProvider::new`] applies Table 7 of the requirements and the
//! model name rule of criterion 7.13. [`ProviderSlot`] reads the settings when a deepening
//! first needs the provider, keeps them after a valid configuration and reads them again
//! after an invalid one (criterion 7.18).
//!
//! The provider has an HTTP client of its own, without a header of RAGFlow: the RAGFlow key
//! and the provider keys go to different clients (criterion 7.16).

use std::fmt;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_openai::Client;
use async_openai::config::OpenAIConfig;
use async_openai::error::OpenAIError;
use async_openai::types::chat::{
    ChatCompletionRequestMessage, ChatCompletionRequestSystemMessage,
    ChatCompletionRequestSystemMessageContent, ChatCompletionRequestUserMessage,
    ChatCompletionRequestUserMessageContent, CreateChatCompletionRequest,
    CreateChatCompletionResponse, ResponseFormat, ResponseFormatJsonSchema,
};
use reqwest::header::HeaderValue;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use crate::config::{ProviderConfig, SettingsSource, load_settings};
use crate::deepening::{Prompt, Provider, ProviderError};
use crate::ragflow::error_detail;
use crate::validation::redact;

/// The provider name of OpenAI (Table 7 of the requirements).
const OPENAI: &str = "openai";
/// The provider name of OpenRouter (Table 7 of the requirements).
const OPENROUTER: &str = "openrouter";
/// The API base of each provider: its endpoint of Table 7 without `/chat/completions`.
const API_BASE_OF: [(&str, &str); 2] = [
    (OPENAI, "https://api.openai.com/v1"),
    (OPENROUTER, "https://openrouter.ai/api/v1"),
];
/// The setting that holds the key of each provider (Table 7).
const KEY_OF: [(&str, &str); 2] = [
    (OPENAI, "OPENAI_API_KEY"),
    (OPENROUTER, "OPENROUTER_API_KEY"),
];
/// What a model name may carry in front of it, which a request to OpenAI leaves out
/// (criterion 7.13).
const OPENAI_MODEL_PREFIX: &str = "openai/";
/// The header of OpenRouter that names the site, and the setting that fills it.
const SITE_TITLE_HEADER: &str = "X-Title";
/// The title sent to OpenRouter when `OPENROUTER_SITE_NAME` is not set (Table 7).
const DEFAULT_SITE_TITLE: &str = "RAGFlow MCP Server";
/// The header of OpenRouter that names the URL of the site, and the setting that fills it.
const SITE_URL_HEADER: &str = "HTTP-Referer";
/// Time the provider has to accept a connection; the deadline of the call limits the rest.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A provider configuration that cannot be used: the message is the one Table 7 of the
/// requirements gives for the provider and its key, or the reason a value cannot be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderConfigurationError(
    /// The message to log.
    pub String,
);

/// What a request to the provider goes out with.
#[derive(Debug, PartialEq, Eq)]
struct Endpoint {
    /// The API base of the provider.
    api_base: String,
    /// The key, as the setting holds it.
    key: String,
    /// The extra headers of the provider, in the order of Table 7.
    headers: Vec<(&'static str, String)>,
}
/// The provider of `config`: its API base, its key and its extra headers, as Table 7 of the
/// requirements gives them. `PROVIDER` is compared ignoring case, as criterion 7.13 says, and
/// an empty key counts as a missing one, as in v0.2.1.
///
/// While `LLM_BASE_URL` is set, every call goes to that API base, whichever provider
/// `PROVIDER` names, and the key of the provider is optional (criterion 2.3 of the spec
/// `agent-setup`): without a key the client is built with an empty one.
///
/// # Errors
///
/// - [`ProviderConfigurationError`] with the message of Table 7 for a missing key or, without
///   `LLM_BASE_URL`, for a provider that is neither `openai` nor `openrouter`.
/// - [`ProviderConfigurationError`] when the key or a header value has a character that
///   cannot go into a request header.
fn endpoint(config: Option<&ProviderConfig>) -> Result<Endpoint, ProviderConfigurationError> {
    let provider = config.map_or_else(
        || OPENAI.to_owned(),
        |config| config.provider.to_lowercase(),
    );
    let api_base_setting = config
        .and_then(|config| config.api_base.as_deref())
        .filter(|api_base| !api_base.is_empty());
    let api_base = match api_base_setting {
        Some(api_base) => api_base.to_owned(),
        None => api_base_of_provider(&provider)?,
    };
    let key_setting = KEY_OF
        .iter()
        .find(|(name, _)| *name == provider)
        .map_or("OPENAI_API_KEY", |(_, setting)| *setting);
    let key = match (provider.as_str(), config) {
        (OPENAI, Some(config)) => config.openai_api_key.as_ref().map(|key| key.expose()),
        (OPENROUTER, Some(config)) => config.openrouter_api_key.as_ref().map(|key| key.expose()),
        _ => None,
    }
    .filter(|key| !key.is_empty());
    let key = match (api_base_setting, key) {
        (_, Some(key)) => key.to_owned(),
        (Some(_), None) => String::new(),
        (None, None) => {
            return Err(ProviderConfigurationError(format!(
                "{key_setting} must be set when PROVIDER is '{provider}'"
            )));
        }
    };
    sendable(key_setting, &format!("Bearer {key}"))?;
    let mut headers = Vec::new();
    if provider == OPENROUTER
        && let Some(site_url) = config
            .and_then(|config| config.site_url.as_deref())
            .filter(|url| !url.is_empty())
    {
        let site_title = config
            .and_then(|config| config.site_name.clone())
            .unwrap_or_else(|| DEFAULT_SITE_TITLE.to_owned());
        sendable("OPENROUTER_SITE_URL", site_url)?;
        sendable("OPENROUTER_SITE_NAME", &site_title)?;
        headers.push((SITE_URL_HEADER, site_url.to_owned()));
        headers.push((SITE_TITLE_HEADER, site_title));
    }
    Ok(Endpoint {
        api_base,
        key,
        headers,
    })
}

/// The API base of the provider of Table 7, or the message of the table for a provider it
/// does not know.
fn api_base_of_provider(provider: &str) -> Result<String, ProviderConfigurationError> {
    API_BASE_OF
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, api_base)| (*api_base).to_owned())
        .ok_or_else(|| {
            ProviderConfigurationError(format!(
                "Unknown provider '{provider}'. Supported providers: 'openai', 'openrouter'"
            ))
        })
}

/// The model name as the provider gets it (criterion 7.13): OpenRouter as written, OpenAI
/// without a leading `openai/`.
fn model_name(config: &ProviderConfig) -> String {
    if config.provider.eq_ignore_ascii_case(OPENAI) {
        config
            .model
            .strip_prefix(OPENAI_MODEL_PREFIX)
            .unwrap_or(&config.model)
            .to_owned()
    } else {
        config.model.clone()
    }
}

/// Checks that `value` can go into a request header as `async-openai` builds it.
fn sendable(setting: &str, value: &str) -> Result<(), ProviderConfigurationError> {
    HeaderValue::from_str(value).map(|_| ()).map_err(|_| {
        ProviderConfigurationError(format!(
            "{setting} has a character that cannot be sent in a request header"
        ))
    })
}
/// The chat-completion provider of query deepening, as Table 7 of the requirements
/// configures it.
///
/// The provider holds one HTTP client, so that every call goes out the same way. It carries
/// no header of RAGFlow (criterion 7.16).
pub struct LlmProvider {
    http: Client<OpenAIConfig>,
    /// The model name as the provider gets it (criterion 7.13).
    model: String,
}

/// The provider without its key: the debug output names the model only.
impl fmt::Debug for LlmProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlmProvider")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl LlmProvider {
    /// The provider of the deepening settings, at the endpoint of Table 7.
    ///
    /// # Errors
    ///
    /// [`ProviderConfigurationError`] when the configuration is invalid, as [`endpoint`]
    /// says, or when the HTTP client cannot be built.
    pub fn new(config: &ProviderConfig) -> Result<Self, ProviderConfigurationError> {
        Self::from_endpoint(endpoint(Some(config))?, model_name(config))
    }

    /// [`Self::new`] with the API at `api_base`: for a provider on localhost.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn with_endpoint(
        config: &ProviderConfig,
        api_base: &str,
    ) -> Result<Self, ProviderConfigurationError> {
        let mut endpoint = endpoint(Some(config))?;
        endpoint.api_base = api_base.to_owned();
        Self::from_endpoint(endpoint, model_name(config))
    }

    /// The provider at `endpoint`, called with `model`.
    fn from_endpoint(
        endpoint: Endpoint,
        model: String,
    ) -> Result<Self, ProviderConfigurationError> {
        // The organization and the project stay empty: a request carries what the settings
        // say, not what the environment of the process happens to hold.
        let mut openai = OpenAIConfig::new()
            .with_api_base(endpoint.api_base)
            .with_api_key(endpoint.key)
            .with_org_id(String::new())
            .with_project_id(String::new());
        for (name, value) in &endpoint.headers {
            openai = openai.with_header(*name, value.as_str()).map_err(|error| {
                ProviderConfigurationError(format!(
                    "OPENROUTER_SITE_URL or OPENROUTER_SITE_NAME cannot be sent: {error}"
                ))
            })?;
        }
        let http = reqwest::Client::builder()
            // As the client of RAGFlow is built: without the proxy settings of the machine,
            // and with the trust store of the operating system.
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| {
                ProviderConfigurationError(format!(
                    "the HTTP client of the provider cannot be built: {}",
                    error_detail(&error)
                ))
            })?;
        Ok(Self {
            // The client the library builds repeats a call that answers 429 or 5xx, or whose
            // connection cannot be made, up to three times, with a wait before each repeat
            // that grows from 100 milliseconds or that `Retry-After` names (criterion 8.29).
            // The deadline of `complete_json` covers the repeats: one that waits or runs
            // when it passes is cancelled with the call.
            http: Client::build(http, openai),
            model,
        })
    }

    /// The model name as the provider gets it (criterion 7.13).
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }
}

impl Provider for LlmProvider {
    fn complete_json(
        &self,
        prompt: &Prompt,
        deadline: Instant,
    ) -> impl Future<Output = Result<Value, ProviderError>> + Send + '_ {
        // The request is built before the future, so that the future borrows the provider
        // only.
        let request = request(&self.model, prompt);
        async move {
            // A call whose deadline has passed sends nothing (criterion 7.15).
            if Instant::now() >= deadline {
                tracing::warn!("Deepening provider call not started: the budget has run out");
                return Err(ProviderError::Deadline);
            }
            match timeout_at(deadline, self.http.chat().create(request)).await {
                Err(_) => {
                    tracing::warn!("Deepening provider call cancelled at its deadline");
                    Err(ProviderError::Deadline)
                }
                Ok(Err(error)) => {
                    let text = call_detail(error);
                    tracing::error!("Deepening provider call failed: {}", redact(&text));
                    Err(ProviderError::Call(text))
                }
                Ok(Ok(response)) => answer(response),
            }
        }
    }
}

/// The one request of a call: the schema of the question as the response format, the system
/// message and the inputs as the user message.
fn request(model: &str, prompt: &Prompt) -> CreateChatCompletionRequest {
    CreateChatCompletionRequest {
        model: model.to_owned(),
        messages: vec![
            ChatCompletionRequestMessage::System(ChatCompletionRequestSystemMessage {
                content: ChatCompletionRequestSystemMessageContent::Text(prompt.system.clone()),
                name: None,
            }),
            ChatCompletionRequestMessage::User(ChatCompletionRequestUserMessage {
                content: ChatCompletionRequestUserMessageContent::Text(prompt.user.clone()),
                name: None,
            }),
        ],
        response_format: Some(ResponseFormat::JsonSchema {
            json_schema: ResponseFormatJsonSchema {
                name: prompt.schema_name.clone(),
                description: None,
                schema: prompt.schema.clone(),
                strict: None,
            },
        }),
        ..Default::default()
    }
}

/// What went wrong in a call, without the URL of the request.
fn call_detail(error: OpenAIError) -> String {
    match error {
        OpenAIError::Reqwest(error) => error_detail(&error.without_url()),
        OpenAIError::JSONDeserialize(error, _) => {
            format!("the answer is not a chat completion: {error}")
        }
        error => error.to_string(),
    }
}

/// The content of the first message of `response` as a JSON object (criterion 7.8).
fn answer(response: CreateChatCompletionResponse) -> Result<Value, ProviderError> {
    let Some(choice) = response.choices.into_iter().next() else {
        return Err(ProviderError::Answer(
            "no choice in the response".to_owned(),
        ));
    };
    let message = choice.message;
    if let Some(refusal) = message.refusal.filter(|refusal| !refusal.is_empty()) {
        return Err(ProviderError::Answer(format!(
            "the provider refused: {refusal}"
        )));
    }
    let Some(content) = message.content else {
        return Err(ProviderError::Answer(
            "the message has no content".to_owned(),
        ));
    };
    let value: Value = serde_json::from_str(&content)
        .map_err(|error| ProviderError::Answer(format!("the content is not JSON: {error}")))?;
    if !value.is_object() {
        return Err(ProviderError::Answer(format!(
            "the content is {}, not an object",
            kind(&value)
        )));
    }
    Ok(value)
}

/// The kind of a JSON value, for a message.
pub(super) fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}
/// The provider of the process, read from the settings when a deepening first needs it
/// (criterion 7.18).
///
/// After a valid configuration the provider stays for the rest of the process; after an
/// invalid one the settings are read again on the next call, as v0.2.1 does.
pub struct ProviderSlot {
    source: Arc<dyn SettingsSource + Send + Sync>,
    /// The API base of the provider in place of the endpoint of Table 7, when it has one.
    api_base: Option<String>,
    /// The provider of the first valid configuration.
    configured: OnceLock<Arc<LlmProvider>>,
}

impl ProviderSlot {
    /// A slot that reads the provider settings from `source`; its provider talks to the
    /// endpoint of Table 7.
    #[must_use]
    pub fn new(source: Arc<dyn SettingsSource + Send + Sync>) -> Self {
        Self {
            source,
            api_base: None,
            configured: OnceLock::new(),
        }
    }

    /// [`Self::new`] with every provider at the API `api_base`, in place of the endpoint of
    /// Table 7: for a provider on localhost, which is how the tests run.
    #[must_use]
    pub fn with_api_base(source: Arc<dyn SettingsSource + Send + Sync>, api_base: &str) -> Self {
        Self {
            source,
            api_base: Some(api_base.to_owned()),
            configured: OnceLock::new(),
        }
    }

    /// The provider, configured on the first call that needs it.
    ///
    /// # Errors
    ///
    /// - [`ProviderConfigurationError`] with the message of the configuration error when the
    ///   settings cannot be read.
    /// - [`ProviderConfigurationError`] with the message of Table 7 of the requirements when
    ///   the provider is not configured or its configuration is invalid (criterion 7.14);
    ///   the settings are read again on the next call.
    pub fn provider(&self) -> Result<Arc<LlmProvider>, ProviderConfigurationError> {
        if let Some(provider) = self.configured.get() {
            return Ok(Arc::clone(provider));
        }
        let settings = load_settings(self.source.as_ref())
            .map_err(|error| ProviderConfigurationError(error.tool_text()))?;
        let mut endpoint = endpoint(settings.deepening.as_ref())?;
        if let Some(api_base) = &self.api_base {
            endpoint.api_base = api_base.clone();
        }
        let model = settings
            .deepening
            .map_or_else(String::new, |config| model_name(&config));
        let provider = Arc::new(LlmProvider::from_endpoint(endpoint, model)?);
        // Two calls that read the settings at the same time build two providers of the same
        // configuration; the first one built is the one that stays.
        let _ = self.configured.set(Arc::clone(&provider));
        Ok(provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SecretString;

    /// The configuration of `provider` with both keys and a model, as the settings read them.
    fn configuration(provider: &str) -> ProviderConfig {
        ProviderConfig {
            provider: provider.to_owned(),
            model: "openai/gpt-4o-mini".to_owned(),
            openai_api_key: Some(SecretString::new("sk-openai-0123456789".to_owned())),
            openrouter_api_key: Some(SecretString::new("sk-or-v1-0123456789".to_owned())),
            site_url: None,
            site_name: None,
            api_base: None,
        }
    }

    #[test]
    fn the_api_base_of_the_setting_replaces_the_base_of_the_provider() {
        let mut own = configuration("openai");
        own.api_base = Some("http://127.0.0.1:11434/v1".to_owned());
        assert_eq!(
            endpoint(Some(&own)).expect("valid"),
            Endpoint {
                api_base: "http://127.0.0.1:11434/v1".to_owned(),
                key: "sk-openai-0123456789".to_owned(),
                headers: Vec::new(),
            }
        );
        own.openai_api_key = None;
        assert_eq!(
            endpoint(Some(&own)).expect("no key needed").key,
            "",
            "without a key the client is built with an empty one"
        );
        own.api_base = Some(String::new());
        assert_eq!(
            endpoint(Some(&own)),
            Err(ProviderConfigurationError(
                "OPENAI_API_KEY must be set when PROVIDER is 'openai'".to_owned()
            )),
            "an empty setting is no setting"
        );
    }

    #[test]
    fn with_the_api_base_of_the_setting_the_provider_may_be_any_name() {
        let mut own = configuration("Acme");
        own.api_base = Some("http://llm.internal/v1".to_owned());
        own.openai_api_key = None;
        own.openrouter_api_key = None;
        assert_eq!(
            endpoint(Some(&own)).expect("any provider name").api_base,
            "http://llm.internal/v1"
        );
        own.api_base = None;
        assert_eq!(
            endpoint(Some(&own)),
            Err(ProviderConfigurationError(
                "Unknown provider 'acme'. Supported providers: 'openai', 'openrouter'".to_owned()
            ))
        );
    }

    #[test]
    fn takes_the_endpoint_and_the_key_of_the_provider() {
        assert_eq!(
            endpoint(Some(&configuration("openai"))).expect("valid"),
            Endpoint {
                api_base: "https://api.openai.com/v1".to_owned(),
                key: "sk-openai-0123456789".to_owned(),
                headers: Vec::new(),
            }
        );
        assert_eq!(
            endpoint(Some(&configuration("OpenRouter"))).expect("valid"),
            Endpoint {
                api_base: "https://openrouter.ai/api/v1".to_owned(),
                key: "sk-or-v1-0123456789".to_owned(),
                headers: Vec::new(),
            }
        );
    }

    #[test]
    fn sends_the_site_headers_together_only_with_a_site_url() {
        let mut openrouter = configuration("openrouter");
        openrouter.site_url = Some("https://example.test".to_owned());
        let with_url = endpoint(Some(&openrouter)).expect("valid").headers;
        assert_eq!(
            with_url,
            vec![
                ("HTTP-Referer", "https://example.test".to_owned()),
                ("X-Title", "RAGFlow MCP Server".to_owned()),
            ]
        );
        openrouter.site_name = Some("My Site".to_owned());
        let named = endpoint(Some(&openrouter)).expect("valid").headers;
        assert_eq!(named[1], ("X-Title", "My Site".to_owned()));

        openrouter.site_url = Some(String::new());
        assert!(
            endpoint(Some(&openrouter))
                .expect("valid")
                .headers
                .is_empty()
        );
        openrouter.site_url = None;
        assert!(
            endpoint(Some(&openrouter))
                .expect("valid")
                .headers
                .is_empty()
        );

        let mut openai = configuration("openai");
        openai.site_url = Some("https://example.test".to_owned());
        assert!(endpoint(Some(&openai)).expect("valid").headers.is_empty());
    }

    #[test]
    fn names_the_missing_key_and_the_unknown_provider() {
        for (provider, message) in [
            (
                "openai",
                "OPENAI_API_KEY must be set when PROVIDER is 'openai'",
            ),
            (
                "openrouter",
                "OPENROUTER_API_KEY must be set when PROVIDER is 'openrouter'",
            ),
        ] {
            let mut without = configuration(provider);
            without.openai_api_key = None;
            without.openrouter_api_key = None;
            assert_eq!(
                endpoint(Some(&without)),
                Err(ProviderConfigurationError(message.to_owned()))
            );
            let mut empty = configuration(provider);
            let key = SecretString::new(String::new());
            empty.openai_api_key = Some(key.clone());
            empty.openrouter_api_key = Some(key);
            assert_eq!(
                endpoint(Some(&empty)),
                Err(ProviderConfigurationError(message.to_owned()))
            );
        }
        assert_eq!(
            endpoint(None),
            Err(ProviderConfigurationError(
                "OPENAI_API_KEY must be set when PROVIDER is 'openai'".to_owned()
            ))
        );
        assert_eq!(
            endpoint(Some(&configuration("Acme"))),
            Err(ProviderConfigurationError(
                "Unknown provider 'acme'. Supported providers: 'openai', 'openrouter'".to_owned()
            ))
        );
        // The key of one provider does not open the other.
        let mut other_key = configuration("openai");
        other_key.openai_api_key = None;
        assert_eq!(
            endpoint(Some(&other_key)),
            Err(ProviderConfigurationError(
                "OPENAI_API_KEY must be set when PROVIDER is 'openai'".to_owned()
            ))
        );
    }

    #[test]
    fn refuses_a_key_that_cannot_be_sent() {
        let mut config = configuration("openai");
        config.openai_api_key = Some(SecretString::new("sk-0123456789\n".to_owned()));
        assert_eq!(
            endpoint(Some(&config)),
            Err(ProviderConfigurationError(
                "OPENAI_API_KEY has a character that cannot be sent in a request header".to_owned()
            ))
        );
        let mut config = configuration("openrouter");
        config.site_url = Some("https://example.test".to_owned());
        config.site_name = Some("My\u{7f} Site".to_owned());
        assert_eq!(
            endpoint(Some(&config)),
            Err(ProviderConfigurationError(
                "OPENROUTER_SITE_NAME has a character that cannot be sent in a request header"
                    .to_owned()
            ))
        );
    }

    #[test]
    fn strips_the_openai_prefix_for_openai_only() {
        for model in ["openai/gpt-4o-mini", "gpt-4o-mini", "openrouter/llama-3"] {
            assert_eq!(
                model_name(&ProviderConfig {
                    model: model.to_owned(),
                    ..configuration("OPENAI")
                }),
                model.strip_prefix("openai/").unwrap_or(model)
            );
            assert_eq!(
                model_name(&ProviderConfig {
                    model: model.to_owned(),
                    ..configuration("openrouter")
                }),
                model
            );
        }
        assert_eq!(
            model_name(&ProviderConfig {
                model: "OpenAI/gpt-4o-mini".to_owned(),
                ..configuration("openai")
            }),
            "OpenAI/gpt-4o-mini"
        );
    }

    #[test]
    fn reads_the_answer_of_the_first_message_as_an_object() {
        let response = |content: Option<&str>| CreateChatCompletionResponse {
            id: "chatcmpl-1".to_owned(),
            created: 1,
            model: "m".to_owned(),
            choices: vec![async_openai::types::chat::ChatChoice {
                index: 0,
                message: async_openai::types::chat::ChatCompletionResponseMessage {
                    content: content.map(ToOwned::to_owned),
                    ..Default::default()
                },
                finish_reason: None,
                logprobs: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            answer(response(Some("  {\"a\": 1} "))).expect("an object"),
            serde_json::json!({"a": 1})
        );
        for (content, text) in [
            ("[1]", "the content is an array"),
            ("\"text\"", "the content is a string"),
            ("not json", "the content is not JSON"),
        ] {
            let error = answer(response(Some(content))).expect_err("not an object");
            assert!(
                error
                    .to_string()
                    .starts_with(&format!("the answer cannot be used: {text}")),
                "{error}"
            );
        }
        assert_eq!(
            answer(response(None)),
            Err(ProviderError::Answer(
                "the message has no content".to_owned()
            ))
        );
        let error = answer(response(Some(""))).expect_err("empty content");
        assert!(
            error
                .to_string()
                .starts_with("the answer cannot be used: the content is not JSON"),
            "{error}"
        );
        assert_eq!(
            answer(CreateChatCompletionResponse::default()),
            Err(ProviderError::Answer(
                "no choice in the response".to_owned()
            ))
        );
        let mut refused = response(None);
        refused.choices[0].message.refusal = Some("I cannot help with that".to_owned());
        assert_eq!(
            answer(refused),
            Err(ProviderError::Answer(
                "the provider refused: I cannot help with that".to_owned()
            ))
        );
    }
}
