//! Validation of the tool arguments, one function per row of Table 5 of the requirements.
//!
//! The module also owns log redaction (criterion 9.2 of the requirements); the
//! validators follow in task 1.3.

/// The replacement for anything that could hold a secret.
const REDACTED: &str = "[REDACTED]";

/// Fragments that make a text one to redact; the text is replaced as a whole.
const SECRET_TEXT: [&str; 3] = ["bearer ", "token ", "key="];

/// Fragments that make the name of a setting one whose value is a secret.
const SECRET_NAME: [&str; 6] = [
    "api_key",
    "token",
    "password",
    "secret",
    "key",
    "authorization",
];

/// Whether the value of a setting with this name is a secret: the name contains
/// one of the fragments of criterion 9.2, ignoring case.
#[must_use]
pub fn is_secret_name(name: &str) -> bool {
    contains_any(&name.to_lowercase(), &SECRET_NAME)
}

/// The text to log or to return: `[REDACTED]` when the text contains `bearer `,
/// `token ` or `key=`, ignoring case, and otherwise the text unchanged (criterion 9.2).
#[must_use]
pub fn redact(text: &str) -> String {
    if contains_any(&text.to_lowercase(), &SECRET_TEXT) {
        REDACTED.to_owned()
    } else {
        text.to_owned()
    }
}

/// Whether the lower-cased text contains one of the fragments.
fn contains_any(lowercased: &str, fragments: &[&str]) -> bool {
    fragments
        .iter()
        .any(|fragment| lowercased.contains(fragment))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name rule of criterion 9.2, with the setting names of Table 4.
    #[test]
    fn setting_names_whose_value_is_a_secret() {
        for name in [
            "RAGFLOW_API_KEY",
            "OPENAI_API_KEY",
            "OPENROUTER_API_KEY",
            "CF_ACCESS_CLIENT_SECRET",
            "Authorization",
            "MY_TOKEN",
            "User_Password",
            "OpenAI-API-Key",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "RAGFLOW_BASE_URL",
            "RAGFLOW_DEFAULT_RERANK",
            "RAGFLOW_CONFIG_PATH",
            "PROVIDER",
            "DSPY_MODEL",
            "OPENROUTER_SITE_URL",
            "OPENROUTER_SITE_NAME",
            "CF_ACCESS_CLIENT_ID",
            "page_size",
            "",
        ] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    /// A quirk of v0.2.1 that stays: every name with `key` in it counts.
    #[test]
    fn every_name_with_key_in_it_counts() {
        assert!(is_secret_name("keywords"));
        assert!(is_secret_name("turkey"));
    }

    /// The text rule of criterion 9.2: a text with a secret pattern is replaced as a whole.
    #[test]
    fn texts_that_are_replaced_as_a_whole() {
        for text in [
            "Authorization: Bearer eyJhbGci",
            "authorization: BEARER eyJhbGci",
            "the token was rejected",
            "api_key=abc123",
            "KEY=abc123",
            "X-Api-Key=abc",
        ] {
            assert_eq!(redact(text), "[REDACTED]", "{text}");
        }
    }

    /// A text without a pattern, or with a near miss, passes unchanged.
    #[test]
    fn texts_that_pass_unchanged() {
        for text in [
            "RAGFlow API error: Unauthorized",
            "Dataset 'Finance' not found. Available datasets: ['Finance']",
            "Bearer",
            "Bearer\teyJhbGci",
            "keys=1",
            "monkey = business",
            "",
        ] {
            assert_eq!(redact(text), text);
        }
    }
}
