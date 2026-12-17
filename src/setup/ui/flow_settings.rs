//! The settings screen (task 7.2 of the spec `.kiro/specs/agent-setup`;
//! design.md §4 "The settings file", §5 "The test of the model" and §9 "The
//! menu"; criteria 2.2, 2.6, 2.7, 2.8 and 10.2). New in this crate: mmhmem has
//! no settings file of its own.
//!
//! The screen asks, in the order of criterion 2.6, for the address and the key
//! of RAGFlow, the two values of Cloudflare Access, and the model of query
//! deepening: its kind ([`ModelKind`]), its name, the API base of an endpoint
//! of the user's own, and its key. Each question says what is set now. An empty
//! answer keeps that; a dash alone takes an optional value out; the two values
//! RAGFlow needs are never taken out. A new kind of the model drops the key
//! and the API base typed for the kind before.
//!
//! **No key is shown (criterion 2.8).** A question about a key says only
//! whether it is `set` or `not set` ([`text::key_state`]), and the front end
//! does not echo what is typed for it ([`Question::hidden`]).
//!
//! **The test of the model (criterion 2.7).** Once the answers make a model,
//! it is called once through [`ModelTester`] and the line to show is kept:
//! `Model <name>: OK`, or a warning that names the reason. A model that does
//! not answer is never a refusal: the install goes on. The numbered prompts
//! call [`Flow::test_model`], which blocks; a full-screen menu takes the
//! input with [`Flow::model_test_input`], runs the call off its own thread
//! and hands the outcome back with [`Flow::set_model_test_outcome`].
//! [`Flow::leave_settings`] runs the test when the front end has not, so no
//! review screen comes before it. An outcome counts only while the settings
//! make the model it tested: an answer, or a change of the file, that makes
//! another one hides it, and the test is pending again.
//!
//! What the answers and the file make together is an [`Entered`], which
//! [`plan_change`] turns into the one change of the plan. The change is planned
//! when a key changes, and also when the rights of the file must be narrowed
//! (criterion 10.3); a second install with the same answers then plans nothing.

use super::flow::{Flow, Next};
use super::flow_install::settings_path;
use super::text;
use crate::setup::model_check::{ModelInput, ModelOutcome, test_model};
use crate::setup::plan::Change;
use crate::setup::settings::{
    Current, Entered, ProviderKey, SettingsProblem, permissions_note, plan_change,
};

/// One question of the settings screen, in the order of criterion 2.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    /// The address of RAGFlow (`RAGFLOW_BASE_URL`).
    RagflowAddress,
    /// The key of RAGFlow (`RAGFLOW_API_KEY`).
    RagflowKey,
    /// The client id of Cloudflare Access (`CF_ACCESS_CLIENT_ID`).
    CfClientId,
    /// The secret of Cloudflare Access (`CF_ACCESS_CLIENT_SECRET`).
    CfClientSecret,
    /// The kind of the model (`PROVIDER`).
    ModelKind,
    /// The name of the model (`DSPY_MODEL`).
    ModelName,
    /// The API base of an endpoint of the user's own (`LLM_BASE_URL`); asked
    /// only for that kind.
    ApiBase,
    /// The key of the model (`OPENAI_API_KEY` or `OPENROUTER_API_KEY`).
    ModelKey,
}

impl Field {
    /// The question.
    pub fn prompt(self) -> &'static str {
        match self {
            Self::RagflowAddress => text::ASK_RAGFLOW_ADDRESS,
            Self::RagflowKey => text::ASK_RAGFLOW_KEY,
            Self::CfClientId => text::ASK_CF_CLIENT_ID,
            Self::CfClientSecret => text::ASK_CF_CLIENT_SECRET,
            Self::ModelKind => text::ASK_MODEL_KIND,
            Self::ModelName => text::ASK_MODEL_NAME,
            Self::ApiBase => text::ASK_API_BASE,
            Self::ModelKey => text::ASK_MODEL_KEY,
        }
    }

    /// What is typed for it is not echoed, because it is a key (criterion 2.8).
    pub fn hidden(self) -> bool {
        matches!(
            self,
            Self::RagflowKey | Self::CfClientSecret | Self::ModelKey
        )
    }

    /// The server needs it: a dash cannot take it out.
    fn required(self) -> bool {
        matches!(self, Self::RagflowAddress | Self::RagflowKey)
    }
}

