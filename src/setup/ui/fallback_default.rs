//! The run of `ragflow-claude-mcp setup` without a terminal (task 7.4 of
//! the spec `.kiro/specs/agent-setup`; design.md §9 "The menu"; criterion
//! 5.7 and decision 9). Ported after mmhmem, `src/setup/ui/fallback_default.rs`
//! of that project (Apache-2.0): nobody can answer a question, so nothing is
//! asked and every result is a plain line.
//!
//! Only the install command gets here, with `setup --bootstrap <tag>`
//! ([`bootstrap`]): `run` answered every other run without a terminal before
//! anything was read. And it acts only when `RAGFLOW_BASE_URL` and
//! `RAGFLOW_API_KEY` are set in the environment of the process
//! ([`Environment`]): otherwise it prints [`text::NEEDS_TERMINAL`], the
//! command to run in a terminal window, changes nothing and gives the code
//! of a refusal. It never removes anything and never updates the program.
//!
//! The steps are those of the menu: [`Flow::begin`] with Install; the
//! settings answered from the environment, where a value that is not set
//! there keeps what the file holds ([`Environment::answers`]), on every run:
//! the server reads the variables before the file, so the file is brought in
//! line with them; [`Flow::leave_settings`], which tests the model;
//! [`Flow::leave_agents`]; [`Flow::confirm`]. Every detected agent is
//! installed (criterion 5.3), checked, and the progress is printed. When the
//! plan is empty, nothing is written, not even the record.
//!
//! Exit codes (criterion 5.9): that of the results; [`super::EXIT_ERROR`]
//! when the RAGFlow values are missing, when the flow refuses a value of the
//! environment (it says which), or when no agent was found; [`super::EXIT_OK`]
//! when everything is installed and current, and nothing changed.

use std::fmt;
use std::io::Write;

use super::fallback::{Console, Scripted, print_review};
use super::flow::{Field, Flow, HomeAction, ModelKind, Newest, Next};
use super::text;
use super::{Deps, EXIT_ERROR, EXIT_OK, SetupArgs};
use crate::config::{ProcessEnv, SettingsSource};

/// The settings the environment of the run holds (criterion 5.7): the
/// variables the server reads (design.md §2). The environment of the process
/// is read in [`Environment::from_process`] alone; every other function takes
/// the values as arguments, so a test never changes it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// `RAGFLOW_BASE_URL`.
    pub base_url: Option<String>,
    /// `RAGFLOW_API_KEY`.
    pub api_key: Option<String>,
    /// `CF_ACCESS_CLIENT_ID`.
    pub cf_client_id: Option<String>,
    /// `CF_ACCESS_CLIENT_SECRET`.
    pub cf_client_secret: Option<String>,
    /// `PROVIDER`.
    pub provider: Option<String>,
    /// `DSPY_MODEL`.
    pub model: Option<String>,
    /// `LLM_BASE_URL`.
    pub api_base: Option<String>,
    /// `OPENAI_API_KEY`.
    pub openai_key: Option<String>,
    /// `OPENROUTER_API_KEY`.
    pub openrouter_key: Option<String>,
}

/// The keys as `set` or `not set` (criterion 10.2): a key is never printed.
impl fmt::Debug for Environment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Environment")
            .field("base_url", &self.base_url)
            .field("api_key", &state(self.api_key.as_deref()))
            .field("cf_client_id", &state(self.cf_client_id.as_deref()))
            .field("cf_client_secret", &state(self.cf_client_secret.as_deref()))
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_base", &self.api_base)
            .field("openai_key", &state(self.openai_key.as_deref()))
            .field("openrouter_key", &state(self.openrouter_key.as_deref()))
            .finish()
    }
}

/// `set` for a value that is not empty, else `not set`.
fn state(value: Option<&str>) -> &'static str {
    if value.is_some_and(|value| !value.is_empty()) {
        text::SET
    } else {
        text::NOT_SET
    }
}

