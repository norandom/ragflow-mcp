//! Tests of the controller of the screens (task 7.2): the home model and its
//! actions, the settings, a first install that applies, checks, stores the
//! record and shows the progress, the second install that has nothing to
//! change, a change of the model, a cancel before the confirm, an agent that
//! was not detected, an entry changed outside the installer, drift and
//! recovery. Temporary homes and the agent doubles. Laid out as the tests of
//! mmhmem (`src/setup/ui/flow_tests.rs` of that project, Apache-2.0).

use std::path::{Path, PathBuf};

use httpmock::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::setup::agents::AgentId;
use crate::setup::check::SessionFailure;
use crate::setup::model_check::ModelOutcome;
use crate::setup::record::{CheckResult, CheckStep, EntryState, Target};
use crate::setup::ui::fixtures::{
    ALL, FOREIGN_TOKEN, Fx, MODEL_KEY, MODEL_NAME, PROGRAM, RAGFLOW_ADDRESS, RAGFLOW_KEY,
    agent_record, answer_settings, at, fx, install, record, tag, with_clis,
};
use crate::setup::user_path::PATH_HINT;

/// The line of the hint for `PATH` in a home whose program is in
/// `~/.local/bin`.
fn hint() -> String {
    PATH_HINT.replace("{folder}", "$HOME/.local/bin")
}

/// The texts of the settings file of `fx`, parsed.
fn settings_of(fx: &Fx) -> Value {
    let text = std::fs::read_to_string(fx.settings()).expect("the settings file");
    serde_json::from_str(&text).expect("the settings file is JSON")
}

/// Every string a screen shows from `flow` right now: the home screen, the
/// settings, the agents, the review with the difference of every one of its
/// items, and the progress. Call it at each screen.
fn screens(flow: &Flow) -> String {
    let mut all = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        flow.home(),
        flow.settings(),
        flow.agent_choices(),
        flow.review(),
        flow.progress()
    );
    for item in flow.review().items() {
        all.push_str(&format!(
            "\n{} {}",
            flow.diff_file(item.index),
            flow.diff(item.index)
        ));
    }
    all
}

#[test]
fn a_fresh_home_offers_only_install() {
    let fx = with_clis();
    let flow = fx.flow(Newest::Checking);
    assert_eq!(
        flow.release_source(),
        super::super::Releases::github().source
    );
    assert_eq!(flow.newest(), &Newest::Checking);
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
    assert!(flow.progress().is_none() && flow.record().is_none());
    let home = flow.home();
    assert_eq!(home.actions, [HomeAction::Install]);
    assert_eq!(home.title, "ragflow-claude-mcp v0.4.0 is not set up yet");
    assert_eq!(home.installed, text::INSTALLED_NOTHING);
    assert_eq!(home.newest, text::NEWEST_CHECKING);
    assert_eq!(
        home.ragflow,
        text::row(text::ROW_RAGFLOW, text::NOT_SET_YET)
    );
    assert_eq!(home.model, text::row(text::ROW_MODEL, text::NOT_SET_YET));
    assert!(home.notes.is_empty(), "{:?}", home.notes);
    assert_eq!(home.rows.len(), ALL.len());
    for row in &home.rows {
        assert_eq!(row.state, AgentState::NotSetUp);
        assert_eq!(row.state_text(), text::STATE_NOT_SET_UP);
        assert_eq!(row.last_check, text::CHECK_NEVER);
    }
    assert_eq!(HomeAction::Install.label(), "Install");
    assert_eq!(HomeAction::Change.label(), "Change");
    assert_eq!(HomeAction::Check.label(), "Check again");
}

#[test]
fn the_newest_release_is_shown_as_it_is_known() {
    let fx = with_clis();
    let mut flow = fx.flow(Newest::Known(tag("v0.4.1")));
    assert_eq!(flow.home().newest, text::newest("v0.4.1"));
    assert_eq!(flow.newest(), &Newest::Known(tag("v0.4.1")));
    flow.set_newest(Newest::Unknown);
    assert_eq!(flow.home().newest, text::NEWEST_UNKNOWN);
}

#[test]
fn a_home_without_any_agent_offers_nothing() {
    let fx = fx();
    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert!(home.actions.is_empty(), "{:?}", home.actions);
    assert!(
        home.notes.contains(&text::NO_AGENT.to_owned()),
        "{:?}",
        home.notes
    );
    for row in home.rows {
        assert!(
            matches!(row.state, AgentState::NotFound(_)),
            "{:?}",
            row.agent
        );
    }
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    // Nothing is detected: nothing is ticked, and the agents screen does not
    // let go.
    assert!(flow.selection().is_empty());
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Agents);
    assert!(flow.selection().agents().is_empty());
}

#[test]
fn an_agent_that_was_not_detected_is_listed_with_its_reason_and_cannot_be_chosen() {
    let fx = with_clis();
    let claude = fx.home.bin().join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    std::fs::remove_file(&claude).expect("take Claude Code off the PATH");
    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    let AgentState::NotFound(reason) = &home.rows[0].state else {
        panic!("Claude Code is not found")
    };
    assert!(reason.contains("claude"), "{reason}");
    // The row says `not found`; the reason is in the row, and the agents
    // screen shows it.
    assert_eq!(home.rows[0].state_text(), text::STATE_NOT_FOUND);
    assert_eq!(home.rows[0].reason(), Some(reason.as_str()));
    assert_eq!(
        text::agent_not_found("Claude Code", reason),
        format!("{}: {} ({reason})", "Claude Code", text::STATE_NOT_FOUND)
    );
    for row in &home.rows[1..] {
        assert_eq!(row.state, AgentState::NotSetUp, "{:?}", row.agent);
        assert_eq!(row.reason(), None);
    }
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(
        flow.selection().agents(),
        [
            AgentId::ClaudeDesktop,
            AgentId::Codex,
            AgentId::OpenCode,
            AgentId::Antigravity,
        ]
    );
    let choices = flow.agent_choices();
    let found = [
        text::agent_not_found("Claude Code", reason),
        "Claude Desktop".to_owned(),
        "Codex".to_owned(),
        "OpenCode".to_owned(),
        "Antigravity".to_owned(),
    ];
    assert_eq!(choices.len(), ALL.len());
    for (choice, label) in choices.iter().zip(found) {
        let Choice::Agent { agent, .. } = choice else {
            panic!("an agent line")
        };
        assert_eq!(
            choice,
            &Choice::Agent {
                agent: *agent,
                label,
                available: *agent != AgentId::ClaudeCode,
                checked: *agent != AgentId::ClaudeCode,
            }
        );
    }
    // A line of an agent that was not detected cannot be ticked; a found one
    // toggles.
    flow.toggle_choice(&choices[0]);
    assert!(!flow.selection().contains(AgentId::ClaudeCode));
    flow.toggle_choice(&choices[2]);
    assert!(!flow.selection().contains(AgentId::Codex));
    assert!(flow.has_selection());
    flow.toggle_choice(&choices[2]);
    assert!(flow.selection().contains(AgentId::Codex));
}

/// The fields of the questions of the settings screen.
fn fields(view: &SettingsView) -> Vec<Field> {
    view.questions
        .iter()
        .map(|question| question.field)
        .collect()
}

/// The paths of the files an install writes in `fx`, besides the settings file.
fn agent_files(fx: &Fx) -> Vec<PathBuf> {
    let home = fx.home.home();
    [
        home.join(".claude.json"),
        home.join(".config")
            .join("Claude")
            .join("claude_desktop_config.json"),
        home.join(".codex").join("config.toml"),
        home.join(".config").join("opencode").join("opencode.jsonc"),
        home.join(".gemini").join("config").join("mcp_config.json"),
    ]
    .to_vec()
}

/// `path` with the home folder of `fx` shown as `~`.
fn tidy(fx: &Fx, path: &Path) -> String {
    path.display()
        .to_string()
        .replace(&fx.home.home().display().to_string(), "~")
}

