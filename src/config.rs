//! Settings from the environment and the settings file, read as v0.2.1 reads them.

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tracing::warn;

use crate::error::ToolError;

const CONFIG_PATH_VARIABLE: &str = "RAGFLOW_CONFIG_PATH";
const DEFAULT_SETTINGS_FILE: &str = "config.json";
const DEFAULT_DEEPENING_MODEL: &str = "openai/gpt-4o-mini";
const DEFAULT_PROVIDER: &str = "openai";
/// v0.2.1 refuses a trimmed key shorter than this as invalid.
const MINIMUM_KEY_LENGTH: usize = 10;

/// Text that must not appear in a log, an error or a result.
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The text itself, for the one place that sends it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

/// Where the settings come from.
pub trait SettingsSource {
    /// The value of an environment variable: `None` when it is not set, `Some("")` when it is
    /// set to an empty value.
    fn env(&self, key: &str) -> Option<String>;

    /// The path of the settings file.
    fn file_path(&self) -> PathBuf;
}

/// The process environment and the settings file of criterion 2.1.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessEnv;

impl SettingsSource for ProcessEnv {
    fn env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    fn file_path(&self) -> PathBuf {
        settings_path(std::env::var(CONFIG_PATH_VARIABLE).ok().as_deref())
    }
}

/// The file to read: the one `RAGFLOW_CONFIG_PATH` names, else `config.json` in the working
/// directory.
fn settings_path(config_path: Option<&str>) -> PathBuf {
    match config_path {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(DEFAULT_SETTINGS_FILE),
    }
}

/// The settings a running server needs, after the checks of criteria 2.7 to 2.9.
#[derive(Debug, Clone)]
pub struct Settings {
    /// `RAGFLOW_BASE_URL` as given; trailing slashes come off when a URL is built.
    pub base_url: String,
    /// `RAGFLOW_API_KEY`.
    pub api_key: SecretString,
    /// Client ID and secret of a Cloudflare Access service token, `Some` only while both are
    /// non-empty (criterion 2.12).
    pub cf_access: Option<(String, String)>,
    /// The deepening settings, `None` when none of their keys is set.
    pub deepening: Option<ProviderConfig>,
}

/// The deepening settings of Table 4 as read. The deepening module checks them when a deepened
/// search is first requested (criterion 7.14).
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    /// `PROVIDER`, lower-cased as v0.2.1 reads it; `openai` when unset.
    pub provider: String,
    /// `DSPY_MODEL`; `openai/gpt-4o-mini` when unset.
    pub model: String,
    /// `OPENAI_API_KEY`.
    pub openai_api_key: Option<SecretString>,
    /// `OPENROUTER_API_KEY`.
    pub openrouter_api_key: Option<SecretString>,
    /// `OPENROUTER_SITE_URL`.
    pub site_url: Option<String>,
    /// `OPENROUTER_SITE_NAME`.
    pub site_name: Option<String>,
    /// `LLM_BASE_URL`: the API base of an OpenAI-compatible endpoint of the user's own,
    /// without a trailing `/` (criterion 2.3 of the spec `agent-setup`). `None` uses the
    /// base of the provider.
    pub api_base: Option<String>,
}

/// The settings file as it was found.
#[derive(Debug)]
enum SettingsFile {
    /// There is no file at that path (criterion 2.2).
    Missing,
    /// The file is there but could not be read; the detail goes into the text of criterion 2.5.
    Unreadable(String),
    /// The text is not JSON; the detail goes into the text of criterion 2.3.
    InvalidJson(String),
    /// JSON, but not an object (criterion 2.4).
    NotAnObject,
    Object(Map<String, Value>),
}

/// Reads the settings from `source` and checks them.
///
/// # Errors
///
/// A [`ToolError::Configuration`] with the text of criteria 2.3 to 2.5 or 2.7 to 2.9.
pub fn load_settings(source: &dyn SettingsSource) -> Result<Settings, ToolError> {
    let path = source.file_path();
    let file = read_settings_file(&path);
    if matches!(file, SettingsFile::Missing) {
        warn!(
            "{} not found. Using env vars only (or create one based on config.json.sample)",
            path.display()
        );
    }
    Settings::resolve(source, &path, file)
}