impl Environment {
    /// The nine variables through `source`: one that is not set, or set to
    /// nothing but blanks, is `None`, as the server reads it.
    pub fn read(source: &dyn SettingsSource) -> Self {
        let value = |name: &str| source.env(name).filter(|value| !value.trim().is_empty());
        Self {
            base_url: value("RAGFLOW_BASE_URL"),
            api_key: value("RAGFLOW_API_KEY"),
            cf_client_id: value("CF_ACCESS_CLIENT_ID"),
            cf_client_secret: value("CF_ACCESS_CLIENT_SECRET"),
            provider: value("PROVIDER"),
            model: value("DSPY_MODEL"),
            api_base: value("LLM_BASE_URL"),
            openai_key: value("OPENAI_API_KEY"),
            openrouter_key: value("OPENROUTER_API_KEY"),
        }
    }

    /// The environment of this process: the only place this module reads it.
    pub fn from_process() -> Self {
        Self::read(&ProcessEnv)
    }

    /// Whether `RAGFLOW_BASE_URL` and `RAGFLOW_API_KEY` are set: on that
    /// alone a run without a terminal may act (criterion 5.7).
    pub fn has_ragflow(&self) -> bool {
        self.base_url.is_some() && self.api_key.is_some()
    }

    /// Whether any of the settings of the model is set.
    fn names_a_model(&self) -> bool {
        [
            self.model.as_ref(),
            self.openai_key.as_ref(),
            self.openrouter_key.as_ref(),
        ]
        .into_iter()
        .any(|value| value.is_some())
    }

    /// The answers of the settings screen for what the environment holds, in
    /// the order of the questions (criterion 2.6). The kind of the model is
    /// the one the environment names: an endpoint of the user's own by
    /// `LLM_BASE_URL`, else `PROVIDER`; else `file_kind`, the kind the
    /// settings file holds; else `openai`, which the server takes when
    /// nothing names a kind, as soon as the environment names a model. The
    /// two values of Cloudflare Access are given together or not at all, as
    /// the server reads them (criterion 2.2). The key of the model is the one
    /// of the kind in effect; the key of the other provider is not written.
    pub(super) fn answers(&self, file_kind: Option<ModelKind>) -> Vec<(Field, String)> {
        let mut answers: Vec<(Field, String)> = [
            (Field::RagflowAddress, &self.base_url),
            (Field::RagflowKey, &self.api_key),
        ]
        .into_iter()
        .filter_map(|(field, value)| value.clone().map(|value| (field, value)))
        .collect();
        if let (Some(id), Some(secret)) = (&self.cf_client_id, &self.cf_client_secret) {
            answers.push((Field::CfClientId, id.clone()));
            answers.push((Field::CfClientSecret, secret.clone()));
        }
        let kind = self.kind(file_kind, &mut answers);
        if let Some(kind) = kind {
            if let Some(model) = &self.model {
                answers.push((Field::ModelName, model.clone()));
            }
            let key = match kind {
                ModelKind::Openrouter => &self.openrouter_key,
                ModelKind::Openai | ModelKind::Own => &self.openai_key,
            };
            if let Some(key) = key {
                answers.push((Field::ModelKey, key.clone()));
            }
        }
        answers
    }

    /// The kind of the model in effect ([`Environment::answers`]), with its
    /// answer among `answers` when the environment names it.
    fn kind(
        &self,
        file_kind: Option<ModelKind>,
        answers: &mut Vec<(Field, String)>,
    ) -> Option<ModelKind> {
        if let Some(api_base) = &self.api_base {
            answers.push((Field::ModelKind, text::KIND_OWN.to_owned()));
            answers.push((Field::ApiBase, api_base.clone()));
            return Some(ModelKind::Own);
        }
        if let Some(provider) = &self.provider {
            answers.push((Field::ModelKind, provider.clone()));
            return ModelKind::parse(provider);
        }
        if file_kind.is_none() && self.names_a_model() {
            answers.push((Field::ModelKind, text::KIND_OPENAI.to_owned()));
            return Some(ModelKind::Openai);
        }
        file_kind
    }
}

