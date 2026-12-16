//! The settings file of the server (task 3.1): the keys the installer asks
//! about, read from the file and turned into one change of the plan.
//!
//! Written for the spec `.kiro/specs/agent-setup`, criteria 2.1, 2.2, 2.9,
//! 10.1 and 10.3. The installer asks the user for the settings of the server:
//! the address and the key of RAGFlow, the Cloudflare Access values, and the
//! model of query deepening with its key. [`plan_change`] turns what the user
//! entered into the one [`Change`] that writes them into the settings file,
//! which the entry of every agent names in `RAGFLOW_CONFIG_PATH` (criterion
//! 2.1). The place of the file is decided by the caller: every function here
//! takes its path, and nothing is written by this module.
//!
//! **What is written (criterion 2.2).** The keys, in this order, and only when
//! they have a value: `RAGFLOW_BASE_URL`, `RAGFLOW_API_KEY`, the two Cloudflare
//! Access values (only together), `PROVIDER`, `DSPY_MODEL`, `LLM_BASE_URL`, and
//! the key of the chosen provider (`OPENAI_API_KEY` or `OPENROUTER_API_KEY`).
//! Nothing is written as an empty string: for a key that may be absent, `None`
//! leaves it as it is and an empty text removes it. The address and the key of
//! RAGFlow are never removed: an empty text is no value, and their keys are
//! left as they are.
//!
//! **An existing file stays the file of the user (criterion 2.9).** It is read
//! as JSONC and edited key by key through `edit::json`, so every other key,
//! every comment, the byte order mark, the line endings and the order of the
//! keys stay; a key that was not there is appended in the order above. A
//! document without a value (no bytes, a byte order mark, whitespace or
//! comments only) gets a new object, and only the byte order mark is kept. A
//! file that does not parse, that holds no JSON object or that cannot be read
//! is left alone and named, with a position where there is one and never with
//! its content: the installer stops before anything else, because the server
//! needs the file.
//!
//! **Keys are never shown (criteria 10.1 and 10.2).** The change is for the
//! owner only and its diff is hidden, so the review screen shows one line
//! without a value. The `Debug` of every type here prints a key as `set` or
//! `not set`. [`permissions_note`] says whether the file could be read by other
//! users (criterion 10.3); the write that applies the change makes it for the
//! owner only.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::setup::edit::json::{self, JsonEditError};
use crate::setup::plan::{Action, Change};
use crate::setup::record::{Scope, Target};

/// `RAGFLOW_BASE_URL`: where RAGFlow is.
const BASE_URL: &str = "RAGFLOW_BASE_URL";

/// `RAGFLOW_API_KEY`: the key of RAGFlow.
const RAGFLOW_KEY: &str = "RAGFLOW_API_KEY";

/// `CF_ACCESS_CLIENT_ID`: the client id of a Cloudflare Access service token.
const CF_CLIENT_ID: &str = "CF_ACCESS_CLIENT_ID";

/// `CF_ACCESS_CLIENT_SECRET`: the secret of the same token.
const CF_CLIENT_SECRET: &str = "CF_ACCESS_CLIENT_SECRET";

/// `PROVIDER`: the provider of the model of query deepening.
const PROVIDER: &str = "PROVIDER";

/// `DSPY_MODEL`: the model of query deepening.
const MODEL: &str = "DSPY_MODEL";

/// `LLM_BASE_URL`: the API base of an endpoint of the user's own.
const API_BASE: &str = "LLM_BASE_URL";

/// `OPENAI_API_KEY`: the key of OpenAI.
const OPENAI_KEY: &str = "OPENAI_API_KEY";

/// `OPENROUTER_API_KEY`: the key of OpenRouter.
const OPENROUTER_KEY: &str = "OPENROUTER_API_KEY";

/// What [`permissions_note`] returns when other users could read the file.
const PERMISSIONS_NOTE: &str =
    "The settings file could be read by other users; it is now for your user only.";

/// The key of the chosen provider, in the setting the server reads it from.
#[derive(Clone, PartialEq, Eq)]
pub enum ProviderKey {
    /// The key of OpenAI, in `OPENAI_API_KEY`.
    Openai(String),
    /// The key of OpenRouter, in `OPENROUTER_API_KEY`.
    Openrouter(String),
}

impl ProviderKey {
    /// The setting the key goes to: `OPENAI_API_KEY` or `OPENROUTER_API_KEY`.
    pub fn setting(&self) -> &'static str {
        match self {
            Self::Openai(_) => OPENAI_KEY,
            Self::Openrouter(_) => OPENROUTER_KEY,
        }
    }

    /// The key as it was entered. An empty text removes the setting.
    pub fn value(&self) -> &str {
        match self {
            Self::Openai(value) | Self::Openrouter(value) => value,
        }
    }
}

/// The key as `set` or `not set` (criterion 10.2): its text is never printed.
impl fmt::Debug for ProviderKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderKey")
            .field("setting", &self.setting())
            .field("key", &format_args!("{}", set_or_not(Some(self.value()))))
            .finish()
    }
}

/// What the user entered for the settings of the server.
///
/// An `Option` that is `None` leaves its key as it is in the file; `Some("")`
/// removes it; any other text is written as it was entered. Nothing is written
/// as an empty string (criterion 2.2).
#[derive(Clone, PartialEq, Eq)]
pub struct Entered {
    /// `RAGFLOW_BASE_URL`: the address of RAGFlow. The server needs it, so it
    /// is never removed: an empty text is no value, and the key is left as it
    /// is.
    pub ragflow_base_url: String,
    /// `RAGFLOW_API_KEY`: the key of RAGFlow, kept like `ragflow_base_url`.
    pub ragflow_api_key: String,
    /// The Cloudflare Access values, `CF_ACCESS_CLIENT_ID` and
    /// `CF_ACCESS_CLIENT_SECRET`: the client id and the secret. Both given,
    /// both are written; both empty, both are removed; a pair with one text
    /// missing counts as `None`. `None` leaves both as they are, except that a
    /// file which holds only one of them loses that one: the values are written
    /// only together (criterion 2.2).
    pub cf_access: Option<(String, String)>,
    /// `PROVIDER`: the kind of the model, `openai`, `openrouter`, or any name
    /// while `api_base` is set.
    pub provider: Option<String>,
    /// `DSPY_MODEL`: the model of query deepening.
    pub model: Option<String>,
    /// `LLM_BASE_URL`: the API base of an endpoint of the user's own.
    pub api_base: Option<String>,
    /// The key of the chosen provider. The key of the other provider, when the
    /// file holds one, is never touched.
    pub provider_key: Option<ProviderKey>,
}