fn read_settings_file(path: &Path) -> SettingsFile {
    // An empty path names no file, as in v0.2.1.
    if path.as_os_str().is_empty() {
        return SettingsFile::Missing;
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return SettingsFile::Missing,
        Err(error) => return SettingsFile::Unreadable(error.to_string()),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => SettingsFile::Object(map),
        Ok(_) => SettingsFile::NotAnObject,
        Err(error) => SettingsFile::InvalidJson(error.to_string()),
    }
}

fn configuration(message: impl Into<String>) -> ToolError {
    ToolError::Configuration(message.into())
}

/// One setting: the environment variable when it is set, else the file, else `None`.
fn read_setting(
    source: &dyn SettingsSource,
    path: &Path,
    file: Option<&Map<String, Value>>,
    key: &str,
) -> Result<Option<String>, ToolError> {
    if let Some(value) = source.env(key) {
        return Ok(Some(value));
    }
    let Some(file) = file else {
        return Ok(None);
    };
    match file.get(key) {
        None => Ok(None),
        // v0.2.1 reads a JSON null as "no value", which for every setting acts like empty text.
        Some(Value::Null) => Ok(Some(String::new())),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(configuration(format!(
            "{key} in {} must be a string",
            path.display()
        ))),
    }
}

/// `LLM_BASE_URL` as the provider uses it: `None` when the setting is not set or empty,
/// else the value without its trailing `/`. The value must name an HTTP endpoint.
pub(crate) fn api_base_of(value: Option<String>) -> Result<Option<String>, ToolError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !value.starts_with("http://") && !value.starts_with("https://") {
        return Err(configuration(
            "LLM_BASE_URL must start with http:// or https://",
        ));
    }
    Ok(Some(value.strip_suffix('/').unwrap_or(&value).to_owned()))
}

impl Settings {
    fn resolve(
        source: &dyn SettingsSource,
        path: &Path,
        file: SettingsFile,
    ) -> Result<Self, ToolError> {
        let file = match file {
            SettingsFile::Missing => None,
            SettingsFile::Unreadable(detail) => {
                return Err(configuration(format!(
                    "Failed to load configuration: {detail}"
                )));
            }
            SettingsFile::InvalidJson(detail) => {
                return Err(configuration(format!(
                    "Invalid JSON in {}: {detail}",
                    path.display()
                )));
            }
            SettingsFile::NotAnObject => {
                return Err(configuration("config.json must contain a JSON object"));
            }
            SettingsFile::Object(map) => Some(map),
        };
        let read = |key: &str| read_setting(source, path, file.as_ref(), key);

        let base_url = read("RAGFLOW_BASE_URL")?.unwrap_or_default();
        let api_key = read("RAGFLOW_API_KEY")?.unwrap_or_default();
        if base_url.is_empty() || api_key.is_empty() {
            return Err(configuration(
                "RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables",
            ));
        }
        if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
            return Err(configuration(
                "RAGFLOW_BASE_URL must start with http:// or https://",
            ));
        }
        if api_key.trim().chars().count() < MINIMUM_KEY_LENGTH {
            return Err(configuration(
                "RAGFLOW_API_KEY appears to be invalid (too short)",
            ));
        }

        // `RAGFLOW_DEFAULT_RERANK` is not read: reranking is left out of this release
        // (criterion 8.24), so a value in the file or in the environment changes nothing.
        let client_id = read("CF_ACCESS_CLIENT_ID")?.unwrap_or_default();
        let client_secret = read("CF_ACCESS_CLIENT_SECRET")?.unwrap_or_default();
        let cf_access = (!client_id.is_empty() && !client_secret.is_empty())
            .then_some((client_id, client_secret));

        let provider = read("PROVIDER")?;
        let model = read("DSPY_MODEL")?;
        let openai_api_key = read("OPENAI_API_KEY")?;
        let openrouter_api_key = read("OPENROUTER_API_KEY")?;
        let site_url = read("OPENROUTER_SITE_URL")?;
        let site_name = read("OPENROUTER_SITE_NAME")?;
        let api_base = api_base_of(read("LLM_BASE_URL")?)?;
        let any_deepening_setting = [
            &provider,
            &model,
            &openai_api_key,
            &openrouter_api_key,
            &site_url,
            &site_name,
            &api_base,
        ]
        .into_iter()
        .any(Option::is_some);
        let deepening = any_deepening_setting.then_some(ProviderConfig {
            provider: provider
                .map(|value| value.to_lowercase())
                .unwrap_or_else(|| DEFAULT_PROVIDER.to_owned()),
            model: model.unwrap_or_else(|| DEFAULT_DEEPENING_MODEL.to_owned()),
            openai_api_key: openai_api_key.map(SecretString::new),
            openrouter_api_key: openrouter_api_key.map(SecretString::new),
            site_url,
            site_name,
            api_base,
        });

