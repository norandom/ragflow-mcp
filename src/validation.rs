//! Validation of the tool arguments, one function per row of Table 5 of the requirements.
//!
//! Each validator takes the argument as it came in the call and returns the cleaned
//! value or a [`ToolError::Validation`] with the message of the table. An argument of
//! the wrong JSON type gets the message of its rule (criterion 4.7). The module also
//! owns log redaction (criterion 9.2).

use crate::error::ToolError;
use serde_json::Value;

/// The longest dataset or document ID.
const ID_MAX_LENGTH: usize = 100;

/// The longest dataset or document name, after trimming.
const NAME_MAX_LENGTH: usize = 200;

/// The shortest query, after trimming.
const QUERY_MIN_LENGTH: usize = 2;

/// The longest query, after trimming.
const QUERY_MAX_LENGTH: usize = 1000;

/// The characters Table 5 removes from a query.
const QUERY_STRIP: [char; 6] = ['<', '>', '&', '"', '\'', '`'];

/// A validation error with this message.
fn validation(message: &str) -> ToolError {
    ToolError::Validation(message.to_owned())
}

/// Checks a dataset ID: non-empty, at most 100 characters, ASCII letters, digits, `_` and `-`.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_dataset_id(dataset_id: &Value) -> Result<String, ToolError> {
    validate_id(dataset_id, "Dataset")
}

/// Checks a document ID with the rule of the dataset ID.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_document_id(document_id: &Value) -> Result<String, ToolError> {
    validate_id(document_id, "Document")
}

/// Checks a non-empty array of dataset IDs and each ID.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5, of the list or of the first
/// invalid ID.
pub fn validate_dataset_ids(dataset_ids: &Value) -> Result<Vec<String>, ToolError> {
    validate_list(dataset_ids, "Dataset IDs")?
        .iter()
        .map(|dataset_id| validate_id(dataset_id, "Dataset"))
        .collect()
}

/// Checks a non-empty array of dataset names and each name.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5, of the list or of the first
/// invalid name.
pub fn validate_dataset_names(dataset_names: &Value) -> Result<Vec<String>, ToolError> {
    validate_list(dataset_names, "Dataset names")?
        .iter()
        .map(|name| validate_name(name, "Dataset"))
        .collect()
}

/// Checks a dataset name: non-empty, at most 200 characters after trimming. Returns the
/// trimmed name.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_dataset_name(dataset_name: &Value) -> Result<String, ToolError> {
    validate_name(dataset_name, "Dataset")
}

/// Checks a document name with the rule of the dataset name.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_document_name(document_name: &Value) -> Result<String, ToolError> {
    validate_name(document_name, "Document")
}

/// Checks a query: non-empty, 2 to 1000 characters after trimming, with the characters of
/// Table 5 removed. The length is taken after trimming and before they come off
/// (criterion 4.2). Returns the query without them.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5, or
/// `Query contains no searchable characters` when nothing is left (approved change 8.4).
pub fn validate_query(query: &Value) -> Result<String, ToolError> {
    let Some(text) = query.as_str().filter(|text| !text.is_empty()) else {
        return Err(validation("Query must be a non-empty string"));
    };
    let trimmed = text.trim();
    let length = trimmed.chars().count();
    if length < QUERY_MIN_LENGTH {
        return Err(validation("Query must be at least 2 characters long"));
    }
    if length > QUERY_MAX_LENGTH {
        return Err(validation("Query too long (max 1000 characters)"));
    }
    let searchable: String = trimmed
        .chars()
        .filter(|character| !QUERY_STRIP.contains(character))
        .collect();
    if searchable.is_empty() {
        return Err(validation("Query contains no searchable characters"));
    }
    Ok(searchable)
}

/// Checks the page number: an integer from 1 to 1000.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_page(page: &Value) -> Result<i64, ToolError> {
    const NOT_POSITIVE: &str = "Page must be a positive integer starting from 1";
    let page = integer(page, NOT_POSITIVE)?;
    if page < 1 {
        Err(validation(NOT_POSITIVE))
    } else if page > 1000 {
        Err(validation("Page number too high (max 1000)"))
    } else {
        Ok(page)
    }
}