#[test]
fn a_first_install_asks_the_settings_before_the_agents_and_the_review_lists_every_change() {
    let fx = with_clis();
    let before = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);

    // The settings come first (criterion 5.4), in the order of criterion 2.6.
    let view = flow.settings();
    assert_eq!(
        fields(&view),
        [
            Field::RagflowAddress,
            Field::RagflowKey,
            Field::CfClientId,
            Field::CfClientSecret,
            Field::ModelKind,
            Field::ModelName,
        ]
    );
    for question in &view.questions {
        assert_eq!(question.prompt, question.field.prompt());
        // A key is shown only as `not set`; so is the client id, half of a
        // token.
        let expected = match question.field {
            Field::RagflowKey => text::key_state(text::RAGFLOW_KEY_NAME, None),
            Field::CfClientId => text::key_state(text::CF_CLIENT_ID_NAME, None),
            Field::CfClientSecret => text::key_state(text::CF_CLIENT_SECRET_NAME, None),
            _ => text::NOT_SET.to_owned(),
        };
        assert_eq!(question.current, expected, "{:?}", question.field);
    }
    assert_eq!(
        view.questions.iter().map(|q| q.hidden).collect::<Vec<_>>(),
        [false, true, false, true, false, false]
    );
    assert!(view.problem.is_none() && view.model_test.is_none());
    assert!(!view.test_pending, "no model is wanted yet");

    // A refused answer names why and is not kept (criteria 2.6 and 2.8).
    assert_eq!(
        flow.answer_settings(Field::RagflowAddress, "ragflow.example"),
        Err(text::PROBLEM_RAGFLOW_ADDRESS)
    );
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_RAGFLOW_ADDRESS)
    );
    assert_eq!(
        flow.answer_settings(Field::RagflowAddress, RAGFLOW_ADDRESS),
        Ok(())
    );
    assert_eq!(flow.settings().problem, None);
    assert_eq!(
        flow.answer_settings(Field::RagflowKey, "-"),
        Err(text::PROBLEM_REQUIRED)
    );
    assert_eq!(flow.answer_settings(Field::RagflowKey, RAGFLOW_KEY), Ok(()));
    assert_eq!(
        flow.answer_settings(Field::ModelKind, "gpt"),
        Err(text::PROBLEM_MODEL_KIND)
    );
    assert_eq!(flow.answer_settings(Field::ModelKind, "OpenAI"), Ok(()));
    assert!(
        !flow.settings().test_pending,
        "a kind without a name is no model"
    );
    assert_eq!(flow.answer_settings(Field::ModelName, MODEL_NAME), Ok(()));
    let view = flow.settings();
    assert!(view.test_pending, "a model is wanted and was not tested");
    assert!(view.model_test.is_none());
    // The key of the model is asked once there is a model, under the name of
    // its kind.
    assert_eq!(fields(&view).last(), Some(&Field::ModelKey));
    let key_question = view.questions.last().expect("the key of the model");
    assert!(key_question.hidden);
    assert_eq!(
        key_question.current,
        text::key_state(text::OPENAI_KEY_NAME, None)
    );
    assert_eq!(flow.answer_settings(Field::ModelKey, MODEL_KEY), Ok(()));
    assert!(flow.settings().test_pending);

    // Leaving runs the test of the model once, with the entered values
    // (criterion 2.7).
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.settings().model_test, Some(text::model_ok(MODEL_NAME)));
    assert_eq!(
        fx.model.asked(),
        [crate::setup::model_check::ModelInput {
            provider: "openai".to_owned(),
            model: MODEL_NAME.to_owned(),
            api_base: None,
            key: Some(MODEL_KEY.to_owned()),
        }]
    );

    // Every detected agent is ticked (criterion 5.3).
    assert_eq!(flow.selection().agents(), ALL);
    assert_eq!(flow.leave_agents(), Next::Review);

    // The review lists every change by file, with the settings file as one line
    // without its contents (criterion 5.4).
    let review = flow.review();
    assert!(!review.is_empty());
    assert_eq!(review.intro, [text::model_ok(MODEL_NAME)]);
    assert_eq!(review.notes, [text::REVIEW_BACKUP]);
    assert!(review.problems.is_empty(), "{:?}", review.problems);
    let files: Vec<String> = review
        .groups
        .iter()
        .map(|group| group.file.clone())
        .collect();
    let mut expected = vec![tidy(&fx, &fx.settings())];
    expected.extend(agent_files(&fx).iter().map(|file| tidy(&fx, file)));
    assert_eq!(files, expected);
    for group in &review.groups[1..] {
        assert_eq!(group.items.len(), 1, "{}", group.file);
        assert_eq!(group.items[0].mark, text::MARK_ADD);
        // One line says what changes (criterion 5.4) ...
        assert!(
            group.items[0].summary.contains("ragflow"),
            "{}",
            group.items[0].summary
        );
        // ... and the difference shows the entry alone, here as added
        // (criterion 10.2): the other server of the file and its token stay
        // out. The one exception is `~/.claude.json`, which also holds the
        // history of the user: its difference is never shown.
        assert!(!group.items[0].drifted, "{}", group.file);
        let diff = flow.diff(group.items[0].index);
        if group.file == tidy(&fx, &agent_files(&fx)[0]) {
            assert!(group.items[0].hidden);
            assert_eq!(diff, text::HIDDEN_DIFF);
            continue;
        }
        assert!(!group.items[0].hidden, "{}", group.file);
        assert!(diff.contains(text::NO_ENTRY), "{diff}");
        assert!(diff.contains("\"RAGFLOW_CONFIG_PATH\":"), "{diff}");
        assert!(
            !diff.contains(FOREIGN_TOKEN) && !diff.contains("\"other\""),
            "{diff}"
        );
    }
    let settings = &review.groups[0].items[0];
    assert!(
        settings.hidden,
        "the difference of the settings file is never shown"
    );
    assert!(!settings.drifted);
    assert_eq!(settings.mark, text::MARK_ADD);
    assert_eq!(
        settings.summary,
        text::review_hidden(&tidy(&fx, &fx.settings()))
    );
    assert_eq!(flow.diff(settings.index), text::HIDDEN_DIFF);
    assert_eq!(flow.diff_file(settings.index), tidy(&fx, &fx.settings()));
    assert_eq!(flow.diff(99), "");
    assert_eq!(flow.diff_file(99), "");
    assert_eq!(review.items().len(), review.groups.len());

    // Nothing is written before the confirm (criterion 5.4).
    assert_eq!(fx.digest(), before, "nothing is written before the confirm");

    flow.confirm();
    assert_eq!(flow.exit_code(), 0);
    let progress = flow.progress().expect("the results");
    assert!(
        progress.lines[0].starts_with("Your original files were backed up to "),
        "{:?}",
        progress.lines
    );
    assert!(progress.lines.contains(&text::CHECKING.to_owned()));
    for line in [
        "Claude Code: OK",
        "Claude Desktop: set up, restart Claude Desktop",
        "Codex: set up, approve the server in Codex",
        "OpenCode: OK",
        "Antigravity: OK",
    ] {
        assert!(
            progress.lines.iter().any(|shown| shown == line),
            "{line}: {:?}",
            progress.lines
        );
    }
    assert!(
        progress
            .lines
            .iter()
            .any(|line| line == &text::model_ok(MODEL_NAME))
    );
    assert_eq!(
        progress.steps_left,
        [
            text::STEP_RESTART_DESKTOP.to_owned(),
            text::STEP_APPROVE_CODEX.to_owned(),
            hint(),
        ]
    );
    let all = progress.all_lines();
    assert!(all.contains(&text::DONE.to_owned()));
    assert!(all.contains(&text::STEPS_LEFT.to_owned()));
    assert_eq!(fx.probe.seen().len(), ALL.len(), "one session per agent");
}

