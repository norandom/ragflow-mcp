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
//! The flows (task 7.2) add what their screens show: the notes of the home
//! screen (the record, a recovery, drift, the program), the rows and the last
//! check of an agent, the questions and the refusals of the settings screen,
//! the lines of the review and of the progress.
//!
//! Not here: the sentences of the release chain
//! ([`crate::setup::release_error`]), of the settings file
//! ([`crate::setup::settings`]) and of the check of an agent
//! ([`crate::setup::check_text`]), of the command `update` (`text_update.rs`), and the
//! hint for `PATH`, which [`crate::setup::user_path`] builds and this module only
//! re-exports ([`PATH_HINT`]).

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

/// The agent was not found on this computer, as the home screen shows its
/// state; the agents screen adds the reason ([`agent_not_found`]).
pub const STATE_NOT_FOUND: &str = "not found";

/// The last check of the agent passed.
pub const CHECK_OK: &str = "OK";

/// The agent was never checked.
pub const CHECK_NEVER: &str = "not checked yet";

/// The last check of the agent failed.
pub const CHECK_FAILED: &str = "failed";

/// The agent is set up and a step is left to the user (criterion 7.6). Contains
/// `{step}`; see [`set_up_with`].
pub const CHECK_SET_UP: &str = "set up, {step}";

/// A last check with its time. Contains `{result}` and `{when}`; see
/// [`checked_at`].
pub const CHECKED_AT: &str = "{result} ({when})";

/// A row of the home screen with its value: the RAGFlow address or the model
/// (criterion 5.2). Contains `{row}` and `{value}`; see [`row`].
pub const ROW_VALUE: &str = "{row}: {value}";

/// The value of a row of the home screen that has none yet; see [`row`].
pub const NOT_SET_YET: &str = "not set yet";

/// The model of the home screen: its name and its kind. Contains `{name}` and
/// `{kind}`; see [`model_value`].
pub const MODEL_VALUE: &str = "{name} ({kind})";

// What the home screen notes (criteria 3.7, 6.3, 6.4 and 6.6).

/// The install record could not be read, so this run goes as a first install
/// (criterion 6.6).
pub const RECORD_UNREADABLE: &str = "The file where setup keeps track of \
    installed could not be read, so setup treats this as a first install. \
    Nothing changes until you confirm.";

/// An earlier run was interrupted; where it stopped was worked out in memory
/// (criterion 6.3).
pub const RECOVERED: &str = "An earlier setup was interrupted. Setup worked out where it stopped.";

/// An interrupted change left a file that matches neither of its versions
/// (criterion 6.3). Contains `{file}`; see [`recovery_unclear`].
pub const RECOVERY_UNCLEAR: &str = "An earlier setup was interrupted while \
    changing {file}, and that file now matches neither the old nor the new \
    version. Please check it.";

/// An entry was changed outside the installer (criterion 6.4). Contains
/// `{file}`; see [`drift_changed`].
pub const DRIFT_CHANGED: &str = "{file} was changed outside setup. The review \
    shows the difference of the ragflow entry before anything is \
    overwritten.";

/// An entry was deleted outside the installer (criterion 6.4). Contains
/// `{file}`; see [`drift_missing`].
pub const DRIFT_MISSING: &str = "{file} was deleted outside setup.";

/// An entry cannot be read (criterion 6.4). Contains `{file}` and `{reason}`;
/// see [`drift_unreadable`].
pub const DRIFT_UNREADABLE: &str = "{file} could not be read: {reason}.";

/// The line above the changes of the review for a file that was changed
/// outside the installer (criterion 6.4). Contains `{file}`; see
/// [`drift_review`].
pub const DRIFT_REVIEW: &str = "{file} was changed outside setup: the \
    difference of the ragflow entry can be shown before you confirm.";

/// The installed program is not the one the record names (criterion 3.7).
pub const BINARY_CHANGED: &str =
    "The installed ragflow-claude-mcp program is not the one setup installed.";

/// There is no program where the record names one (criterion 3.7).
pub const BINARY_MISSING: &str = "The installed ragflow-claude-mcp program is missing.";

/// Nothing can be installed: no agent was found.
pub const NO_AGENT: &str = "No supported agent was found on this computer, so nothing was changed.";

/// How the review names the entry of `PATH`, which is in no file
/// (criterion 5.4).
pub const PATH_SETTING: &str = "your PATH setting";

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

/// A value that is not a key, as the settings screen shows what is there now.
/// Contains `{value}`; see [`current_value`].
pub const CURRENT_VALUE: &str = "Set now: {value}";

