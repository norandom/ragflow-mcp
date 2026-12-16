//! The test of the model of query deepening (task 3.2): one small call to the model
//! the user entered, made through the provider of the server.
//!
//! Written for the spec `.kiro/specs/agent-setup`, criteria 2.7 and 10.2. Before its
//! review screen the installer asks the user for the model of query deepening and tests
//! it with one call shaped like a call of query deepening: a [`Prompt`] with a JSON
//! schema as the response format, answered within 30 seconds. The installer shows
//! `Model <name>: OK`, or a warning that names the reason; a model that does not answer
//! is a warning and does not stop the install (criterion 2.7).
//!
//! [`test_model`] builds the deepening settings of the entered values and the
//! [`LlmProvider`] of the server, and sends nothing by any other way: the call goes as a
//! call of query deepening goes (no proxy, the trust store of the operating system, the
//! repeat of a call that answers 429 or 5xx), so what passes here passes there.
//!
//! A reason is the text of the provider's error or of the configuration error, short and
//! on one line, and it never names a key (criterion 10.2). Every text goes through
//! `redact`; before that, the key that was entered is taken out of it, because `redact`
//! replaces a text only when it has `bearer `, `token ` or `key=` in it, and the body of
//! an error can name a key without them.

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::config::{ProviderConfig, SecretString};
use crate::deepening::llm::LlmProvider;
use crate::deepening::{Prompt, Provider, ProviderError};
use crate::validation::redact;

/// How long the model has to answer (criterion 2.7). The menu can name it while the
/// user waits.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);

/// The name of OpenAI in the settings (Table 7 of the requirements).
const OPENAI: &str = "openai";

/// The name of OpenRouter in the settings (Table 7 of the requirements).
const OPENROUTER: &str = "openrouter";

/// The one field the schema of the test asks for.
const FIELD: &str = "ok";

/// What the field of the answer says.
const FIELD_DESCRIPTION: &str = "Whether the model can answer a question";

/// The name of the schema, which the request carries with it.
const SCHEMA_NAME: &str = "model_check";

/// The most characters a reason has: the body of an error can be a whole page.
const REASON_CHARACTERS: usize = 200;

/// What replaces the key that was entered in the text of a failure.
const REDACTED: &str = "[REDACTED]";

/// A key with fewer characters than this is not taken out of a text: it is too short to
/// be a secret, and taking it out would cut up the words that have its letters.
const SHORTEST_HIDDEN_KEY: usize = 8;

/// The values the user entered for the model of query deepening, as the settings file
/// will hold them.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelInput {
    /// `PROVIDER`: `openai`, `openrouter`, or any other name while `api_base` is set.
    pub provider: String,
    /// `DSPY_MODEL`, the name as the provider knows it.
    pub model: String,
    /// `LLM_BASE_URL`: the API base of an endpoint of the user's own. `None` uses the
    /// base of the provider.
    pub api_base: Option<String>,
    /// The key of the provider: `OPENAI_API_KEY` for `openai`, `OPENROUTER_API_KEY` for
    /// `openrouter`, and no setting for another name, as the server sends it. `None`, or
    /// an empty text, when there is none.
    pub key: Option<String>,
}

/// The input without its key: the key appears as `set` or `not set` (criterion 10.2).
impl fmt::Debug for ModelInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = if self.key.as_deref().is_some_and(|key| !key.is_empty()) {
            "set"
        } else {
            "not set"
        };
        formatter
            .debug_struct("ModelInput")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_base", &self.api_base)
            .field("key", &format_args!("{key}"))
            .finish()
    }
}

/// What [`test_model`] found. The installer shows `Model <name>: OK` for
/// [`ModelOutcome::Ok`] and a warning with the text of [`ModelOutcome::Failed`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ModelOutcome {
    /// The model answered with the one object the schema asked for.
    Ok,
    /// The model did not answer in time or answered something else, or the entered values
    /// cannot be used. The text names the reason for the user and holds no key.
    Failed(String),
}

/// Tests the model of `input` with one small call, which has `TIMEOUT` to be answered.
///
/// The call is the one the menu runs before its review screen (criterion 2.7). It does
/// not stop on any failure: the outcome says what happened.
pub async fn test_model(input: &ModelInput) -> ModelOutcome {
    test_model_within(input, TIMEOUT).await
}

