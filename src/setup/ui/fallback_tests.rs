//! Tests of the numbered prompts and of the run without a terminal (task
//! 7.4 of the spec `agent-setup`; criteria 5.5, 5.6 and 5.7, with 2.7, 2.8,
//! 5.3, 5.4 and 10.2): whole sessions driven line by line over the agent
//! doubles and temporary homes, as mmhmem's `fallback_tests.rs` does. Every
//! way out before the review is confirmed leaves the temporary folder
//! byte-identical, and no key ever reaches the output. Adapted after mmhmem,
//! `src/setup/ui/fallback_tests.rs` of that project (Apache-2.0).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use httpmock::prelude::*;

use super::super::{EXIT_ERROR, EXIT_OK};
use super::*;
use crate::config::SettingsSource;
use crate::setup::agents::AgentId;
use crate::setup::record::CheckResult;
use crate::setup::release_fixtures::{FakeRelease, source};
use crate::setup::release_target::Target;
use crate::setup::ui::fallback_default::{Environment, refused, run as unattended_run};
use crate::setup::ui::fixtures::{
    ALL, Fx, MODEL_KEY, MODEL_NAME, RAGFLOW_ADDRESS, RAGFLOW_KEY, fx, install, tag, with_clis,
};

/// The two values of Cloudflare Access the tests enter; not values of anything.
const CF_ID: &str = "cf-access-not-a-real-id";
const CF_SECRET: &str = "cf-access-not-a-real-secret";

/// The key of OpenRouter the tests enter; not a key of anything.
const OPENROUTER_KEY: &str = "openrouter-key-not-a-real-one-0123456789";

/// Runs the numbered screens on `script`; gives the exit code, the output and
/// how many lines were read as a key.
fn session(fx: &Fx, script: &str) -> (u8, String, usize) {
    let mut flow = fx.flow(Newest::Unknown);
    let mut input = Scripted::new(Cursor::new(script.as_bytes()));
    let mut out = Vec::new();
    let code = run(&mut flow, &mut Console::new(&mut input, &mut out));
    (code, shown(out), input.keys())
}

/// Runs the no-terminal install with `environment`; gives the exit code and
/// the output.
fn unattended(fx: &Fx, environment: &Environment) -> (u8, String) {
    let mut flow = fx.flow(Newest::Unknown);
    let mut out = Vec::new();
    let code = unattended_run(&mut flow, environment, &mut out);
    (code, shown(out))
}

/// The output with `/` as the folder separator on every OS.
fn shown(out: Vec<u8>) -> String {
    String::from_utf8(out).expect("UTF-8").replace('\\', "/")
}

/// The answers that reach the agents screen: Install, the address and the key
/// of RAGFlow, Enter.
fn to_agents() -> String {
    format!("{}\n", to_agents_unleft())
}

/// The same without the Enter: the settings screen is shown with the address
/// and the key answered, and no model.
fn to_agents_unleft() -> String {
    format!("1\n1\n{RAGFLOW_ADDRESS}\n2\n{RAGFLOW_KEY}\n")
}

/// Every value of a first install answered by its number; the settings screen
/// is shown, not left.
fn settings_answered() -> String {
    format!(
        "1\n1\n{RAGFLOW_ADDRESS}\n2\n{RAGFLOW_KEY}\n5\nopenai\n6\n{MODEL_NAME}\n7\n{MODEL_KEY}\n"
    )
}

/// The same, left: the model is tested and the agents screen comes.
fn to_agents_with_model() -> String {
    format!("{}\n", settings_answered())
}

/// The same with the agents ticked as they are: the review screen comes.
fn to_review_with_model() -> String {
    format!("{}\n", to_agents_with_model())
}

/// A home with the program in place and only `programs` of the agents on its
/// `PATH`: the agents behind the other commands are not found.
fn home_with(programs: &[&str]) -> Fx {
    let fx = fx();
    for program in programs {
        fx.home.install_program(program);
    }
    fx.script_checks();
    fx
}

/// The texts of the settings file of `fx`, parsed.
fn settings_of(fx: &Fx) -> serde_json::Value {
    let text = std::fs::read_to_string(fx.settings()).expect("the settings file");
    serde_json::from_str(&text).expect("the settings file is JSON")
}

/// `path` with the home folder of `fx` shown as `~`, and `/` as the folder
/// separator as in the output.
fn tidy(fx: &Fx, path: &Path) -> String {
    path.display()
        .to_string()
        .replace(&fx.home.home().display().to_string(), "~")
        .replace('\\', "/")
}