/// How an answer keeps the value that is set now.
pub const KEEP_CURRENT: &str = "Leave an answer empty to keep what is set now.";

/// How an answer takes an optional value out.
pub const REMOVE_ANSWER: &str = "To take out an optional value, answer with a dash alone: -";

/// `openai`, the kind of the model, as `PROVIDER` holds it.
pub const KIND_OPENAI: &str = "openai";

/// `openrouter`, the kind of the model, as `PROVIDER` holds it.
pub const KIND_OPENROUTER: &str = "openrouter";

/// An endpoint of the user's own, the third kind of the model, as the question
/// is answered. Its key goes to the setting of OpenAI, because the server sends
/// that one to any API base (decision 4 of the design).
pub const KIND_OWN: &str = "own";

/// The name of the setting of the key of RAGFlow, as a question shows what is
/// set now.
pub const RAGFLOW_KEY_NAME: &str = "RAGFLOW_API_KEY";

/// The name of the setting of the client id of Cloudflare Access.
pub const CF_CLIENT_ID_NAME: &str = "CF_ACCESS_CLIENT_ID";

/// The name of the setting of the secret of Cloudflare Access.
pub const CF_CLIENT_SECRET_NAME: &str = "CF_ACCESS_CLIENT_SECRET";

/// The name of the setting of the key of OpenAI.
pub const OPENAI_KEY_NAME: &str = "OPENAI_API_KEY";

/// The name of the setting of the key of OpenRouter.
pub const OPENROUTER_KEY_NAME: &str = "OPENROUTER_API_KEY";

// What the settings screen answers when it refuses (criteria 2.2 and 2.6).

/// The address of RAGFlow is missing or is not an address.
pub const PROBLEM_RAGFLOW_ADDRESS: &str = "The address of your RAGFlow is needed, and it starts with http:// or \
     https://.";

/// The key of RAGFlow is missing.
pub const PROBLEM_RAGFLOW_KEY: &str = "The key of RAGFlow is needed.";

/// A value the server needs cannot be taken out.
pub const PROBLEM_REQUIRED: &str = "This value is needed, so it cannot be taken out.";

/// Only one of the two Cloudflare Access values is given (criterion 2.2).
pub const PROBLEM_CF_PAIR: &str = "Give the client id and the secret of Cloudflare Access together, or \
     neither.";

/// The kind of the model is not one of the three.
pub const PROBLEM_MODEL_KIND: &str = "Answer openai, openrouter or own.";

/// A kind of the model is given without a name.
pub const PROBLEM_MODEL_NAME: &str = "Give the name of the model, or take the model out.";

/// The API base of an endpoint of the user's own is missing or is not an
/// address.
pub const PROBLEM_API_BASE: &str = "The API base of your own endpoint is needed, and it starts with \
     http:// or https://.";

// The test of the model (criterion 2.7).

/// The test of the model is running.
pub const MODEL_TESTING: &str = "Testing the model with one small call...";

/// The model answered. Contains `{name}`; see [`model_ok`].
pub const MODEL_OK: &str = "Model {name}: OK";

/// The model did not answer: a warning that names the reason, and the install goes on.
/// Contains `{name}` and `{reason}`; see [`model_warning`].
pub const MODEL_WARNING: &str = "Warning: the model {name} did not answer ({reason}). You can \
    go on, but query deepening will not work until the model answers.";

/// Why the test of the model could not run at all: the reason
/// [`model_warning`] gets then.
pub const MODEL_TEST_FAILED: &str = "the test of the model could not run";

// The program and its folder on `PATH` in the review (design.md, §3).

/// The program is copied to its permanent place. Contains `{sha}`; see
/// [`change_binary`].
pub const CHANGE_BINARY_ADD: &str = "Install the ragflow-claude-mcp program here (SHA-256 {sha})";

/// The program at its permanent place is replaced by this release's. Contains
/// `{sha}`; see [`change_binary`].
pub const CHANGE_BINARY_UPDATE: &str = "Replace the ragflow-claude-mcp program here with the one of this release \
    (SHA-256 {sha})";

/// The folder of the program is added to the user's `PATH`. Contains
/// `{folder}`; see [`change_path`].
pub const CHANGE_PATH_ADD: &str = "Add {folder} to your PATH, so that a terminal can start \
    ragflow-claude-mcp by name";

// The agents screen (criterion 5.3).

/// The title of the agents screen.
pub const TITLE_AGENTS: &str = "Which agents should get the server?";