/// The kind of the model of query deepening (criterion 2.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    /// OpenAI.
    Openai,
    /// OpenRouter.
    Openrouter,
    /// An OpenAI-compatible endpoint of the user's own, reached through
    /// `LLM_BASE_URL`.
    Own,
}

impl ModelKind {
    /// The kind an answer names: `openai`, `openrouter` or `own`, in any letter
    /// case.
    pub fn parse(answer: &str) -> Option<Self> {
        match answer.trim().to_ascii_lowercase().as_str() {
            text::KIND_OPENAI => Some(Self::Openai),
            text::KIND_OPENROUTER => Some(Self::Openrouter),
            text::KIND_OWN => Some(Self::Own),
            _ => None,
        }
    }

    /// The kind as the question is answered and as the screen shows it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Openai => text::KIND_OPENAI,
            Self::Openrouter => text::KIND_OPENROUTER,
            Self::Own => text::KIND_OWN,
        }
    }

    /// The value of `PROVIDER` for this kind. An endpoint of the user's own
    /// goes as `openai`: the server sends the key of OpenAI to any API base,
    /// and no key at all for any other name (design.md §2).
    pub fn setting(self) -> &'static str {
        match self {
            Self::Openai | Self::Own => text::KIND_OPENAI,
            Self::Openrouter => text::KIND_OPENROUTER,
        }
    }

    /// The setting that holds the key of this kind.
    pub fn key_setting(self) -> &'static str {
        match self {
            Self::Openai | Self::Own => text::OPENAI_KEY_NAME,
            Self::Openrouter => text::OPENROUTER_KEY_NAME,
        }
    }

    /// The key of this kind in the settings as they are now (`""` when there is
    /// none).
    fn key_in(self, current: &Current) -> String {
        let key = match self {
            Self::Openai | Self::Own => &current.openai_api_key,
            Self::Openrouter => &current.openrouter_api_key,
        };
        non_empty(key.as_deref()).unwrap_or_default().to_owned()
    }

    fn provider_key(self, key: String) -> ProviderKey {
        match self {
            Self::Openai | Self::Own => ProviderKey::Openai(key),
            Self::Openrouter => ProviderKey::Openrouter(key),
        }
    }

    /// What [`Entered::api_base`] becomes for this kind: the base of an
    /// endpoint of the user's own, and for the other kinds an empty text, which
    /// takes the base out: a base left in the file would send every call of the
    /// server there, whichever kind was chosen.
    fn base(self, api_base: Option<String>) -> Option<String> {
        match self {
            Self::Own => api_base,
            Self::Openai | Self::Openrouter => Some(String::new()),
        }
    }
}

/// One line of the settings screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Which value.
    pub field: Field,
    /// The question.
    pub prompt: &'static str,
    /// What is set now: the value, `not set`, or, for a key, `set` or `not set`
    /// (criterion 2.8).
    pub current: String,
    /// The answer is a key: it is typed without being echoed.
    pub hidden: bool,
}

/// Everything the settings screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsView {
    /// The questions, in the order of criterion 2.6. The API base comes only
    /// for an endpoint of the user's own, and the key of the model only once
    /// there is a model.
    pub questions: Vec<Question>,
    /// Why the last answer or the last attempt to leave was refused.
    pub problem: Option<String>,
    /// The line of the test of the model, once it ran for the answers so far
    /// (criterion 2.7): `Model <name>: OK` or the warning.
    pub model_test: Option<String>,
    /// A model is wanted and was not tested with the answers so far: the front
    /// end shows [`text::MODEL_TESTING`] and calls [`Flow::test_model`].
    pub test_pending: bool,
}

