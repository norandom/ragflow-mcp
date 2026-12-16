//! Every sentence of the installer, `ragflow-claude-mcp setup`, in one place (task 7.1 of
//! the spec `.kiro/specs/agent-setup`; design.md §9 "The menu" and "Error handling"; criteria
//! 2.6, 2.7, 2.8, 5.4, 5.10 and 7.6). Ported after mmhmem, `src/setup/ui/text.rs` of that
//! project (Apache-2.0), with the sentences of the design of this crate.
//!
//! Written for someone who has never read the spec: plain words (criterion 5.10). A screen
//! never writes a sentence of its own; it takes it here. A constant with a `{placeholder}`
//! is filled by the function next to it, so a text never holds a key and no text holds a
//! path of a machine: paths, versions and reasons are arguments. [`ALL`] lists every text,
//! so that a test can check those rules.
//!
//! Not here: the sentences of the release chain ([`crate::setup::release_error`]) and of
//! the settings file ([`crate::setup::settings`]), and the hint for `PATH`, which
//! [`crate::setup::user_path`] builds and this module only re-exports ([`PATH_HINT`]).

use crate::setup::plan::Action;
use crate::setup::record::PendingUserStep;

/// The line that tells Linux and macOS users how to put a folder on `PATH`: the one text of
/// [`crate::setup::user_path`], re-exported so that every text is found here. It contains
/// `{folder}`; [`crate::setup::user_path::path_hint`] fills it.
pub use crate::setup::user_path::PATH_HINT;

// What the entry refuses, before anything is read or changed (design.md, "Error handling").

/// A `--release-dir` that is not a folder on this computer. Contains `{dir}`; see
/// [`no_release_folder`].
pub const NO_RELEASE_FOLDER: &str =
    "The release folder {dir} is not a folder on this computer. Nothing was changed.";

/// An argument that is not an option of `setup` (criterion 5.8): the command takes no
/// option a user needs. Printed with the exit code 2.
pub const BAD_ARGUMENT: &str = "ragflow-claude-mcp setup does not take any options. \
    Just run: ragflow-claude-mcp setup";

/// A run without a terminal that was not started by the install command (criterion 5.7):
/// nothing was read and nothing was changed; the sentence names what to run instead.
pub const NEEDS_TERMINAL: &str = "ragflow-claude-mcp setup asks before it changes anything, \
    and there is no terminal window here to ask in, so nothing was changed. To install, update \
    or remove it, open a terminal window and run: ragflow-claude-mcp setup";

/// No home folder is known, so the installer has no place for its files.
pub const NO_HOME: &str =
    "ragflow-claude-mcp setup could not find your home folder, so nothing was changed.";

/// How every refusal ends (design.md, "Error handling"); a cancel prints it alone (criterion
/// 5.5).
pub const NOTHING_CHANGED: &str = "Nothing was changed.";

/// A front end that task 7.3 or task 7.4 fills in is not in this program yet. The sentence
/// goes away when those tasks land.
pub const NOT_BUILT: &str = "The screens of ragflow-claude-mcp setup are not built into this \
    program yet. Nothing was changed.";

// The home screen (criterion 5.2).

/// The title of the home screen once the server is installed. Contains `{version}`; see
/// [`title`].
pub const TITLE_SET_UP: &str = "ragflow-claude-mcp {version} is set up";

/// The title of the home screen before the first install. Contains `{version}`; see
/// [`title`].
pub const TITLE_NOT_SET_UP: &str = "ragflow-claude-mcp {version} is not set up yet";

/// The installed release. Contains `{version}`; see [`installed`].
pub const INSTALLED: &str = "Installed: {version}";

/// Nothing is installed yet; see [`installed`].
pub const INSTALLED_NOTHING: &str = "Installed: nothing yet";

/// The newest stable release (criterion 3.7). Contains `{version}`; see [`newest`].
pub const NEWEST: &str = "Newest release: {version}";

/// The newest release is being looked up (criterion 3.7).
pub const NEWEST_CHECKING: &str = "Newest release: checking...";

/// The lookup did not answer (criterion 3.7).
pub const NEWEST_UNKNOWN: &str = "Newest release: unknown (offline?)";

/// The row of the RAGFlow address on the home screen (criterion 5.2).
pub const ROW_RAGFLOW: &str = "RAGFlow address";