/// The kind of the model the settings file holds, as the settings screen
/// shows it is set now: `None` when none is.
fn kind_set_now(flow: &Flow) -> Option<ModelKind> {
    let view = flow.settings();
    let question = view
        .questions
        .iter()
        .find(|question| question.field == Field::ModelKind)?;
    let name = question.current.strip_prefix(&text::current_value(""))?;
    ModelKind::parse(name)
}

/// `setup --bootstrap <tag>` without a terminal: the whole run (criterion
/// 5.7), and the only run without a terminal that may act. The environment
/// of the process is read first, before anything else: without the RAGFlow
/// values the command to run in a terminal window is printed, nothing is
/// read and nothing changed.
pub(super) fn bootstrap(deps: Deps, _args: &SetupArgs) -> u8 {
    let environment = Environment::from_process();
    if !environment.has_ragflow() {
        return refused(&mut std::io::stderr().lock());
    }
    let mut flow = Flow::load(deps);
    // No lookup of the newest release: nothing here offers an update.
    flow.set_newest(Newest::Unknown);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    run(&mut flow, &environment, &mut out)
}

/// Without the RAGFlow values (criterion 5.7): the command to run in a
/// terminal window, written to `out`, and the code of a refusal. Nothing was
/// read and nothing changed.
pub(super) fn refused(out: &mut dyn Write) -> u8 {
    let _ = writeln!(out, "{}", text::NEEDS_TERMINAL);
    EXIT_ERROR
}

/// The run without a terminal, with the RAGFlow values given: prints what it
/// does as plain lines and gives the exit code (the module docs). Nothing is
/// written before [`Flow::confirm`].
pub(super) fn run(flow: &mut Flow, environment: &Environment, out: &mut dyn Write) -> u8 {
    let mut input = Scripted::new(std::io::empty());
    let mut c = Console::new(&mut input, out);
    let view = flow.home();
    c.say(&view.title);
    for note in &view.notes {
        c.say("");
        c.say(note);
    }
    // Nothing is installed and no agent was found: the notes said so.
    if !flow.is_installed() && !view.actions.contains(&HomeAction::Install) {
        return EXIT_ERROR;
    }
    c.say("");
    c.say(text::NO_TERMINAL);
    // On a first install the settings come first (criterion 5.4); on an
    // installed system `begin` brings the recorded choices up to date and
    // goes to the review, and the settings screen is gone through all the
    // same, so that the file is in line with the environment.
    flow.begin(&HomeAction::Install);
    if !answer_from_environment(flow, &mut c, environment) {
        return EXIT_ERROR;
    }
    // Nothing is ticked, so no agent was detected: the notes said so.
    if flow.leave_agents() != Next::Review {
        c.say(text::NO_AGENT);
        return EXIT_ERROR;
    }
    let view = flow.review();
    // Everything is as the environment and the record want it: nothing is
    // written, not even the record.
    if view.is_empty() && view.problems.is_empty() {
        c.say("");
        view.notes.iter().for_each(|line| c.say(line));
        return EXIT_OK;
    }
    c.say("");
    print_review(&mut c, &view, false);
    // The apply and the check take a moment: the title of the progress screen
    // says that the run goes on.
    c.say("");
    c.say(text::TITLE_PROGRESS);
    flow.confirm();
    c.say("");
    if let Some(progress) = flow.progress() {
        progress.all_lines().iter().for_each(|line| c.say(line));
    }
    flow.exit_code()
}

/// Answers the settings from the environment and leaves the screen, which
/// tests the model when one is wanted (criterion 2.7): that takes up to 30
/// seconds, so its sentence comes first. `false` when the flow refused
/// something: the sentence was printed, and nothing was changed.
fn answer_from_environment(flow: &mut Flow, c: &mut Console, environment: &Environment) -> bool {
    for (field, answer) in environment.answers(kind_set_now(flow)) {
        if let Err(problem) = flow.answer_settings(field, &answer) {
            c.say(problem);
            return false;
        }
    }
    if flow.settings().test_pending {
        c.say(text::MODEL_TESTING);
    }
    if flow.leave_settings() == Next::Settings {
        if let Some(problem) = flow.settings().problem {
            c.say(&problem);
        }
        return false;
    }
    true
}