/// An agent that was not found on this computer: listed with its reason, and it cannot be
/// chosen. Contains `{agent}` and `{reason}`; see [`agent_not_found`].
pub const AGENT_NOT_FOUND: &str = "{agent}: not found ({reason})";

/// No agent is ticked on the agents screen.
pub const NOTHING_SELECTED: &str = "Choose at least one agent, or press q to quit.";

/// One of several Claude Desktop profiles, as a line of the agents screen.
/// Contains `{path}`; see [`profile_choice`].
pub const PROFILE_CHOICE: &str = "Use the Claude Desktop profile in {path}";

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

/// The line instead of the difference of a file whose contents are never
/// shown: the settings file, and the file of an agent, which can hold the
/// secrets of its other servers (criterion 10.2). It is the line of the plan.
pub const HIDDEN_DIFF: &str = crate::setup::plan::HIDDEN_DIFF;

/// The line instead of the difference of the program, whose bytes are not
/// text. It is the line of the plan.
pub const BINARY_DIFF: &str = crate::setup::plan::BINARY_DIFF;

/// The line for a change that leaves a file as it is. It is the line of the
/// plan.
pub const NO_DIFF: &str = crate::setup::plan::NO_DIFF;

/// The name of the side of the difference of an entry where the entry does
/// not exist: it is added or removed. It is the one of the plan.
pub const NO_ENTRY: &str = crate::setup::plan::NO_ENTRY;

/// The review is empty: everything is as the user chose.
pub const REVIEW_NOTHING: &str = "Nothing needs to change.";

/// Every file is saved before it is changed (criterion 4.3).
pub const REVIEW_BACKUP: &str = "Every file is backed up before it is changed.";

/// The question of the review screen; nothing is written before the answer.
pub const CONFIRM: &str = "Make these changes? (y/n)";

/// The title of the lines of the agents that will be skipped (criterion 4.2).
pub const REVIEW_PROBLEMS: &str = "These agents will be skipped:";

/// An agent that is skipped, on the review screen and in the progress. Contains
/// `{agent}` and `{reason}`; see [`agent_skipped`].
pub const AGENT_SKIPPED: &str = "{agent} was skipped: {reason}.";

/// The changes made for an agent or for the program, in the progress. Contains
/// `{agent}` and `{count}`; see [`changes_made`].
pub const CHANGES_MADE: &str = "{agent}: {count} change(s) made.";

/// Where the backups of a run are, in the progress (criterion 4.3). Contains
/// `{dir}`; see [`backups_in`].
pub const BACKUPS_IN: &str = "Your original files were backed up to {dir}.";

/// How the progress names the part of the plan that is no agent's: the program,
/// its folder on `PATH` and the settings file.
pub const THE_INSTALL: &str = "ragflow-claude-mcp";

/// A part of the plan was put back, and some of its files could not be.
/// Contains `{reason}` and `{problems}`; see [`rollback_incomplete`].
pub const ROLLBACK_INCOMPLETE: &str = "{reason} {problems}";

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

// The update of the program (task 8.1; criteria 3.5, 3.6 and 8.2).

/// The note of the home screen instead of [`REVIEW_NOTHING`] when a newer release is known:
/// the agents are current, the program is not.
pub const HOME_UPDATE_AVAILABLE: &str =
    "Your agents are set up as you chose. A newer version of ragflow-claude-mcp is available.";

/// The first line of the results once the program was replaced (criterion 8.2). Contains
/// `{version}`; see [`updated`].
pub const UPDATED_TO: &str = "Updated to {version}.";

/// The last line of the results when an update did not finish; the line before says
/// why (criterion 3.5). An update never touches the settings or the agents; the program
/// may be replaced already when a step after that failed.
pub const UPDATE_FAILED: &str = "The update did not finish. Your settings and your agents \
    stay as they are. To check that all is in order, run ragflow-claude-mcp setup and \
    choose Check again.";

/// The note of the home screen when the install command brought a release that is not
/// newer than the installed one: its program is not copied. Contains `{brought}` and
/// `{installed}`; see [`brought_not_newer`].
pub const BROUGHT_NOT_NEWER: &str = "The install command brings {brought}, which is not \
    newer than the installed {installed}, so its program is not copied.";

/// The first line of the results when the action Update was asked for a release that is
/// not the newest stable one this run found: another tag, or a pre-release (criterion
/// 3.8). Contains `{tag}`; see [`not_newest`].
pub const NOT_NEWEST: &str = "{tag} is not the newest stable release this run found, so it \
    was not installed. Nothing was changed.";

