//! The provider client of query deepening against the fake provider (task 3.1): the endpoint,
//! the headers and the model name of Table 7 and criterion 7.13, the messages of an invalid
//! configuration (criterion 7.14), the deadline (criterion 7.15), the keys that stay with
//! their own service (criterion 7.16) and the settings read on demand (criterion 7.18).

#[path = "fake_provider.rs"]
mod fake_provider;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fake_provider::common::Reply;
use fake_provider::{FakeProvider, Step};
use ragflow_claude_mcp::config::{ProviderConfig, SecretString, SettingsSource, load_settings};
use ragflow_claude_mcp::deepening::Prompt;
use ragflow_claude_mcp::deepening::llm::{LlmProvider, ProviderConfigurationError, ProviderSlot};
use ragflow_claude_mcp::deepening::{Provider, ProviderError};
use serde_json::{Value, json};
use tokio::time::Instant as Deadline;

const OPENAI_KEY: &str = "sk-test-0123456789";
const OPENROUTER_KEY: &str = "sk-or-v1-0123456789";
/// A key of RAGFlow, which must not reach the provider.
const RAGFLOW_KEY: &str = "ragflow-ragflow-ragflow";
/// A deadline that a call to the fake keeps easily.
const LATER: Duration = Duration::from_secs(30);
/// A path whose directory does not exist, so that no settings file is read.
const NO_FILE: &str = "tests/fixtures/no-such-directory/config.json";

/// Settings in memory, which a test can change between two calls.
struct MemorySource {
    variables: Mutex<Vec<(&'static str, &'static str)>>,
}

impl SettingsSource for MemorySource {
    fn env(&self, key: &str) -> Option<String> {
        self.variables
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| (*value).to_owned())
    }

    fn file_path(&self) -> PathBuf {
        PathBuf::from(NO_FILE)
    }
}

/// The settings of a running server with the given deepening settings on top.
fn source(variables: &[(&'static str, &'static str)]) -> Arc<MemorySource> {
    let mut all = vec![
        ("RAGFLOW_BASE_URL", "http://ragflow.internal:9380"),
        ("RAGFLOW_API_KEY", RAGFLOW_KEY),
    ];
    all.extend_from_slice(variables);
    Arc::new(MemorySource {
        variables: Mutex::new(all),
    })
}

/// The deepening settings as the settings reader hands them out.
fn settings(
    provider: &str,
    model: &str,
    site_url: Option<&str>,
    site_name: Option<&str>,
) -> ProviderConfig {
    ProviderConfig {
        provider: provider.to_ascii_lowercase(),
        model: model.to_owned(),
        openai_api_key: Some(SecretString::new(OPENAI_KEY.to_owned())),
        openrouter_api_key: Some(SecretString::new(OPENROUTER_KEY.to_owned())),
        site_url: site_url.map(ToOwned::to_owned),
        site_name: site_name.map(ToOwned::to_owned),
        api_base: None,
    }
}

/// One question, as the deepening loop hands it to the provider.
fn prompt() -> Prompt {
    Prompt {
        system: "Answer with the fields: refinement_needed (boolean)".to_owned(),
        user: "Original query: what is RAGFlow?\nResult count: 2\nSearch results:\nResult 1: a"
            .to_owned(),
        schema_name: "analysis".to_owned(),
        schema: json!({
            "type": "object",
            "properties": {"refinement_needed": {"type": "boolean"}},
            "required": ["refinement_needed"],
        }),
    }
}