/// The environment of a test: variables in memory, never those of the
/// process.
#[derive(Default)]
struct Variables(Vec<(&'static str, String)>);

impl Variables {
    /// Adds `name`, or replaces its value.
    fn with(mut self, name: &'static str, value: &str) -> Self {
        self.0.retain(|(set, _)| *set != name);
        self.0.push((name, value.to_owned()));
        self
    }

    fn environment(&self) -> Environment {
        Environment::read(self)
    }
}

impl SettingsSource for Variables {
    fn env(&self, key: &str) -> Option<String> {
        self.0
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.clone())
    }

    fn file_path(&self) -> PathBuf {
        PathBuf::new()
    }
}

/// The two values without which a run without a terminal may not act.
fn ragflow() -> Variables {
    Variables::default()
        .with("RAGFLOW_BASE_URL", RAGFLOW_ADDRESS)
        .with("RAGFLOW_API_KEY", RAGFLOW_KEY)
}

/// The record of `fx`, which must exist.
fn record_of(fx: &Fx) -> crate::setup::record::InstallRecord {
    fx.deps
        .store
        .load()
        .expect("the record loads")
        .expect("a record")
}

/// The removal through the prompts (task 8.2): Remove is the third action of an
/// installed home, the question about the settings file takes `y` (criterion 8.6),
/// the review confirms (criterion 8.8), and the program, the settings file and the
/// record are gone while the files of the agents stay.
#[test]
fn a_removal_through_the_numbered_prompts_takes_out_what_setup_added() {
    let fx = with_clis();
    install(&fx);
    let agents = fx.home.home().join(".codex").join("config.toml");
    assert!(agents.is_file());
    let (code, out, _) = session(&fx, "3\ny\ny\n\n");
    assert_eq!(code, EXIT_OK, "{out}");
    for sentence in [
        "This takes out everything setup added",
        "Delete your settings file too? It holds your RAGFlow address and keys. [y/N]",
        "Your settings file is deleted too.",
        "ragflow-claude-mcp was removed.",
    ] {
        assert!(out.contains(sentence), "{sentence:?} is missing:\n{out}");
    }
    assert!(!fx.deps.binary.exists());
    assert!(!fx.settings().exists());
    assert!(!fx.deps.store.record_path().exists());
    assert!(agents.is_file());
    assert!(!out.contains("other-token-not-a-real-one"), "{out}");
}

/// `q`, `b`, the end of the input and `n` at the review, after the question about the
/// settings file, are a cancel (criterion 8.8): nothing was changed.
#[test]
fn quitting_at_the_question_about_the_settings_file_changes_nothing() {
    let fx = with_clis();
    install(&fx);
    let before = fx.digest();
    for script in [
        "3\n".to_owned(),
        "3\nq\n".to_owned(),
        "3\nb\nq\n".to_owned(),
        "3\ny\nn\n".to_owned(),
    ] {
        let (code, out, _) = session(&fx, &script);
        assert_eq!(code, EXIT_CANCELLED, "{script:?}\n{out}");
        assert!(
            out.trim_end().ends_with(text::NOTHING_CHANGED),
            "{script:?}\n{out}"
        );
        assert_eq!(fx.digest(), before, "{script:?} changed files");
    }
}

#[test]
fn quitting_at_any_screen_before_the_confirm_changes_nothing() {
    let fx = with_clis();
    let before = fx.digest();
    let home = "1\n";
    let agents = to_agents_with_model();
    let review = to_review_with_model();
    let scripts = [
        "".to_owned(),
        "q\n".to_owned(),
        "7\nx\n0\nq\n".to_owned(),
        format!("{home}q\n"),
        home.to_owned(),
        format!("{}q\n", settings_answered()),
        settings_answered(),
        format!("{}b\nq\n", settings_answered()),
        format!("{agents}q\n"),
        format!("{agents}b\nb\nq\n"),
        format!("{review}n\n"),
        format!("{review}no\n"),
        review.clone(),
        format!("{review}d 1\nn\n"),
        format!("{review}b\nq\n"),
        format!("{review}maybe\nn\n"),
    ];
    for script in scripts {
        let (code, out, _) = session(&fx, &script);
        assert_eq!(code, EXIT_CANCELLED, "{script:?}\n{out}");
        assert!(
            out.trim_end().ends_with(text::NOTHING_CHANGED),
            "{script:?}\n{out}"
        );
        assert_eq!(fx.digest(), before, "{script:?} changed files");
    }
}

#[test]
fn the_home_screen_lists_the_state_and_numbered_actions() {
    let fx = with_clis();
    let (_, out, keys) = session(&fx, "q\n");
    let lines = [
        text::title("v0.4.0", false),
        text::INSTALLED_NOTHING.to_owned(),
        text::NEWEST_UNKNOWN.to_owned(),
        text::row(text::ROW_RAGFLOW, text::NOT_SET_YET),
        text::row(text::ROW_MODEL, text::NOT_SET_YET),
        text::home_row("Claude Code", text::STATE_NOT_SET_UP),
        text::home_row("Codex", text::STATE_NOT_SET_UP),
        text::home_row("Antigravity", text::STATE_NOT_SET_UP),
        text::numbered(1, text::ACTION_INSTALL),
        text::HELP_HOME.to_owned(),
    ];
    let mut earlier = 0;
    for line in lines {
        let at = out
            .find(&line)
            .unwrap_or_else(|| panic!("{line:?} is missing:\n{out}"));
        assert!(at >= earlier, "{line:?} comes too early:\n{out}");
        earlier = at;
    }
    assert!(!out.contains("2) "), "{out}");
    assert!(out.contains(text::ANSWER_PROMPT));
    assert_eq!(keys, 0);
}

#[test]
fn a_home_without_an_action_prints_its_notes_and_only_quits() {
    let fx = fx();
    let before = fx.digest();
    let (code, out, _) = session(&fx, "1\n\nq\n");
    assert_eq!(code, EXIT_CANCELLED);
    for agent in ALL {
        assert!(
            out.contains(&format!("{}: not found (", agent.label())),
            "{out}"
        );
    }
    assert!(out.contains(text::NO_AGENT), "{out}");
    assert!(!out.contains(&text::numbered(1, text::ACTION_INSTALL)));
    assert!(out.contains(text::HELP_HOME));
    assert_eq!(out.matches(text::BAD_CHOICE).count(), 2, "{out}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn bad_answers_are_met_with_a_hint_and_asked_again() {
    let fx = with_clis();
    let (code, out, _) = session(&fx, "7\nx\n1\n9\nzz\nq\n");
    assert_eq!(code, EXIT_CANCELLED);
    assert_eq!(out.matches(text::BAD_CHOICE).count(), 4, "{out}");
    assert!(out.contains(text::TITLE_SETTINGS), "{out}");
}

#[test]
fn the_settings_screen_numbers_its_questions_and_shows_what_is_set_now() {
    let fx = with_clis();
    let (_, out, keys) = session(&fx, "1\nq\n");
    let mut earlier = 0;
    for (number, prompt) in [
        text::ASK_RAGFLOW_ADDRESS,
        text::ASK_RAGFLOW_KEY,
        text::ASK_CF_CLIENT_ID,
        text::ASK_CF_CLIENT_SECRET,
        text::ASK_MODEL_KIND,
        text::ASK_MODEL_NAME,
    ]
    .into_iter()
    .enumerate()
    {
        let line = text::numbered(number + 1, prompt);
        let at = out
            .find(&line)
            .unwrap_or_else(|| panic!("{line:?} is missing:\n{out}"));
        assert!(at > earlier, "{line:?} comes too early:\n{out}");
        earlier = at;
    }
    assert!(out.contains(&format!("{INDENT}{}", text::NOT_SET)), "{out}");
    assert!(
        out.contains(&format!(
            "{INDENT}{}",
            text::key_state(text::RAGFLOW_KEY_NAME, None)
        )),
        "{out}"
    );
    for line in [
        text::TITLE_SETTINGS,
        text::KEEP_CURRENT,
        text::REMOVE_ANSWER,
        text::HELP_SETTINGS,
    ] {
        assert!(out.contains(line), "{line:?} is missing:\n{out}");
    }
    assert_eq!(keys, 0);

    // Enter without the two values RAGFlow needs is refused, and the screen
    // comes again with the reason (criteria 2.6 and 2.7).
    let (code, out, _) = session(&fx, "1\n\n\nq\n");
    assert_eq!(code, EXIT_CANCELLED);
    assert_eq!(
        out.matches(text::PROBLEM_RAGFLOW_ADDRESS).count(),
        2,
        "{out}"
    );
    assert_eq!(out.matches(text::TITLE_SETTINGS).count(), 3, "{out}");
}

#[test]
fn a_key_is_typed_without_ever_being_shown() {
    let fx = with_clis();
    let script =
        format!("1\n1\n{RAGFLOW_ADDRESS}\n2\n{RAGFLOW_KEY}\n3\n{CF_ID}\n4\n{CF_SECRET}\nq\n");
    let (code, out, keys) = session(&fx, &script);
    assert_eq!(code, EXIT_CANCELLED);
    // The key of RAGFlow and the secret of Cloudflare Access are read as
    // keys; the address and the client id as plain lines (criterion 2.8).
    assert_eq!(keys, 2, "{out}");
    assert!(
        out.contains(&format!("{INDENT}{}", text::ANSWER_HIDDEN)),
        "{out}"
    );
    assert!(
        out.contains(&format!("{INDENT}{}", text::answer_given(RAGFLOW_ADDRESS))),
        "{out}"
    );
    // Nothing of a key, and nothing of the client id, which is half of a
    // token: both appear only as taken (criteria 2.8 and 10.2).
    for secret in [RAGFLOW_KEY, CF_SECRET, CF_ID] {
        let compact = secret
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect::<String>();
        assert!(!out.replace(' ', "").contains(&compact), "{out}");
    }
}

#[test]
fn a_refused_answer_is_not_kept_and_the_screen_says_why() {
    let fx = with_clis();
    let (code, out, _) = session(&fx, "1\n1\nragflow.example\n5\ngpt\n2\n-\n6\nopenai\nq\n");
    assert_eq!(code, EXIT_CANCELLED);
    assert_eq!(
        out.matches(text::PROBLEM_RAGFLOW_ADDRESS).count(),
        1,
        "{out}"
    );
    assert_eq!(out.matches(text::PROBLEM_MODEL_KIND).count(), 1, "{out}");
    assert_eq!(out.matches(text::PROBLEM_REQUIRED).count(), 1, "{out}");
    assert!(!out.contains("Your answer: ragflow.example"), "{out}");
    assert!(
        !out.contains(&format!("{INDENT}{}", text::ANSWER_HIDDEN)),
        "{out}"
    );
    // A kind without a name is refused when the screen is left.
    let (_, out, _) = session(&fx, &format!("{}5\nopenai\n\nq\n", to_agents_unleft()));
    assert!(out.contains(text::PROBLEM_MODEL_NAME), "{out}");
}

#[test]
fn the_model_is_tested_when_the_settings_are_left_and_the_result_follows() {
    let fx = with_clis();
    let (code, out, _) = session(&fx, &format!("{}q\n", settings_answered()));
    assert_eq!(code, EXIT_CANCELLED);
    // No test ran while the screen was not left.
    assert!(fx.model.asked().is_empty());
    assert!(!out.contains(text::MODEL_TESTING), "{out}");

    // Leaving tests the model once: the sentence comes first, the result
    // follows, and leaving again runs no second test (criterion 2.7).
    let (code, out, _) = session(&fx, &format!("{}\nb\n\nq\n", settings_answered()));
    assert_eq!(code, EXIT_CANCELLED, "{out}");
    assert_eq!(fx.model.asked().len(), 1);
    assert_eq!(out.matches(text::MODEL_TESTING).count(), 1, "{out}");
    let testing = out.find(text::MODEL_TESTING).expect("the sentence");
    let result = out.find(&text::model_ok(MODEL_NAME)).expect("the result");
    assert!(testing < result, "{out}");
    assert!(out.contains(text::TITLE_AGENTS), "{out}");
}

#[test]
fn the_agents_screen_numbers_only_what_can_be_switched() {
    let fx = home_with(&["claude", "codex"]);
    let (code, out, _) = session(&fx, &format!("{}q\n", to_agents()));
    assert_eq!(code, EXIT_CANCELLED);
    // What comes after the title of the agents screen is that screen.
    let at = out.find(text::TITLE_AGENTS).expect("the agents screen");
    let agents = &out[at..];
    assert!(
        agents.contains(&text::numbered(1, &format!("{} Claude Code", text::TICKED))),
        "{agents}"
    );
    assert!(
        agents.contains(&text::numbered(2, &format!("{} Codex", text::TICKED))),
        "{agents}"
    );
    assert!(!agents.contains("3) "), "{agents}");
    assert!(
        agents.contains(&format!(
            "{INDENT}{}",
            text::agent_not_found("Claude Desktop", "no Claude Desktop folder was found")
        )),
        "{agents}"
    );
    assert!(
        agents.contains(&format!("{INDENT}OpenCode: not found (")),
        "{agents}"
    );
    assert!(agents.contains(text::HELP_AGENTS));
    assert!(agents.contains(text::ANSWER_PROMPT));

    // A number unticks; several numbers untick each; Enter with nothing
    // ticked stays on the screen (criterion 5.3).
    let (_, out, _) = session(&fx, &format!("{}2\nq\n", to_agents()));
    assert!(
        out.contains(&text::numbered(2, &format!("{} Codex", text::UNTICKED))),
        "{out}"
    );
    let (_, out, _) = session(&fx, &format!("{}1, 2\n\nq\n", to_agents()));
    assert!(out.contains(text::NOTHING_SELECTED), "{out}");
    assert!(out.contains(&format!("{} Claude Code", text::UNTICKED)));
}

#[test]
fn the_profiles_of_claude_desktop_are_numbered_lines_too() {
    let fx = with_clis();
    let mac = fx
        .home
        .home()
        .join("Library")
        .join("Application Support")
        .join("Claude");
    let linux = fx.home.home().join(".config").join("Claude");
    std::fs::create_dir_all(&mac).expect("the second profile of Claude Desktop");
    let line = |number: usize, profile: &Path, mark: &str| {
        text::numbered(
            number,
            &format!("{mark} {}", text::profile_choice(&tidy(&fx, profile))),
        )
    };
    // Both are numbered lines after Claude Desktop; the first one found is
    // chosen, and the agents keep their numbers after them.
    let (_, out, _) = session(&fx, &format!("{}q\n", to_agents()));
    assert!(out.contains(&line(3, &mac, text::TICKED)), "{out}");
    assert!(out.contains(&line(4, &linux, text::UNTICKED)), "{out}");
    assert!(
        out.contains(&text::numbered(5, &format!("{} Codex", text::TICKED))),
        "{out}"
    );
    // A number picks the other profile.
    let (_, out, _) = session(&fx, &format!("{}4\nq\n", to_agents()));
    assert!(out.contains(&line(4, &linux, text::TICKED)), "{out}");
    assert!(out.contains(&line(3, &mac, text::UNTICKED)), "{out}");
}

#[test]
fn the_review_lists_the_changes_by_file_and_shows_a_difference_on_request() {
    let fx = with_clis();
    let (code, out, _) = session(
        &fx,
        &format!("{}d 4\nd 99\nd 1\nq\n", to_review_with_model()),
    );
    assert_eq!(code, EXIT_CANCELLED);
    for line in [
        text::TITLE_REVIEW.to_owned(),
        text::HELP_REVIEW.to_owned(),
        text::REVIEW_BACKUP.to_owned(),
        tidy(&fx, &fx.home.home().join(".codex").join("config.toml")),
        text::numbered(
            1,
            &format!(
                "{} {}",
                text::MARK_ADD,
                text::review_hidden(&tidy(&fx, &fx.settings()))
            ),
        ),
    ] {
        assert!(out.contains(&line), "{line:?} is missing:\n{out}");
    }
    // The difference of Codex's file is shown: the entry `ragflow` alone
    // (design.md 7), never the rest of the file...
    assert!(out.contains("+  \"command\": \""), "{out}");
    // ...never that of the settings file (criterion 5.4)...
    assert!(out.contains(crate::setup::plan::HIDDEN_DIFF), "{out}");
    // ...and a number without a change is not one of the choices.
    assert_eq!(out.matches(text::BAD_CHOICE).count(), 1, "{out}");
    assert!(out.contains(text::CONFIRM));
    for secret in [RAGFLOW_KEY, MODEL_KEY] {
        assert!(!out.contains(secret), "{out}");
    }
}

#[test]
fn a_full_install_through_the_numbered_prompts_checks_and_records() {
    let fx = with_clis();
    let (code, out, keys) = session(&fx, &format!("{}y\n", to_review_with_model()));
    assert_eq!(code, EXIT_OK, "{out}");
    for line in [
        text::CHECKING.to_owned(),
        text::agent_step_left("Claude Desktop", text::STEP_RESTART_DESKTOP),
        text::DONE.to_owned(),
        text::STEPS_LEFT.to_owned(),
        text::model_ok(MODEL_NAME),
    ] {
        assert!(out.contains(&line), "{line:?} is missing:\n{out}");
    }
    assert!(!out.contains(text::NOTHING_CHANGED), "{out}");
    // The checks are announced once, by their own line in the results, and
    // the progress screen follows `y` at once.
    assert_eq!(out.matches(text::CHECKING).count(), 1, "{out}");
    assert!(out.contains(text::TITLE_PROGRESS), "{out}");
    for secret in [RAGFLOW_KEY, MODEL_KEY] {
        assert!(!out.contains(secret), "{out}");
    }
    assert_eq!(keys, 2);

    // The settings file holds what was typed (criterion 2.2)...
    let settings = settings_of(&fx);
    assert_eq!(settings["RAGFLOW_BASE_URL"], RAGFLOW_ADDRESS);
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert_eq!(settings["PROVIDER"], "openai");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    // ...every detected agent is in the record with its check...
    let record = record_of(&fx);
    for id in ALL {
        assert!(record.agents.contains_key(&id), "{id:?}");
    }
    assert_eq!(
        record.agents[&AgentId::ClaudeDesktop]
            .last_check
            .as_ref()
            .map(|check| check.result),
        Some(CheckResult::UserStepsPending)
    );

    // The next run shows the state and no longer offers Install.
    let (_, out, _) = session(&fx, "q\n");
    assert!(out.contains(&text::title("v0.4.0", true)), "{out}");
    assert!(out.contains(&text::row(text::ROW_RAGFLOW, RAGFLOW_ADDRESS)));
    assert!(
        out.contains(&text::home_row(
            "Claude Desktop",
            &format!("{} (", text::set_up_with(text::STEP_RESTART_DESKTOP))
        )),
        "{out}"
    );
    assert!(!out.contains(&text::numbered(1, text::ACTION_INSTALL)));
}

#[test]
fn a_second_run_offers_change_and_check_again_and_not_install() {
    let fx = with_clis();
    install(&fx);
    let before = fx.digest();
    let (code, out, _) = session(&fx, "q\n");
    assert_eq!(code, EXIT_CANCELLED);
    assert!(
        out.contains(&text::numbered(1, text::ACTION_CHANGE)),
        "{out}"
    );
    assert!(
        out.contains(&text::numbered(2, text::ACTION_CHECK)),
        "{out}"
    );
    assert!(!out.contains(") Install"), "{out}");
    assert_eq!(fx.digest(), before);

    // Check again runs the checks and shows their lines (criterion 7.7). The
    // record then holds the time of this check.
    let (code, out, _) = session(&fx, "2\n");
    assert_eq!(code, EXIT_OK, "{out}");
    assert!(out.contains(text::CHECKING), "{out}");
    assert!(!out.contains(text::TITLE_REVIEW), "{out}");
    let before = fx.digest();

    // Change asks the settings with what is set now; Enter keeps everything;
    // the review has nothing to change, and `n` changes nothing (criterion
    // 5.5), not even the record.
    let (code, out, _) = session(&fx, "1\n\n\nn\n");
    assert_eq!(code, EXIT_CANCELLED, "{out}");
    assert!(
        out.contains(&format!("{INDENT}{}", text::current_value(RAGFLOW_ADDRESS))),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "{INDENT}{}",
            text::key_state(text::RAGFLOW_KEY_NAME, Some(RAGFLOW_KEY))
        )),
        "{out}"
    );
    assert!(out.contains(text::REVIEW_NOTHING), "{out}");
    assert!(!out.contains(RAGFLOW_KEY), "{out}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn only_the_update_is_announced_before_it_begins() {
    // The actions that begin at once say nothing first; the update downloads, so
    // its line comes before `begin` (task 8.1).
    for action in [
        HomeAction::Install,
        HomeAction::Change,
        HomeAction::Check,
        HomeAction::Remove,
    ] {
        assert_eq!(announcement(&action), None, "{action:?}");
    }
    assert_eq!(
        announcement(&HomeAction::Update(tag("v9.9.9"))),
        Some(text_update::downloading("v9.9.9"))
    );
}

#[test]
fn answers_are_understood() {
    assert_eq!(parse(""), Answer::Enter);
    assert_eq!(parse(" Q "), Answer::Quit);
    assert_eq!(parse("back"), Answer::Back);
    assert_eq!(parse("1, 3 2"), Answer::Numbers(vec![0, 2, 1]));
    assert_eq!(parse("1 1"), Answer::Numbers(vec![0]));
    for bad in ["0", "x", "1 x", "-1"] {
        assert_eq!(parse(bad), Answer::Bad, "{bad}");
    }
    assert_eq!(parse_review("Y"), ReviewAnswer::Yes);
    assert_eq!(parse_review("d 3"), ReviewAnswer::Diff(2));
    assert_eq!(parse_review("d3"), ReviewAnswer::Diff(2));
    assert_eq!(parse_review("back"), ReviewAnswer::Back);
    for quit in ["n", "no", "q", "quit"] {
        assert_eq!(parse_review(quit), ReviewAnswer::Quit, "{quit}");
    }
    for bad in ["d", "d 0", "maybe", ""] {
        assert_eq!(parse_review(bad), ReviewAnswer::Bad, "{bad:?}");
    }
}

#[test]
fn a_key_typed_in_the_raw_mode_builds_a_line_and_no_key_of_the_terminal_does_harm() {
    let pressed = |code, modifiers| KeyEvent::new(code, modifiers);
    let mut line = String::new();
    assert_eq!(
        press(&mut line, pressed(KeyCode::Char('s'), KeyModifiers::NONE)),
        Press::More
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Char('S'), KeyModifiers::SHIFT)),
        Press::More
    );
    // A key that was released changes nothing: Windows reports both.
    assert_eq!(
        press(
            &mut line,
            KeyEvent::new_with_kind(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
                KeyEventKind::Release
            )
        ),
        Press::More
    );
    // A character with Alt or Ctrl is not part of the key...
    assert_eq!(
        press(
            &mut line,
            pressed(KeyCode::Char('v'), KeyModifiers::CONTROL)
        ),
        Press::More
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Char('7'), KeyModifiers::ALT)),
        Press::More
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Tab, KeyModifiers::NONE)),
        Press::More
    );
    assert_eq!(line, "sS");
    // ...Backspace and Delete take the last character...
    assert_eq!(
        press(&mut line, pressed(KeyCode::Backspace, KeyModifiers::NONE)),
        Press::More
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Delete, KeyModifiers::NONE)),
        Press::More
    );
    assert_eq!(line, "");
    // ...and a key held down repeats.
    assert_eq!(
        press(
            &mut line,
            KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Repeat)
        ),
        Press::More
    );
    assert_eq!(line, "a");
    // Esc and Ctrl+C end the input; Enter ends the line.
    assert_eq!(
        press(
            &mut line,
            pressed(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ),
        Press::Cancelled
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Esc, KeyModifiers::NONE)),
        Press::Cancelled
    );
    assert_eq!(
        press(&mut line, pressed(KeyCode::Enter, KeyModifiers::NONE)),
        Press::Done
    );
    assert_eq!(line, "a");
}