#[test]
fn a_first_install_writes_the_settings_file_for_the_owner_only_and_names_it_in_the_record() {
    let fx = with_clis();
    install(&fx);

    // The keys the installer asks about, and nothing else (criterion 2.2).
    let settings = settings_of(&fx);
    assert_eq!(settings["RAGFLOW_BASE_URL"], RAGFLOW_ADDRESS);
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert_eq!(settings["PROVIDER"], "openai");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    assert_eq!(
        settings.as_object().map(|keys| keys.len()),
        Some(5),
        "{settings}"
    );
    // The file is for the owner only (criterion 10.1).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(fx.settings())
            .expect("the settings file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(windows)]
    crate::setup::fsx::tests::windows::assert_current_user_only(&fx.settings());

    // The record names the release, the program and the settings file, and
    // holds the last check of every agent (criteria 6.1 and 6.5) but no hash
    // of the settings file (criterion 6.2).
    let flow = fx.flow(Newest::Unknown);
    let record = flow.record().expect("the record");
    assert_eq!(
        record,
        &fx.deps.store.load().expect("load").expect("record")
    );
    assert_eq!(record.release, Some(tag("v0.4.0")));
    assert_eq!(
        record.binary,
        Some(crate::setup::record::BinaryInfo {
            path: fx.deps.binary.clone(),
            sha256: crate::setup::record::Sha256Hex::of(PROGRAM),
        })
    );
    assert_eq!(record.settings_file, Some(fx.settings()));
    assert_eq!(
        record.path_entry.as_ref().map(|entry| entry.added),
        Some(false)
    );
    assert!(
        record
            .managed
            .iter()
            .all(|entry| !matches!(entry.target, Target::File { .. })),
        "the settings file is not a managed entry"
    );
    for id in ALL {
        let agent = &record.agents[&id];
        assert!(!agent.managed.is_empty(), "{id:?}");
        assert!(
            agent
                .managed
                .iter()
                .all(|entry| entry.state == EntryState::Done)
        );
        let last = agent.last_check.as_ref().expect("a last check");
        let expected = if matches!(id, AgentId::ClaudeDesktop | AgentId::Codex) {
            CheckResult::UserStepsPending
        } else {
            CheckResult::Pass
        };
        assert_eq!(last.result, expected, "{id:?}");
    }
    assert_eq!(
        record.agents[&AgentId::ClaudeDesktop].pending_user_steps,
        [crate::setup::record::PendingUserStep::RestartClaudeDesktop]
    );
    assert_eq!(
        record.agents[&AgentId::Codex].pending_user_steps,
        [crate::setup::record::PendingUserStep::ApproveInCodex]
    );
    assert!(
        record.agents[&AgentId::ClaudeCode]
            .pending_user_steps
            .is_empty()
    );

    // Every entry names the settings file, and the rest of each file stays
    // (criterion 4.1).
    for file in agent_files(&fx) {
        let text = std::fs::read_to_string(&file).expect("the file of an agent");
        assert!(text.contains("RAGFLOW_CONFIG_PATH"), "{}", file.display());
        assert!(text.contains("ragflow"), "{}", file.display());
    }
    let claude = std::fs::read_to_string(fx.home.home().join(".claude.json")).expect("claude");
    assert!(claude.contains("\"other\"") && claude.contains("numStartups"));
    let opencode = std::fs::read_to_string(&agent_files(&fx)[3]).expect("the file of OpenCode");
    assert!(opencode.contains("// keep me") && opencode.contains("dark"));
}

#[test]
fn a_second_install_changes_nothing() {
    let fx = with_clis();
    install(&fx);
    let mut files = agent_files(&fx);
    files.push(fx.settings());
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("read"))
        .collect();

    // The second run finds everything current: nothing to change, no install
    // offered.
    let digest = fx.digest();
    let flow = fx.flow(Newest::Known(tag("v0.4.0")));
    let home = flow.home();
    assert_eq!(home.title, "ragflow-claude-mcp v0.4.0 is set up");
    assert_eq!(home.installed, "Installed: v0.4.0");
    assert_eq!(home.newest, "Newest release: v0.4.0");
    assert_eq!(home.ragflow, text::row(text::ROW_RAGFLOW, RAGFLOW_ADDRESS));
    assert_eq!(
        home.model,
        text::row(text::ROW_MODEL, &text::model_value(MODEL_NAME, "openai"))
    );
    assert!(
        home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );
    for row in &home.rows {
        assert_eq!(row.state, AgentState::SetUp);
        assert_eq!(row.state_text(), text::STATE_SET_UP);
        assert_ne!(row.last_check, text::CHECK_NEVER);
    }
    assert!(
        home.rows[0].last_check.starts_with("OK ("),
        "{}",
        home.rows[0].last_check
    );
    assert!(
        home.rows[1]
            .last_check
            .starts_with("set up, restart Claude Desktop (")
    );
    assert!(
        home.rows[2]
            .last_check
            .starts_with("set up, approve the server in Codex (")
    );
    assert_eq!(fx.digest(), digest, "`load` writes nothing");

    // Going through the whole flow again with every answer kept changes no
    // file.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    let view = flow.settings();
    let current: Vec<String> = view.questions.iter().map(|q| q.current.clone()).collect();
    assert_eq!(
        current,
        [
            text::current_value(RAGFLOW_ADDRESS),
            text::key_state(text::RAGFLOW_KEY_NAME, Some(RAGFLOW_KEY)),
            text::key_state(text::CF_CLIENT_ID_NAME, None),
            text::key_state(text::CF_CLIENT_SECRET_NAME, None),
            text::current_value("openai"),
            text::current_value(MODEL_NAME),
            text::key_state(text::OPENAI_KEY_NAME, Some(MODEL_KEY)),
        ]
    );
    assert!(
        view.test_pending,
        "before every review the model is tested again"
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.selection().agents(), ALL);
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert!(review.is_empty(), "{:?}", review.groups);
    assert_eq!(review.intro, [text::model_ok(MODEL_NAME)]);
    assert_eq!(review.notes, [text::REVIEW_NOTHING.to_owned()]);
    assert_eq!(fx.digest(), digest, "nothing is written before the confirm");
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let progress = flow.progress().expect("the results");
    assert!(progress.lines.contains(&text::CHECKING.to_owned()));
    assert!(
        !progress
            .lines
            .iter()
            .any(|line| line.contains("change(s) made"))
    );
    assert_eq!(
        fx.model.asked().len(),
        2,
        "once at the install, once before this review"
    );
    assert_eq!(
        flow.record(),
        Some(&fx.deps.store.load().expect("load").expect("record"))
    );
    for (file, bytes) in files.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
}

#[test]
fn a_change_of_the_model_rewrites_only_that_key() {
    let fx = with_clis();
    install(&fx);
    // A key of the user's own in the settings file stays (criterion 2.9).
    let mut settings = settings_of(&fx);
    settings["RAGFLOW_LOG"] = Value::String("debug".to_owned());
    std::fs::write(
        fx.settings(),
        serde_json::to_string(&settings).expect("JSON"),
    )
    .expect("the settings file");
    let before: Vec<Vec<u8>> = agent_files(&fx)
        .iter()
        .map(|file| std::fs::read(file).expect("read"))
        .collect();

    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert!(
        !home.notes.iter().any(|note| note.contains("outside setup")),
        "the settings file is the user's: {:?}",
        home.notes
    );
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(flow.answer_settings(Field::ModelName, "gpt-4.1"), Ok(()));
    assert!(flow.settings().test_pending, "a new model is tested again");
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(
        fx.model.asked().last().map(|input| input.model.as_str()),
        Some("gpt-4.1")
    );
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert_eq!(review.intro, [text::model_ok("gpt-4.1")]);
    // Only the settings file changes, and it is the one line without contents.
    assert_eq!(review.groups.len(), 1, "{:?}", review.groups);
    let item = &review.groups[0].items[0];
    assert_eq!(item.mark, text::MARK_CHANGE);
    assert!(item.hidden);
    assert_eq!(flow.diff(item.index), text::HIDDEN_DIFF);

    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    assert_eq!(settings["DSPY_MODEL"], "gpt-4.1");
    assert_eq!(settings["RAGFLOW_BASE_URL"], RAGFLOW_ADDRESS);
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    assert_eq!(settings["RAGFLOW_LOG"], "debug");
    for (file, bytes) in agent_files(&fx).iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
}

#[test]
fn a_cancel_before_the_confirm_changes_nothing_and_gives_the_code_2() {
    let fx = with_clis();
    let digest = fx.digest();
    // A cancel on each screen before the confirm: nothing is written.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
    assert_eq!(flow.leave_agents(), Next::Review);
    assert!(!flow.review().is_empty());
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
    assert_eq!(fx.digest(), digest, "a cancel writes nothing");

    // A confirm with no plan does nothing at all.
    let mut again = fx.flow(Newest::Unknown);
    again.confirm();
    assert!(again.progress().is_none());
    assert_eq!(again.exit_code(), super::super::EXIT_CANCELLED);
    assert_eq!(fx.digest(), digest);

    // The same on an installed system: Change up to the review, then a cancel.
    install(&fx);
    let installed = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(
        flow.answer_settings(Field::RagflowAddress, "https://elsewhere.example"),
        Ok(())
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    assert!(!flow.review().is_empty());
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
    assert_eq!(fx.digest(), installed, "a cancel writes nothing");
}

#[test]
fn an_entry_changed_outside_the_installer_is_asked_about() {
    let fx = with_clis();
    install(&fx);
    // The user edits the entry of Codex outside the installer.
    let codex = agent_files(&fx)[2].clone();
    let text = std::fs::read_to_string(&codex).expect("the file of Codex");
    std::fs::write(&codex, text.replace("ragflow-claude-mcp", "another-server"))
        .expect("the edit outside the installer");
    let shown = tidy(&fx, &codex);
    let digest = fx.digest();

    // The home screen notes it (criterion 6.4) and offers the install again.
    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert!(
        home.notes.contains(&text::drift_changed(&shown)),
        "{:?}",
        home.notes
    );
    assert!(!home.notes.contains(&text::REVIEW_NOTHING.to_owned()));
    assert_eq!(
        home.actions,
        [
            HomeAction::Install,
            HomeAction::Change,
            HomeAction::Check,
            HomeAction::Remove
        ]
    );

    // The review names the change above its list and marks its item, before
    // anything is overwritten (criterion 6.4), and the difference of the entry
    // shows what was changed outside: the entry alone, so the token of the
    // other server in the file stays out (criterion 10.2).
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    let review = flow.review();
    assert!(
        review.intro.contains(&text::drift_review(&shown)),
        "{:?}",
        review.intro
    );
    assert_eq!(review.groups.len(), 1, "{:?}", review.groups);
    let group = &review.groups[0];
    assert_eq!(group.file, shown);
    assert_eq!(group.items.len(), 1);
    assert_eq!(group.items[0].mark, text::MARK_CHANGE);
    assert!(group.items[0].drifted, "the item of the changed file");
    assert!(!group.items[0].hidden);
    let diff = flow.diff(group.items[0].index);
    assert!(
        diff.contains("another-server") && diff.contains("ragflow-claude-mcp"),
        "{diff}"
    );
    assert!(
        diff.contains("-  \"command\": ") && diff.contains("+  \"command\": "),
        "{diff}"
    );
    assert!(
        !diff.contains(FOREIGN_TOKEN) && !diff.contains("\"other\""),
        "{diff}"
    );
    assert_eq!(flow.diff_file(group.items[0].index), shown);
    assert_eq!(fx.digest(), digest, "the user is asked first");

    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let text = std::fs::read_to_string(&codex).expect("the file of Codex");
    assert!(!text.contains("another-server"), "the entry is back");
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        !home.notes.iter().any(|note| note.contains("outside setup")),
        "{:?}",
        home.notes
    );
    assert!(home.notes.contains(&text::REVIEW_NOTHING.to_owned()));
}