/// The error of a provider that cannot be configured, as text.
fn text_of(error: ProviderConfigurationError) -> String {
    error.0
}
#[tokio::test]
async fn sends_one_request_to_the_endpoint_with_the_key_of_the_provider() {
    let fake = FakeProvider::start();
    fake.set_answer(r#"{"refinement_needed": false}"#);
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let answer = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    assert_eq!(answer, json!({"refinement_needed": false}));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1, "one chat-completion request per call");
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/chat/completions");
    assert_eq!(
        request.header("authorization"),
        Some(format!("Bearer {OPENAI_KEY}").as_str())
    );
    assert!(
        request
            .header("content-type")
            .is_some_and(|value| value.starts_with("application/json"))
    );
    assert!(request.query.is_none(), "the request has no query");
    assert!(!request.body.is_empty());
    let body = request.body_json().expect("a JSON body");
    assert_eq!(
        body["model"], "gpt-4o-mini",
        "OpenAI gets the name without openai/"
    );
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], prompt().system);
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], prompt().user);
    assert_eq!(body["messages"].as_array().expect("messages").len(), 2);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["name"], "analysis");
    assert_eq!(
        body["response_format"]["json_schema"]["schema"],
        prompt().schema
    );
    assert!(body.get("stream").is_none_or(Value::is_null), "no stream");
    for name in [
        "http-referer",
        "x-title",
        "openai-organization",
        "openai-project",
    ] {
        assert!(
            request.header(name).is_none(),
            "no {name} header for OpenAI"
        );
    }
    assert_eq!(provider.model(), "gpt-4o-mini");
}

#[tokio::test]
async fn sends_the_model_name_as_written_to_openrouter_with_its_headers() {
    let fake = FakeProvider::start();
    fake.set_answer("{}");
    let provider = LlmProvider::with_endpoint(
        &settings(
            "openrouter",
            "openai/gpt-4o-mini",
            Some("https://example.test"),
            None,
        ),
        &fake.base_url(),
    )
    .expect("configured");

    provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    let request = &fake.requests()[0];
    assert_eq!(
        request.header("authorization"),
        Some(format!("Bearer {OPENROUTER_KEY}").as_str())
    );
    assert_eq!(request.header("http-referer"), Some("https://example.test"));
    assert_eq!(request.header("x-title"), Some("RAGFlow MCP Server"));
    assert_eq!(
        request.body_json().expect("JSON")["model"],
        "openai/gpt-4o-mini",
        "OpenRouter gets the name as written"
    );
    assert_eq!(provider.model(), "openai/gpt-4o-mini");

    fake.clear_requests();
    fake.set_answer("{}");
    let named = LlmProvider::with_endpoint(
        &settings(
            "OpenRouter",
            "acme/llama-3",
            Some("https://example.test"),
            Some("My Site"),
        ),
        &fake.base_url(),
    )
    .expect("PROVIDER is compared ignoring case");

    named
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    let request = &fake.requests()[0];
    assert_eq!(
        request.header("x-title"),
        Some("My Site"),
        "OPENROUTER_SITE_NAME names the title"
    );
    assert_eq!(request.body_json().expect("JSON")["model"], "acme/llama-3");
}

#[tokio::test]
async fn sends_neither_site_header_without_a_site_url() {
    let fake = FakeProvider::start();
    for site_url in [None, Some("")] {
        fake.clear_requests();
        let provider = LlmProvider::with_endpoint(
            &settings(
                "openrouter",
                "openai/gpt-4o-mini",
                site_url,
                Some("My Site"),
            ),
            &fake.base_url(),
        )
        .expect("configured");
        provider
            .complete_json(&prompt(), Deadline::now() + LATER)
            .await
            .expect("an answer");
        let request = &fake.requests()[0];
        assert!(
            request.header("http-referer").is_none(),
            "no HTTP-Referer without OPENROUTER_SITE_URL"
        );
        assert!(
            request.header("x-title").is_none(),
            "no X-Title without OPENROUTER_SITE_URL"
        );
    }
    assert_eq!(
        fake.requests().len(),
        1,
        "clear_requests empties the record"
    );
}