/// The row of the model on the home screen (criterion 5.2).
pub const ROW_MODEL: &str = "Model";

/// The column of the name of an agent.
pub const COL_AGENT: &str = "Agent";

/// The column that says whether an agent has the server.
pub const COL_STATE: &str = "State";

/// The column of the last check of an agent (criterion 5.2).
pub const COL_CHECK: &str = "Last check";

/// The agent has the entry of the server.
pub const STATE_SET_UP: &str = "set up";

/// The agent has no entry of the server.
pub const STATE_NOT_SET_UP: &str = "not set up";

/// The agent was not found on this computer; with its reason, see [`agent_not_found`].
pub const STATE_NOT_FOUND: &str = "not found";

/// The last check of the agent passed.
pub const CHECK_OK: &str = "OK";

/// The agent was never checked.
pub const CHECK_NEVER: &str = "not checked yet";

// The actions of the home screen (criterion 5.2): only those that apply are offered.

/// The action that installs the server into the chosen agents.
pub const ACTION_INSTALL: &str = "Install";

/// The action that changes the settings and the agents.
pub const ACTION_CHANGE: &str = "Change";

/// The action that installs a newer release (criterion 8.2). Contains `{version}`; see
/// [`update_to`].
pub const ACTION_UPDATE_TO: &str = "Update to {version} (keeps your settings)";

/// The action that runs only the checks and changes nothing (criterion 7.7).
pub const ACTION_CHECK: &str = "Check again";

/// The action that takes out only what the record says was added (criterion 8.5).
pub const ACTION_REMOVE: &str = "Remove";

// The legend of the keys, on every screen (criterion 5.1).

/// The keys of the menu as criterion 5.1 lists them: a screen that moves, selects, chooses,
/// goes back and quits.
pub const LEGEND: &str = "↑↓ move · space select · Enter choose · Esc back · q quit";

/// The keys of the home screen: up, down, Enter and `q`.
pub const LEGEND_HOME: &str = "↑↓ move · Enter choose · q quit";

/// The keys of the settings screen: the user types, Enter goes on and Esc goes back.
pub const LEGEND_SETTINGS: &str = "type your answer · Enter continue · Esc back";

/// The keys of the agents screen: up, down, space, Enter and Esc.
pub const LEGEND_AGENTS: &str = "↑↓ move · space select · Enter continue · Esc back";

/// The keys of the review screen: `d` shows the difference of the change under the cursor.
pub const LEGEND_REVIEW: &str =
    "↑↓ move · d show the difference · Enter make these changes · Esc back · q quit";

/// The keys while a difference is shown.
pub const LEGEND_DIFF: &str = "↑↓ scroll · d or Esc close the difference";

/// The keys of the progress screen.
pub const LEGEND_PROGRESS: &str = "Enter finish";

// The settings screen (criterion 2.6).

/// The title of the settings screen.
pub const TITLE_SETTINGS: &str = "The settings of the server";

/// The question for the address of RAGFlow.
pub const ASK_RAGFLOW_ADDRESS: &str = "The address of your RAGFlow";

/// The question for the key of RAGFlow; what is typed is not echoed (criterion 2.8).
pub const ASK_RAGFLOW_KEY: &str = "Your RAGFlow key (not shown while you type it)";

/// The question for the client id of Cloudflare Access, which is optional.
pub const ASK_CF_CLIENT_ID: &str =
    "The client id of Cloudflare Access, when RAGFlow is behind Cloudflare Access (optional)";

/// The question for the secret of Cloudflare Access, which is optional; what is typed is
/// not echoed (criterion 2.8).
pub const ASK_CF_CLIENT_SECRET: &str =
    "The secret of the same Cloudflare Access token (optional; not shown while you type it)";

/// The question for the kind of the model: OpenAI, OpenRouter, or an endpoint of the user's
/// own.
pub const ASK_MODEL_KIND: &str =
    "The kind of the model: openai, openrouter, or own (an endpoint of your own)";

/// The question for the name of the model.
pub const ASK_MODEL_NAME: &str = "The name of the model";

/// The question for the API base of an endpoint of the user's own.
pub const ASK_API_BASE: &str =
    "The API base of your own endpoint (it starts with http:// or https://)";