/// [`test_model`] with a deadline of `timeout` from now: for the tests, which cannot
/// wait 30 seconds.
pub(crate) async fn test_model_within(input: &ModelInput, timeout: Duration) -> ModelOutcome {
    let key = input.key.as_deref();
    let config = match provider_config(input) {
        Ok(config) => config,
        Err(text) => return ModelOutcome::Failed(reason(&text, key)),
    };
    let provider = match LlmProvider::new(&config) {
        Ok(provider) => provider,
        Err(error) => return ModelOutcome::Failed(reason(&error.0, key)),
    };
    let deadline = Instant::now() + timeout;
    match provider.complete_json(&prompt(), deadline).await {
        Ok(answer) if answer.get(FIELD).is_some_and(Value::is_boolean) => ModelOutcome::Ok,
        Ok(_) => ModelOutcome::Failed(format!("the answer has no boolean field '{FIELD}'")),
        Err(ProviderError::Deadline) => ModelOutcome::Failed(deadline_text(timeout)),
        Err(ProviderError::Call(text)) | Err(ProviderError::Answer(text)) => {
            ModelOutcome::Failed(reason(&text, key))
        }
    }
}

/// The deepening settings of the entered values, as the settings reader builds them from
/// the settings file: the provider in lower case, the API base without its trailing `/`,
/// and the key in the setting of the provider, which is the only one the server sends.
///
/// # Errors
///
/// The text the server gives for a `LLM_BASE_URL` that does not name an HTTP endpoint.
/// The rule is the one of the settings reader (`config::api_base_of`), so the text is the
/// same here and in a call of the server.
fn provider_config(input: &ModelInput) -> Result<ProviderConfig, String> {
    let api_base =
        crate::config::api_base_of(input.api_base.clone()).map_err(|error| error.tool_text())?;
    let provider = input.provider.to_lowercase();
    let key = input
        .key
        .clone()
        .filter(|key| !key.is_empty())
        .map(SecretString::new);
    let (openai_api_key, openrouter_api_key) = if provider == OPENAI {
        (key, None)
    } else if provider == OPENROUTER {
        (None, key)
    } else {
        (None, None)
    };
    Ok(ProviderConfig {
        provider,
        model: input.model.clone(),
        openai_api_key,
        openrouter_api_key,
        site_url: None,
        site_name: None,
        api_base,
    })
}

/// The one question of the test: small, and shaped like a question of query deepening,
/// whose system message lists the fields of the answer and whose JSON schema goes with
/// the request as the response format.
fn prompt() -> Prompt {
    Prompt {
        system: format!(
            "Say whether you can answer a question.\n\nAnswer with one JSON object with these fields:\n- `{FIELD}` (boolean): {FIELD_DESCRIPTION}"
        ),
        user: format!("This is a test of the model. Set `{FIELD}` to true."),
        schema_name: SCHEMA_NAME.to_owned(),
        schema: json!({
            "type": "object",
            "properties": { FIELD: { "type": "boolean", "description": FIELD_DESCRIPTION } },
            "required": [FIELD],
            "additionalProperties": false,
        }),
    }
}

/// The text of a failure as the user reads it (criterion 10.2): `key` is taken out of
/// `text` when it is long enough to be worth hiding, the rest goes through `redact`, and
/// what remains is on one line and has at most `REASON_CHARACTERS` characters.
fn reason(text: &str, key: Option<&str>) -> String {
    let key = key.filter(|key| key.chars().count() >= SHORTEST_HIDDEN_KEY);
    let text = match key {
        Some(key) => text.replace(key, REDACTED),
        None => text.to_owned(),
    };
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&redact(&one_line), REASON_CHARACTERS)
}

/// The first `count` characters of `text`, followed by `...` when something was cut.
fn cut(text: &str, count: usize) -> String {
    let mut shown: String = text.chars().take(count).collect();
    if text.chars().nth(count).is_some() {
        shown.push_str("...");
    }
    shown
}

/// Why the test ended at its deadline, for the user: `the model did not answer in 30
/// seconds`, with the time rounded down to whole seconds and never less than one.
fn deadline_text(timeout: Duration) -> String {
    let seconds = timeout.as_secs().max(1);
    if seconds == 1 {
        "the model did not answer in 1 second".to_owned()
    } else {
        format!("the model did not answer in {seconds} seconds")
    }
}