#[tokio::test]
async fn keeps_the_key_of_ragflow_away_from_the_provider() {
    let fake = FakeProvider::start();
    fake.set_answer("{}");
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    let request = &fake.requests()[0];
    for (name, value) in &request.headers {
        assert!(
            !value.contains(RAGFLOW_KEY),
            "{name} carries the key of RAGFlow"
        );
        assert_ne!(name.to_ascii_lowercase(), "api-key");
    }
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
        let mut without = settings(provider, "openai/gpt-4o-mini", None, None);
        without.openai_api_key = None;
        without.openrouter_api_key = None;
        assert_eq!(
            text_of(LlmProvider::new(&without).expect_err("no key")),
            message
        );
        let mut empty = without.clone();
        empty.openai_api_key = Some(SecretString::new(String::new()));
        empty.openrouter_api_key = Some(SecretString::new(String::new()));
        assert_eq!(
            text_of(LlmProvider::new(&empty).expect_err("an empty key")),
            message
        );
    }
    let unknown = settings("Acme", "openai/gpt-4o-mini", None, None);
    assert_eq!(
        text_of(LlmProvider::new(&unknown).expect_err("unknown")),
        "Unknown provider 'acme'. Supported providers: 'openai', 'openrouter'"
    );
}

#[tokio::test]
async fn fails_the_call_when_the_provider_answers_with_an_error_or_closes() {
    let fake = FakeProvider::start();
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    fake.fail_with(
        401,
        r#"{"error": {"message": "Invalid key", "type": "invalid_request_error"}}"#,
    );
    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("an error status");
    let ProviderError::Call(text) = error else {
        panic!("a failed call, not {error:?}")
    };
    assert!(
        text.contains("401") && text.contains("Invalid key"),
        "{text}"
    );
    assert!(!text.contains(OPENAI_KEY), "the key is not in the message");
    assert_eq!(
        fake.requests().len(),
        1,
        "a call that answers 401 is not repeated (criterion 8.29)"
    );

    let fake = FakeProvider::start();
    fake.fail_with(500, "upstream is down");
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");
    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("an error status");
    let ProviderError::Call(text) = error else {
        panic!("a failed call, not {error:?}")
    };
    assert!(
        text.contains("500") && text.contains("upstream is down"),
        "{text}"
    );
    assert_eq!(
        fake.requests().len(),
        4,
        "a call that answers 5xx is sent once and repeated three times (criterion 8.29)"
    );

    let fake = FakeProvider::start();
    fake.close_connection();
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");
    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("a closed connection");
    let ProviderError::Call(text) = error else {
        panic!("a failed call, not {error:?}")
    };
    assert!(
        !text.is_empty() && !text.contains("127.0.0.1"),
        "the message has no URL: {text}"
    );
    assert_eq!(
        fake.requests().len(),
        1,
        "a call whose connection closes before the answer is not repeated (criterion 8.29)"
    );
}

#[tokio::test]
async fn repeats_a_call_that_answers_429_up_to_three_times() {
    let fake = FakeProvider::start();
    fake.fail_with(
        429,
        r#"{"error": {"message": "slow down", "type": "rate_limit_error"}}"#,
    );
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("429");

    let ProviderError::Call(text) = error else {
        panic!("a failed call, not {error:?}")
    };
    assert!(text.contains("429") && text.contains("slow down"), "{text}");
    let requests = fake.requests();
    assert_eq!(
        requests.len(),
        4,
        "a call that answers 429 is sent once and repeated three times (criterion 8.29)"
    );
    assert!(
        requests.iter().all(|request| *request == requests[0]),
        "every repeat is the request of the call, unchanged"
    );

    let fake = FakeProvider::start();
    fake.fail_with(
        429,
        r#"{"error": {"message": "Quota exceeded", "type": "insufficient_quota"}}"#,
    );
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");
    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("429");

    assert!(
        matches!(error, ProviderError::Call(_)),
        "a failed call, not {error:?}"
    );
    assert_eq!(
        fake.requests().len(),
        1,
        "a 429 that reports a used-up quota is not repeated (criterion 8.29)"
    );

    let fake = FakeProvider::start();
    fake.fail_with(429, "slow down");
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");
    let error = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect_err("429");

    assert!(
        matches!(error, ProviderError::Call(_)),
        "a failed call, not {error:?}"
    );
    assert_eq!(
        fake.requests().len(),
        1,
        "a 429 whose body is not an error object of the OpenAI API is not repeated"
    );
}