#[test]
fn an_entry_deleted_outside_the_installer_is_reported_and_added_again() {
    let fx = with_clis();
    install(&fx);
    let gemini = agent_files(&fx)[4].clone();
    std::fs::remove_file(&gemini).expect("the user deleted the file");
    let shown = tidy(&fx, &gemini);

    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert!(
        home.notes.contains(&text::drift_missing(&shown)),
        "{:?}",
        home.notes
    );
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    let review = flow.review();
    assert!(review.intro.contains(&text::drift_review(&shown)));
    let group = review
        .groups
        .iter()
        .find(|group| group.file == shown)
        .expect("the file is in the review");
    assert_eq!(group.items[0].mark, text::MARK_ADD);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert!(gemini.is_file());
    assert!(
        std::fs::read_to_string(&gemini)
            .expect("the file")
            .contains("ragflow")
    );
}

#[test]
fn check_again_runs_only_the_checks_and_changes_no_file() {
    let fx = with_clis();
    install(&fx);
    let mut files = agent_files(&fx);
    files.push(fx.settings());
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("read"))
        .collect();
    let backups = fx.deps.store.backup_dir(&at("1970-01-01T00:00:00Z"));
    let backups = backups.parent().expect("the backups folder").to_path_buf();

    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Check), Next::Progress);
    let progress = flow.progress().expect("the results");
    assert_eq!(progress.code, 0, "{:?}", progress.lines);
    assert!(progress.lines.contains(&text::CHECKING.to_owned()));
    assert!(progress.lines.iter().any(|line| line == "OpenCode: OK"));
    assert_eq!(
        progress.steps_left,
        [
            text::STEP_RESTART_DESKTOP.to_owned(),
            text::STEP_APPROVE_CODEX.to_owned()
        ]
    );
    assert_eq!(
        fx.probe.seen().len(),
        2 * ALL.len(),
        "one session per agent, at the install and now"
    );

    // A failing check again gives the code 1 (criterion 5.9) and still writes
    // nothing.
    fx.probe.fail_with(SessionFailure::ExitedEarly {
        step: CheckStep::Handshake,
    });
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Check), Next::Progress);
    assert_eq!(flow.exit_code(), 1);
    let lines = &flow.progress().expect("the results").lines;
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Claude Code: failed")),
        "{lines:?}"
    );
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        home.rows[0].last_check.starts_with("failed ("),
        "{}",
        home.rows[0].last_check
    );
    for (file, bytes) in files.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    // Only the record changed: no backup folder was made for a check.
    let made = std::fs::read_dir(&backups)
        .map(|read| read.count())
        .unwrap_or(0);
    assert_eq!(made, 1, "the backups of the install only");
}

#[test]
fn an_interrupted_change_is_resolved_in_memory_only() {
    let fx = with_clis();
    install(&fx);
    let mut stored = fx.deps.store.load().expect("load").expect("record");
    stored
        .agents
        .get_mut(&AgentId::Codex)
        .expect("Codex")
        .managed[0]
        .state = EntryState::Applying;
    fx.save(&stored);
    let digest = fx.digest();
    let flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.home().notes[0], text::RECOVERED);
    let codex = &flow.record().expect("record").agents[&AgentId::Codex];
    assert_eq!(codex.managed[0].state, EntryState::Done);
    assert_eq!(
        fx.digest(),
        digest,
        "the record on disk is saved with the next change"
    );
}

#[test]
fn an_unreadable_record_is_a_first_install() {
    let fx = with_clis();
    install(&fx);
    std::fs::write(fx.deps.store.record_path(), "{ not json").expect("a broken record");
    let flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert!(
        home.notes.contains(&text::RECORD_UNREADABLE.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(home.actions, [HomeAction::Install]);
    assert!(!flow.is_installed());
    assert_eq!(flow.installed_release(), tag("v0.4.0"));

    // The entries that are already the planned ones are kept and tracked again
    // (criterion 6.6): the install goes on, and only the record is rebuilt.
    let files = agent_files(&fx);
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("read"))
        .collect();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.selection().agents(), ALL);
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert_eq!(review.groups.len(), ALL.len(), "{:?}", review.groups);
    for group in &review.groups {
        assert_eq!(group.items[0].mark, text::MARK_CHANGE, "{}", group.file);
        // The entry is already the planned one: the file will not be rewritten.
        assert!(
            group.items[0].summary.contains("ragflow"),
            "{}",
            group.items[0].summary
        );
    }
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    for (file, bytes) in files.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    let record = fx.deps.store.load().expect("load").expect("record");
    assert_eq!(record.agents.len(), ALL.len());
    assert!(
        record
            .agents
            .values()
            .all(|agent| !agent.managed.is_empty())
    );
    assert_eq!(record.settings_file, Some(fx.settings()));
}

#[test]
fn several_desktop_profiles_are_offered_and_the_chosen_one_is_planned() {
    let fx = with_clis();
    let mac = fx
        .home
        .home()
        .join("Library")
        .join("Application Support")
        .join("Claude");
    let linux = fx.home.home().join(".config").join("Claude");
    std::fs::create_dir_all(&mac).expect("the profile of macOS");
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    // Both profiles are lines of the agents screen; the first one found is
    // chosen.
    let mut profiles: Vec<Choice> = flow
        .agent_choices()
        .into_iter()
        .filter(|choice| matches!(choice, Choice::Profile { .. }))
        .collect();
    assert_eq!(profiles.len(), 2);
    let line = |path: &Path, on: bool| Choice::Profile {
        path: path.to_path_buf(),
        label: text::profile_choice(&tidy(&fx, path)),
        chosen: on,
    };
    assert!(profiles.contains(&line(&mac, true)), "{profiles:?}");
    assert!(profiles.contains(&line(&linux, false)), "{profiles:?}");
    let other = profiles
        .iter()
        .position(|choice| matches!(choice, Choice::Profile { path, .. } if path == &linux))
        .expect("the other profile");
    flow.toggle_choice(&profiles[other]);
    profiles = flow
        .agent_choices()
        .into_iter()
        .filter(|choice| matches!(choice, Choice::Profile { .. }))
        .collect();
    assert!(profiles.contains(&line(&mac, false)), "{profiles:?}");
    assert!(profiles.contains(&line(&linux, true)), "{profiles:?}");
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert!(review.problems.is_empty(), "{:?}", review.problems);
    assert!(
        review
            .groups
            .iter()
            .any(|group| group.file == tidy(&fx, &linux.join("claude_desktop_config.json"))),
        "{:?}",
        review.groups
    );
    assert!(
        !review
            .groups
            .iter()
            .any(|group| group.file == tidy(&fx, &mac.join("claude_desktop_config.json")))
    );
    // Space on an un-ticked Claude Desktop takes its lines away.
    let desktop = flow
        .agent_choices()
        .into_iter()
        .find(|choice| {
            matches!(
                choice,
                Choice::Agent {
                    agent: AgentId::ClaudeDesktop,
                    ..
                }
            )
        })
        .expect("the line of Claude Desktop");
    flow.toggle_choice(&desktop);
    assert!(!flow.selection().contains(AgentId::ClaudeDesktop));
    assert!(
        flow.agent_choices()
            .iter()
            .all(|choice| !matches!(choice, Choice::Profile { .. }))
    );
}

#[test]
fn an_agent_whose_file_does_not_parse_is_skipped_and_named_and_the_others_go_on() {
    let fx = with_clis();
    let opencode = agent_files(&fx)[3].clone();
    std::fs::write(&opencode, "{ \"theme\": \"dark\", oops").expect("a broken file");
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert_eq!(
        review.groups.len(),
        ALL.len(),
        "the settings file and four agents"
    );
    assert_eq!(review.problems.len(), 1, "{:?}", review.problems);
    assert!(
        review.problems[0].starts_with("OpenCode was skipped: "),
        "{}",
        review.problems[0]
    );
    assert!(
        review.problems[0].contains(&tidy(&fx, &opencode)),
        "{}",
        review.problems[0]
    );
    // The broken file is not in the list: nothing will be written to it.
    assert!(
        !review
            .groups
            .iter()
            .any(|group| group.file == tidy(&fx, &opencode))
    );
    flow.confirm();
    // The install does not pass as a whole (criterion 5.9), and says why.
    assert_eq!(flow.exit_code(), 1, "{:?}", flow.progress());
    let progress = flow.progress().expect("the results");
    assert!(progress.lines[1].starts_with("OpenCode was skipped: "));
    assert!(progress.lines.iter().any(|line| line == "Claude Code: OK"));
    assert_eq!(
        std::fs::read_to_string(&opencode).expect("the file"),
        "{ \"theme\": \"dark\", oops"
    );
    assert_eq!(
        flow.record()
            .expect("record")
            .agents
            .get(&AgentId::OpenCode),
        Some(&crate::setup::record::AgentRecord::default()),
        "chosen, but nothing of it is managed"
    );
}