/// The question for the key of the model, when there is one; what is typed is not echoed
/// (criterion 2.8).
pub const ASK_MODEL_KEY: &str =
    "The key of the model, when there is one (not shown while you type it)";

/// How a key is shown when it has a value (criterion 2.8).
pub const SET: &str = "set";

/// How a key is shown when it has no value (criterion 2.8).
pub const NOT_SET: &str = "not set";

/// A setting as the settings screen shows what is there now. Contains `{name}` and
/// `{state}`; see [`key_state`].
pub const SHOWN_AS: &str = "{name} ({state})";

// The test of the model (criterion 2.7).

/// The test of the model is running.
pub const MODEL_TESTING: &str = "Testing the model with one small call...";

/// The model answered. Contains `{name}`; see [`model_ok`].
pub const MODEL_OK: &str = "Model {name}: OK";

/// The model did not answer: a warning that names the reason, and the install goes on.
/// Contains `{name}` and `{reason}`; see [`model_warning`].
pub const MODEL_WARNING: &str = "Warning: the model {name} did not answer ({reason}). You can \
    go on, but query deepening will not work until the model answers.";

// The agents screen (criterion 5.3).

/// The title of the agents screen.
pub const TITLE_AGENTS: &str = "Which agents should get the server?";

/// An agent that was not found on this computer: listed with its reason, and it cannot be
/// chosen. Contains `{agent}` and `{reason}`; see [`agent_not_found`].
pub const AGENT_NOT_FOUND: &str = "{agent}: not found ({reason})";

/// No agent is ticked on the agents screen.
pub const NOTHING_SELECTED: &str = "Choose at least one agent, or press q to quit.";

// The review screen (criterion 5.4).

/// The title of the review screen.
pub const TITLE_REVIEW: &str = "Review: this is what setup will change";

/// The mark of a file or an entry that the installer adds.
pub const MARK_ADD: &str = "+";

/// The mark of a file or an entry that the installer changes.
pub const MARK_CHANGE: &str = "~";

/// The mark of a file or an entry that the installer takes out.
pub const MARK_REMOVE: &str = "-";

/// One line of the review: the mark and the sentence of the change. Contains `{mark}` and
/// `{line}`; see [`review_line`].
pub const REVIEW_LINE: &str = "{mark} {line}";

/// The settings file in the review, as one line without its contents. Contains `{file}`;
/// see [`review_hidden`].
pub const REVIEW_HIDDEN: &str =
    "{file}: the settings file, without its contents (they hold your keys)";

/// How the numbered prompts ask for the difference of one file (task 7.4). Contains
/// `{number}`; see [`diff_ask`].
pub const DIFF_ASK: &str = "d {number} shows the difference of one file";

/// The review is empty: everything is as the user chose.
pub const REVIEW_NOTHING: &str = "Nothing needs to change.";

/// Every file is saved before it is changed (criterion 4.3).
pub const REVIEW_BACKUP: &str = "Every file is backed up before it is changed.";

/// The question of the review screen; nothing is written before the answer.
pub const CONFIRM: &str = "Make these changes? (y/n)";

// The check of the agents and the progress screen (criteria 4.4 and 7.5 to 7.7).

/// The title of the progress screen.
pub const TITLE_PROGRESS: &str = "Setting things up";

/// The checks run after the changes.
pub const CHECKING: &str = "Checking that each agent can reach the server...";

/// Everything is done.
pub const DONE: &str = "Done.";

/// The agent passed its check (criterion 7.5). Contains `{agent}`; see [`agent_ok`].
pub const AGENT_OK: &str = "{agent}: OK";

/// The agent is set up and a step is left to the user (criteria 7.5 and 7.6). Contains
/// `{agent}` and `{step}`; see [`agent_step_left`].
pub const AGENT_STEP_LEFT: &str = "{agent}: set up, {step}";

/// The check of the agent failed and its files were put back (criteria 4.4 and 7.5).
/// Contains `{agent}` and `{reason}`; see [`restored`].
pub const RESTORED: &str = "{agent}: failed, your settings were restored: {reason}";

/// RAGFlow did not answer, so the step stays open (criteria 7.3 and 7.5): the start of the
/// note; see [`ragflow_did_not_answer`].
pub const RAGFLOW_DID_NOT_ANSWER: &str = "RAGFlow did not answer: ";