/// The entered values without a key: every key appears as `set` or `not set`
/// (criterion 10.2).
impl fmt::Debug for Entered {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pair = if matches!(
            self.cf_access.as_ref(),
            Some((id, secret)) if !id.is_empty() && !secret.is_empty()
        ) {
            "set"
        } else {
            "not set"
        };
        let provider_key = self
            .provider_key
            .as_ref()
            .map_or("not set", |key| set_or_not(Some(key.value())));
        formatter
            .debug_struct("Entered")
            .field("ragflow_base_url", &self.ragflow_base_url)
            .field(
                "ragflow_api_key",
                &format_args!("{}", set_or_not(Some(&self.ragflow_api_key))),
            )
            .field("cf_access", &format_args!("{pair}"))
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_base", &self.api_base)
            .field("provider_key", &format_args!("{provider_key}"))
            .finish()
    }
}

/// `set` for a text that is not empty, else `not set` (criterion 10.2).
fn set_or_not(value: Option<&str>) -> &'static str {
    if value.is_some_and(|value| !value.is_empty()) {
        "set"
    } else {
        "not set"
    }
}

/// The keys the installer owns in the settings file, as [`read`] found them.
///
/// A key the file does not hold is `None`; one it holds as `null` or as an
/// empty text is `Some("")`, as the server reads it. The other keys of the
/// file, the ones the installer does not ask about, are not read.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Current {
    /// `RAGFLOW_BASE_URL`.
    pub ragflow_base_url: Option<String>,
    /// `RAGFLOW_API_KEY`.
    pub ragflow_api_key: Option<String>,
    /// `CF_ACCESS_CLIENT_ID`, on its own: a file may hold it without the
    /// secret.
    pub cf_access_client_id: Option<String>,
    /// `CF_ACCESS_CLIENT_SECRET`, on its own.
    pub cf_access_client_secret: Option<String>,
    /// `PROVIDER`.
    pub provider: Option<String>,
    /// `DSPY_MODEL`.
    pub model: Option<String>,
    /// `LLM_BASE_URL`.
    pub api_base: Option<String>,
    /// `OPENAI_API_KEY`.
    pub openai_api_key: Option<String>,
    /// `OPENROUTER_API_KEY`.
    pub openrouter_api_key: Option<String>,
}

/// The keys without their values where they are keys: each of them appears as
/// `set` or `not set` (criterion 10.2).
impl fmt::Debug for Current {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = |value: &Option<String>| set_or_not(value.as_deref());
        formatter
            .debug_struct("Current")
            .field("ragflow_base_url", &self.ragflow_base_url)
            .field(
                "ragflow_api_key",
                &format_args!("{}", key(&self.ragflow_api_key)),
            )
            .field(
                "cf_access_client_id",
                &format_args!("{}", key(&self.cf_access_client_id)),
            )
            .field(
                "cf_access_client_secret",
                &format_args!("{}", key(&self.cf_access_client_secret)),
            )
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_base", &self.api_base)
            .field(
                "openai_api_key",
                &format_args!("{}", key(&self.openai_api_key)),
            )
            .field(
                "openrouter_api_key",
                &format_args!("{}", key(&self.openrouter_api_key)),
            )
            .finish()
    }
}

/// Why the settings file was not read or not changed. Every text names the
/// file, never its content, and ends as every refusal of the design does.
#[derive(Debug, thiserror::Error)]
pub enum SettingsProblem {
    /// The file is not valid JSON or JSONC. It was left as it is.
    #[error(
        "The settings file '{path}' is not valid JSON (line {line}, column {column}); \
         correct it by hand and run the installer again. Nothing was changed."
    )]
    Invalid {
        /// The file.
        path: PathBuf,
        /// The 1-based line of the problem.
        line: usize,
        /// The 1-based column of the problem.
        column: usize,
    },
    /// The file holds JSON, but no object. The server refuses it as well.
    #[error(
        "The settings file '{path}' does not hold a JSON object; correct it by hand and \
         run the installer again. Nothing was changed."
    )]
    NotAnObject {
        /// The file.
        path: PathBuf,
    },
    /// The file holds something other than text or `null` at one of the keys
    /// the installer asks about. The server refuses it as well.
    #[error(
        "The settings file '{path}' holds a value that is not text at '{key}'; correct it \
         by hand and run the installer again. Nothing was changed."
    )]
    NotText {
        /// The file.
        path: PathBuf,
        /// The key, one of the names this module writes.
        key: &'static str,
    },
    /// The file could not be read.
    #[error("The settings file '{path}' could not be read: {source} Nothing was changed.")]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The error of the system.
        #[source]
        source: io::Error,
    },
    /// An edit did not give text that parses. Nothing is written on it.
    #[error("The settings file '{path}' could not be edited. Nothing was changed.")]
    Uneditable {
        /// The file.
        path: PathBuf,
    },
}

/// The note of criterion 10.3 for the settings file at `path`: `Some` when its
/// mode lets anyone but the owner read or write it, else `None`.
///
/// On Windows the answer is always `None`: the access list of the file is
/// replaced with the one of the owner on every change. Ask before the change
/// is applied and show the text after the write: once the file is written, it
/// is for the owner only and there is nothing to say.
pub fn permissions_note(path: &Path) -> Option<&'static str> {
    open_to_others(path).then_some(PERMISSIONS_NOTE)
}

/// Whether the mode of the file lets anyone but the owner read or write it.
#[cfg(unix)]
fn open_to_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o066 != 0)
}

/// Windows has no mode: the access list is replaced on every change.
#[cfg(not(unix))]
fn open_to_others(_path: &Path) -> bool {
    false
}

/// The keys the installer owns in the settings file at `path`.
///
/// A missing file gives a [`Current`] without a value: nothing is set yet.
///
/// # Errors
///
/// [`SettingsProblem::Unreadable`] when the file cannot be read,
/// [`SettingsProblem::Invalid`] when it is not text that parses,
/// [`SettingsProblem::NotAnObject`] when it holds no JSON object, and
/// [`SettingsProblem::NotText`] when one of these keys holds something other
/// than text or `null`.
pub fn read(path: &Path) -> Result<Current, SettingsProblem> {
    let Some(bytes) = read_bytes(path)? else {
        return Ok(Current::default());
    };
    let text = text_of(&bytes, path)?;
    check_object(text, path)?;
    Ok(Current {
        ragflow_base_url: text_at(text, BASE_URL, path)?,
        ragflow_api_key: text_at(text, RAGFLOW_KEY, path)?,
        cf_access_client_id: text_at(text, CF_CLIENT_ID, path)?,
        cf_access_client_secret: text_at(text, CF_CLIENT_SECRET, path)?,
        provider: text_at(text, PROVIDER, path)?,
        model: text_at(text, MODEL, path)?,
        api_base: text_at(text, API_BASE, path)?,
        openai_api_key: text_at(text, OPENAI_KEY, path)?,
        openrouter_api_key: text_at(text, OPENROUTER_KEY, path)?,
    })
}