#[test]
fn without_the_ragflow_values_the_command_for_a_terminal_window_is_printed_and_nothing_changes() {
    let fx = with_clis();
    let before = fx.digest();
    let mut out = Vec::new();
    assert_eq!(refused(&mut out), EXIT_ERROR);
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        format!("{}\n", text::NEEDS_TERMINAL)
    );
    assert_eq!(fx.digest(), before);
}

#[test]
fn a_variable_of_the_environment_counts_only_when_it_holds_something() {
    let variables = ragflow()
        .with("RAGFLOW_API_KEY", "  ")
        .with("DSPY_MODEL", "")
        .with("CF_ACCESS_CLIENT_ID", CF_ID);
    let environment = variables.environment();
    // `RAGFLOW_API_KEY` set to blanks is not set: the run may not act.
    assert!(!environment.has_ragflow());
    assert_eq!(environment.api_key, None);
    assert_eq!(environment.model, None);
    assert_eq!(environment.cf_client_id.as_deref(), Some(CF_ID));
    assert!(ragflow().environment().has_ragflow());
    assert!(!Variables::default().environment().has_ragflow());
    // The client id, half of a token, never comes out of the Debug.
    assert!(
        !format!("{environment:?}").contains(CF_ID),
        "{environment:?}"
    );
}