/// The title of the list of the steps only the user can do (criterion 7.6).
pub const STEPS_LEFT: &str = "Steps left to you:";

/// The step left to the user for Claude Desktop.
pub const STEP_RESTART_DESKTOP: &str = "Restart Claude Desktop";

/// The step left to the user for Codex.
pub const STEP_APPROVE_CODEX: &str = "Approve the server in Codex";

// The numbered prompts (criterion 5.6).

/// The terminal cannot show the menu (`TERM=dumb`), so the same screens come as numbered
/// prompts.
pub const DUMB_TERMINAL: &str =
    "This terminal cannot show the menu, so setup will ask the same things as numbered choices.";

/// Fills the `{key}` placeholders of `template` with their values.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(template.to_owned(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}

/// A reason without the full stop at its end: the sentence that takes it brings its own.
fn without_full_stop(reason: &str) -> &str {
    reason.trim().trim_end_matches('.')
}

/// `text` with a small first letter, to stand in the middle of another sentence.
fn with_small_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// [`NO_RELEASE_FOLDER`] with `dir` in place of `{dir}`.
pub fn no_release_folder(dir: &str) -> String {
    fill(NO_RELEASE_FOLDER, &[("dir", dir)])
}

/// [`TITLE_SET_UP`] or [`TITLE_NOT_SET_UP`], with `version` in place of `{version}`.
pub fn title(version: &str, set_up: bool) -> String {
    let template = if set_up {
        TITLE_SET_UP
    } else {
        TITLE_NOT_SET_UP
    };
    fill(template, &[("version", version)])
}

/// [`INSTALLED`] with `version`, or [`INSTALLED_NOTHING`] when there is none.
pub fn installed(version: Option<&str>) -> String {
    version.map_or_else(
        || INSTALLED_NOTHING.to_owned(),
        |version| fill(INSTALLED, &[("version", version)]),
    )
}

/// [`NEWEST`] with `version` in place of `{version}`; while it is looked for, and when
/// the lookup did not answer, [`NEWEST_CHECKING`] and [`NEWEST_UNKNOWN`] stand alone.
pub fn newest(version: &str) -> String {
    fill(NEWEST, &[("version", version)])
}

/// [`ACTION_UPDATE_TO`] with `version` in place of `{version}`.
pub fn update_to(version: &str) -> String {
    fill(ACTION_UPDATE_TO, &[("version", version)])
}

/// What the settings screen shows is there now: [`SHOWN_AS`] with `name` and its state,
/// [`SET`] or [`NOT_SET`] for no value or an empty one. `value` is never printed: a key
/// appears only as `set` or `not set` (criterion 2.8).
pub fn key_state(name: &str, value: Option<&str>) -> String {
    let state = if value.is_some_and(|value| !value.is_empty()) {
        SET
    } else {
        NOT_SET
    };
    fill(SHOWN_AS, &[("name", name), ("state", state)])
}

/// [`MODEL_OK`] with `name` in place of `{name}`.
pub fn model_ok(name: &str) -> String {
    fill(MODEL_OK, &[("name", name)])
}

/// [`MODEL_WARNING`] with `name`, and with `reason` without its full stop. `reason` is
/// what the test of the model says; it holds no key.
pub fn model_warning(name: &str, reason: &str) -> String {
    fill(
        MODEL_WARNING,
        &[("name", name), ("reason", without_full_stop(reason))],
    )
}

/// [`AGENT_NOT_FOUND`] with `agent`, and with `reason` without its full stop.
pub fn agent_not_found(agent: &str, reason: &str) -> String {
    fill(
        AGENT_NOT_FOUND,
        &[("agent", agent), ("reason", without_full_stop(reason))],
    )
}

/// The mark of a change of the plan: `+` for [`Action::Add`], `~` for [`Action::Update`] and
/// `-` for [`Action::Remove`].
pub fn mark(action: Action) -> &'static str {
    match action {
        Action::Add => MARK_ADD,
        Action::Update => MARK_CHANGE,
        Action::Remove => MARK_REMOVE,
    }
}

/// [`REVIEW_LINE`] with the mark of [`mark`] and the sentence `line` of the change.
pub fn review_line(mark: &str, line: &str) -> String {
    fill(REVIEW_LINE, &[("mark", mark), ("line", line)])
}