/// The one change that writes what the user `entered` into the settings file
/// at `path`.
///
/// A missing file is added as a new JSON object; an existing file is edited
/// key by key. The change is for the owner only and its diff is hidden, and it
/// is given even when no key changes, because the installer writes the file
/// again with the rights of the owner alone (criterion 10.3).
///
/// # Errors
///
/// [`SettingsProblem`] when the file cannot be read, does not parse or holds
/// no JSON object. Nothing is written then.
pub fn plan_change(path: &Path, entered: &Entered) -> Result<Change, SettingsProblem> {
    match read_bytes(path)? {
        None => Ok(new_file(path, entered)),
        Some(before) => edited_file(path, entered, before),
    }
}

/// One key and what is done to it: `None` leaves it, `Some("")` removes it,
/// and any other text is set.
type Edit = (&'static str, Option<String>);

/// The change that adds the file: a pretty JSON object, with two spaces, LF
/// and a final newline, holding the keys that have a value, in their order.
fn new_file(path: &Path, entered: &Entered) -> Change {
    let mut text = String::from("{");
    let mut written = 0usize;
    for (key, value) in edits(entered, None) {
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            continue;
        };
        if written > 0 {
            text.push(',');
        }
        // The text of a JSON string, with the escapes `serde_json` writes.
        text.push_str("\n  ");
        text.push_str(&Value::String(key.to_owned()).to_string());
        text.push_str(": ");
        text.push_str(&Value::String(value).to_string());
        written += 1;
    }
    if written > 0 {
        text.push('\n');
    }
    text.push_str("}\n");
    let summary = format!(
        "the settings file {}: {}",
        path.display(),
        count(written, "key")
    );
    change(path, Action::Add, None, text.into_bytes(), summary)
}

/// The change that edits the file `before` holds, key by key.
fn edited_file(path: &Path, entered: &Entered, before: Vec<u8>) -> Result<Change, SettingsProblem> {
    let text = text_of(&before, path)?;
    check_object(text, path)?;
    let mut current = text.to_owned();
    let mut changed = 0usize;
    for (key, value) in edits(entered, lone_cloudflare_value(text, entered, path)?) {
        let Some(next) = applied(&current, key, value.as_deref(), path)? else {
            continue;
        };
        if next != current {
            changed += 1;
        }
        current = next;
    }
    let summary = if changed == 0 {
        format!("the settings file {}: no key changed", path.display())
    } else {
        format!(
            "the settings file {}: {} changed",
            path.display(),
            count(changed, "key")
        )
    };
    Ok(change(
        path,
        Action::Update,
        Some(before),
        current.into_bytes(),
        summary,
    ))
}

/// The change of the settings file: a whole file of the install, for the
/// owner only and with a hidden diff.
fn change(
    path: &Path,
    action: Action,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    summary: String,
) -> Change {
    Change {
        scope: Scope::Install,
        target: Target::File {
            file: path.to_path_buf(),
        },
        file: path.to_path_buf(),
        action,
        before,
        after: Some(after),
        owner_only: true,
        hide_diff: true,
        missing_parents: None,
        summary,
    }
}

/// The keys in the order they are written, with what is done to each.
fn edits(entered: &Entered, lone: Option<&'static str>) -> Vec<Edit> {
    let (client_id, client_secret) = cloudflare(entered);
    let mut edits = vec![
        (BASE_URL, non_empty(&entered.ragflow_base_url)),
        (RAGFLOW_KEY, non_empty(&entered.ragflow_api_key)),
        (CF_CLIENT_ID, client_id),
        (CF_CLIENT_SECRET, client_secret),
        (PROVIDER, entered.provider.clone()),
        (MODEL, entered.model.clone()),
        (API_BASE, entered.api_base.clone()),
    ];
    if let Some(key) = &entered.provider_key {
        edits.push((key.setting(), Some(key.value().to_owned())));
    }
    if let Some(key) = lone
        && let Some((_, value)) = edits.iter_mut().find(|(name, _)| *name == key)
    {
        *value = Some(String::new());
    }
    edits
}

/// What is done with the two Cloudflare values, the client id and the secret.
fn cloudflare(entered: &Entered) -> (Option<String>, Option<String>) {
    match entered.cf_access.as_ref() {
        // Both given: both are written.
        Some((id, secret)) if !id.is_empty() && !secret.is_empty() => {
            (Some(id.clone()), Some(secret.clone()))
        }
        // Both empty: both are removed, as an empty text removes any other key.
        Some((id, secret)) if id.is_empty() && secret.is_empty() => {
            (Some(String::new()), Some(String::new()))
        }
        // `None`, or one text missing: not entered.
        _ => (None, None),
    }
}

/// The one Cloudflare value a file holds while none were entered: it is
/// removed, because the values are written only together (criterion 2.2).
fn lone_cloudflare_value(
    text: &str,
    entered: &Entered,
    path: &Path,
) -> Result<Option<&'static str>, SettingsProblem> {
    if cloudflare(entered) != (None, None) {
        return Ok(None);
    }
    Ok(
        match (
            present(text, CF_CLIENT_ID, path)?,
            present(text, CF_CLIENT_SECRET, path)?,
        ) {
            (true, false) => Some(CF_CLIENT_ID),
            (false, true) => Some(CF_CLIENT_SECRET),
            _ => None,
        },
    )
}

/// The text after the edit of one key, or `None` when the key is left as it
/// is.
fn applied(
    current: &str,
    key: &'static str,
    value: Option<&str>,
    path: &Path,
) -> Result<Option<String>, SettingsProblem> {
    match value {
        None => Ok(None),
        Some("") => json::remove(current, &[key])
            .map(Some)
            .map_err(|error| edit_problem(error, path)),
        Some(text) => json::set(current, &[key], &Value::String(text.to_owned()))
            .map(Some)
            .map_err(|error| edit_problem(error, path)),
    }
}

/// The text when it is not empty. The address and the key of RAGFlow are never
/// removed, so an empty one is no value.
fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

/// The bytes of the file at `path`, or `None` when there is no file: the same
/// cases in which the check of the plan sees none.
fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, SettingsProblem> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(source) => Err(SettingsProblem::Unreadable {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The bytes as text. Bytes that are not UTF-8 are refused like a file that
/// does not parse, at the line and the column where they begin.
fn text_of<'a>(bytes: &'a [u8], path: &Path) -> Result<&'a str, SettingsProblem> {
    std::str::from_utf8(bytes).map_err(|error| {
        let (line, column) = position(bytes, error.valid_up_to());
        SettingsProblem::Invalid {
            path: path.to_path_buf(),
            line,
            column,
        }
    })
}

/// The 1-based line and the 1-based byte column of the byte at `index`.
fn position(bytes: &[u8], index: usize) -> (usize, usize) {
    let before = &bytes[..index];
    let line = before.iter().filter(|&&byte| byte == b'\n').count() + 1;
    let column = index
        - before
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |start| start + 1)
        + 1;
    (line, column)
}