#[test]
fn with_the_ragflow_values_every_detected_agent_is_installed_checked_and_recorded() {
    let fx = with_clis();
    let (code, out) = unattended(&fx, &ragflow().environment());
    assert_eq!(code, EXIT_OK, "{out}");
    for line in [
        text::title("v0.4.0", false),
        text::NO_TERMINAL.to_owned(),
        text::CHECKING.to_owned(),
        text::agent_step_left("Claude Desktop", text::STEP_RESTART_DESKTOP),
        text::DONE.to_owned(),
    ] {
        assert!(out.contains(&line), "{line:?} is missing:\n{out}");
    }
    // The changes are listed without numbers, and nobody is asked.
    assert!(out.contains(text::TITLE_REVIEW), "{out}");
    assert!(!out.lines().any(|line| line.starts_with("1) ")), "{out}");
    assert!(!out.contains(text::HELP_REVIEW) && !out.contains(text::ANSWER_PROMPT));
    assert!(!out.contains(text::CONFIRM), "{out}");
    // The checks are announced once, by their own line in the results.
    assert_eq!(out.matches(text::CHECKING).count(), 1, "{out}");
    // No model is in the environment: none is tested.
    assert!(!out.contains(text::MODEL_TESTING), "{out}");
    assert!(fx.model.asked().is_empty());

    // The settings file holds exactly the two values (criterion 5.7)...
    let settings = settings_of(&fx);
    assert_eq!(settings["RAGFLOW_BASE_URL"], RAGFLOW_ADDRESS);
    assert_eq!(settings["RAGFLOW_API_KEY"], RAGFLOW_KEY);
    assert_eq!(
        settings
            .as_object()
            .expect("an object")
            .keys()
            .collect::<Vec<_>>(),
        ["RAGFLOW_BASE_URL", "RAGFLOW_API_KEY"]
    );
    // ...every detected agent is in the record and was checked...
    let record = record_of(&fx);
    for id in ALL {
        assert!(record.agents.contains_key(&id), "{id:?}");
    }
    // ...and the output never shows the key.
    assert!(!out.contains(RAGFLOW_KEY), "{out}");
}