/// The test of the model, as the settings screen runs it (criterion 2.7): one
/// small call through the provider of the server. The real one is
/// [`ServerModelTester`]; a test gives a double.
pub trait ModelTester: Send + Sync {
    /// Tests the model of `input`; what `model_check::test_model` gives.
    fn test(&self, input: &ModelInput) -> ModelOutcome;
}

/// The real test: [`test_model`], on a thread of its own with a runtime of its
/// own, so that it blocks neither a runtime the caller may be in nor the drop
/// of its own. It takes up to 30 seconds.
pub struct ServerModelTester;

impl ModelTester for ServerModelTester {
    fn test(&self, input: &ModelInput) -> ModelOutcome {
        let failed = || ModelOutcome::Failed(text::MODEL_TEST_FAILED.to_owned());
        let run = || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(test_model(input)),
                Err(_) => failed(),
            }
        };
        std::thread::scope(|scope| scope.spawn(run).join().unwrap_or_else(|_| failed()))
    }
}

/// What an answer does to its value.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Effect {
    /// No answer, or an empty one: the value stays as it is.
    Keep,
    /// The answer replaces the value.
    Set(String),
    /// A dash alone takes the value out.
    Remove,
}

/// The model as the answers and the file make it.
struct Model {
    kind: ModelKind,
    name: String,
    api_base: Option<String>,
    /// The key of the model, `""` when there is none.
    key: String,
}

/// What is done with the four keys of the model in [`Entered`]: `None` leaves a
/// key as it is, `Some("")` takes it out.
#[derive(Default)]
struct ModelEdits {
    provider: Option<String>,
    model: Option<String>,
    api_base: Option<String>,
    provider_key: Option<ProviderKey>,
}

impl Model {
    /// The input of the test of the model, as the settings file will hold it.
    fn input(&self) -> ModelInput {
        let key = (!self.key.is_empty()).then(|| self.key.clone());
        ModelInput {
            provider: self.kind.setting().to_owned(),
            model: self.name.clone(),
            api_base: self.api_base.clone(),
            key,
        }
    }
}

/// A value that is not empty.
pub(super) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

/// Whether `text` starts with `http://` or `https://`, as the server needs.
fn is_address(text: &str) -> bool {
    text.starts_with("http://") || text.starts_with("https://")
}

/// The kind of the model in the settings as they are now: `None` when there is
/// none. A file with an API base is an endpoint of the user's own, whatever
/// `PROVIDER` says, because the server sends every call there.
fn current_kind(current: &Current) -> Option<ModelKind> {
    if non_empty(current.api_base.as_deref()).is_some() {
        return Some(ModelKind::Own);
    }
    match current.provider.as_deref() {
        Some(kind) if kind.eq_ignore_ascii_case(text::KIND_OPENROUTER) => {
            Some(ModelKind::Openrouter)
        }
        Some(_) => Some(ModelKind::Openai),
        None => None,
    }
}

/// A value that is not a key, as a question shows what is set now.
fn shown_value(value: Option<&str>) -> String {
    non_empty(value).map_or_else(|| text::NOT_SET.to_owned(), text::current_value)
}

/// The value of a settings key after its answer: the answer, or what the file
/// holds, or nothing when it was taken out.
fn kept_or(in_file: &Option<String>, effect: Effect) -> String {
    match effect {
        Effect::Keep => in_file.as_deref().unwrap_or_default().to_owned(),
        Effect::Set(answer) => answer,
        Effect::Remove => String::new(),
    }
}

/// The line to show for the outcome of the test of a model (criterion 2.7):
/// `Model <name>: OK`, or the warning that names the reason.
fn model_line(tested: &ModelInput, outcome: ModelOutcome) -> String {
    match outcome {
        ModelOutcome::Ok => text::model_ok(&tested.model),
        ModelOutcome::Failed(reason) => text::model_warning(&tested.model, &reason),
    }
}