/// Refuses a file that does not parse, with its line and its column, or that
/// holds no JSON object. A document without a value (no bytes, a byte order
/// mark, whitespace, comments only) is accepted: it gets an object with its
/// first key.
fn check_object(text: &str, path: &Path) -> Result<(), SettingsProblem> {
    match json::get(text, &[]) {
        Ok(None | Some(Value::Object(_))) => Ok(()),
        Ok(Some(_)) => Err(SettingsProblem::NotAnObject {
            path: path.to_path_buf(),
        }),
        Err(error) => Err(edit_problem(error, path)),
    }
}

/// The text the file holds at `key`: `None` when the key is absent, `Some("")`
/// for `null`. Anything else is refused: the server refuses it as well.
fn text_at(text: &str, key: &'static str, path: &Path) -> Result<Option<String>, SettingsProblem> {
    match json::get(text, &[key]) {
        Ok(None) => Ok(None),
        Ok(Some(Value::String(text))) => Ok(Some(text)),
        Ok(Some(Value::Null)) => Ok(Some(String::new())),
        Ok(Some(_)) | Err(JsonEditError::UnsupportedNumber) => Err(SettingsProblem::NotText {
            path: path.to_path_buf(),
            key,
        }),
        Err(error) => Err(edit_problem(error, path)),
    }
}

/// Whether the file holds `key`, whatever its value.
fn present(text: &str, key: &'static str, path: &Path) -> Result<bool, SettingsProblem> {
    text_at(text, key, path).map(|value| value.is_some())
}

/// The refusal for an error of `edit::json`: a position for a file that does
/// not parse, and never the content of the file.
fn edit_problem(error: JsonEditError, path: &Path) -> SettingsProblem {
    match error {
        JsonEditError::Parse { line, column, .. } => SettingsProblem::Invalid {
            path: path.to_path_buf(),
            line,
            column,
        },
        JsonEditError::RootNotObject => SettingsProblem::NotAnObject {
            path: path.to_path_buf(),
        },
        JsonEditError::InvalidOutput { .. }
        | JsonEditError::EmptyPath
        | JsonEditError::NotAnObject { .. }
        | JsonEditError::NotAnArray
        | JsonEditError::UnsupportedNumber => SettingsProblem::Uneditable {
            path: path.to_path_buf(),
        },
    }
}