#[tokio::test]
async fn uses_the_answer_of_a_repeat() {
    let fake = FakeProvider::start();
    fake.script(vec![
        Step::Failure(Reply::text(500, "upstream is down")),
        Step::Failure(Reply::text(500, "upstream is down")),
        Step::Content(r#"{"refinement_needed": false}"#.to_owned()),
    ]);
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let answer = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("the answer of the third request");

    assert_eq!(answer, json!({"refinement_needed": false}));
    assert_eq!(
        fake.requests().len(),
        3,
        "two requests fail and the third is answered: nothing is sent after an answer"
    );
}

#[tokio::test]
async fn ends_the_repeats_at_the_deadline() {
    let fake = FakeProvider::start();
    fake.fail_with(500, "upstream is down");
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    // A repeat waits 100 milliseconds at least, so this deadline passes before the first.
    let error = provider
        .complete_json(&prompt(), Deadline::now() + Duration::from_millis(50))
        .await
        .expect_err("the deadline ends the call");

    assert_eq!(error, ProviderError::Deadline, "not a failed call");
    assert!(
        fake.requests().len() <= 1,
        "no repeat is sent once the deadline has passed: {} requests",
        fake.requests().len()
    );
}

#[tokio::test]
async fn rejects_an_answer_that_is_not_a_json_object() {
    let fake = FakeProvider::start();
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");
    for (content, expected) in [
        ("[1, 2]", "an array"),
        ("\"refine it\"", "a string"),
        ("not json", "not JSON"),
    ] {
        fake.clear_requests();
        fake.set_answer(content);
        let error = provider
            .complete_json(&prompt(), Deadline::now() + LATER)
            .await
            .expect_err("not an object");
        let ProviderError::Answer(text) = error else {
            panic!("an answer error, not {error:?}")
        };
        assert!(text.contains(expected), "{text} does not say {expected}");
        assert_eq!(
            fake.requests().len(),
            1,
            "one request, whatever the answer was"
        );
    }
}

#[tokio::test]
async fn parses_an_answer_with_surrounding_whitespace() {
    let fake = FakeProvider::start();
    fake.set_answer("  \n{\"refinement_needed\": false}\n ");
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let answer = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    assert_eq!(answer, json!({"refinement_needed": false}));
}

#[tokio::test]
async fn ends_a_call_that_hits_the_deadline() {
    let fake = FakeProvider::start();
    fake.hang();
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let started = Instant::now();
    let error = provider
        .complete_json(&prompt(), Deadline::now() + Duration::from_millis(300))
        .await
        .expect_err("no answer before the deadline");

    assert_eq!(error, ProviderError::Deadline);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the call ends with the deadline"
    );
    assert_eq!(
        fake.requests().len(),
        1,
        "the call was sent before the deadline"
    );
}

#[tokio::test]
async fn sends_nothing_once_the_deadline_has_passed() {
    let fake = FakeProvider::start();
    let provider = LlmProvider::with_endpoint(
        &settings("openai", "openai/gpt-4o-mini", None, None),
        &fake.base_url(),
    )
    .expect("configured");

    let error = provider
        .complete_json(&prompt(), Deadline::now())
        .await
        .expect_err("the deadline has passed");

    assert_eq!(error, ProviderError::Deadline);
    assert!(fake.requests().is_empty(), "no request after the deadline");
}

#[test]
fn reads_the_settings_again_after_an_invalid_configuration_and_keeps_them_after_a_valid_one() {
    let settings_source = source(&[("PROVIDER", "openai")]);
    let slot = ProviderSlot::new(settings_source.clone());
    assert_eq!(
        text_of(slot.provider().expect_err("no key")),
        "OPENAI_API_KEY must be set when PROVIDER is 'openai'"
    );

    settings_source
        .variables
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(("OPENAI_API_KEY", OPENAI_KEY));
    let provider = slot
        .provider()
        .expect("read again after the invalid configuration");
    assert_eq!(
        provider.model(),
        "gpt-4o-mini",
        "the default model, for OpenAI"
    );

    settings_source
        .variables
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(name, _)| *name != "OPENAI_API_KEY");
    let again = slot.provider().expect("kept after the valid configuration");
    assert!(Arc::ptr_eq(&provider, &again), "the same provider");
}