/// The settings file in the review, as one line without its contents.
pub fn review_hidden(file: &str) -> String {
    fill(REVIEW_HIDDEN, &[("file", file)])
}

/// [`DIFF_ASK`] with `number` in place of `{number}`.
pub fn diff_ask(number: usize) -> String {
    fill(DIFF_ASK, &[("number", &number.to_string())])
}

/// [`AGENT_OK`] with `agent` in place of `{agent}`.
pub fn agent_ok(agent: &str) -> String {
    fill(AGENT_OK, &[("agent", agent)])
}

/// [`AGENT_STEP_LEFT`] as criterion 7.5 shows it: `step` is the line of a step
/// ([`pending_step`]), put in the middle of the sentence with a small first letter.
pub fn agent_step_left(agent: &str, step: &str) -> String {
    fill(
        AGENT_STEP_LEFT,
        &[("agent", agent), ("step", &with_small_first(step))],
    )
}

/// [`RESTORED`] with `agent`, and with `reason` without its full stop.
pub fn restored(agent: &str, reason: &str) -> String {
    fill(
        RESTORED,
        &[("agent", agent), ("reason", without_full_stop(reason))],
    )
}

/// [`RAGFLOW_DID_NOT_ANSWER`] followed by `reason`, without its full stop.
pub fn ragflow_did_not_answer(reason: &str) -> String {
    format!("{RAGFLOW_DID_NOT_ANSWER}{}", without_full_stop(reason))
}

/// The step left to the user, as a line of the progress screen.
pub fn pending_step(step: PendingUserStep) -> &'static str {
    match step {
        PendingUserStep::RestartClaudeDesktop => STEP_RESTART_DESKTOP,
        PendingUserStep::ApproveInCodex => STEP_APPROVE_CODEX,
    }
}

/// Every text of this module, for the tests that check the rules of the module docs. A text
/// that is added goes in here too.
pub const ALL: &[&str] = &[
    PATH_HINT,
    NO_RELEASE_FOLDER,
    BAD_ARGUMENT,
    NEEDS_TERMINAL,
    NO_HOME,
    NOTHING_CHANGED,
    NOT_BUILT,
    TITLE_SET_UP,
    TITLE_NOT_SET_UP,
    INSTALLED,
    INSTALLED_NOTHING,
    NEWEST,
    NEWEST_CHECKING,
    NEWEST_UNKNOWN,
    ROW_RAGFLOW,
    ROW_MODEL,
    COL_AGENT,
    COL_STATE,
    COL_CHECK,
    STATE_SET_UP,
    STATE_NOT_SET_UP,
    STATE_NOT_FOUND,
    CHECK_OK,
    CHECK_NEVER,
    ACTION_INSTALL,
    ACTION_CHANGE,
    ACTION_UPDATE_TO,
    ACTION_CHECK,
    ACTION_REMOVE,
    LEGEND,
    LEGEND_HOME,
    LEGEND_SETTINGS,
    LEGEND_AGENTS,
    LEGEND_REVIEW,
    LEGEND_DIFF,
    LEGEND_PROGRESS,
    TITLE_SETTINGS,
    ASK_RAGFLOW_ADDRESS,
    ASK_RAGFLOW_KEY,
    ASK_CF_CLIENT_ID,
    ASK_CF_CLIENT_SECRET,
    ASK_MODEL_KIND,
    ASK_MODEL_NAME,
    ASK_API_BASE,
    ASK_MODEL_KEY,
    SET,
    NOT_SET,
    SHOWN_AS,
    MODEL_TESTING,
    MODEL_OK,
    MODEL_WARNING,
    TITLE_AGENTS,
    AGENT_NOT_FOUND,
    NOTHING_SELECTED,
    TITLE_REVIEW,
    MARK_ADD,
    MARK_CHANGE,
    MARK_REMOVE,
    REVIEW_LINE,
    REVIEW_HIDDEN,
    DIFF_ASK,
    REVIEW_NOTHING,
    REVIEW_BACKUP,
    CONFIRM,
    TITLE_PROGRESS,
    CHECKING,
    DONE,
    AGENT_OK,
    AGENT_STEP_LEFT,
    RESTORED,
    RAGFLOW_DID_NOT_ANSWER,
    STEPS_LEFT,
    STEP_RESTART_DESKTOP,
    STEP_APPROVE_CODEX,
    DUMB_TERMINAL,
];