/// The fake of the integration tests. The test binaries of the integration tests include
/// the same files under the same module names.
///
/// It is declared here and not inside `mod tests`: a path inside an inline module is read
/// from a folder (`src/setup/model_check/tests/`) that does not exist on disk, and Linux
/// and macOS resolve every part of a path, so a `..` through that folder fails there
/// (Windows normalizes the path first).
#[cfg(test)]
#[allow(clippy::duplicate_mod)]
#[path = "../../tests/fake_provider.rs"]
mod fake_provider;

#[cfg(test)]
mod tests {
    use super::fake_provider;
    use super::*;
    use fake_provider::common::Reply;
    use fake_provider::{FakeProvider, Step};

    /// The key of the provider in the tests.
    const KEY: &str = "sk-test-0123456789";

    /// The body of a 401 in the shape of the OpenAI API.
    const UNAUTHORIZED: &str =
        r#"{"error": {"message": "Invalid key", "type": "invalid_request_error"}}"#;

    /// A deadline that a call to the fake keeps easily.
    const LATER: Duration = Duration::from_secs(30);

    /// The entered values of an endpoint of the user's own at `base_url`, with a key.
    fn entered(base_url: &str) -> ModelInput {
        ModelInput {
            provider: "openai".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            api_base: Some(base_url.to_owned()),
            key: Some(KEY.to_owned()),
        }
    }

    /// The text of a failure; anything else is a mistake of the test.
    fn failed(outcome: ModelOutcome) -> String {
        let ModelOutcome::Failed(text) = outcome else {
            panic!("a failure, not {outcome:?}")
        };
        text
    }