#[test]
fn reads_the_provider_from_the_settings() {
    let unconfigured = source(&[]);
    assert_eq!(
        text_of(
            ProviderSlot::new(unconfigured)
                .provider()
                .expect_err("not configured")
        ),
        "OPENAI_API_KEY must be set when PROVIDER is 'openai'"
    );

    let unknown = source(&[("PROVIDER", "Acme"), ("OPENAI_API_KEY", OPENAI_KEY)]);
    assert_eq!(
        text_of(ProviderSlot::new(unknown).provider().expect_err("unknown")),
        "Unknown provider 'acme'. Supported providers: 'openai', 'openrouter'"
    );

    let openrouter = source(&[
        ("PROVIDER", "OpenRouter"),
        ("DSPY_MODEL", "acme/llama-3"),
        ("OPENROUTER_API_KEY", OPENROUTER_KEY),
    ]);
    assert_eq!(
        ProviderSlot::new(openrouter)
            .provider()
            .expect("configured")
            .model(),
        "acme/llama-3",
        "the name as the setting holds it"
    );
}

#[tokio::test]
async fn sends_the_call_to_the_api_base_of_the_setting_without_a_key() {
    let fake = FakeProvider::start();
    fake.set_answer(r#"{"refinement_needed": false}"#);
    let mut own = settings("Acme", "mistral-small-2603", None, None);
    own.api_base = Some(fake.base_url());
    own.openai_api_key = None;
    own.openrouter_api_key = None;

    let provider = LlmProvider::new(&own).expect("configured");
    let answer = provider
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    assert_eq!(answer, json!({"refinement_needed": false}));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1, "one chat-completion request per call");
    assert_eq!(requests[0].path, "/v1/chat/completions");
    // Without a key the client is built with an empty one: the header carries the word only.
    assert_eq!(requests[0].header("authorization"), Some("Bearer"));
    assert_eq!(
        requests[0].body_json().expect("a JSON body")["model"],
        "mistral-small-2603",
        "the name as the setting holds it"
    );
}

#[tokio::test]
async fn sends_the_key_and_the_headers_of_the_provider_to_the_api_base_of_the_setting() {
    let fake = FakeProvider::start();
    fake.set_answer(r#"{"refinement_needed": true}"#);
    let mut own = settings(
        "openrouter",
        "mistral-small-2603",
        Some("https://site.example"),
        Some("Site"),
    );
    own.api_base = Some(fake.base_url());

    LlmProvider::new(&own)
        .expect("configured")
        .complete_json(&prompt(), Deadline::now() + LATER)
        .await
        .expect("an answer");

    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(
        requests[0].header("authorization"),
        Some(format!("Bearer {OPENROUTER_KEY}").as_str())
    );
    assert_eq!(
        requests[0].header("http-referer"),
        Some("https://site.example")
    );
    assert_eq!(requests[0].header("x-title"), Some("Site"));
}

#[test]
fn reads_the_api_base_from_the_settings_and_an_empty_value_as_unset() {
    let set = load_settings(&*source(&[("LLM_BASE_URL", "http://127.0.0.1:11434/v1/")]))
        .expect("valid settings");
    assert_eq!(
        set.deepening
            .as_ref()
            .and_then(|deepening| deepening.api_base.as_deref()),
        Some("http://127.0.0.1:11434/v1"),
        "the setting alone turns deepening on, without its trailing slash"
    );
    let empty = load_settings(&*source(&[("LLM_BASE_URL", "")])).expect("valid settings");
    assert!(
        empty.deepening.is_none(),
        "a variable that is set to empty is no deepening setting"
    );
    let refused = load_settings(&*source(&[("LLM_BASE_URL", "llm.internal:11434/v1")]))
        .expect_err("a base without http");
    assert_eq!(
        refused.tool_text(),
        "Configuration Error: LLM_BASE_URL must start with http:// or https://"
    );
}