/// Checks the page size: an integer from 1 to 100.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_page_size(page_size: &Value) -> Result<i64, ToolError> {
    const NOT_POSITIVE: &str = "Page size must be a positive integer";
    let page_size = integer(page_size, NOT_POSITIVE)?;
    if page_size < 1 {
        Err(validation(NOT_POSITIVE))
    } else if page_size > 100 {
        Err(validation("Page size too large (max 100)"))
    } else {
        Ok(page_size)
    }
}

/// Checks the similarity threshold: a number from 0.0 to 1.0.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_similarity_threshold(threshold: &Value) -> Result<f64, ToolError> {
    let number = threshold
        .as_f64()
        .ok_or_else(|| validation("Similarity threshold must be a number"))?;
    if (0.0..=1.0).contains(&number) {
        Ok(number)
    } else {
        Err(validation(
            "Similarity threshold must be between 0.0 and 1.0",
        ))
    }
}

/// Checks `top_k`: an integer from 1 to 10000.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_top_k(top_k: &Value) -> Result<i64, ToolError> {
    const NOT_POSITIVE: &str = "top_k must be a positive integer";
    let top_k = integer(top_k, NOT_POSITIVE)?;
    if top_k < 1 {
        Err(validation(NOT_POSITIVE))
    } else if top_k > 10000 {
        Err(validation("top_k too large (max 10000)"))
    } else {
        Ok(top_k)
    }
}

/// Checks the deepening level: an integer from 0 to 3.
///
/// # Errors
///
/// A [`ToolError::Validation`] with the message of Table 5.
pub fn validate_deepening_level(level: &Value) -> Result<i64, ToolError> {
    let level = integer(level, "Deepening level must be an integer")?;
    if (0..=3).contains(&level) {
        Ok(level)
    } else {
        Err(validation("Deepening level must be between 0 and 3"))
    }
}

/// The rule of one ID; `kind` is `Dataset` or `Document`.
fn validate_id(value: &Value, kind: &str) -> Result<String, ToolError> {
    let Some(text) = value.as_str().filter(|text| !text.is_empty()) else {
        return Err(validation(&format!("{kind} ID must be a non-empty string")));
    };
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    if !text.bytes().all(allowed) {
        return Err(validation(&format!(
            "{kind} ID contains invalid characters"
        )));
    }
    if text.chars().count() > ID_MAX_LENGTH {
        return Err(validation(&format!(
            "{kind} ID too long (max {ID_MAX_LENGTH} characters)"
        )));
    }
    Ok(text.to_owned())
}

/// The rule of one name; `kind` is `Dataset` or `Document`.
fn validate_name(value: &Value, kind: &str) -> Result<String, ToolError> {
    let Some(text) = value.as_str().filter(|text| !text.is_empty()) else {
        return Err(validation(&format!(
            "{kind} name must be a non-empty string"
        )));
    };
    let trimmed = text.trim();
    if trimmed.chars().count() > NAME_MAX_LENGTH {
        return Err(validation(&format!(
            "{kind} name too long (max {NAME_MAX_LENGTH} characters)"
        )));
    }
    Ok(trimmed.to_owned())
}

/// The rule of a non-empty array; `kind` is `Dataset IDs` or `Dataset names`.
fn validate_list<'a>(value: &'a Value, kind: &str) -> Result<&'a [Value], ToolError> {
    let Some(items) = value.as_array() else {
        return Err(validation(&format!("{kind} must be a list")));
    };
    if items.is_empty() {
        return Err(validation(&format!("{kind} list cannot be empty")));
    }
    Ok(items)
}