#[test]
fn a_failed_check_puts_the_agent_back_and_the_line_says_so() {
    let fx = with_clis();
    let files = agent_files(&fx);
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("read"))
        .collect();
    fx.probe.fail_with(SessionFailure::ExitedEarly {
        step: CheckStep::Handshake,
    });
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 1);
    let progress = flow.progress().expect("the results");
    // Every agent was rolled back (criterion 4.4) and its line says so
    // (criterion 7.5).
    assert!(
        progress
            .lines
            .iter()
            .any(|line| line.starts_with("OpenCode: failed, your settings were restored: ")),
        "{:?}",
        progress.lines
    );
    assert!(
        progress
            .lines
            .iter()
            .any(|line| line.starts_with("Claude Desktop: failed, your settings were restored: "))
    );
    assert!(progress.steps_left.is_empty());
    for (file, bytes) in files.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(file).expect("read"),
            bytes,
            "{}",
            file.display()
        );
    }
    // The settings file stays: it is not an agent's (design.md §8).
    assert!(fx.settings().is_file());
    // The record keeps the program and the settings file, and no entry of an
    // agent.
    let record = flow.record().expect("the record");
    assert!(record.binary.is_some() && record.settings_file.is_some());
    assert!(record.agents.values().all(|agent| agent.managed.is_empty()));
    assert!(!fx.flow(Newest::Unknown).is_installed());
}

#[test]
fn a_pending_call_keeps_the_files_and_gives_the_code_0() {
    let fx = with_clis();
    fx.probe.pend();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let progress = flow.progress().expect("the results");
    assert!(
        progress
            .lines
            .iter()
            .any(|line| line.starts_with("Codex: set up, RAGFlow did not answer: HTTP 500")),
        "{:?}",
        progress.lines
    );
    assert!(agent_files(&fx).iter().all(|file| file.is_file()));
    assert_eq!(flow.selection().agents(), ALL);
}

#[test]
fn a_model_that_does_not_answer_is_a_warning_that_does_not_stop_the_install() {
    let fx = with_clis();
    fx.model
        .answer(ModelOutcome::Failed("HTTP 401.".to_owned()));
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    let warning = text::model_warning(MODEL_NAME, "HTTP 401.");
    // The front end can run the test itself and show the line on the settings
    // screen.
    assert!(flow.settings().test_pending);
    flow.test_model();
    let view = flow.settings();
    assert_eq!(view.model_test, Some(warning.clone()));
    assert!(!view.test_pending);
    // A new answer about the model makes the test run again.
    assert_eq!(flow.answer_settings(Field::ModelName, "gpt-4.1"), Ok(()));
    assert!(flow.settings().test_pending);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(
        flow.settings().model_test,
        Some(text::model_warning("gpt-4.1", "HTTP 401."))
    );
    assert_eq!(flow.leave_agents(), Next::Review);
    // The warning is shown again before the confirm and in the results.
    assert_eq!(
        flow.review().intro,
        [text::model_warning("gpt-4.1", "HTTP 401.")]
    );
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert!(
        flow.progress()
            .expect("the results")
            .lines
            .contains(&text::model_warning("gpt-4.1", "HTTP 401."))
    );
    assert_eq!(settings_of(&fx)["DSPY_MODEL"], "gpt-4.1");
}

/// The client id and the secret of Cloudflare Access the tests enter; not real
/// ones.
const CF_ID: &str = "cf-access-id-not-a-real-one";
const CF_SECRET: &str = "cf-access-secret-not-a-real-one";

#[test]
fn settings_answers_are_refused_until_they_make_a_whole_set() {
    let fx = with_clis();
    let digest = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    // Nothing entered: the address and the key of RAGFlow are needed.
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_RAGFLOW_ADDRESS)
    );
    assert_eq!(
        flow.answer_settings(Field::RagflowAddress, RAGFLOW_ADDRESS),
        Ok(())
    );
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_RAGFLOW_KEY)
    );
    assert_eq!(flow.answer_settings(Field::RagflowKey, RAGFLOW_KEY), Ok(()));
    // A kind without a name is refused; no model at all is fine.
    assert_eq!(flow.answer_settings(Field::ModelKind, "openrouter"), Ok(()));
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_MODEL_NAME)
    );
    // One of the two Cloudflare Access values alone is refused (criterion 2.2).
    assert_eq!(flow.answer_settings(Field::ModelName, MODEL_NAME), Ok(()));
    assert_eq!(flow.answer_settings(Field::CfClientId, CF_ID), Ok(()));
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_CF_PAIR)
    );
    assert_eq!(
        flow.answer_settings(Field::CfClientSecret, CF_SECRET),
        Ok(())
    );
    // An endpoint of the user's own needs its API base, asked after the name.
    assert_eq!(flow.answer_settings(Field::ModelKind, "own"), Ok(()));
    assert_eq!(fields(&flow.settings()).last(), Some(&Field::ModelKey));
    assert!(
        fields(&flow.settings()).contains(&Field::ApiBase),
        "{:?}",
        fields(&flow.settings())
    );
    assert_eq!(
        flow.answer_settings(Field::ApiBase, "localhost:11434/v1"),
        Err(text::PROBLEM_API_BASE)
    );
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(
        flow.settings().problem.as_deref(),
        Some(text::PROBLEM_API_BASE)
    );
    assert_eq!(fx.digest(), digest, "a refusal writes nothing");
    assert_eq!(
        flow.answer_settings(Field::ApiBase, "http://127.0.0.1:11434/v1"),
        Ok(())
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert!(flow.settings().problem.is_none());
    // The model is tested as the settings file will hold it: an endpoint of the
    // user's own goes as `openai`, so that its key is sent (decision 4).
    assert_eq!(
        fx.model.asked(),
        [crate::setup::model_check::ModelInput {
            provider: "openai".to_owned(),
            model: MODEL_NAME.to_owned(),
            api_base: Some("http://127.0.0.1:11434/v1".to_owned()),
            key: None,
        }]
    );
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openai");
    assert_eq!(settings["LLM_BASE_URL"], "http://127.0.0.1:11434/v1");
    assert_eq!(settings["CF_ACCESS_CLIENT_ID"], CF_ID);
    assert_eq!(settings["CF_ACCESS_CLIENT_SECRET"], CF_SECRET);
    assert!(settings.get("OPENAI_API_KEY").is_none());
}

#[test]
fn taking_the_model_out_removes_its_keys_and_keeps_the_rest() {
    let fx = with_clis();
    install(&fx);
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(flow.answer_settings(Field::ModelName, "-"), Ok(()));
    // Without a model there is no question about its key, and nothing to test.
    assert_eq!(fields(&flow.settings()).last(), Some(&Field::ModelName));
    assert!(!flow.settings().test_pending);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert!(review.intro.is_empty());
    assert_eq!(review.groups.len(), 1, "{:?}", review.groups);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    for key in ["PROVIDER", "DSPY_MODEL", "OPENAI_API_KEY"] {
        assert!(
            settings.get(key).is_none(),
            "{key} is still there: {settings}"
        );
    }
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert_eq!(settings["RAGFLOW_BASE_URL"], RAGFLOW_ADDRESS);
    let home = fx.flow(Newest::Unknown).home();
    assert_eq!(home.model, text::row(text::ROW_MODEL, text::NOT_SET_YET));
}

#[test]
fn the_key_of_the_other_provider_is_never_touched() {
    let fx = with_clis();
    install(&fx);
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(flow.answer_settings(Field::ModelKind, "OpenRouter"), Ok(()));
    // The key is asked under the name of the new kind, and shown as not set.
    let view = flow.settings();
    assert_eq!(
        view.questions.last().map(|q| q.current.clone()),
        Some(text::key_state(text::OPENROUTER_KEY_NAME, None))
    );
    assert_eq!(
        flow.answer_settings(Field::ModelKey, "openrouter-key-not-a-real-one"),
        Ok(())
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openrouter");
    assert_eq!(
        settings["OPENROUTER_API_KEY"],
        "openrouter-key-not-a-real-one"
    );
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    assert_eq!(
        fx.model.asked().last().map(|input| input.provider.as_str()),
        Some("openrouter"),
        "the test goes to the provider the user chose"
    );
}

#[test]
fn a_dash_on_one_cloudflare_value_takes_out_both() {
    let fx = with_clis();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.answer_settings(Field::CfClientId, CF_ID), Ok(()));
    assert_eq!(
        flow.answer_settings(Field::CfClientSecret, CF_SECRET),
        Ok(())
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(settings_of(&fx)["CF_ACCESS_CLIENT_ID"], CF_ID);

    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    let view = flow.settings();
    assert_eq!(
        view.questions[2].current,
        text::key_state(text::CF_CLIENT_ID_NAME, Some(CF_ID))
    );
    assert_eq!(
        view.questions[3].current,
        text::key_state(text::CF_CLIENT_SECRET_NAME, Some(CF_SECRET))
    );
    assert_eq!(flow.answer_settings(Field::CfClientId, "-"), Ok(()));
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    assert!(settings.get("CF_ACCESS_CLIENT_ID").is_none());
    assert!(settings.get("CF_ACCESS_CLIENT_SECRET").is_none());
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
}

#[test]
fn a_settings_file_that_does_not_parse_stops_before_anything_else() {
    let fx = with_clis();
    install(&fx);
    std::fs::write(fx.settings(), "{ \"RAGFLOW_BASE_URL\": oops").expect("a broken file");
    let digest = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    // The home screen names the file; nothing of its content is shown.
    let home = flow.home();
    let problem = home
        .notes
        .iter()
        .find(|note| note.starts_with("The settings file"))
        .expect("the note");
    assert!(
        problem.contains("config.json") && problem.ends_with("Nothing was changed."),
        "{problem}"
    );
    assert_eq!(
        home.ragflow,
        text::row(text::ROW_RAGFLOW, text::NOT_SET_YET)
    );
    // The settings screen says the same and does not let go.
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(flow.settings().problem.as_deref(), Some(problem.as_str()));
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Settings);
    assert_eq!(flow.settings().problem.as_deref(), Some(problem.as_str()));
    assert_eq!(fx.digest(), digest);
    assert_eq!(flow.exit_code(), super::super::EXIT_CANCELLED);
}