#[test]
fn the_other_settings_of_the_environment_are_written_too() {
    let fx = with_clis();
    let variables = ragflow()
        .with("CF_ACCESS_CLIENT_ID", CF_ID)
        .with("CF_ACCESS_CLIENT_SECRET", CF_SECRET)
        .with("DSPY_MODEL", MODEL_NAME)
        .with("OPENAI_API_KEY", MODEL_KEY);
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_OK, "{out}");
    // A model without a kind is OpenAI, which the server takes when nothing
    // names one; it is tested before the install (criterion 2.7).
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openai", "{settings}\n{out}");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    assert_eq!(settings["CF_ACCESS_CLIENT_ID"], CF_ID);
    assert_eq!(settings["CF_ACCESS_CLIENT_SECRET"], CF_SECRET);
    assert!(out.contains(text::MODEL_TESTING), "{out}");
    assert!(out.contains(&text::model_ok(MODEL_NAME)), "{out}");
    assert_eq!(fx.model.asked().len(), 1);
    for secret in [CF_ID, CF_SECRET, MODEL_KEY, RAGFLOW_KEY] {
        assert!(!out.contains(secret), "{out}");
    }
}

#[test]
fn an_endpoint_of_the_user_s_own_and_openrouter_are_written_as_the_screen_writes_them() {
    // An endpoint of the user's own: `openai` with the API base, so that the
    // key is sent (decision 4), whatever `PROVIDER` says.
    let fx = with_clis();
    let variables = ragflow()
        .with("PROVIDER", "openrouter")
        .with("LLM_BASE_URL", "http://127.0.0.1:11434/v1")
        .with("DSPY_MODEL", MODEL_NAME)
        .with("OPENAI_API_KEY", MODEL_KEY)
        .with("OPENROUTER_API_KEY", OPENROUTER_KEY);
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_OK, "{out}");
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openai");
    assert_eq!(settings["LLM_BASE_URL"], "http://127.0.0.1:11434/v1");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENAI_API_KEY"], MODEL_KEY);
    assert!(settings.get("OPENROUTER_API_KEY").is_none());

    // OpenRouter: its key under its own name (criterion 2.2).
    let fx = with_clis();
    let variables = ragflow()
        .with("PROVIDER", "openrouter")
        .with("DSPY_MODEL", MODEL_NAME)
        .with("OPENROUTER_API_KEY", OPENROUTER_KEY)
        .with("OPENAI_API_KEY", MODEL_KEY);
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_OK, "{out}");
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openrouter");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENROUTER_API_KEY"], OPENROUTER_KEY);
    assert!(
        settings.get("OPENAI_API_KEY").is_none(),
        "the other key is never written"
    );
    assert!(!out.contains(OPENROUTER_KEY), "{out}");
}