/// An integer argument; a value of any other JSON type gets `message`.
fn integer(value: &Value, message: &str) -> Result<i64, ToolError> {
    value.as_i64().ok_or_else(|| validation(message))
}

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
    use serde_json::json;

    type IntegerValidator = fn(&Value) -> Result<i64, ToolError>;

    fn invalid(message: &str) -> Result<String, ToolError> {
        Err(ToolError::Validation(message.to_owned()))
    }

    fn invalid_list(message: &str) -> Result<Vec<String>, ToolError> {
        Err(ToolError::Validation(message.to_owned()))
    }

    /// Every dataset ID of one allowed character passes, and so does the longest one.
    #[test]
    fn ids_that_pass() {
        let allowed = (0u32..=0x7F)
            .filter_map(char::from_u32)
            .filter(|character| {
                character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
            })
            .map(String::from)
            .chain([String::from("a").repeat(100), "ds_001-A_b".to_owned()]);
        for id in allowed {
            assert_eq!(validate_dataset_id(&json!(id)), Ok(id.clone()), "{id:?}");
        }
    }

    /// Every other ASCII character, and a character outside ASCII, is an invalid character.
    #[test]
    fn every_forbidden_character_in_an_id() {
        let forbidden = (0u32..=0x7F)
            .filter_map(char::from_u32)
            .filter(|character| {
                !(character.is_ascii_alphanumeric() || *character == '_' || *character == '-')
            })
            .chain(['é', '😀']);
        for character in forbidden {
            let id = format!("ab{character}cd");
            assert_eq!(
                validate_dataset_id(&json!(id)),
                invalid("Dataset ID contains invalid characters"),
                "{id:?}"
            );
        }
        assert_eq!(
            validate_document_id(&json!("d/1")),
            invalid("Document ID contains invalid characters")
        );
    }

    /// Leading or trailing whitespace in an ID is rejected (approved change 8.6).
    #[test]
    fn whitespace_around_an_id_is_rejected() {
        for whitespace in [' ', '\t', '\n', '\r'] {
            let id = format!("{whitespace}abc{whitespace}");
            assert_eq!(
                validate_dataset_id(&json!(id)),
                invalid("Dataset ID contains invalid characters"),
                "{id:?}"
            );
            assert_eq!(
                validate_dataset_id(&json!(format!("abc{whitespace}"))),
                invalid("Dataset ID contains invalid characters")
            );
        }
    }

    /// The length of an ID: 100 characters pass, 101 do not; an empty or non-string ID too.
    #[test]
    fn id_boundaries() {
        assert_eq!(
            validate_dataset_id(&json!("a".repeat(100))),
            Ok("a".repeat(100))
        );
        assert_eq!(
            validate_dataset_id(&json!("a".repeat(101))),
            invalid("Dataset ID too long (max 100 characters)")
        );
        for value in [
            json!(""),
            json!(null),
            json!(5),
            json!(["abc"]),
            json!(true),
        ] {
            assert_eq!(
                validate_dataset_id(&value),
                invalid("Dataset ID must be a non-empty string"),
                "{value}"
            );
            assert_eq!(
                validate_document_id(&value),
                invalid("Document ID must be a non-empty string"),
                "{value}"
            );
        }
    }

    /// A list of IDs or names: not a list, empty, and the first invalid item.
    #[test]
    fn lists_of_ids_and_names() {
        for value in [json!("ds1"), json!(null), json!({"id": "ds1"}), json!(5)] {
            assert_eq!(
                validate_dataset_ids(&value),
                invalid_list("Dataset IDs must be a list"),
                "{value}"
            );
            assert_eq!(
                validate_dataset_names(&value),
                invalid_list("Dataset names must be a list"),
                "{value}"
            );
        }
        assert_eq!(
            validate_dataset_ids(&json!([])),
            invalid_list("Dataset IDs list cannot be empty")
        );
        assert_eq!(
            validate_dataset_names(&json!([])),
            invalid_list("Dataset names list cannot be empty")
        );
        assert_eq!(
            validate_dataset_ids(&json!(["ds1", "bad id"])),
            invalid_list("Dataset ID contains invalid characters")
        );
        assert_eq!(
            validate_dataset_names(&json!([" Finance ", "Legal"])),
            Ok(vec!["Finance".to_owned(), "Legal".to_owned()])
        );
    }

    /// The length of a query is taken after trimming and before the characters come off.
    #[test]
    fn query_boundaries() {
        let cases = [
            (json!(""), "Query must be a non-empty string"),
            (json!(" "), "Query must be at least 2 characters long"),
            (json!("a"), "Query must be at least 2 characters long"),
            (json!(" a "), "Query must be at least 2 characters long"),
            (
                json!("a".repeat(1001)),
                "Query too long (max 1000 characters)",
            ),
            (json!(null), "Query must be a non-empty string"),
            (json!(7), "Query must be a non-empty string"),
        ];
        for (query, message) in cases {
            assert_eq!(validate_query(&query), invalid(message), "{query}");
        }
        assert_eq!(validate_query(&json!("ab")), Ok("ab".to_owned()));
        assert_eq!(validate_query(&json!(" ab ")), Ok("ab".to_owned()));
        assert_eq!(
            validate_query(&json!("a".repeat(1000))),
            Ok("a".repeat(1000))
        );
        assert_eq!(
            validate_query(&json!(format!(" {} ", "a".repeat(1000)))),
            Ok("a".repeat(1000))
        );
    }

    /// The characters of Table 5 come off, and a query left empty by them is rejected.
    #[test]
    fn query_characters() {
        assert_eq!(
            validate_query(&json!("a<b>&c\"d'e'f`g")),
            Ok("abcdefg".to_owned())
        );
        assert_eq!(
            validate_query(&json!("<>")),
            invalid("Query contains no searchable characters")
        );
        // The result is not trimmed again, as in v0.2.1.
        assert_eq!(validate_query(&json!("<> x")), Ok(" x".to_owned()));
    }

    /// The length of a name after trimming: 200 characters pass, 201 do not.
    #[test]
    fn name_boundaries() {
        assert_eq!(
            validate_dataset_name(&json!("a".repeat(200))),
            Ok("a".repeat(200))
        );
        assert_eq!(
            validate_dataset_name(&json!(format!(" {} ", "a".repeat(200)))),
            Ok("a".repeat(200))
        );
        for value in [
            json!("a".repeat(201)),
            json!(format!(" {} ", "a".repeat(201))),
        ] {
            assert_eq!(
                validate_dataset_name(&value),
                invalid("Dataset name too long (max 200 characters)"),
                "{value}"
            );
            assert_eq!(
                validate_document_name(&value),
                invalid("Document name too long (max 200 characters)"),
                "{value}"
            );
        }
        for value in [json!(""), json!(null), json!(3.5)] {
            assert_eq!(
                validate_dataset_name(&value),
                invalid("Dataset name must be a non-empty string"),
                "{value}"
            );
            assert_eq!(
                validate_document_name(&value),
                invalid("Document name must be a non-empty string"),
                "{value}"
            );
        }
    }

    /// A name of whitespace only passes as an empty name: a quirk of v0.2.1 that stays.
    #[test]
    fn a_name_of_whitespace_only_is_an_empty_name() {
        assert_eq!(validate_dataset_name(&json!("   ")), Ok(String::new()));
    }

    /// The boundaries of every numeric rule, with the message of the rule that fires.
    #[test]
    fn numeric_boundaries() {
        let cases: [(IntegerValidator, Value, Result<i64, ToolError>); 14] = [
            (
                validate_page,
                json!(0),
                invalid_i("Page must be a positive integer starting from 1"),
            ),
            (validate_page, json!(1), Ok(1)),
            (validate_page, json!(1000), Ok(1000)),
            (
                validate_page,
                json!(1001),
                invalid_i("Page number too high (max 1000)"),
            ),
            (
                validate_page_size,
                json!(0),
                invalid_i("Page size must be a positive integer"),
            ),
            (validate_page_size, json!(1), Ok(1)),
            (validate_page_size, json!(100), Ok(100)),
            (
                validate_page_size,
                json!(101),
                invalid_i("Page size too large (max 100)"),
            ),
            (
                validate_top_k,
                json!(0),
                invalid_i("top_k must be a positive integer"),
            ),
            (validate_top_k, json!(1), Ok(1)),
            (validate_top_k, json!(10000), Ok(10000)),
            (
                validate_top_k,
                json!(10001),
                invalid_i("top_k too large (max 10000)"),
            ),
            (
                validate_deepening_level,
                json!(4),
                invalid_i("Deepening level must be between 0 and 3"),
            ),
            (validate_deepening_level, json!(0), Ok(0)),
        ];
        for (validate, value, expected) in cases {
            assert_eq!(validate(&value), expected, "{value}");
        }
        assert_eq!(validate_deepening_level(&json!(3)), Ok(3));
        assert_eq!(
            validate_deepening_level(&json!(-1)),
            invalid_i("Deepening level must be between 0 and 3")
        );
    }

    /// An integer rule rejects every value that is not a JSON integer (criterion 4.7).
    #[test]
    fn integers_reject_other_json_types() {
        let cases = [
            (
                json!(1.0),
                "Page must be a positive integer starting from 1",
            ),
            (json!(-5), "Page must be a positive integer starting from 1"),
            (
                json!(true),
                "Page must be a positive integer starting from 1",
            ),
            (
                json!("2"),
                "Page must be a positive integer starting from 1",
            ),
            (
                json!(null),
                "Page must be a positive integer starting from 1",
            ),
        ];
        for (value, message) in cases {
            assert_eq!(validate_page(&value), invalid_i(message), "{value}");
        }
        assert_eq!(
            validate_page_size(&json!(2.0)),
            invalid_i("Page size must be a positive integer")
        );
        assert_eq!(
            validate_top_k(&json!(2.0)),
            invalid_i("top_k must be a positive integer")
        );
        assert_eq!(
            validate_deepening_level(&json!(2.0)),
            invalid_i("Deepening level must be an integer")
        );
    }

    /// The similarity threshold: 0 and 1 included, an integer counts, and only numbers pass.
    #[test]
    fn similarity_threshold() {
        for value in [json!(0), json!(1), json!(1.0), json!(0.35), json!(-0.0)] {
            let expected = value.as_f64().expect("a number");
            assert_eq!(
                validate_similarity_threshold(&value),
                Ok(expected),
                "{value}"
            );
        }
        for value in [json!(1.01), json!(-0.01), json!(2)] {
            assert_eq!(
                validate_similarity_threshold(&value),
                Err(ToolError::Validation(
                    "Similarity threshold must be between 0.0 and 1.0".to_owned()
                )),
                "{value}"
            );
        }
        for value in [json!("0.5"), json!(null), json!(true), json!([0.5])] {
            assert_eq!(
                validate_similarity_threshold(&value),
                Err(ToolError::Validation(
                    "Similarity threshold must be a number".to_owned()
                )),
                "{value}"
            );
        }
    }

    fn invalid_i(message: &str) -> Result<i64, ToolError> {
        Err(ToolError::Validation(message.to_owned()))
    }

    /// What the validators of v0.2.1 return, call by call: `validation.json` in
    /// `tests/fixtures/v0.2.1`, recorded from commit ed6c753 on 2026-12-14.
    const RECORDED: &str = include_str!("../tests/fixtures/v0.2.1/validation.json");

    /// One recorded call through the Rust validator of the same name.
    fn run(name: &str, input: &Value) -> Result<Value, String> {
        let result = match name {
            "dataset_id" => validate_dataset_id(input).map(Value::String),
            "document_id" => validate_document_id(input).map(Value::String),
            "dataset_ids" => validate_dataset_ids(input).map(|ids| json!(ids)),
            "dataset_names" => validate_dataset_names(input).map(|names| json!(names)),
            "dataset_name" => validate_dataset_name(input).map(Value::String),
            "document_name" => validate_document_name(input).map(Value::String),
            "query" => validate_query(input).map(Value::String),
            "page" => validate_page(input).map(|page| json!(page)),
            "page_size" => validate_page_size(input).map(|size| json!(size)),
            "similarity_threshold" => {
                validate_similarity_threshold(input).map(|value| json!(value))
            }
            "top_k" => validate_top_k(input).map(|value| json!(value)),
            "deepening_level" => validate_deepening_level(input).map(|value| json!(value)),
            other => panic!("no validator named {other}"),
        };
        result.map_err(|error| match error {
            ToolError::Validation(message) => message,
            other => other.to_string(),
        })
    }

    /// Every recorded call gives the value or the message that v0.2.1 gives.
    #[test]
    fn recorded_calls_match_v0_2_1() {
        let vectors: Vec<Value> =
            serde_json::from_str(RECORDED).expect("the recorded calls are JSON");
        assert!(
            vectors.len() >= 240,
            "a recorded call was lost: {}",
            vectors.len()
        );
        for vector in &vectors {
            let name = vector["fn"].as_str().expect("fn is a string");
            let expected = match vector["error"].as_str() {
                Some(message) => Err(message.to_owned()),
                None => Ok(vector["ok"].clone()),
            };
            assert_eq!(run(name, &vector["input"]), expected, "{vector}");
        }
    }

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