// The numbered prompts and the run without a terminal (task 7.4; criteria 5.5, 5.6
// and 5.7).

/// One agent of the home screen as the numbered prompts list it: its state,
/// or its last check once there is one. Contains `{agent}` and `{state}`;
/// see [`home_row`].
pub const HOME_ROW: &str = "{agent}: {state}";

/// A numbered line of a screen: the number and what it names. Contains
/// `{number}` and `{choice}`; see [`numbered`].
pub const NUMBERED: &str = "{number}) {choice}";

/// The mark of an agent, or of a profile of Claude Desktop, that is chosen, as
/// the numbered prompts show it.
pub const TICKED: &str = "[x]";

/// The mark of an agent, or of a profile of Claude Desktop, that is not chosen.
pub const UNTICKED: &str = "[ ]";

/// What the numbered prompts answer on the home screen.
pub const HELP_HOME: &str = "Type the number of what to do, or q to quit.";

/// What the numbered prompts answer on the settings screen.
pub const HELP_SETTINGS: &str = "Type the number of a value to change it. Press Enter to go \
    on, b to go back, or q to quit.";

/// What the numbered prompts answer on the agents screen.
pub const HELP_AGENTS: &str = "Type the number of an agent to tick or untick it. Press Enter \
    to go on, b to go back, or q to quit.";

/// What the numbered prompts answer on the review screen.
pub const HELP_REVIEW: &str = "Type d and the number of a change, like d 1, to see its \
    difference. Type y to make these changes, b to go back, or q to quit.";

/// The prompt under every question of the numbered prompts.
pub const ANSWER_PROMPT: &str = "Your answer:";

/// What was typed is none of the choices of the screen; the question comes
/// again.
pub const BAD_CHOICE: &str = "That is not one of the choices.";

/// The line under a question of the numbered prompts once it was answered,
/// when the answer may be shown again. Contains `{answer}`; see
/// [`answer_given`].
pub const ANSWER_GIVEN: &str = "Your answer: {answer}";

/// The line under a question of the numbered prompts once a key was typed
/// for it: the answer is never shown (criterion 2.8).
pub const ANSWER_HIDDEN: &str = "Your answer is taken, and it is not shown.";

/// The run without a terminal: nobody can answer, so nothing is asked.
pub const NO_TERMINAL: &str = "There is no terminal window to ask in, so setup does not ask: \
    it installs the server into every agent it finds, with the settings of this \
    environment.";

/// [`HOME_ROW`] with the agent and what the line shows for it.
pub fn home_row(agent: &str, state: &str) -> String {
    fill(HOME_ROW, &[("agent", agent), ("state", state)])
}

/// [`NUMBERED`] with the number and its line.
pub fn numbered(number: usize, choice: &str) -> String {
    fill(
        NUMBERED,
        &[("number", &number.to_string()), ("choice", choice)],
    )
}

/// [`ANSWER_GIVEN`] with the answer that was typed.
pub fn answer_given(answer: &str) -> String {
    fill(ANSWER_GIVEN, &[("answer", answer)])
}

// The full-screen menu (task 7.3; criteria 5.1 and 5.10).

/// The title of the screen that says setup is working: the state is loaded, a home action
/// runs, the model is tested or the changes are applied and checked.
pub const TITLE_WORKING: &str = "Setup is working";

/// The line while setup reads this computer at the start.
pub const STARTING: &str = "Looking at this computer...";

/// The line while a home action runs and setup has nothing more precise to say.
pub const WORKING: &str = "Please wait. This can take a minute.";

/// How long a step has been running, under the line that names it. Contains `{seconds}`;
/// see [`working_for`].
pub const WORKING_FOR: &str = "{seconds} seconds so far.";

/// The keys while setup works: none is taken until it is done.
pub const LEGEND_WORKING: &str = "please wait · the keys work again when setup is done";

/// The line where an answer is typed, and where a typed answer is shown under its
/// question. Contains `{answer}`; see [`answer_line`]. For a key, `{answer}` is a star
/// for each character typed (criterion 2.8).
pub const ANSWER_LINE: &str = "Answer: {answer}";

/// The last line of the review screen, above the keys: Enter writes, Esc writes nothing
/// (criterion 5.4).
pub const REVIEW_ASK: &str =
    "Press Enter to make these changes, or press Esc to leave without changing anything.";

/// How the review marks a change whose file was changed outside the installer
/// (criterion 6.4).
pub const DRIFTED_MARK: &str = "(changed outside setup)";