#[test]
fn the_home_screen_shows_the_last_check_of_every_agent() {
    let fx = fx();
    fx.save(&record(
        "v0.4.0",
        vec![
            (AgentId::ClaudeCode, agent_record(CheckResult::Pass, &[])),
            (
                AgentId::ClaudeDesktop,
                agent_record(
                    CheckResult::UserStepsPending,
                    &[crate::setup::record::PendingUserStep::RestartClaudeDesktop],
                ),
            ),
            (AgentId::Codex, agent_record(CheckResult::Fail, &[])),
        ],
    ));
    // An agent the record lists without a managed entry is not set up.
    let flow = fx.flow(Newest::Unknown);
    assert!(!flow.is_installed());
    let home = flow.home();
    assert_eq!(home.title, "ragflow-claude-mcp v0.4.0 is not set up yet");
    assert_eq!(home.installed, "Installed: v0.4.0");
    assert_eq!(home.rows[0].last_check, "OK (2026-12-16 09:31)");
    assert_eq!(
        home.rows[1].last_check,
        "set up, restart Claude Desktop (2026-12-16 09:31)"
    );
    assert_eq!(home.rows[2].last_check, "failed (2026-12-16 09:31)");
    assert_eq!(home.rows[3].last_check, text::CHECK_NEVER);
    // Nothing of the agent is managed, and this home has no Codex: not found.
    assert_eq!(
        home.rows[2].state,
        AgentState::NotFound("Codex is not installed".to_owned())
    );
}

#[test]
fn the_recorded_selection_is_the_one_of_the_record() {
    let fx = with_clis();
    // The first install with three of the five agents.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    for choice in flow.agent_choices() {
        if matches!(
            choice,
            Choice::Agent {
                agent: AgentId::Codex | AgentId::Antigravity,
                ..
            }
        ) {
            flow.toggle_choice(&choice);
        }
    }
    let chosen = [
        AgentId::ClaudeCode,
        AgentId::ClaudeDesktop,
        AgentId::OpenCode,
    ];
    assert_eq!(flow.selection().agents(), chosen);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let home = fx.flow(Newest::Unknown).home();
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );
    assert_eq!(home.rows[2].state, AgentState::NotSetUp);
    assert_eq!(home.rows[2].last_check, text::CHECK_NEVER);

    // Change and a repair of the recorded choices start from that selection.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(flow.selection().agents(), chosen);
    // An entry changed outside the installer: Install brings the recorded
    // choices up to date.
    let claude_code = agent_files(&fx)[0].clone();
    let text = std::fs::read_to_string(&claude_code).expect("the file");
    std::fs::write(
        &claude_code,
        text.replace("ragflow-claude-mcp", "another-server"),
    )
    .expect("the edit outside the installer");
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    assert_eq!(flow.selection().agents(), chosen);
    let review = flow.review();
    assert_eq!(review.groups.len(), 1, "{:?}", review.groups);
    assert_eq!(review.groups[0].file, tidy(&fx, &claude_code));
}

#[test]
fn the_program_of_the_record_is_hashed_again_at_each_start() {
    let fx = with_clis();
    install(&fx);
    let program = tidy(&fx, &fx.deps.binary);
    let notes = fx.flow(Newest::Unknown).home().notes;
    assert!(
        !notes.iter().any(|note| note.contains(&program)),
        "{notes:?}"
    );

    std::fs::write(&fx.deps.binary, b"another program").expect("changed outside the installer");
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        home.notes.contains(&text::BINARY_CHANGED.to_owned()),
        "{:?}",
        home.notes
    );
    // The program has one note of its own, not a line of drift as well.
    assert_eq!(
        home.notes
            .iter()
            .filter(|note| note.contains("outside setup"))
            .count(),
        0,
        "{:?}",
        home.notes
    );
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );

    std::fs::remove_file(&fx.deps.binary).expect("deleted outside the installer");
    let home = fx.flow(Newest::Unknown).home();
    assert!(
        home.notes.contains(&text::BINARY_MISSING.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );
}

#[test]
fn the_real_tester_calls_the_model_once_through_the_provider_of_the_server() {
    let server = httpmock::MockServer::start();
    let ok = server.mock(|when, then| {
        when.method(POST).path("/v1/chat/completions");
        then.status(200).json_body(json!({
            "id": "chatcmpl-fake",
            "object": "chat.completion",
            "created": 1_733_961_600_u64,
            "model": MODEL_NAME,
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "{\"ok\": true}"},
                "logprobs": null,
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }));
    });
    let input = crate::setup::model_check::ModelInput {
        provider: "openai".to_owned(),
        model: MODEL_NAME.to_owned(),
        api_base: Some(format!("{}/v1", server.base_url())),
        key: Some(MODEL_KEY.to_owned()),
    };
    let tester: &dyn ModelTester = &ServerModelTester;
    assert_eq!(tester.test(&input), ModelOutcome::Ok);
    assert_eq!(ok.calls(), 1);

    // A 401 is a failure whose reason names the status and never the key.
    let server = httpmock::MockServer::start();
    let unauthorized = server.mock(|when, then| {
        when.method(POST).path("/v1/chat/completions");
        then.status(401).json_body(json!({
            "error": {"message": "Invalid key", "type": "invalid_request_error"}
        }));
    });
    let input = crate::setup::model_check::ModelInput {
        api_base: Some(format!("{}/v1", server.base_url())),
        ..input
    };
    let ModelOutcome::Failed(reason) = tester.test(&input) else {
        panic!("a failure")
    };
    assert!(reason.contains("401"), "{reason}");
    assert!(!reason.contains(MODEL_KEY), "{reason}");
    assert_eq!(unauthorized.calls(), 1);
}

#[test]
fn no_key_reaches_a_screen() {
    let fx = with_clis();
    // Another server's token sits next to the entry of `ragflow` in every
    // settings file of an agent, where a difference of the file would show it.
    for file in agent_files(&fx) {
        let text = std::fs::read_to_string(&file).expect("the file of an agent");
        assert!(text.contains(FOREIGN_TOKEN), "{}", file.display());
    }
    let mut flow = fx.flow(Newest::Unknown);
    let mut shown = screens(&flow);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.answer_settings(Field::CfClientId, CF_ID), Ok(()));
    assert_eq!(
        flow.answer_settings(Field::CfClientSecret, CF_SECRET),
        Ok(())
    );
    shown.push_str(&screens(&flow));
    assert_eq!(flow.leave_settings(), Next::Agents);
    shown.push_str(&screens(&flow));
    assert_eq!(flow.leave_agents(), Next::Review);
    // The review and the difference of every one of its items.
    assert_eq!(
        flow.review().groups.len(),
        ALL.len() + 1,
        "the settings file and one file per agent"
    );
    // The premise of what follows: the difference of the file of each agent
    // is shown, except `~/.claude.json`, and it names the entry of the
    // installer. The token stays out because the entry is all it shows
    // (criterion 10.2), not because it is hidden.
    let claude_json = tidy(&fx, &agent_files(&fx)[0]);
    let mut shown_entries = 0;
    for group in &flow.review().groups[1..] {
        let item = &group.items[0];
        if group.file == claude_json {
            assert!(item.hidden, "{}", group.file);
            assert_eq!(flow.diff(item.index), text::HIDDEN_DIFF);
            continue;
        }
        assert!(!item.hidden, "{}", group.file);
        let diff = flow.diff(item.index);
        if diff.contains("RAGFLOW_CONFIG_PATH") {
            shown_entries += 1;
        }
    }
    assert_eq!(shown_entries, ALL.len() - 1);
    shown.push_str(&screens(&flow));
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    shown.push_str(&screens(&flow));
    for secret in [RAGFLOW_KEY, MODEL_KEY, CF_ID, CF_SECRET, FOREIGN_TOKEN] {
        assert!(!shown.contains(secret), "{secret} is on a screen");
    }
    // The settings file holds the keys all the same, and the files of the
    // agents the token.
    let text = std::fs::read_to_string(fx.settings()).expect("the settings file");
    for secret in [RAGFLOW_KEY, MODEL_KEY, CF_ID, CF_SECRET] {
        assert!(text.contains(secret), "{secret} is not in the file");
    }
    for file in agent_files(&fx) {
        let text = std::fs::read_to_string(&file).expect("the file of an agent");
        assert!(text.contains(FOREIGN_TOKEN), "{}", file.display());
    }
}