        Ok(Self {
            base_url,
            api_key: SecretString::new(api_key),
            cf_access,
            deepening,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemorySource {
        variables: Vec<(&'static str, &'static str)>,
        path: PathBuf,
    }

    impl MemorySource {
        fn new(variables: &[(&'static str, &'static str)]) -> Self {
            Self {
                variables: variables.to_vec(),
                path: PathBuf::from(DEFAULT_SETTINGS_FILE),
            }
        }
    }

    impl SettingsSource for MemorySource {
        fn env(&self, key: &str) -> Option<String> {
            self.variables
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned())
        }

        fn file_path(&self) -> PathBuf {
            self.path.clone()
        }
    }

    fn file(pairs: &[(&str, Value)]) -> SettingsFile {
        let mut map = Map::new();
        for (key, value) in pairs {
            map.insert((*key).to_owned(), value.clone());
        }
        SettingsFile::Object(map)
    }

    fn load(
        variables: &[(&'static str, &'static str)],
        file: SettingsFile,
    ) -> Result<Settings, ToolError> {
        Settings::resolve(
            &MemorySource::new(variables),
            Path::new("config.json"),
            file,
        )
    }

    fn load_ok(variables: &[(&'static str, &'static str)], file: SettingsFile) -> Settings {
        load(variables, file).expect("valid settings")
    }

    fn load_err(variables: &[(&'static str, &'static str)], file: SettingsFile) -> String {
        match load(variables, file) {
            Ok(_) => panic!("the settings should have been refused"),
            Err(error) => error.tool_text(),
        }
    }

    const VALID: [(&str, &str); 2] = [
        ("RAGFLOW_BASE_URL", "http://ragflow.internal:9380"),
        ("RAGFLOW_API_KEY", "ragflow-ragflow-ragflow"),
    ];

    #[test]
    fn a_missing_file_leaves_the_environment() {
        let settings = load_ok(&VALID, SettingsFile::Missing);
        assert_eq!(settings.base_url, "http://ragflow.internal:9380");
        assert_eq!(settings.api_key.expose(), "ragflow-ragflow-ragflow");
        assert_eq!(
            load_err(&[], SettingsFile::Missing),
            "Configuration Error: RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables"
        );
    }

    #[test]
    fn an_unreadable_file_fails_with_its_detail() {
        assert_eq!(
            load_err(&VALID, SettingsFile::Unreadable("denied".to_owned())),
            "Configuration Error: Failed to load configuration: denied"
        );
    }

    #[test]
    fn a_file_that_is_not_json_fails_naming_the_path() {
        assert_eq!(
            load_err(
                &VALID,
                SettingsFile::InvalidJson("expected value at line 1 column 1".to_owned())
            ),
            "Configuration Error: Invalid JSON in config.json: expected value at line 1 column 1"
        );
    }

    #[test]
    fn a_file_that_is_not_an_object_fails() {
        assert_eq!(
            load_err(&VALID, SettingsFile::NotAnObject),
            "Configuration Error: config.json must contain a JSON object"
        );
    }

    #[test]
    fn a_file_with_two_entries_is_enough() {
        let settings = load_ok(
            &[],
            file(&[
                (
                    "RAGFLOW_BASE_URL",
                    Value::String("http://ragflow.internal".to_owned()),
                ),
                (
                    "RAGFLOW_API_KEY",
                    Value::String("ragflow-ragflow-ragflow".to_owned()),
                ),
            ]),
        );
        assert_eq!(settings.base_url, "http://ragflow.internal");
        assert!(settings.cf_access.is_none());
        assert!(settings.deepening.is_none());
    }

    #[test]
    fn a_set_variable_overrides_the_file_even_when_empty() {
        let pairs = [
            (
                "RAGFLOW_BASE_URL",
                Value::String("http://from-file".to_owned()),
            ),
            (
                "RAGFLOW_API_KEY",
                Value::String("ragflow-ragflow-ragflow".to_owned()),
            ),
            ("CF_ACCESS_CLIENT_ID", Value::String("cf-access".to_owned())),
            (
                "CF_ACCESS_CLIENT_SECRET",
                Value::String("cf-secret-value".to_owned()),
            ),
        ];
        let settings = load_ok(
            &[("RAGFLOW_BASE_URL", "http://from-environment")],
            file(&pairs),
        );
        assert_eq!(settings.base_url, "http://from-environment");
        assert_eq!(
            settings.cf_access,
            Some(("cf-access".to_owned(), "cf-secret-value".to_owned()))
        );

        assert_eq!(
            load_err(&[("RAGFLOW_API_KEY", "")], file(&pairs)),
            "Configuration Error: RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables"
        );
        let settings = load_ok(&[("CF_ACCESS_CLIENT_ID", "")], file(&pairs));
        assert!(
            settings.cf_access.is_none(),
            "an empty variable overrides the file, so the token is not complete"
        );
    }

    #[test]
    fn a_rerank_model_in_the_file_or_in_the_environment_is_ignored() {
        // Criterion 8.24: reranking is left out, and v0.2.1's setting for it is not read,
        // so a config.json written for v0.2.1 loads as it is.
        const MODEL: &str = "bge-reranker-v2-m3";
        let file_with_model = file(&[
            (
                "RAGFLOW_BASE_URL",
                Value::String("http://ragflow.internal".to_owned()),
            ),
            (
                "RAGFLOW_API_KEY",
                Value::String("ragflow-ragflow-ragflow".to_owned()),
            ),
            ("RAGFLOW_DEFAULT_RERANK", Value::String(MODEL.to_owned())),
        ]);
        let file_without_model = file(&[
            (
                "RAGFLOW_BASE_URL",
                Value::String("http://ragflow.internal".to_owned()),
            ),
            (
                "RAGFLOW_API_KEY",
                Value::String("ragflow-ragflow-ragflow".to_owned()),
            ),
        ]);

        let from_file = load_ok(&[], file_with_model);
        let from_environment = load_ok(&[("RAGFLOW_DEFAULT_RERANK", MODEL)], file_without_model);

        for settings in [&from_file, &from_environment] {
            assert_eq!(settings.base_url, "http://ragflow.internal");
            assert!(
                !format!("{settings:?}").contains(MODEL),
                "the model is nowhere in the settings"
            );
        }
    }

    #[test]
    fn the_checks_run_in_order_with_their_texts() {
        let cases: [(&[(&str, &str)], &str); 6] = [
            (
                &[],
                "RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables",
            ),
            (
                &[
                    ("RAGFLOW_BASE_URL", "ragflow.internal:9380"),
                    ("RAGFLOW_API_KEY", "short"),
                ],
                "RAGFLOW_BASE_URL must start with http:// or https://",
            ),
            (
                &[
                    ("RAGFLOW_BASE_URL", "ftp://ragflow.internal"),
                    ("RAGFLOW_API_KEY", ""),
                ],
                "RAGFLOW_BASE_URL and RAGFLOW_API_KEY must be set in config.json or environment variables",
            ),
            (
                &[
                    ("RAGFLOW_BASE_URL", "https://ragflow.internal"),
                    ("RAGFLOW_API_KEY", "123456789"),
                ],
                "RAGFLOW_API_KEY appears to be invalid (too short)",
            ),
            (
                &[
                    ("RAGFLOW_BASE_URL", "x"),
                    ("RAGFLOW_API_KEY", "ragflow-ragflow-ragflow"),
                ],
                "RAGFLOW_BASE_URL must start with http:// or https://",
            ),
            (
                &[
                    ("RAGFLOW_BASE_URL", "http://ragflow.internal"),
                    ("RAGFLOW_API_KEY", "0123456789"),
                ],
                "",
            ),
        ];
        for (variables, expected) in cases {
            let outcome = load(variables, SettingsFile::Missing);
            if expected.is_empty() {
                assert!(outcome.is_ok(), "accepted: {variables:?}");
            } else {
                assert_eq!(
                    outcome.err().map(|error| error.tool_text()),
                    Some(format!("Configuration Error: {expected}")),
                    "{variables:?}"
                );
            }
        }
        let settings = load_ok(
            &[
                ("RAGFLOW_BASE_URL", "http://ragflow.internal"),
                ("RAGFLOW_API_KEY", "  0123456789  "),
            ],
            SettingsFile::Missing,
        );
        assert_eq!(
            settings.api_key.expose(),
            "  0123456789  ",
            "the key is not changed"
        );
    }

    #[test]
    fn a_file_with_every_key_is_read() {
        let settings = load_ok(
            &[],
            file(&[
                (
                    "RAGFLOW_BASE_URL",
                    Value::String("http://ragflow.internal".to_owned()),
                ),
                (
                    "RAGFLOW_API_KEY",
                    Value::String("ragflow-ragflow-ragflow".to_owned()),
                ),
                ("CF_ACCESS_CLIENT_ID", Value::String("cf-access".to_owned())),
                (
                    "CF_ACCESS_CLIENT_SECRET",
                    Value::String("cf-secret-value".to_owned()),
                ),
                ("PROVIDER", Value::String("OpenRouter".to_owned())),
                ("DSPY_MODEL", Value::String("openai/gpt-4o-mini".to_owned())),
                (
                    "OPENAI_API_KEY",
                    Value::String("sk-openai-openai-openai".to_owned()),
                ),
                (
                    "OPENROUTER_API_KEY",
                    Value::String("sk-or-openrouter-key".to_owned()),
                ),
                (
                    "OPENROUTER_SITE_URL",
                    Value::String("https://example.internal".to_owned()),
                ),
                (
                    "OPENROUTER_SITE_NAME",
                    Value::String("RAGFlow MCP Server".to_owned()),
                ),
            ]),
        );
        assert_eq!(
            settings.cf_access,
            Some(("cf-access".to_owned(), "cf-secret-value".to_owned()))
        );
        let deepening = settings.deepening.expect("deepening settings");
        assert_eq!(deepening.provider, "openrouter");
        assert_eq!(deepening.model, "openai/gpt-4o-mini");
        assert_eq!(deepening.site_name.as_deref(), Some("RAGFlow MCP Server"));
        assert_eq!(
            deepening
                .openrouter_api_key
                .as_ref()
                .map(SecretString::expose),
            Some("sk-or-openrouter-key")
        );
    }

    #[test]
    fn cloudflare_access_needs_both_values() {
        let base = [
            (
                "RAGFLOW_BASE_URL",
                Value::String("http://ragflow.internal".to_owned()),
            ),
            (
                "RAGFLOW_API_KEY",
                Value::String("ragflow-ragflow-ragflow".to_owned()),
            ),
        ];
        let only_id = load_ok(&[("CF_ACCESS_CLIENT_ID", "cf-access")], file(&base));
        assert!(only_id.cf_access.is_none());
        let both = load_ok(
            &[
                ("CF_ACCESS_CLIENT_ID", "cf-access"),
                ("CF_ACCESS_CLIENT_SECRET", "cf-secret-value"),
            ],
            file(&base),
        );
        assert_eq!(
            both.cf_access.map(|(_, secret)| secret),
            Some("cf-secret-value".to_owned())
        );
    }

    #[test]
    fn a_setting_that_is_not_text_fails() {
        assert_eq!(
            load_err(
                &[],
                file(&[
                    ("RAGFLOW_BASE_URL", Value::Number(9380.into())),
                    (
                        "RAGFLOW_API_KEY",
                        Value::String("ragflow-ragflow-ragflow".to_owned())
                    ),
                ])
            ),
            "Configuration Error: RAGFLOW_BASE_URL in config.json must be a string"
        );
    }

    #[test]
    fn the_api_base_is_read_like_the_other_deepening_settings() {
        let pairs = [
            (
                "RAGFLOW_BASE_URL",
                Value::String("http://ragflow.internal".to_owned()),
            ),
            (
                "RAGFLOW_API_KEY",
                Value::String("ragflow-ragflow-ragflow".to_owned()),
            ),
            (
                "LLM_BASE_URL",
                Value::String("http://127.0.0.1:11434/v1/".to_owned()),
            ),
        ];
        let api_base = |settings: &Settings| {
            settings
                .deepening
                .as_ref()
                .and_then(|deepening| deepening.api_base.clone())
        };
        assert_eq!(
            api_base(&load_ok(&[], file(&pairs))),
            Some("http://127.0.0.1:11434/v1".to_owned()),
            "from the file, without the trailing slash"
        );
        assert_eq!(
            api_base(&load_ok(
                &[("LLM_BASE_URL", "https://llm.example/api/v1")],
                file(&pairs)
            )),
            Some("https://llm.example/api/v1".to_owned()),
            "the environment wins"
        );
        assert_eq!(
            api_base(&load_ok(&[("LLM_BASE_URL", "")], file(&pairs))),
            None,
            "a variable that is set to empty makes the setting unset"
        );
        assert_eq!(
            api_base(&load_ok(&VALID, SettingsFile::Missing)),
            None,
            "unset"
        );
        let mut variables = VALID.to_vec();
        variables.push(("LLM_BASE_URL", "http://127.0.0.1:11434/v1"));
        assert!(
            load_ok(&variables, SettingsFile::Missing)
                .deepening
                .is_some(),
            "the setting alone turns deepening on"
        );
    }

    #[test]
    fn an_api_base_without_http_fails_with_its_text() {
        let mut variables = VALID.to_vec();
        variables.push(("LLM_BASE_URL", "127.0.0.1:11434/v1"));
        assert_eq!(
            load_err(&variables, SettingsFile::Missing),
            "Configuration Error: LLM_BASE_URL must start with http:// or https://"
        );
        for value in ["http://127.0.0.1:11434/v1", "https://llm.example/v1"] {
            let mut variables = VALID.to_vec();
            variables.push(("LLM_BASE_URL", value));
            assert!(load(&variables, SettingsFile::Missing).is_ok(), "{value}");
        }
        assert_eq!(
            load_err(
                &[],
                file(&[
                    (
                        "RAGFLOW_BASE_URL",
                        Value::String("http://ragflow.internal".to_owned()),
                    ),
                    (
                        "RAGFLOW_API_KEY",
                        Value::String("ragflow-ragflow-ragflow".to_owned()),
                    ),
                    ("LLM_BASE_URL", Value::Number(11434.into())),
                ])
            ),
            "Configuration Error: LLM_BASE_URL in config.json must be a string"
        );
    }

    #[test]
    fn keys_do_not_appear_in_debug_output() {
        let settings = load_ok(
            &[
                VALID[0],
                VALID[1],
                ("OPENAI_API_KEY", "sk-openai-openai-openai"),
            ],
            SettingsFile::Missing,
        );
        let shown = format!("{settings:?}");
        assert!(!shown.contains("ragflow-ragflow-ragflow"), "{shown}");
        assert!(!shown.contains("sk-openai-openai-openai"), "{shown}");
        assert!(shown.contains("[REDACTED]"), "{shown}");
    }

    #[test]
    fn the_config_path_variable_names_the_file() {
        assert_eq!(
            settings_path(Some("/etc/ragflow-mcp/config.json")),
            PathBuf::from("/etc/ragflow-mcp/config.json")
        );
        assert_eq!(settings_path(Some("")), PathBuf::from(""));
        assert_eq!(settings_path(None), PathBuf::from("config.json"));
    }

    #[test]
    fn a_file_is_read_as_text_or_reported() {
        let directory =
            std::env::temp_dir().join(format!("ragflow-mcp-settings-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("a scratch directory");
        let path = directory.join("config.json");
        assert!(matches!(read_settings_file(&path), SettingsFile::Missing));
        assert!(matches!(
            read_settings_file(Path::new("")),
            SettingsFile::Missing
        ));

        fs::write(&path, b"{\"RAGFLOW_BASE_URL\"").expect("write an invalid file");
        assert!(matches!(
            read_settings_file(&path),
            SettingsFile::InvalidJson(_)
        ));

        fs::write(&path, b"[1, 2]").expect("write a JSON array");
        assert!(matches!(
            read_settings_file(&path),
            SettingsFile::NotAnObject
        ));

        fs::write(&path, [0xC3, 0x28, b'a']).expect("write bytes that are not UTF-8");
        assert!(matches!(
            read_settings_file(&path),
            SettingsFile::Unreadable(_)
        ));

        fs::write(&path, b"{}").expect("write an empty object");
        assert!(matches!(read_settings_file(&path), SettingsFile::Object(_)));

        fs::remove_dir_all(&directory).expect("remove the scratch directory");
    }
}