/// Why the menu closed before the user left it (a key could not be read, the screen could
/// not be drawn). Contains `{reason}`; see [`menu_stopped`].
pub const MENU_STOPPED: &str =
    "The menu stopped before it could go on ({reason}). Run setup again in a terminal window.";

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

/// [`ROW_VALUE`] with the name of the row and its value.
pub fn row(row: &str, value: &str) -> String {
    fill(ROW_VALUE, &[("row", row), ("value", value)])
}

/// [`MODEL_VALUE`] with the name of the model and its kind.
pub fn model_value(name: &str, kind: &str) -> String {
    fill(MODEL_VALUE, &[("name", name), ("kind", kind)])
}

/// [`CHECK_SET_UP`] with the line of a step ([`pending_step`]) that is left
/// to the user, in the middle of the sentence with a small first letter.
pub fn set_up_with(step: &str) -> String {
    fill(CHECK_SET_UP, &[("step", &with_small_first(step))])
}

/// [`CHECKED_AT`] with the result of a check and the time it ran.
pub fn checked_at(result: &str, when: &str) -> String {
    fill(CHECKED_AT, &[("result", result), ("when", when)])
}

/// [`CURRENT_VALUE`] with the value that is set now.
pub fn current_value(value: &str) -> String {
    fill(CURRENT_VALUE, &[("value", value)])
}

/// [`RECOVERY_UNCLEAR`] with `file`.
pub fn recovery_unclear(file: &str) -> String {
    fill(RECOVERY_UNCLEAR, &[("file", file)])
}

/// [`DRIFT_CHANGED`] with `file`.
pub fn drift_changed(file: &str) -> String {
    fill(DRIFT_CHANGED, &[("file", file)])
}

/// [`DRIFT_MISSING`] with `file`.
pub fn drift_missing(file: &str) -> String {
    fill(DRIFT_MISSING, &[("file", file)])
}

/// [`DRIFT_UNREADABLE`] with `file`, and with `reason` without its full stop.
pub fn drift_unreadable(file: &str, reason: &str) -> String {
    fill(
        DRIFT_UNREADABLE,
        &[("file", file), ("reason", without_full_stop(reason))],
    )
}

/// [`DRIFT_REVIEW`] with `file`.
pub fn drift_review(file: &str) -> String {
    fill(DRIFT_REVIEW, &[("file", file)])
}

/// [`PROFILE_CHOICE`] with the folder of the profile.
pub fn profile_choice(path: &str) -> String {
    fill(PROFILE_CHOICE, &[("path", path)])
}

/// [`AGENT_SKIPPED`] with `agent`, and with `reason` without its full stop.
pub fn agent_skipped(agent: &str, reason: &str) -> String {
    fill(
        AGENT_SKIPPED,
        &[("agent", agent), ("reason", without_full_stop(reason))],
    )
}

/// [`CHANGES_MADE`] with `agent` and the number of its changes.
pub fn changes_made(agent: &str, count: usize) -> String {
    fill(
        CHANGES_MADE,
        &[("agent", agent), ("count", &count.to_string())],
    )
}

/// [`BACKUPS_IN`] with the folder of the backups.
pub fn backups_in(dir: &str) -> String {
    fill(BACKUPS_IN, &[("dir", dir)])
}

/// [`ROLLBACK_INCOMPLETE`] with the reason and the files that could not be put
/// back, one after the other.
pub fn rollback_incomplete(reason: &str, problems: &[String]) -> String {
    fill(
        ROLLBACK_INCOMPLETE,
        &[("reason", reason), ("problems", &problems.join("; "))],
    )
}

/// [`CHANGE_BINARY_ADD`] or [`CHANGE_BINARY_UPDATE`], with the SHA-256 of
/// the program.
pub fn change_binary(update: bool, sha: &str) -> String {
    let template = if update {
        CHANGE_BINARY_UPDATE
    } else {
        CHANGE_BINARY_ADD
    };
    fill(template, &[("sha", sha)])
}

/// [`CHANGE_PATH_ADD`] with the folder of the program.
pub fn change_path(folder: &str) -> String {
    fill(CHANGE_PATH_ADD, &[("folder", folder)])
}

/// The step left to the user, as a line of the progress screen.
pub fn pending_step(step: PendingUserStep) -> &'static str {
    match step {
        PendingUserStep::RestartClaudeDesktop => STEP_RESTART_DESKTOP,
        PendingUserStep::ApproveInCodex => STEP_APPROVE_CODEX,
    }
}