/// `1 key` or `5 keys`, for the noun given.
fn count(number: usize, noun: &str) -> String {
    if number == 1 {
        format!("1 {noun}")
    } else {
        format!("{number} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    //! The settings file (task 3.1), on temporary folders only: a missing
    //! file, the file of a user with a comment, a byte order mark and CRLF, a
    //! key without a value, a file that does not parse, and no key in any text.

    use serde_json::Value;

    use super::*;
    use crate::setup::edit::json::JsonEditError;
    #[cfg(windows)]
    use crate::setup::fsx;
    use crate::setup::plan::tests::{assert_record_matches_disk, env, outcome, plan};
    use crate::setup::plan::{HIDDEN_DIFF, Outcome, Skip};
    use crate::setup::plan_apply::apply;
    use crate::setup::record::InstallRecord;

    /// The address of RAGFlow in the tests.
    const ADDRESS: &str = "https://ragflow.example.test";

    /// The key of RAGFlow in the tests: never a real one.
    const KEY: &str = "ragflow-test-0123456789";

    /// The client id of Cloudflare Access in the tests.
    const CLIENT_ID: &str = "cf-test-client";

    /// The secret of Cloudflare Access in the tests.
    const SECRET: &str = "cf-test-secret-0123456789";

    /// The model of query deepening in the tests.
    const MODEL_NAME: &str = "openai/gpt-4o-mini";

    /// The key of OpenAI in the tests.
    const OPENAI_TEXT: &str = "sk-test-openai-0123456789";

    /// The key of OpenRouter in the tests.
    const OPENROUTER_TEXT: &str = "sk-or-v1-test-0123456789";

    /// The API base of an endpoint of the user's own in the tests.
    const OWN_BASE: &str = "https://llm.example.test/v1";

    /// The keys of the tests, which no text of the module may contain: none
    /// of them is real.
    const SECRETS: [&str; 5] = [KEY, CLIENT_ID, SECRET, OPENAI_TEXT, OPENROUTER_TEXT];

    /// A new file with every key, line by line, as [`plan_change`] writes it.
    const EVERYTHING: [&str; 10] = [
        "{",
        "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\",",
        "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
        "  \"CF_ACCESS_CLIENT_ID\": \"cf-test-client\",",
        "  \"CF_ACCESS_CLIENT_SECRET\": \"cf-test-secret-0123456789\",",
        "  \"PROVIDER\": \"openrouter\",",
        "  \"DSPY_MODEL\": \"openai/gpt-4o-mini\",",
        "  \"LLM_BASE_URL\": \"https://llm.example.test/v1\",",
        "  \"OPENROUTER_API_KEY\": \"sk-or-v1-test-0123456789\"",
        "}",
    ];

    /// The file of a user: a comment, a key the installer does not know, and
    /// its keys in another order than the one the installer writes.
    const MINE: [&str; 13] = [
        "// the settings of my server",
        "{",
        "  // where RAGFlow is",
        "  \"RAGFLOW_BASE_URL\": \"http://old.example.test\", // old address",
        "  \"theme\": \"dark\",",
        "  \"RAGFLOW_DEFAULT_RERANK\": \"bge\",",
        "  \"DSPY_MODEL\": \"old-model\",",
        "  \"CF_ACCESS_CLIENT_SECRET\": \"old-cf-secret\",",
        "  \"RAGFLOW_API_KEY\": \"old-ragflow-key\",",
        "  \"OPENROUTER_API_KEY\": \"sk-or-v1-old\",",
        "  \"LLM_BASE_URL\": \"\",",
        "  \"PROVIDER\": \"openrouter\"",
        "}",
    ];

    /// `MINE` after the change of the test: the address, the key of RAGFlow
    /// and the key of OpenRouter are replaced, the lone Cloudflare secret and
    /// the model are gone, and every other byte is where it was.
    const MINE_AFTER: [&str; 11] = [
        "// the settings of my server",
        "{",
        "  // where RAGFlow is",
        "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\", // old address",
        "  \"theme\": \"dark\",",
        "  \"RAGFLOW_DEFAULT_RERANK\": \"bge\",",
        "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
        "  \"OPENROUTER_API_KEY\": \"sk-or-v1-test-0123456789\",",
        "  \"LLM_BASE_URL\": \"\",",
        "  \"PROVIDER\": \"openrouter\"",
        "}",
    ];

    /// A file with what the server needs, a provider, a model and a base.
    const FOUR: [&str; 7] = [
        "{",
        "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\",",
        "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
        "  \"PROVIDER\": \"openai\",",
        "  \"DSPY_MODEL\": \"m\",",
        "  \"LLM_BASE_URL\": \"x\"",
        "}",
    ];

    /// Everything entered, for OpenRouter and an endpoint of the user's own.
    fn everything() -> Entered {
        Entered {
            ragflow_base_url: ADDRESS.to_owned(),
            ragflow_api_key: KEY.to_owned(),
            cf_access: Some((CLIENT_ID.to_owned(), SECRET.to_owned())),
            provider: Some("openrouter".to_owned()),
            model: Some(MODEL_NAME.to_owned()),
            api_base: Some(OWN_BASE.to_owned()),
            provider_key: Some(ProviderKey::Openrouter(OPENROUTER_TEXT.to_owned())),
        }
    }

    /// Only what the server needs.
    fn required_only() -> Entered {
        Entered {
            ragflow_base_url: ADDRESS.to_owned(),
            ragflow_api_key: KEY.to_owned(),
            cf_access: None,
            provider: None,
            model: None,
            api_base: None,
            provider_key: None,
        }
    }

    /// The settings file of a temporary folder.
    fn settings_file(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("config.json")
    }

    /// The lines joined with LF, the last one followed by LF too.
    fn lf(lines: &[&str]) -> String {
        let mut text = lines.join("\n");
        text.push('\n');
        text
    }

    /// The lines as a file with CRLF endings.
    fn crlf(lines: &[&str]) -> String {
        lf(lines).replace('\n', "\r\n")
    }

    /// The bytes of a change as text; anything else is a mistake of the test.
    fn text(bytes: &Option<Vec<u8>>) -> String {
        String::from_utf8(bytes.clone().expect("bytes")).expect("UTF-8")
    }

    /// The line of the review screen for the file at `path`.
    fn summary(path: &Path, what: &str) -> String {
        format!("the settings file {}: {what}", path.display())
    }

    /// Whether the edited `text` still holds `key`.
    fn holds(text: &str, key: &str) -> bool {
        json::get(text, &[key]).unwrap().is_some()
    }

    /// The file can be read by its owner alone (criterion 10.1).
    fn owner_only(path: &Path) {
        #[cfg(windows)]
        fsx::tests::windows::assert_current_user_only(path);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_missing_file_is_added_with_the_keys_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let change = plan_change(&path, &everything()).unwrap();
        assert_eq!(change.action, Action::Add);
        assert_eq!(change.before, None);
        assert_eq!(text(&change.after), lf(&EVERYTHING));
        assert!(change.owner_only, "for the owner only (criterion 10.1)");
        assert!(change.hide_diff, "never a diff of the keys (criterion 5.4)");
        assert_eq!(change.diff(), HIDDEN_DIFF);
        assert_eq!(change.scope, Scope::Install);
        assert_eq!(change.target, Target::File { file: path.clone() });
        assert_eq!(change.file, path);
        assert_eq!(change.missing_parents, None);
        assert_eq!(change.summary, summary(&path, "8 keys"));
        assert!(!path.exists(), "the plan writes nothing");
    }

    #[test]
    fn the_new_file_is_pretty_json_with_a_final_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let after = plan_change(&path, &everything()).unwrap().after.unwrap();
        assert!(after.starts_with(b"{\n  \"RAGFLOW_BASE_URL\""));
        assert!(after.ends_with(b"\n"));
        assert!(!after.contains(&b'\r'));
        let value: Value = serde_json::from_slice(&after).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "RAGFLOW_BASE_URL",
                "RAGFLOW_API_KEY",
                "CF_ACCESS_CLIENT_ID",
                "CF_ACCESS_CLIENT_SECRET",
                "PROVIDER",
                "DSPY_MODEL",
                "LLM_BASE_URL",
                "OPENROUTER_API_KEY",
            ]
        );
    }

    #[test]
    fn a_new_file_has_no_empty_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let mut entered = required_only();
        // One Cloudflare text is missing and the model is empty: neither is written.
        entered.cf_access = Some((String::new(), SECRET.to_owned()));
        entered.model = Some(String::new());
        entered.provider_key = Some(ProviderKey::Openai(OPENAI_TEXT.to_owned()));
        let change = plan_change(&path, &entered).unwrap();
        assert_eq!(
            text(&change.after),
            lf(&[
                "{",
                "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\",",
                "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
                "  \"OPENAI_API_KEY\": \"sk-test-openai-0123456789\"",
                "}",
            ])
        );
        assert_eq!(change.summary, summary(&path, "3 keys"));
    }

    #[test]
    fn nothing_entered_makes_an_empty_object() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let entered = Entered {
            ragflow_base_url: String::new(),
            ragflow_api_key: String::new(),
            cf_access: Some((String::new(), String::new())),
            provider: Some(String::new()),
            model: None,
            api_base: Some(String::new()),
            provider_key: Some(ProviderKey::Openrouter(String::new())),
        };
        let change = plan_change(&path, &entered).unwrap();
        assert_eq!(text(&change.after), "{}\n");
        assert_eq!(change.summary, summary(&path, "0 keys"));
    }

    #[test]
    fn a_value_with_quotes_and_line_breaks_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let odd = "a \"quoted\" \\ text\nwith a tab\tand \u{e9}";
        let mut entered = required_only();
        entered.model = Some(odd.to_owned());
        let new = plan_change(&path, &entered).unwrap().after.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&new).unwrap()["DSPY_MODEL"],
            odd
        );
        std::fs::write(&path, "{}\n").unwrap();
        let edited = plan_change(&path, &entered).unwrap().after.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&edited).unwrap()["DSPY_MODEL"],
            odd
        );
    }

    #[test]
    fn an_existing_file_keeps_its_comment_its_bom_and_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let before = format!("\u{feff}{}", crlf(&MINE));
        std::fs::write(&path, &before).unwrap();
        let mut entered = everything();
        // The provider is entered as the file holds it: that key does not change.
        entered.cf_access = None;
        entered.model = Some(String::new());
        entered.api_base = None;
        let change = plan_change(&path, &entered).unwrap();
        let after = text(&change.after);
        assert_eq!(after, format!("\u{feff}{}", crlf(&MINE_AFTER)));
        assert_eq!(change.action, Action::Update);
        assert_eq!(change.before.as_deref(), Some(before.as_bytes()));
        assert!(after.starts_with('\u{feff}'));
        assert!(
            !after.replace("\r\n", "").contains('\n'),
            "a bare LF in {after:?}"
        );
        assert_eq!(change.summary, summary(&path, "5 keys changed"));
        assert!(change.owner_only && change.hide_diff);
        assert_eq!(change.diff(), HIDDEN_DIFF);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "the plan writes nothing"
        );
    }

    #[test]
    fn a_key_without_a_value_is_left_and_an_empty_one_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        std::fs::write(&path, lf(&FOUR)).unwrap();
        let mut entered = required_only();
        entered.provider = None;
        entered.model = Some(String::new());
        entered.api_base = None;
        let change = plan_change(&path, &entered).unwrap();
        assert_eq!(
            text(&change.after),
            lf(&[
                "{",
                "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\",",
                "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
                "  \"PROVIDER\": \"openai\",",
                "  \"LLM_BASE_URL\": \"x\"",
                "}",
            ])
        );
        assert_eq!(change.summary, summary(&path, "1 key changed"));
        assert_eq!(change.before.as_deref(), Some(lf(&FOUR).as_bytes()));
    }

    #[test]
    fn a_lone_cloudflare_value_is_removed_when_none_are_entered() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let (id, secret) = ("CF_ACCESS_CLIENT_ID", "CF_ACCESS_CLIENT_SECRET");
        let cases: [(&str, bool, bool); 6] = [
            ("{\"theme\": \"dark\"}", false, false),
            (
                "{\"theme\": \"dark\", \"CF_ACCESS_CLIENT_SECRET\": \"s\"}",
                false,
                false,
            ),
            ("{\"CF_ACCESS_CLIENT_ID\": \"c\"}", false, false),
            (
                "{\"CF_ACCESS_CLIENT_ID\": \"c\", \"CF_ACCESS_CLIENT_SECRET\": \"s\"}",
                true,
                true,
            ),
            // Both keys are there, one with an empty value: that is no lone key.
            (
                "{\"CF_ACCESS_CLIENT_ID\": \"c\", \"CF_ACCESS_CLIENT_SECRET\": \"\"}",
                true,
                true,
            ),
            ("{\"CF_ACCESS_CLIENT_ID\": null}", false, false),
        ];
        for (file, id_stays, secret_stays) in cases {
            std::fs::write(&path, file).unwrap();
            let after = text(&plan_change(&path, &required_only()).unwrap().after);
            assert_eq!(
                (holds(&after, id), holds(&after, secret)),
                (id_stays, secret_stays),
                "{file} gave {after}"
            );
            assert_eq!(
                after.contains("\"theme\": \"dark\""),
                file.contains("\"theme\""),
                "{file} gave {after}"
            );
        }
        // A pair with one text missing counts as none.
        let mut half = required_only();
        half.cf_access = Some((String::new(), SECRET.to_owned()));
        std::fs::write(&path, "{\"CF_ACCESS_CLIENT_ID\": \"c\"}").unwrap();
        assert!(!holds(&text(&plan_change(&path, &half).unwrap().after), id));
        // Both empty: both are removed.
        let mut clear = required_only();
        clear.cf_access = Some((String::new(), String::new()));
        std::fs::write(
            &path,
            "{\"CF_ACCESS_CLIENT_ID\": \"c\", \"CF_ACCESS_CLIENT_SECRET\": \"s\"}",
        )
        .unwrap();
        let after = text(&plan_change(&path, &clear).unwrap().after);
        assert!(!holds(&after, id) && !holds(&after, secret));
        // Both given: both are written, whichever the file held.
        let mut both = required_only();
        both.cf_access = Some((CLIENT_ID.to_owned(), SECRET.to_owned()));
        std::fs::write(&path, "{\"CF_ACCESS_CLIENT_SECRET\": \"old\"}").unwrap();
        let after = text(&plan_change(&path, &both).unwrap().after);
        assert_eq!(
            json::get(&after, &[id]).unwrap(),
            Some(Value::String(CLIENT_ID.to_owned()))
        );
        assert_eq!(
            json::get(&after, &[secret]).unwrap(),
            Some(Value::String(SECRET.to_owned()))
        );
    }

    #[test]
    fn a_file_that_does_not_parse_is_left_alone_with_its_line_and_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        // No colon after the second key.
        let broken = "{\n  \"RAGFLOW_BASE_URL\": \"x\",\n  \"RAGFLOW_API_KEY\" \"SECRET\"\n}\n";
        std::fs::write(&path, broken).unwrap();
        let Err(JsonEditError::Parse { line, column, .. }) = json::dialect(broken) else {
            panic!("the file does not parse")
        };
        assert_eq!((line, column), (3, 21));
        let problem = plan_change(&path, &everything()).unwrap_err();
        let SettingsProblem::Invalid {
            path: found,
            line: found_line,
            column: found_column,
        } = &problem
        else {
            panic!("a file that does not parse, not {problem}")
        };
        assert_eq!(
            (found.as_path(), *found_line, *found_column),
            (path.as_path(), line, column)
        );
        let message = problem.to_string();
        assert!(message.ends_with("Nothing was changed."));
        assert!(message.contains(&format!("line {line}, column {column}")));
        assert!(!message.contains("SECRET"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        // The file is checked even when nothing is entered.
        let nothing = Entered {
            ragflow_base_url: String::new(),
            ragflow_api_key: String::new(),
            ..required_only()
        };
        assert!(matches!(
            plan_change(&path, &nothing),
            Err(SettingsProblem::Invalid { .. })
        ));
        assert!(matches!(read(&path), Err(SettingsProblem::Invalid { .. })));
    }

    #[test]
    fn no_debug_output_and_no_summary_holds_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let change = plan_change(&path, &everything()).unwrap();
        let key = ProviderKey::Openrouter(OPENROUTER_TEXT.to_owned());
        let current = Current {
            ragflow_api_key: Some(KEY.to_owned()),
            cf_access_client_id: Some(CLIENT_ID.to_owned()),
            cf_access_client_secret: Some(SECRET.to_owned()),
            openai_api_key: Some(OPENAI_TEXT.to_owned()),
            openrouter_api_key: Some(OPENROUTER_TEXT.to_owned()),
            ..Current::default()
        };
        std::fs::write(&path, format!("{{\"RAGFLOW_API_KEY\": \"{KEY}\"")).unwrap();
        let problem = read(&path).unwrap_err();
        let shown = [
            format!("{:?}", everything()),
            format!("{key:?}"),
            format!("{current:?}"),
            format!("{change:?}"),
            change.summary.clone(),
            format!("{problem:?}"),
            problem.to_string(),
        ];
        for shown in &shown {
            for secret in SECRETS {
                assert!(!shown.contains(secret), "{shown}");
            }
        }
        // What is said is whether a key is set.
        let debug = format!("{:?}", everything());
        assert!(debug.contains("ragflow_api_key: set, cf_access: set"));
        assert!(debug.contains("provider_key: set"));
        assert!(format!("{key:?}").contains("key: set"));
        assert!(format!("{current:?}").contains("ragflow_api_key: set"));
        let bare = Entered {
            ragflow_api_key: String::new(),
            cf_access: None,
            provider_key: Some(ProviderKey::Openai(String::new())),
            ..everything()
        };
        assert_eq!(format!("{bare:?}").matches("not set").count(), 3);
        assert_eq!(
            format!("{:?}", ProviderKey::Openai(String::new())),
            "ProviderKey { setting: \"OPENAI_API_KEY\", key: not set }"
        );
        // The summary names the file and a count: no key, no address, no model.
        assert_eq!(change.summary, summary(&path, "8 keys"));
        for value in [ADDRESS, MODEL_NAME, OWN_BASE, "openrouter", "RAGFLOW"] {
            assert!(!change.summary.contains(value), "{}", change.summary);
        }
    }

    /// The file of a user as `read` sees it: a comment, a key the installer
    /// does not know, a `null` and an empty key.
    const WITH_COMMENT: [&str; 13] = [
        "// mine",
        "{",
        "  \"theme\": \"dark\",",
        "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\", // here",
        "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
        "  \"CF_ACCESS_CLIENT_ID\": \"cf-test-client\",",
        "  \"CF_ACCESS_CLIENT_SECRET\": \"cf-test-secret-0123456789\",",
        "  \"PROVIDER\": \"openrouter\",",
        "  \"DSPY_MODEL\": \"openai/gpt-4o-mini\",",
        "  \"LLM_BASE_URL\": null,",
        "  \"OPENAI_API_KEY\": \"\",",
        "  \"OPENROUTER_API_KEY\": \"sk-or-v1-test-0123456789\",",
        "}",
    ];

    #[test]
    fn read_gives_the_keys_the_installer_owns_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        assert_eq!(read(&path).unwrap(), Current::default());
        std::fs::write(&path, format!("\u{feff}{}", crlf(&WITH_COMMENT))).unwrap();
        let current = read(&path).unwrap();
        assert_eq!(
            current,
            Current {
                ragflow_base_url: Some(ADDRESS.to_owned()),
                ragflow_api_key: Some(KEY.to_owned()),
                cf_access_client_id: Some(CLIENT_ID.to_owned()),
                cf_access_client_secret: Some(SECRET.to_owned()),
                provider: Some("openrouter".to_owned()),
                model: Some(MODEL_NAME.to_owned()),
                // The server reads `null` and an empty text as no value.
                api_base: Some(String::new()),
                openai_api_key: Some(String::new()),
                openrouter_api_key: Some(OPENROUTER_TEXT.to_owned()),
            }
        );
    }

    #[test]
    fn a_key_that_is_not_text_is_named_by_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        std::fs::write(&path, "{\n  \"theme\": 1,\n  \"DSPY_MODEL\": 5\n}\n").unwrap();
        let problem = read(&path).unwrap_err();
        assert!(matches!(
            &problem,
            SettingsProblem::NotText { path: found, key: "DSPY_MODEL" } if found == &path
        ));
        let message = problem.to_string();
        assert!(message.contains("'DSPY_MODEL'") && message.ends_with("Nothing was changed."));
        // A key the installer does not ask about may hold anything.
        std::fs::write(&path, "{\n  \"theme\": 1\n}\n").unwrap();
        assert_eq!(read(&path).unwrap(), Current::default());
    }

    #[test]
    fn a_file_without_an_object_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        for file in ["[]", "\"settings\"", "3", "// nothing\nnull"] {
            std::fs::write(&path, file).unwrap();
            let problem = plan_change(&path, &everything()).unwrap_err();
            assert!(
                matches!(&problem, SettingsProblem::NotAnObject { path: found } if found == &path),
                "{file}: {problem}"
            );
            assert!(problem.to_string().contains("does not hold a JSON object"));
            assert!(problem.to_string().ends_with("Nothing was changed."));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), file);
            assert!(matches!(
                read(&path),
                Err(SettingsProblem::NotAnObject { .. })
            ));
        }
    }

    #[test]
    fn bytes_that_are_not_text_give_their_line_and_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        std::fs::write(&path, b"{\n  \"a\": \xff\"\n}\n").unwrap();
        for problem in [
            plan_change(&path, &everything()).unwrap_err(),
            read(&path).unwrap_err(),
        ] {
            let SettingsProblem::Invalid { line, column, .. } = problem else {
                panic!("bytes that are not text")
            };
            // Line 2, after `  "a": `: the eighth byte of the line.
            assert_eq!((line, column), (2, 8));
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"{\n  \"a\": \xff\"\n}\n");
    }

    #[test]
    fn a_directory_in_place_of_the_file_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        std::fs::create_dir(&path).unwrap();
        for problem in [
            plan_change(&path, &everything()).unwrap_err(),
            read(&path).unwrap_err(),
        ] {
            let SettingsProblem::Unreadable {
                path: found,
                source,
            } = &problem
            else {
                panic!("an unreadable file, not {problem}")
            };
            assert_eq!(found, &path);
            assert!(std::error::Error::source(&problem).is_some());
            let message = problem.to_string();
            assert!(message.contains(&source.to_string()), "{message}");
            assert!(message.ends_with("Nothing was changed."));
        }
        assert!(path.is_dir());
    }

    #[test]
    fn an_empty_file_gets_an_object() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        // A document without a value, with and without a byte order mark.
        let empty: [(&str, bool); 4] = [
            ("", false),
            ("\u{feff}", true),
            ("\n\n", false),
            ("// nothing yet\n", false),
        ];
        for (empty, bom) in empty {
            std::fs::write(&path, empty).unwrap();
            let change = plan_change(&path, &required_only()).unwrap();
            assert_eq!(change.action, Action::Update, "{empty:?}");
            assert_eq!(change.before.as_deref(), Some(empty.as_bytes()));
            let after = text(&change.after);
            assert_eq!(after.starts_with('\u{feff}'), bom, "{after:?}");
            assert_eq!(
                json::get(&after, &[BASE_URL]).unwrap(),
                Some(Value::String(ADDRESS.to_owned()))
            );
            assert_eq!(
                json::get(&after, &[RAGFLOW_KEY]).unwrap(),
                Some(Value::String(KEY.to_owned()))
            );
            assert_eq!(change.summary, summary(&path, "2 keys changed"));
        }
    }

    #[test]
    fn an_unchanged_file_is_still_a_change_for_the_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        std::fs::write(&path, lf(&EVERYTHING)).unwrap();
        // What `read` gives, entered again, changes no key.
        let current = read(&path).unwrap();
        let entered = Entered {
            ragflow_base_url: current.ragflow_base_url.unwrap_or_default(),
            ragflow_api_key: current.ragflow_api_key.unwrap_or_default(),
            cf_access: Some((
                current.cf_access_client_id.unwrap_or_default(),
                current.cf_access_client_secret.unwrap_or_default(),
            )),
            provider: current.provider,
            model: current.model,
            api_base: current.api_base,
            provider_key: current.openrouter_api_key.map(ProviderKey::Openrouter),
        };
        assert_eq!(entered, everything());
        let change = plan_change(&path, &entered).unwrap();
        assert_eq!(change.action, Action::Update);
        assert_eq!(change.before.as_deref(), Some(lf(&EVERYTHING).as_bytes()));
        assert_eq!(change.after, change.before);
        assert!(change.owner_only && change.hide_diff);
        assert_eq!(change.diff(), HIDDEN_DIFF);
        assert_eq!(change.summary, summary(&path, "no key changed"));
    }

    #[test]
    fn the_key_of_the_other_provider_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let key = ProviderKey::Openrouter(OPENROUTER_TEXT.to_owned());
        assert_eq!(key.setting(), "OPENROUTER_API_KEY");
        assert_eq!(key.value(), OPENROUTER_TEXT);
        assert_eq!(
            ProviderKey::Openai(OPENAI_TEXT.to_owned()).setting(),
            "OPENAI_API_KEY"
        );
        std::fs::write(
            &path,
            format!("{{\n  \"OPENAI_API_KEY\": \"{OPENAI_TEXT}\"\n}}\n"),
        )
        .unwrap();
        let mut entered = required_only();
        entered.provider_key = Some(key);
        let change = plan_change(&path, &entered).unwrap();
        // The key of OpenAI stays where it was; the others follow in their order.
        assert_eq!(
            text(&change.after),
            format!(
                "{{\n  \"OPENAI_API_KEY\": \"{OPENAI_TEXT}\",\n  \"RAGFLOW_BASE_URL\": \"{ADDRESS}\",\n  \"RAGFLOW_API_KEY\": \"{KEY}\",\n  \"OPENROUTER_API_KEY\": \"{OPENROUTER_TEXT}\"\n}}\n"
            )
        );
        assert_eq!(change.summary, summary(&path, "3 keys changed"));
        // An empty key removes its own setting and no other.
        entered.provider_key = Some(ProviderKey::Openrouter(String::new()));
        std::fs::write(&path, format!("{{\n  \"OPENAI_API_KEY\": \"{OPENAI_TEXT}\",\n  \"OPENROUTER_API_KEY\": \"{OPENROUTER_TEXT}\"\n}}\n")).unwrap();
        let change = plan_change(&path, &entered).unwrap();
        assert_eq!(
            text(&change.after),
            format!(
                "{{\n  \"OPENAI_API_KEY\": \"{OPENAI_TEXT}\",\n  \"RAGFLOW_BASE_URL\": \"{ADDRESS}\",\n  \"RAGFLOW_API_KEY\": \"{KEY}\"\n}}\n"
            )
        );
        assert_eq!(change.summary, summary(&path, "3 keys changed"));
    }

    #[test]
    fn the_address_and_the_key_of_ragflow_are_never_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        let mut bare = Entered {
            ragflow_base_url: String::new(),
            ragflow_api_key: String::new(),
            ..required_only()
        };
        std::fs::write(&path, lf(&FOUR)).unwrap();
        let change = plan_change(&path, &bare).unwrap();
        assert_eq!(change.after, change.before);
        assert_eq!(change.summary, summary(&path, "no key changed"));
        // Another key changes; the two stay as they are.
        bare.model = Some(MODEL_NAME.to_owned());
        let change = plan_change(&path, &bare).unwrap();
        assert_eq!(
            text(&change.after),
            lf(&[
                "{",
                "  \"RAGFLOW_BASE_URL\": \"https://ragflow.example.test\",",
                "  \"RAGFLOW_API_KEY\": \"ragflow-test-0123456789\",",
                "  \"PROVIDER\": \"openai\",",
                "  \"DSPY_MODEL\": \"openai/gpt-4o-mini\",",
                "  \"LLM_BASE_URL\": \"x\"",
                "}",
            ])
        );
        assert_eq!(change.summary, summary(&path, "1 key changed"));
    }

    #[test]
    fn the_permissions_note_on_this_system() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_file(&dir);
        assert_eq!(permissions_note(&path), None, "there is no file");
        std::fs::write(&path, "{}\n").unwrap();
        // The access list of the file is replaced on every change: no note.
        #[cfg(windows)]
        assert_eq!(permissions_note(&path), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            const NOTE: &str =
                "The settings file could be read by other users; it is now for your user only.";
            let modes: [(u32, Option<&str>); 9] = [
                (0o600, None),
                (0o400, None),
                (0o611, None),
                (0o644, Some(NOTE)),
                (0o640, Some(NOTE)),
                (0o620, Some(NOTE)),
                (0o602, Some(NOTE)),
                (0o666, Some(NOTE)),
                (0o777, Some(NOTE)),
            ];
            for (mode, note) in modes {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(permissions_note(&path), note, "mode {mode:o}");
            }
        }
    }

    #[test]
    fn the_applied_change_leaves_a_file_for_the_owner_only() {
        let e = env();
        let path = e.root.join("config.json");
        let first = plan_change(&path, &everything()).unwrap();
        let mut record = InstallRecord::new();
        let report = apply(&plan(vec![first]), &e.store, &mut record);
        assert_eq!(
            outcome(&report, Scope::Install),
            &Outcome::Applied,
            "{report:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), lf(&EVERYTHING).as_bytes());
        owner_only(&path);
        assert_record_matches_disk(&e, &record);

        // Others could read the file (criterion 10.3): the note says so before
        // the write, and a run that changes no key narrows the file again.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(permissions_note(&path).is_some());
        }
        let again = plan_change(&path, &everything()).unwrap();
        assert_eq!(again.action, Action::Update);
        assert_eq!(again.summary, summary(&path, "no key changed"));
        let report = apply(&plan(vec![again]), &e.store, &mut record);
        assert_eq!(
            outcome(&report, Scope::Install),
            &Outcome::Applied,
            "{report:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), lf(&EVERYTHING).as_bytes());
        owner_only(&path);
        assert_eq!(permissions_note(&path), None);
        assert_record_matches_disk(&e, &record);
    }

    #[test]
    fn the_change_of_an_existing_file_is_checked_and_applied() {
        let e = env();
        let path = e.root.join("config.json");
        let before = format!("\u{feff}{}", crlf(&MINE));
        std::fs::write(&path, &before).unwrap();
        let mut entered = everything();
        entered.cf_access = None;
        entered.model = Some(String::new());
        entered.api_base = None;
        let change = plan_change(&path, &entered).unwrap();
        let mut record = InstallRecord::new();
        let report = apply(&plan(vec![change]), &e.store, &mut record);
        assert_eq!(
            outcome(&report, Scope::Install),
            &Outcome::Applied,
            "{report:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("\u{feff}{}", crlf(&MINE_AFTER))
        );
        owner_only(&path);
        assert_record_matches_disk(&e, &record);

        // A file that changed since the plan was made is not written.
        let change = plan_change(&path, &everything()).unwrap();
        std::fs::write(&path, "{}\n").unwrap();
        let report = apply(&plan(vec![change]), &e.store, &mut record);
        assert_eq!(
            outcome(&report, Scope::Install),
            &Outcome::Skipped(Skip::Stale { file: path.clone() })
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
    }
}