#[test]
fn the_kinds_and_the_new_texts_are_as_written() {
    assert_eq!(ModelKind::parse(" openai "), Some(ModelKind::Openai));
    assert_eq!(ModelKind::parse("OpenRouter"), Some(ModelKind::Openrouter));
    assert_eq!(ModelKind::parse("own"), Some(ModelKind::Own));
    assert_eq!(ModelKind::parse("gpt"), None);
    assert_eq!(ModelKind::Own.setting(), "openai");
    assert_eq!(ModelKind::Own.key_setting(), "OPENAI_API_KEY");
    assert_eq!(ModelKind::Openrouter.key_setting(), "OPENROUTER_API_KEY");
    assert_eq!(ModelKind::Own.name(), "own");
    assert!(Field::RagflowKey.hidden() && !Field::CfClientId.hidden());
    assert_eq!(Field::ApiBase.prompt(), text::ASK_API_BASE);
    assert!(Selection::default().is_empty());
    assert_eq!(text::row("a", "b"), "a: b");
    assert_eq!(text::model_value("m", "openai"), "m (openai)");
    assert_eq!(text::set_up_with("step"), "set up, step");
    assert_eq!(text::checked_at("OK", "then"), "OK (then)");
    assert_eq!(text::current_value("v"), "Set now: v");
    assert_eq!(
        text::recovery_unclear("f"),
        "An earlier setup was interrupted while changing f, and that file now matches \
         neither the old nor the new version. Please check it."
    );
    assert_eq!(
        text::drift_changed("f"),
        "f was changed outside setup. The review shows the difference of the ragflow entry \
         before anything is overwritten."
    );
    assert_eq!(text::drift_missing("f"), "f was deleted outside setup.");
    assert_eq!(
        text::drift_unreadable("f", "denied."),
        "f could not be read: denied."
    );
    assert_eq!(
        text::drift_review("f"),
        "f was changed outside setup: the difference of the ragflow entry can be shown \
         before you confirm."
    );
    assert_eq!(
        text::profile_choice("~/p"),
        "Use the Claude Desktop profile in ~/p"
    );
    assert_eq!(
        text::agent_skipped("Codex", "broken."),
        "Codex was skipped: broken."
    );
    assert_eq!(text::changes_made("Codex", 2), "Codex: 2 change(s) made.");
    assert_eq!(
        text::backups_in("/b"),
        "Your original files were backed up to /b."
    );
    assert_eq!(
        text::change_binary(true, "abc"),
        "Replace the ragflow-claude-mcp program here with the one of this release (SHA-256 abc)"
    );
    assert_eq!(
        text::change_binary(false, "abc"),
        "Install the ragflow-claude-mcp program here (SHA-256 abc)"
    );
    assert_eq!(
        text::change_path("~/bin"),
        "Add ~/bin to your PATH, so that a terminal can start ragflow-claude-mcp by name"
    );
    assert_eq!(
        text::changes_made(text::THE_INSTALL, 2),
        "ragflow-claude-mcp: 2 change(s) made."
    );
    let files = ["a".to_owned(), "b".to_owned()];
    assert_eq!(
        text::rollback_incomplete("Not every file was put back.", &files),
        "Not every file was put back. a; b"
    );
    assert_eq!(text::STATE_NOT_FOUND, "not found");
    // The four lines of the plan are texts of the menu too.
    assert_eq!(text::HIDDEN_DIFF, crate::setup::plan::HIDDEN_DIFF);
    assert_eq!(text::BINARY_DIFF, crate::setup::plan::BINARY_DIFF);
    assert_eq!(text::NO_DIFF, crate::setup::plan::NO_DIFF);
    assert_eq!(text::NO_ENTRY, crate::setup::plan::NO_ENTRY);
    assert_eq!(text::NO_ENTRY, "(no entry)");
}

#[test]
fn a_key_typed_for_one_kind_does_not_carry_over_to_another() {
    let fx = with_clis();
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    for (field, answer) in [
        (Field::RagflowAddress, RAGFLOW_ADDRESS),
        (Field::RagflowKey, RAGFLOW_KEY),
        (Field::ModelKind, "own"),
        (Field::ModelName, MODEL_NAME),
        (Field::ApiBase, "http://127.0.0.1:11434/v1"),
        (Field::ModelKey, MODEL_KEY),
    ] {
        assert_eq!(flow.answer_settings(field, answer), Ok(()));
    }
    // An endpoint of the user's own goes as `openai`: its key is the one of
    // OpenAI, and the base is asked.
    let input = flow.model_test_input().expect("a model is wanted");
    assert_eq!(
        (input.api_base.as_deref(), input.key.as_deref()),
        (Some("http://127.0.0.1:11434/v1"), Some(MODEL_KEY))
    );
    // Another kind: the base is not asked any more, and the key is `not set`.
    assert_eq!(flow.answer_settings(Field::ModelKind, "openrouter"), Ok(()));
    let view = flow.settings();
    assert!(!fields(&view).contains(&Field::ApiBase));
    assert_eq!(
        view.questions.last().map(|question| question.field),
        Some(Field::ModelKey)
    );
    assert_eq!(
        view.questions
            .last()
            .map(|question| question.current.clone()),
        Some(text::key_state(text::OPENROUTER_KEY_NAME, None))
    );
    let input = flow.model_test_input().expect("a model is wanted");
    assert_eq!(
        (
            input.provider.as_str(),
            input.api_base.as_deref(),
            input.key.as_deref()
        ),
        ("openrouter", None, None)
    );
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openrouter");
    for key in ["LLM_BASE_URL", "OPENAI_API_KEY", "OPENROUTER_API_KEY"] {
        assert!(settings.get(key).is_none(), "{key} is written: {settings}");
    }

    // The other way round: a key typed for OpenRouter does not become the
    // key of an endpoint of the user's own.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    assert_eq!(
        flow.answer_settings(Field::ModelKey, "openrouter-key-not-a-real-one"),
        Ok(())
    );
    assert_eq!(
        flow.model_test_input().map(|input| input.key),
        Some(Some("openrouter-key-not-a-real-one".to_owned()))
    );
    assert_eq!(flow.answer_settings(Field::ModelKind, "own"), Ok(()));
    assert!(fields(&flow.settings()).contains(&Field::ApiBase));
    assert_eq!(
        flow.answer_settings(Field::ApiBase, "http://127.0.0.1:11434/v1"),
        Ok(())
    );
    assert_eq!(flow.model_test_input().map(|input| input.key), Some(None));
    // An empty answer to the kind keeps the key typed for the kind in effect.
    assert_eq!(
        flow.answer_settings(Field::ModelKey, "own-endpoint-key-not-a-real-one"),
        Ok(())
    );
    assert_eq!(flow.answer_settings(Field::ModelKind, ""), Ok(()));
    assert_eq!(
        flow.model_test_input().map(|input| input.key),
        Some(Some("own-endpoint-key-not-a-real-one".to_owned()))
    );
}

#[test]
fn the_model_is_tested_before_the_review_of_the_install_shortcut() {
    let fx = with_clis();
    install(&fx);
    assert_eq!(fx.model.asked().len(), 1);
    // An entry changed outside the installer: the home screen offers Install.
    let claude_code = agent_files(&fx)[0].clone();
    let text = std::fs::read_to_string(&claude_code).expect("the file");
    std::fs::write(
        &claude_code,
        text.replace("ragflow-claude-mcp", "another-server"),
    )
    .expect("the edit outside the installer");
    fx.model
        .answer(ModelOutcome::Failed("HTTP 500.".to_owned()));
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    assert_eq!(
        fx.model.asked().len(),
        2,
        "before every review the model is tested (criterion 2.7)"
    );
    let review = flow.review();
    assert!(
        review
            .intro
            .contains(&text::model_warning(MODEL_NAME, "HTTP 500.")),
        "{:?}",
        review.intro
    );
    // A model that does not answer is a warning: the install goes on.
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
}

#[test]
fn an_outcome_handed_over_before_the_install_shortcut_is_used_and_nothing_blocks() {
    use crate::setup::model_check::ModelInput;

    let fx = with_clis();
    install(&fx);
    assert_eq!(fx.model.asked().len(), 1);
    // An entry changed outside the installer: the home screen offers
    // Install, which goes straight to the review.
    let claude_code = agent_files(&fx)[0].clone();
    let text = std::fs::read_to_string(&claude_code).expect("the file");
    std::fs::write(
        &claude_code,
        text.replace("ragflow-claude-mcp", "another-server"),
    )
    .expect("the edit outside the installer");
    let mut flow = fx.flow(Newest::Unknown);
    // The front end takes the input while the home screen is shown, runs the
    // call on a thread of its own, and hands the outcome back before `begin`.
    let input: ModelInput = flow
        .model_test_input()
        .expect("the model of the settings file");
    assert!(flow.settings().test_pending);
    assert!(!flow.set_model_test_outcome(
        &ModelInput {
            key: None,
            ..input.clone()
        },
        ModelOutcome::Ok,
    ));
    assert!(flow.set_model_test_outcome(&input, ModelOutcome::Failed("HTTP 500.".to_owned())));
    assert!(!flow.settings().test_pending);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    // The outcome handed over is used: the flow ran no call, so nothing
    // blocked in `begin`.
    assert_eq!(fx.model.asked().len(), 1);
    assert!(
        flow.review()
            .intro
            .contains(&text::model_warning(MODEL_NAME, "HTTP 500.")),
        "{:?}",
        flow.review().intro
    );
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert_eq!(fx.model.asked().len(), 1, "the flow still ran no call");

    // Without an outcome of a test of that model at hand, `begin` runs the
    // test itself, as before.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Review);
    assert_eq!(fx.model.asked().len(), 2);
    assert!(
        flow.review().intro.contains(&text::model_ok(MODEL_NAME)),
        "{:?}",
        flow.review().intro
    );
}