/// [`UPDATED_TO`] with `version` in place of `{version}`.
pub fn updated(version: &str) -> String {
    fill(UPDATED_TO, &[("version", version)])
}

/// [`BROUGHT_NOT_NEWER`] with `brought` and `installed` in place of their
/// placeholders.
pub fn brought_not_newer(brought: &str, installed: &str) -> String {
    fill(
        BROUGHT_NOT_NEWER,
        &[("brought", brought), ("installed", installed)],
    )
}

/// [`NOT_NEWEST`] with `tag` in place of `{tag}`.
pub fn not_newest(tag: &str) -> String {
    fill(NOT_NEWEST, &[("tag", tag)])
}

/// [`WORKING_FOR`] with the number of seconds a step has been running.
pub fn working_for(seconds: u64) -> String {
    fill(WORKING_FOR, &[("seconds", &seconds.to_string())])
}

/// [`ANSWER_LINE`] with the answer, or with a star for each character of a key.
pub fn answer_line(answer: &str) -> String {
    fill(ANSWER_LINE, &[("answer", answer)])
}

/// [`MENU_STOPPED`] with the reason, without its full stop.
pub fn menu_stopped(reason: &str) -> String {
    fill(MENU_STOPPED, &[("reason", without_full_stop(reason))])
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
    CHECK_FAILED,
    CHECK_SET_UP,
    CHECKED_AT,
    ROW_VALUE,
    NOT_SET_YET,
    MODEL_VALUE,
    RECORD_UNREADABLE,
    RECOVERED,
    RECOVERY_UNCLEAR,
    DRIFT_CHANGED,
    DRIFT_MISSING,
    DRIFT_UNREADABLE,
    DRIFT_REVIEW,
    BINARY_CHANGED,
    BINARY_MISSING,
    NO_AGENT,
    PATH_SETTING,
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
    CURRENT_VALUE,
    KEEP_CURRENT,
    REMOVE_ANSWER,
    KIND_OPENAI,
    KIND_OPENROUTER,
    KIND_OWN,
    RAGFLOW_KEY_NAME,
    CF_CLIENT_ID_NAME,
    CF_CLIENT_SECRET_NAME,
    OPENAI_KEY_NAME,
    OPENROUTER_KEY_NAME,
    PROBLEM_RAGFLOW_ADDRESS,
    PROBLEM_RAGFLOW_KEY,
    PROBLEM_REQUIRED,
    PROBLEM_CF_PAIR,
    PROBLEM_MODEL_KIND,
    PROBLEM_MODEL_NAME,
    PROBLEM_API_BASE,
    MODEL_TESTING,
    MODEL_OK,
    MODEL_WARNING,
    MODEL_TEST_FAILED,
    CHANGE_BINARY_ADD,
    CHANGE_BINARY_UPDATE,
    CHANGE_PATH_ADD,
    TITLE_AGENTS,
    AGENT_NOT_FOUND,
    NOTHING_SELECTED,
    PROFILE_CHOICE,
    TITLE_REVIEW,
    MARK_ADD,
    MARK_CHANGE,
    MARK_REMOVE,
    REVIEW_LINE,
    REVIEW_HIDDEN,
    DIFF_ASK,
    HIDDEN_DIFF,
    BINARY_DIFF,
    NO_DIFF,
    NO_ENTRY,
    REVIEW_NOTHING,
    REVIEW_BACKUP,
    CONFIRM,
    REVIEW_PROBLEMS,
    AGENT_SKIPPED,
    CHANGES_MADE,
    BACKUPS_IN,
    THE_INSTALL,
    ROLLBACK_INCOMPLETE,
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
    HOME_UPDATE_AVAILABLE,
    UPDATED_TO,
    UPDATE_FAILED,
    BROUGHT_NOT_NEWER,
    NOT_NEWEST,
    HOME_ROW,
    NUMBERED,
    TICKED,
    UNTICKED,
    HELP_HOME,
    HELP_SETTINGS,
    HELP_AGENTS,
    HELP_REVIEW,
    ANSWER_PROMPT,
    BAD_CHOICE,
    ANSWER_GIVEN,
    ANSWER_HIDDEN,
    NO_TERMINAL,
    TITLE_WORKING,
    STARTING,
    WORKING,
    WORKING_FOR,
    LEGEND_WORKING,
    ANSWER_LINE,
    REVIEW_ASK,
    DRIFTED_MARK,
    MENU_STOPPED,
];