/// The entered values that change nothing: every key stays as the file holds
/// it.
pub(super) fn keep_current() -> Entered {
    Entered {
        ragflow_base_url: String::new(),
        ragflow_api_key: String::new(),
        cf_access: None,
        provider: None,
        model: None,
        api_base: None,
        provider_key: None,
    }
}

impl Flow {
    /// The settings screen: the questions, what is set now, the last refusal
    /// and the result of the test of the model.
    pub fn settings(&self) -> SettingsView {
        let current = self.current();
        SettingsView {
            questions: self.questions(&current),
            // A file that cannot be read is named here too: nothing can go on.
            problem: self
                .problem
                .clone()
                .or_else(|| self.loaded.settings.as_ref().err().cloned()),
            model_test: self.model_test_line().map(str::to_owned),
            test_pending: self.model_test_pending(),
        }
    }

    /// Hands over the answer to one question. An empty answer keeps what is set
    /// now; a dash alone takes an optional value out. An answer the screen can
    /// refuse at once (an address without `http://`, a kind that is not one of
    /// the three) is refused here and not kept: `Err` holds the sentence, and
    /// [`Flow::settings`] shows it as the problem. An answer that makes
    /// another model leaves the outcome of the test before: the test is
    /// pending again. A new kind drops the key and the API base that were
    /// typed for the kind before: they would be written under the setting of
    /// the new one.
    pub fn answer_settings(&mut self, field: Field, answer: &str) -> Result<(), &'static str> {
        let answer = answer.trim();
        if let Some(problem) = refusal(field, answer) {
            self.problem = Some(problem.to_owned());
            return Err(problem);
        }
        if field == Field::ModelKind
            && !answer.is_empty()
            && ModelKind::parse(answer) != self.kind_in_effect()
        {
            self.answers.remove(&Field::ModelKey);
            self.answers.remove(&Field::ApiBase);
        }
        self.answers.insert(field, answer.to_owned());
        self.problem = None;
        Ok(())
    }

    /// The input of the test of the model (criterion 2.7), for a front end
    /// that runs the call off the thread of the screen: `None` while no model
    /// is wanted or the answers do not make one yet, so that nothing is to
    /// run. Take it, draw [`text::MODEL_TESTING`], call the tester elsewhere
    /// and hand the outcome back with [`Flow::set_model_test_outcome`]. The
    /// numbered prompts call [`Flow::test_model`] instead.
    pub fn model_test_input(&self) -> Option<ModelInput> {
        self.model().ok().flatten().map(|model| model.input())
    }

    /// Hands over the outcome of a test that ran off the thread of the
    /// screen, with `tested`, the input it was given by
    /// [`Flow::model_test_input`]: the line to show is kept, `Model <name>:
    /// OK` or the warning that names the reason. The outcome is dropped, and
    /// `false` comes back, when the model is no longer the one that was
    /// tested (the answers changed meanwhile): the test is still pending. It
    /// counts until the settings make another model: then nothing shows it
    /// and the test is pending again.
    pub fn set_model_test_outcome(&mut self, tested: &ModelInput, outcome: ModelOutcome) -> bool {
        if self.model_test_input().as_ref() != Some(tested) {
            return false;
        }
        self.tested = Some(tested.clone());
        self.model_line = Some(model_line(tested, outcome));
        true
    }

    /// Tests the model with what was answered so far and keeps the line to
    /// show (criterion 2.7): `Model <name>: OK`, or the warning that names
    /// the reason. It blocks for up to 30 seconds, so a front end draws
    /// [`text::MODEL_TESTING`] first. Nothing runs while no model is wanted
    /// or the answers are not complete.
    pub fn test_model(&mut self) {
        let Some(input) = self.model_test_input() else {
            return;
        };
        let outcome = self.deps.model.test(&input);
        self.model_line = Some(model_line(&input, outcome));
        self.tested = Some(input);
    }

    /// Whether the answers and the file make a model: its test is wanted
    /// before every review (criterion 2.7).
    pub(super) fn model_wanted(&self) -> bool {
        self.model_test_input().is_some()
    }

    /// Whether a model is wanted and no outcome of a test of that model is
    /// at hand: a front end runs the test, on its own thread or through
    /// [`Flow::test_model`].
    pub(super) fn model_test_pending(&self) -> bool {
        self.model_wanted() && !self.model_test_is_fresh()
    }

    /// Whether the line kept is the outcome of a test of the model as the
    /// settings make it now.
    fn model_test_is_fresh(&self) -> bool {
        self.model_line.is_some() && self.tested == self.model_test_input()
    }

    /// The line of the test of the model when it is fresh (an outcome of a
    /// test of the model as the settings make it now); `None` otherwise, so
    /// that the outcome of a test of another model is never shown.
    pub(super) fn model_test_line(&self) -> Option<&str> {
        self.model_test_is_fresh()
            .then_some(self.model_line.as_deref())
            .flatten()
    }

    /// The kind of the model in effect: the one answered, else the one of the
    /// file; `None` when there is none or it was taken out.
    fn kind_in_effect(&self) -> Option<ModelKind> {
        match self.effect(Field::ModelKind) {
            Ok(Effect::Set(answer)) => ModelKind::parse(&answer),
            Ok(Effect::Keep) => current_kind(&self.current()),
            _ => None,
        }
    }

    /// Leaves the settings screen. The answers must make a whole set of values
    /// (the address and the key of RAGFlow, and a name for a kind that was
    /// given); the model is tested when the front end did not; then the agents
    /// come. On a refusal the screen stays and [`Flow::settings`] says why. A
    /// settings file that cannot be read or edited is named, and nothing else
    /// happens (design.md §4).
    pub fn leave_settings(&mut self) -> Next {
        let entered = match self.entered() {
            Ok(entered) => entered,
            Err(problem) => {
                self.problem = Some(problem.to_owned());
                return Next::Settings;
            }
        };
        match self.settings_change_for(&entered) {
            Ok(change) => self.settings_change = change,
            Err(problem) => {
                self.problem = Some(problem.to_string());
                return Next::Settings;
            }
        }
        self.problem = None;
        // The front end ran no test off its thread (or its outcome was for
        // another model): the test runs here.
        if self.model_test_pending() {
            self.test_model();
        }
        Next::Agents
    }

    /// The change of the settings file for `entered`, or `None` when nothing
    /// would be written: no key changes and the rights of the file are right. A
    /// file that can be read by others is written again, for the owner only
    /// (criterion 10.3).
    pub(super) fn settings_change_for(
        &self,
        entered: &Entered,
    ) -> Result<Option<Change>, SettingsProblem> {
        let path = settings_path(&self.deps);
        let change = plan_change(&path, entered)?;
        let same = change.before.as_deref() == change.after.as_deref();
        Ok(if same && permissions_note(&path).is_none() {
            None
        } else {
            Some(change)
        })
    }

    /// What the answers and the file make, once they are whole.
    fn entered(&self) -> Result<Entered, &'static str> {
        let current = self.current();
        let ragflow_base_url = kept_or(
            &current.ragflow_base_url,
            self.effect(Field::RagflowAddress)?,
        );
        if !is_address(&ragflow_base_url) {
            return Err(text::PROBLEM_RAGFLOW_ADDRESS);
        }
        let ragflow_api_key = kept_or(&current.ragflow_api_key, self.effect(Field::RagflowKey)?);
        if ragflow_api_key.is_empty() {
            return Err(text::PROBLEM_RAGFLOW_KEY);
        }
        let cf_access = self.cloudflare(&current)?;
        let ModelEdits {
            provider,
            model,
            api_base,
            provider_key,
        } = self.model_edits(&current)?;
        Ok(Entered {
            ragflow_base_url,
            ragflow_api_key,
            cf_access,
            provider,
            model,
            api_base,
            provider_key,
        })
    }

    /// What an answer does to its value; a dash on a value the server needs is
    /// refused.
    fn effect(&self, field: Field) -> Result<Effect, &'static str> {
        match self.answers.get(&field).map(String::as_str) {
            None | Some("") => Ok(Effect::Keep),
            Some("-") if field.required() => Err(text::PROBLEM_REQUIRED),
            Some("-") => Ok(Effect::Remove),
            Some(answer) => Ok(Effect::Set(answer.to_owned())),
        }
    }

    /// The two values of Cloudflare Access: they are written together and taken
    /// out together (criterion 2.2). `None` leaves both as they are.
    fn cloudflare(&self, current: &Current) -> Result<Option<(String, String)>, &'static str> {
        let id = self.effect(Field::CfClientId)?;
        let secret = self.effect(Field::CfClientSecret)?;
        let pair = match (id, secret) {
            (Effect::Keep, Effect::Keep) => return Ok(None),
            (Effect::Remove, _) | (_, Effect::Remove) => (String::new(), String::new()),
            (id, secret) => (
                match id {
                    Effect::Set(id) => id,
                    Effect::Keep => current.cf_access_client_id.clone().unwrap_or_default(),
                    Effect::Remove => String::new(),
                },
                match secret {
                    Effect::Set(secret) => secret,
                    Effect::Keep => current.cf_access_client_secret.clone().unwrap_or_default(),
                    Effect::Remove => String::new(),
                },
            ),
        };
        if pair.0.is_empty() != pair.1.is_empty() {
            return Err(text::PROBLEM_CF_PAIR);
        }
        Ok(Some(pair))
    }

    /// The model as the answers and the file make it: `None` when there is
    /// none. A kind that was given needs a name; a dash on the kind or on the
    /// name takes the model out.
    fn model(&self) -> Result<Option<Model>, &'static str> {
        let current = self.current();
        let kind: Option<ModelKind> = match self.effect(Field::ModelKind)? {
            Effect::Remove => return Ok(None),
            Effect::Set(answer) => Some(ModelKind::parse(&answer).ok_or(text::PROBLEM_MODEL_KIND)?),
            Effect::Keep => current_kind(&current),
        };
        let name = match self.effect(Field::ModelName)? {
            Effect::Remove => return Ok(None),
            Effect::Set(name) => Some(name),
            Effect::Keep => non_empty(current.model.as_deref()).map(str::to_owned),
        };
        let (Some(kind), Some(name)) = (kind, name) else {
            return if matches!(self.effect(Field::ModelKind), Ok(Effect::Set(_))) {
                Err(text::PROBLEM_MODEL_NAME)
            } else {
                Ok(None)
            };
        };
        let api_base = if kind == ModelKind::Own {
            let base = match self.effect(Field::ApiBase)? {
                Effect::Set(base) => Some(base),
                Effect::Keep => non_empty(current.api_base.as_deref()).map(str::to_owned),
                Effect::Remove => None,
            };
            Some(base.ok_or(text::PROBLEM_API_BASE)?)
        } else {
            None
        };
        let key = match self.effect(Field::ModelKey)? {
            Effect::Set(key) => key,
            Effect::Keep => kind.key_in(&current),
            Effect::Remove => String::new(),
        };
        Ok(Some(Model {
            kind,
            name,
            api_base,
            key,
        }))
    }

    /// The four keys of the model in the settings file: left as they are when
    /// there is no model and none was asked for, taken out when the model was
    /// taken out, and written as the answers and the file make them otherwise.
    fn model_edits(&self, current: &Current) -> Result<ModelEdits, &'static str> {
        let model = self.model()?;
        let took_out = [Field::ModelKind, Field::ModelName]
            .iter()
            .any(|field| matches!(self.effect(*field), Ok(Effect::Remove)));
        Ok(if took_out {
            ModelEdits {
                provider: Some(String::new()),
                model: Some(String::new()),
                api_base: Some(String::new()),
                provider_key: current_kind(current).map(|kind| kind.provider_key(String::new())),
            }
        } else {
            model.map_or_else(ModelEdits::default, |model| ModelEdits {
                provider: Some(model.kind.setting().to_owned()),
                model: Some(model.name.clone()),
                api_base: model.kind.base(model.api_base.clone()),
                provider_key: Some(model.kind.provider_key(model.key.clone())),
            })
        })
    }

    /// The questions in the order of criterion 2.6. The API base comes only for
    /// an endpoint of the user's own and the key of the model only once there
    /// is a model.
    fn questions(&self, current: &Current) -> Vec<Question> {
        let mut fields = [
            Field::RagflowAddress,
            Field::RagflowKey,
            Field::CfClientId,
            Field::CfClientSecret,
            Field::ModelKind,
            Field::ModelName,
        ]
        .to_vec();
        let kind = self.kind_in_effect();
        let named = match self.effect(Field::ModelName) {
            Ok(Effect::Set(_)) => true,
            Ok(Effect::Keep) => non_empty(current.model.as_deref()).is_some(),
            _ => false,
        };
        if kind.is_some() && named {
            if kind == Some(ModelKind::Own) {
                fields.push(Field::ApiBase);
            }
            fields.push(Field::ModelKey);
        }
        fields
            .into_iter()
            .map(|field| Question {
                field,
                prompt: field.prompt(),
                current: self.shown_now(field, current, kind),
                hidden: field.hidden(),
            })
            .collect()
    }

    /// What a question shows is set now: what the file holds. A key appears
    /// only as `set` or `not set` (criterion 2.8), and so does the client id,
    /// which is half of a token. `kind` is the kind in effect, which names the
    /// setting of the key.
    fn shown_now(&self, field: Field, current: &Current, kind: Option<ModelKind>) -> String {
        match field {
            Field::RagflowAddress => shown_value(current.ragflow_base_url.as_deref()),
            Field::RagflowKey => {
                text::key_state(text::RAGFLOW_KEY_NAME, current.ragflow_api_key.as_deref())
            }
            Field::CfClientId => text::key_state(
                text::CF_CLIENT_ID_NAME,
                current.cf_access_client_id.as_deref(),
            ),
            Field::CfClientSecret => text::key_state(
                text::CF_CLIENT_SECRET_NAME,
                current.cf_access_client_secret.as_deref(),
            ),
            Field::ModelKind => shown_value(current_kind(current).map(ModelKind::name)),
            Field::ModelName => shown_value(current.model.as_deref()),
            Field::ApiBase => shown_value(current.api_base.as_deref()),
            // Asked only once there is a model, so a kind is known.
            Field::ModelKey => {
                let kind = kind.unwrap_or(ModelKind::Openai);
                let key = kind.key_in(current);
                text::key_state(kind.key_setting(), Some(key.as_str()))
            }
        }
    }
}

/// Why an answer is refused as it is given.
fn refusal(field: Field, answer: &str) -> Option<&'static str> {
    match (field, answer) {
        (_, "") => None,
        (field, "-") if field.required() => Some(text::PROBLEM_REQUIRED),
        (Field::RagflowAddress, answer) if !is_address(answer) => {
            Some(text::PROBLEM_RAGFLOW_ADDRESS)
        }
        (Field::ModelKind, answer) if ModelKind::parse(answer).is_none() => {
            Some(text::PROBLEM_MODEL_KIND)
        }
        (Field::ApiBase, answer) if answer != "-" && !is_address(answer) => {
            Some(text::PROBLEM_API_BASE)
        }
        _ => None,
    }
}