#[test]
fn install_without_its_settings_file_goes_to_the_settings() {
    let fx = with_clis();
    install(&fx);
    std::fs::remove_file(fx.settings()).expect("the settings file is gone");
    let digest = fx.digest();
    let mut flow = fx.flow(Newest::Unknown);
    // The recorded choices are not current: the home screen offers Install.
    assert!(flow.home().actions.contains(&HomeAction::Install));
    // An empty settings file would not do: the questions come first, and
    // nothing is planned.
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    assert_eq!(fx.digest(), digest, "nothing was written");
    assert_eq!(
        flow.settings().questions[0].current,
        text::NOT_SET,
        "nothing is set any more"
    );
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.selection().agents(), ALL, "the recorded selection");
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert_eq!(settings_of(&fx)["RAGFLOW_API_KEY"], RAGFLOW_KEY);
}

#[test]
fn a_recorded_agent_that_is_no_longer_detected_is_listed_unticked_and_not_planned() {
    let fx = with_clis();
    install(&fx);
    // The user removes Claude Desktop: its profile folder is gone.
    let profile = agent_files(&fx)[1]
        .parent()
        .expect("the profile of Claude Desktop")
        .to_path_buf();
    std::fs::remove_dir_all(&profile).expect("Claude Desktop is gone");
    let mut flow = fx.flow(Newest::Unknown);
    let home = flow.home();
    assert_eq!(home.rows[1].state_text(), text::STATE_NOT_FOUND);
    assert!(
        home.rows[1]
            .reason()
            .is_some_and(|reason| !reason.is_empty())
    );

    assert_eq!(flow.begin(&HomeAction::Change), Next::Settings);
    // Only the agents that are still there are ticked (criterion 5.3).
    assert_eq!(
        flow.selection().agents(),
        [
            AgentId::ClaudeCode,
            AgentId::Codex,
            AgentId::OpenCode,
            AgentId::Antigravity,
        ]
    );
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    let choices = flow.agent_choices();
    let line = choices
        .iter()
        .find(|choice| {
            matches!(
                choice,
                Choice::Agent {
                    agent: AgentId::ClaudeDesktop,
                    ..
                }
            )
        })
        .expect("the line of Claude Desktop");
    let Choice::Agent { label, .. } = line else {
        panic!("the line of an agent")
    };
    assert!(
        label.starts_with("Claude Desktop: not found ("),
        "listed with its reason: {label}"
    );
    assert_eq!(
        line,
        &Choice::Agent {
            agent: AgentId::ClaudeDesktop,
            label: label.clone(),
            available: false,
            checked: false,
        }
    );
    // It cannot be ticked.
    flow.toggle_choice(line);
    assert!(!flow.selection().contains(AgentId::ClaudeDesktop));
    // The others are planned; nothing fails.
    assert_eq!(flow.leave_agents(), Next::Review);
    let review = flow.review();
    assert!(review.problems.is_empty(), "{:?}", review.problems);
    assert!(review.is_empty(), "{:?}", review.groups);
    assert_eq!(review.notes, [text::REVIEW_NOTHING.to_owned()]);
    flow.confirm();
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    // Its record stays until the user removes it.
    let desktop = &flow.record().expect("record").agents[&AgentId::ClaudeDesktop];
    assert!(!desktop.managed.is_empty());
    // "Check again" leaves it out too.
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Check), Next::Progress);
    assert_eq!(flow.exit_code(), 0, "{:?}", flow.progress());
    assert_eq!(
        fx.probe.seen().len(),
        3 * ALL.len() - 2,
        "five sessions at the install, four at the change, four now"
    );
}

#[test]
fn the_flow_can_move_to_another_thread() {
    fn is_send<T: Send>() {}
    is_send::<Flow>();
    is_send::<super::super::Deps>();
    is_send::<HomeView>();
    is_send::<SettingsView>();
    is_send::<ReviewView>();
    is_send::<Progress>();
    is_send::<crate::setup::model_check::ModelInput>();
    is_send::<ModelOutcome>();
}

#[test]
fn the_test_of_the_model_can_run_off_the_thread_of_the_screen() {
    use crate::setup::model_check::ModelInput;

    let fx = with_clis();
    let mut flow = fx.flow(Newest::Unknown);
    // No model is wanted yet: there is nothing to run, and no outcome fits.
    let stale = ModelInput {
        provider: "openai".to_owned(),
        model: MODEL_NAME.to_owned(),
        api_base: None,
        key: None,
    };
    assert_eq!(flow.model_test_input(), None);
    assert!(!flow.set_model_test_outcome(&stale, ModelOutcome::Ok));
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    for (field, answer) in [
        (Field::RagflowAddress, RAGFLOW_ADDRESS),
        (Field::RagflowKey, RAGFLOW_KEY),
        (Field::ModelKind, "openai"),
        (Field::ModelName, MODEL_NAME),
        (Field::ModelKey, MODEL_KEY),
    ] {
        assert_eq!(flow.answer_settings(field, answer), Ok(()));
    }
    let input = flow.model_test_input().expect("the input of the test");
    assert_eq!(input.key.as_deref(), Some(MODEL_KEY));
    assert!(flow.settings().test_pending);
    assert!(fx.model.asked().is_empty(), "the flow ran no call");

    // The call runs on another thread, with the tester of the dependencies.
    let tester = flow.deps.model.clone();
    let outcome = std::thread::scope(|scope| {
        scope
            .spawn(|| tester.test(&input))
            .join()
            .expect("the thread of the test")
    });
    assert_eq!(outcome, ModelOutcome::Ok);
    assert!(
        flow.settings().test_pending,
        "the outcome was not handed over yet"
    );
    assert!(flow.set_model_test_outcome(&input, outcome));
    let view = flow.settings();
    assert_eq!(view.model_test, Some(text::model_ok(MODEL_NAME)));
    assert!(!view.test_pending);
    assert_eq!(fx.model.asked(), std::slice::from_ref(&input));

    // A new answer about the model makes the test pending again, and the
    // outcome of the model before is dropped.
    assert_eq!(flow.answer_settings(Field::ModelName, "gpt-4.1"), Ok(()));
    assert!(flow.settings().test_pending);
    assert!(!flow.set_model_test_outcome(&input, ModelOutcome::Ok));
    assert_eq!(flow.settings().model_test, None);
    let input = flow.model_test_input().expect("the input of the new test");
    assert_eq!(input.model, "gpt-4.1");

    // Leaving without an outcome runs the test on the thread of the screen.
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.settings().model_test, Some(text::model_ok("gpt-4.1")));
}

#[test]
fn the_home_screen_is_truthful_after_a_confirm() {
    let fx = with_clis();
    let mut flow = fx.flow(Newest::Unknown);
    let before = flow.home();
    assert_eq!(before.actions, [HomeAction::Install]);
    assert!(!before.notes.contains(&text::REVIEW_NOTHING.to_owned()));
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    let home = flow.home();
    assert_eq!(home.title, "ragflow-claude-mcp v0.4.0 is set up");
    assert_eq!(home.installed, "Installed: v0.4.0");
    assert_eq!(
        home.actions,
        [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
    );
    assert!(
        home.notes.contains(&text::REVIEW_NOTHING.to_owned()),
        "{:?}",
        home.notes
    );
    assert_eq!(home.ragflow, text::row(text::ROW_RAGFLOW, RAGFLOW_ADDRESS));
    assert_eq!(
        home.model,
        text::row(text::ROW_MODEL, &text::model_value(MODEL_NAME, "openai"))
    );
    for row in &home.rows {
        assert_eq!(row.state, AgentState::SetUp);
        assert_ne!(row.last_check, text::CHECK_NEVER, "{:?}", row.agent);
    }
    assert_eq!(
        flow.record(),
        Some(&fx.deps.store.load().expect("load").expect("record"))
    );

    // A failed check that rolled everything back: the home screen says so.
    let fx = with_clis();
    fx.probe.fail_with(SessionFailure::ExitedEarly {
        step: CheckStep::Handshake,
    });
    let mut flow = fx.flow(Newest::Unknown);
    assert_eq!(flow.begin(&HomeAction::Install), Next::Settings);
    answer_settings(&mut flow);
    assert_eq!(flow.leave_settings(), Next::Agents);
    assert_eq!(flow.leave_agents(), Next::Review);
    flow.confirm();
    assert_eq!(flow.exit_code(), 1);
    let home = flow.home();
    assert_eq!(home.title, "ragflow-claude-mcp v0.4.0 is not set up yet");
    assert!(!home.notes.contains(&text::REVIEW_NOTHING.to_owned()));
    // The record stays (the program and the settings file were kept), so Remove applies.
    assert_eq!(home.actions, [HomeAction::Install, HomeAction::Remove]);
    assert!(
        home.rows
            .iter()
            .all(|row| row.state == AgentState::NotSetUp)
    );
    // The settings file stayed: it is not an agent's.
    assert_eq!(home.ragflow, text::row(text::ROW_RAGFLOW, RAGFLOW_ADDRESS));
}