    #[tokio::test]
    async fn an_answer_gives_ok() {
        let fake = FakeProvider::start();
        fake.set_answer(r#"{"ok": true}"#);

        let outcome = test_model(&entered(&fake.base_url())).await;

        assert_eq!(outcome, ModelOutcome::Ok);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1, "one chat-completion request");
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/chat/completions");
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {KEY}").as_str()),
            "the key of the provider goes to the API base"
        );
        let body = request.body_json().expect("a JSON body");
        assert_eq!(body["model"], "gpt-4o-mini");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], prompt().system);
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], prompt().user);
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(
            body["response_format"]["json_schema"]["name"],
            "model_check"
        );
        assert_eq!(
            body["response_format"]["json_schema"]["schema"],
            prompt().schema,
            "the JSON schema is the response format"
        );
    }

    #[tokio::test]
    async fn the_call_is_repeated_like_a_call_of_the_server() {
        let fake = FakeProvider::start();
        fake.script(vec![
            Step::Failure(Reply::text(500, "upstream is down")),
            Step::Content(r#"{"ok": true}"#.to_owned()),
        ]);

        let outcome = test_model(&entered(&fake.base_url())).await;

        assert_eq!(outcome, ModelOutcome::Ok, "the answer of the repeat counts");
        assert_eq!(
            fake.requests().len(),
            2,
            "one request that failed, and its repeat"
        );
    }

    #[tokio::test]
    async fn sends_the_key_of_openrouter_to_an_endpoint_of_the_user() {
        let fake = FakeProvider::start();
        fake.set_answer(r#"{"ok": false}"#);
        let mut input = entered(&fake.base_url());
        input.provider = "OpenRouter".to_owned();

        let outcome = test_model(&input).await;

        assert_eq!(outcome, ModelOutcome::Ok);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {KEY}").as_str()),
            "the key goes to the setting of the provider, compared ignoring case"
        );
    }

    #[tokio::test]
    async fn a_401_gives_the_status_and_no_key() {
        let fake = FakeProvider::start();
        fake.fail_with(401, UNAUTHORIZED);

        let reason = failed(test_model(&entered(&fake.base_url())).await);

        assert_eq!(
            reason, "401 Unauthorized invalid_request_error: Invalid key",
            "the status and the message of the body"
        );
        assert!(!reason.contains(KEY), "the key is not in the reason");
        assert_eq!(fake.requests().len(), 1, "a 401 is not repeated");
    }

    #[tokio::test]
    async fn a_malformed_answer_gives_the_failure() {
        let fake = FakeProvider::start();
        for (content, expected) in [
            ("not json", "the content is not JSON"),
            ("[1, 2]", "the content is an array, not an object"),
            ("{}", "the answer has no boolean field 'ok'"),
            (r#"{"ok": "true"}"#, "the answer has no boolean field 'ok'"),
        ] {
            fake.clear_requests();
            fake.set_answer(content);

            let reason = failed(test_model_within(&entered(&fake.base_url()), LATER).await);

            assert!(
                reason.contains(expected),
                "{reason:?} does not say {expected:?}"
            );
            assert_eq!(
                fake.requests().len(),
                1,
                "one request, whatever the answer was"
            );
        }
    }

    #[tokio::test]
    async fn a_hang_ends_at_the_deadline() {
        let fake = FakeProvider::start();
        fake.hang();
        let started = Instant::now();

        let outcome =
            test_model_within(&entered(&fake.base_url()), Duration::from_millis(300)).await;

        assert_eq!(
            outcome,
            ModelOutcome::Failed("the model did not answer in 1 second".to_owned())
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the test ends with its deadline"
        );
        assert_eq!(
            fake.requests().len(),
            1,
            "the call was sent before the deadline"
        );
        // The fake hangs until it is dropped: no second request goes to it.

        let fake = FakeProvider::start();
        let outcome = test_model_within(&entered(&fake.base_url()), Duration::ZERO).await;

        assert_eq!(
            outcome,
            ModelOutcome::Failed("the model did not answer in 1 second".to_owned())
        );
        assert!(
            fake.requests().is_empty(),
            "nothing is sent once the deadline has passed"
        );
    }

    #[tokio::test]
    async fn a_key_in_the_body_of_an_error_is_redacted() {
        let fake = FakeProvider::start();
        fake.fail_with(
            401,
            &format!(
                r#"{{"error": {{"message": "Incorrect API key provided: {KEY}", "type": "invalid_request_error"}}}}"#
            ),
        );

        let reason = failed(test_model(&entered(&fake.base_url())).await);

        assert_eq!(
            reason,
            "401 Unauthorized invalid_request_error: Incorrect API key provided: [REDACTED]"
        );
        assert!(!reason.contains(KEY), "the key is not in the reason");
    }

    #[tokio::test]
    async fn an_api_base_without_http_gives_the_text_of_the_configuration_error() {
        for api_base in ["localhost:11434/v1", "ftp://llm.internal/v1"] {
            let input = ModelInput {
                api_base: Some(api_base.to_owned()),
                ..entered("http://127.0.0.1:1/v1")
            };

            let outcome = test_model(&input).await;

            assert_eq!(
                outcome,
                ModelOutcome::Failed(
                    "Configuration Error: LLM_BASE_URL must start with http:// or https://"
                        .to_owned(),
                ),
                "{api_base}"
            );
        }
    }

    #[tokio::test]
    async fn a_provider_that_cannot_be_configured_gives_its_text() {
        for (provider, expected) in [
            (
                "Acme",
                "Unknown provider 'acme'. Supported providers: 'openai', 'openrouter'",
            ),
            (
                "openai",
                "OPENAI_API_KEY must be set when PROVIDER is 'openai'",
            ),
            (
                "OpenRouter",
                "OPENROUTER_API_KEY must be set when PROVIDER is 'openrouter'",
            ),
        ] {
            let input = ModelInput {
                provider: provider.to_owned(),
                model: "gpt-4o-mini".to_owned(),
                api_base: None,
                key: None,
            };

            let outcome = test_model(&input).await;

            assert_eq!(
                outcome,
                ModelOutcome::Failed(expected.to_owned()),
                "{provider}"
            );
        }

        // An empty key counts as no key.
        let empty = ModelInput {
            provider: "openai".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            api_base: None,
            key: Some(String::new()),
        };
        assert_eq!(
            test_model(&empty).await,
            ModelOutcome::Failed("OPENAI_API_KEY must be set when PROVIDER is 'openai'".to_owned())
        );
    }

    #[tokio::test]
    async fn an_endpoint_of_the_user_is_called_without_a_key() {
        let fake = FakeProvider::start();
        fake.set_answer(r#"{"ok": true}"#);
        let mut input = entered(&fake.base_url());
        input.key = None;

        let outcome = test_model(&input).await;

        assert_eq!(outcome, ModelOutcome::Ok);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer"),
            "the key is optional with an API base of the user's own"
        );
        assert_eq!(requests[0].path, "/v1/chat/completions");
    }

    #[test]
    fn the_trailing_slash_of_the_api_base_comes_off() {
        let input = entered("http://127.0.0.1:1/v1/");
        let config = provider_config(&input).expect("a valid configuration");

        assert_eq!(config.api_base.as_deref(), Some("http://127.0.0.1:1/v1"));
        assert_eq!(config.provider, "openai");
        let empty = ModelInput {
            api_base: Some(String::new()),
            ..input
        };
        assert_eq!(
            provider_config(&empty).expect("no API base").api_base,
            None,
            "an empty setting is no setting"
        );
    }

    #[test]
    fn debug_of_the_input_shows_the_key_as_set_or_not_set() {
        let input = entered("http://127.0.0.1:1/v1");

        let shown = format!("{input:?}");

        assert!(shown.contains("key: set"), "{shown}");
        assert!(shown.contains("gpt-4o-mini"), "{shown}");
        assert!(
            !shown.contains(KEY),
            "the key is in the debug output: {shown}"
        );

        let without = ModelInput { key: None, ..input };
        let shown = format!("{without:?}");
        assert!(shown.contains("key: not set"), "{shown}");
        let empty = ModelInput {
            key: Some(String::new()),
            ..without
        };
        assert!(
            format!("{empty:?}").contains("key: not set"),
            "an empty key is not set"
        );
    }

    #[test]
    fn the_deadline_text_names_the_seconds() {
        for (timeout, expected) in [
            (TIMEOUT, "the model did not answer in 30 seconds"),
            (
                Duration::from_secs(1),
                "the model did not answer in 1 second",
            ),
            (
                Duration::from_secs(2),
                "the model did not answer in 2 seconds",
            ),
            (
                Duration::from_millis(300),
                "the model did not answer in 1 second",
            ),
            (Duration::ZERO, "the model did not answer in 1 second"),
        ] {
            assert_eq!(deadline_text(timeout), expected);
        }
        assert_eq!(TIMEOUT, Duration::from_secs(30), "criterion 2.7");
    }

    #[test]
    fn a_reason_is_short_on_one_line_and_without_the_key() {
        let page = format!(
            "500 Internal Server Error\n<html>\n  <body>{}</body>\n</html>",
            "x".repeat(1_000)
        );

        let shown = reason(&page, None);

        assert!(!shown.contains(['\n', '\r']), "{shown:?} is on one line");
        assert_eq!(
            shown.chars().count(),
            REASON_CHARACTERS + 3,
            "the first characters of the text and the mark of a cut"
        );
        assert!(shown.starts_with("500 Internal Server Error <html> <body>xxx"));
        assert!(shown.ends_with("..."));

        assert_eq!(
            reason(
                "Incorrect API key provided: sk-test-0123456789. You can find it at /account.",
                Some(KEY)
            ),
            "Incorrect API key provided: [REDACTED]. You can find it at /account."
        );
        assert_eq!(
            reason("Invalid token sk-test-0123456789", Some(KEY)),
            "[REDACTED]",
            "a text with `token ` is replaced as a whole"
        );
        assert_eq!(reason("Authorization: Bearer abc", None), "[REDACTED]");
        assert_eq!(
            reason("401 Unauthorized", Some("a")),
            "401 Unauthorized",
            "a key too short to be a secret is left in a text"
        );
        assert_eq!(reason("", None), "");
        let short = "400 Bad Request".to_owned();
        assert_eq!(
            reason(&short, Some(KEY)),
            short,
            "a short text stays as it is"
        );
    }

    #[test]
    fn the_prompt_asks_for_one_object_with_one_boolean_field() {
        let prompt = prompt();

        assert_eq!(prompt.schema_name, "model_check");
        assert_eq!(
            prompt.schema,
            json!({
                "type": "object",
                "properties": {
                    "ok": { "type": "boolean", "description": FIELD_DESCRIPTION }
                },
                "required": ["ok"],
                "additionalProperties": false,
            })
        );
        assert!(
            prompt
                .system
                .contains("Answer with one JSON object with these fields")
        );
        assert!(prompt.system.contains("- `ok` (boolean)"));
        assert!(prompt.user.contains("ok"));
    }
}