#[test]
fn the_kind_of_the_settings_file_is_kept_when_the_environment_names_none() {
    let fx = with_clis();
    let file = fx.settings();
    std::fs::create_dir_all(file.parent().expect("the folder of the record"))
        .expect("the folder of the record");
    std::fs::write(&file, "{\n  \"PROVIDER\": \"openrouter\"\n}\n").expect("the settings file");
    let variables = ragflow()
        .with("DSPY_MODEL", MODEL_NAME)
        .with("OPENROUTER_API_KEY", OPENROUTER_KEY);
    let (code, _) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_OK);
    let settings = settings_of(&fx);
    assert_eq!(settings["PROVIDER"], "openrouter");
    assert_eq!(settings["DSPY_MODEL"], MODEL_NAME);
    assert_eq!(settings["OPENROUTER_API_KEY"], OPENROUTER_KEY);
    assert!(settings.get("OPENAI_API_KEY").is_none());
}

#[test]
fn a_value_of_the_environment_that_the_flow_refuses_changes_nothing() {
    let fx = with_clis();
    let before = fx.digest();
    // An address without its scheme.
    let variables = ragflow().with("RAGFLOW_BASE_URL", "ragflow.example");
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_ERROR, "{out}");
    assert!(out.contains(text::PROBLEM_RAGFLOW_ADDRESS), "{out}");
    assert!(!out.contains(text::CHECKING), "{out}");
    assert_eq!(fx.digest(), before);

    // A kind of the model the screen does not know.
    let variables = ragflow().with("PROVIDER", "some-other-provider");
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_ERROR, "{out}");
    assert!(out.contains(text::PROBLEM_MODEL_KIND), "{out}");
    assert!(!out.contains("some-other-provider"), "{out}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn without_an_agent_the_run_changes_nothing() {
    let fx = fx();
    let before = fx.digest();
    let (code, out) = unattended(&fx, &ragflow().environment());
    assert_eq!(code, EXIT_ERROR, "{out}");
    assert!(out.contains(text::NO_AGENT), "{out}");
    assert!(!out.contains(text::NO_TERMINAL), "{out}");
    assert!(!out.contains(text::CHECKING), "{out}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn a_second_run_when_everything_is_installed_changes_nothing() {
    let fx = with_clis();
    assert_eq!(unattended(&fx, &ragflow().environment()).0, EXIT_OK);
    let before = fx.digest();
    let (code, out) = unattended(&fx, &ragflow().environment());
    assert_eq!(code, EXIT_OK, "{out}");
    assert!(out.contains(text::REVIEW_NOTHING), "{out}");
    assert!(!out.contains(text::CHECKING), "{out}");
    assert!(!out.contains(text::NO_AGENT), "{out}");
    assert_eq!(fx.digest(), before);
}

#[test]
fn a_second_run_writes_the_values_that_changed_in_the_environment_and_brings_the_entries_back() {
    let fx = with_clis();
    assert_eq!(unattended(&fx, &ragflow().environment()).0, EXIT_OK);
    // The user edits the entry of Codex outside the installer...
    let codex = fx.home.home().join(".codex").join("config.toml");
    let edited = std::fs::read_to_string(&codex)
        .expect("the file of Codex")
        .replace("ragflow-claude-mcp", "another-server");
    std::fs::write(&codex, edited).expect("the edit outside the installer");
    // ...and moves RAGFlow: the server reads the variable before the file, so
    // the file is brought in line with the environment (criterion 5.7), and
    // the recorded choices are brought up to date (criterion 6.4).
    let sessions = fx.probe.seen().len();
    let variables = ragflow().with("RAGFLOW_BASE_URL", "https://other.example");
    let (code, out) = unattended(&fx, &variables.environment());
    assert_eq!(code, EXIT_OK, "{out}");
    let settings = settings_of(&fx);
    assert_eq!(settings["RAGFLOW_BASE_URL"], "https://other.example");
    assert!(
        std::fs::read_to_string(&codex)
            .expect("the file of Codex")
            .contains("ragflow-claude-mcp")
    );
    assert!(
        out.contains(&text::drift_changed(&tidy(&fx, &codex))),
        "{out}"
    );
    assert!(out.contains(text::CHECKING), "{out}");
    assert_eq!(
        fx.probe.seen().len() - sessions,
        ALL.len(),
        "one session per agent"
    );
}

#[test]
fn the_newest_release_is_looked_up_off_the_console_thread() {
    // A lookup that answers within the wait.
    let fake = FakeRelease::good(Target::WindowsX64, b"NEW");
    let server = MockServer::start();
    let _mocks = fake.serve(&server);
    assert_eq!(
        newest_within(source(&server), NEWEST_WAIT),
        Newest::Known(tag("v9.9.9"))
    );

    // One that does not: the answer is unknown when the wait is over, and
    // the console is not held until the server answers.
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/repos/o/r/releases/latest");
        then.delay(Duration::from_secs(20))
            .status(200)
            .json_body(serde_json::json!({"tag_name": "v9.9.9", "assets": []}));
    });
    let started = Instant::now();
    assert_eq!(
        newest_within(source(&server), Duration::from_millis(200)),
        Newest::Unknown
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the console was held"
    );
}
