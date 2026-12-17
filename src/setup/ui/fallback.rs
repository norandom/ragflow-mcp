//! The numbered prompts of `ragflow-claude-mcp setup` (task 7.4 of the spec
//! `.kiro/specs/agent-setup`; design.md §9 "The menu"; criteria 2.7, 2.8, 5.4,
//! 5.5, 5.6 and 10.2): the same screens as the full-screen menu, as numbered
//! prompts over the same [`Flow`], so no setup logic is repeated. Ported from
//! mmhmem, `src/setup/ui/fallback.rs` of that project (Apache-2.0). New here:
//! the settings screen, the reading of a key and the lines of the home screen.
//! Used when `TERM=dumb`, and when the terminal cannot enter its raw mode
//! (task 7.3).
//!
//! Screens: Home (the state and numbered actions), Settings (the questions,
//! numbered: a number asks that one; Enter goes on, `b` goes back), Agents
//! (numbers tick and untick, Enter goes on), Review (the changes per file;
//! `d <n>` shows one difference, `y` makes the changes, `b` goes back) and
//! Progress. `q`, `n` or the end of the input before the review is confirmed
//! ends the run with [`super::EXIT_CANCELLED`] and nothing changed, and
//! prints [`text::NOTHING_CHANGED`] alone (criterion 5.5).
//!
//! **A key is typed without being shown (criterion 2.8).** The prompts print
//! the question and never the answer. A question whose answer is a key
//! ([`Question::hidden`]) is read with [`Input::key`]: the terminal
//! ([`Terminal`]) takes it in its raw mode, one key at a time, and echoes
//! nothing; a script ([`Scripted`]) has nothing that echoes. The fields of
//! the flow are visible to this module: `answers`, and anything typed for a
//! hidden key, are never printed.
//!
//! Input and output are injected ([`Console`]), so tests drive whole
//! sessions. The run without any terminal is in `fallback_default.rs`.

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod tests;

use std::io::{BufRead, Write};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::EXIT_CANCELLED;
use super::flow::{
    AgentRow, Choice, Field, Flow, HomeAction, HomeView, Newest, Next, Question, ReviewView,
};
use super::text;
use super::text_remove;
use super::text_update;
use crate::setup::release::ReleaseSource;
use crate::setup::release_latest::latest_release;
use crate::setup::release_target::Target;

/// How long the prompts wait for the lookup of the newest release. A lookup
/// that takes longer goes on on its own thread and is not waited for: the
/// home screen says the newest release is unknown.
const NEWEST_WAIT: Duration = Duration::from_secs(3);

/// The space before the line under a numbered line.
const INDENT: &str = "    ";

/// The input of the prompts: lines, and a line that is a key.
pub(super) trait Input {
    /// The next line; `None` at the end of the input.
    fn line(&mut self) -> Option<String>;
    /// The next line, which is a key (criterion 2.8): it is read in a way
    /// that shows nothing of it.
    fn key(&mut self) -> Option<String>;
}

/// The lines of a buffer, as a script, or no input at all: the run without a
/// terminal and the tests. Nothing echoes a line here, so a key is read like
/// any other line; [`Scripted::keys`] counts how many were.
pub(super) struct Scripted<R> {
    source: R,
    keys: usize,
}

impl<R: BufRead> Scripted<R> {
    /// The lines of `source`.
    pub(super) fn new(source: R) -> Self {
        Self { source, keys: 0 }
    }

    /// How many lines were read as a key; the tests assert it.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(super) fn keys(&self) -> usize {
        self.keys
    }
}

impl<R: BufRead> Input for Scripted<R> {
    fn line(&mut self) -> Option<String> {
        let mut line = String::new();
        read_line(&mut self.source, &mut line)
    }

    fn key(&mut self) -> Option<String> {
        self.keys += 1;
        self.line()
    }
}

/// The terminal of this process: the lines of the standard input, and a key
/// typed without being shown (criterion 2.8). A key is taken in the raw mode
/// of the terminal, one key at a time, and nothing is echoed: Enter ends the
/// line, Backspace and Delete take the last character, and Esc or Ctrl+C end
/// the input, which cancels the run before anything was changed. What was
/// typed ahead is not shown either: a whole line already read into the
/// buffer is taken from there, and what still waits in the terminal comes in
/// the raw mode. Where the terminal has no raw mode, the line is read like
/// any other: the program still never prints it, but the terminal may echo
/// it.
struct Terminal {
    input: std::io::BufReader<std::io::StdinLock<'static>>,
}

impl Terminal {
    fn new() -> Self {
        Self {
            input: std::io::BufReader::new(std::io::stdin().lock()),
        }
    }
}

impl Input for Terminal {
    fn line(&mut self) -> Option<String> {
        let mut line = String::new();
        read_line(&mut self.input, &mut line)
    }

    fn key(&mut self) -> Option<String> {
        if self.input.buffer().contains(&b'\n') {
            return self.line();
        }
        let Some(raw) = RawMode::enter() else {
            return self.line();
        };
        let mut line = String::new();
        let pressed = loop {
            match crossterm::event::read() {
                Ok(Event::Key(key)) => match press(&mut line, key) {
                    Press::More => {}
                    done => break done,
                },
                Ok(_) => {}
                Err(_) => break Press::Cancelled,
            }
        };
        drop(raw);
        (pressed == Press::Done).then_some(line)
    }
}

/// What a key does to a line typed in the raw mode.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    /// The line goes on.
    More,
    /// Enter: the line is complete.
    Done,
    /// Esc or Ctrl+C: the input ends.
    Cancelled,
}

/// One key of a line typed in the raw mode (see [`Terminal`]). A key that was
/// released, and one with Alt or Ctrl other than Ctrl+C, changes nothing.
fn press(line: &mut String, key: KeyEvent) -> Press {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return Press::More;
    }
    match key.code {
        KeyCode::Enter => Press::Done,
        KeyCode::Backspace | KeyCode::Delete => {
            line.pop();
            Press::More
        }
        KeyCode::Esc => Press::Cancelled,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Press::Cancelled,
        KeyCode::Char(character)
            if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
        {
            line.push(character);
            Press::More
        }
        _ => Press::More,
    }
}

/// The raw mode of the terminal, left again when this is dropped.
struct RawMode;

impl RawMode {
    /// Enters the raw mode; `None` where the terminal has none.
    fn enter() -> Option<Self> {
        crossterm::terminal::enable_raw_mode().ok().map(|()| Self)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// The next line of `input`; `None` at the end of the input or when it cannot
/// be read.
fn read_line(input: &mut dyn BufRead, line: &mut String) -> Option<String> {
    match input.read_line(line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(std::mem::take(line)),
    }
}

/// The injected input and output of the prompts.
pub(super) struct Console<'a> {
    input: &'a mut dyn Input,
    out: &'a mut dyn Write,
}

impl<'a> Console<'a> {
    /// A console that reads `input` and writes `out`.
    pub(super) fn new(input: &'a mut dyn Input, out: &'a mut dyn Write) -> Self {
        Self { input, out }
    }

    /// A line of the screen. One that cannot be written is not an error.
    pub(super) fn say(&mut self, line: &str) {
        let _ = writeln!(self.out, "{line}");
    }

    /// Shows `prompt` and reads a line; `None` at the end of the input.
    fn ask(&mut self, prompt: &str) -> Option<String> {
        self.show(prompt);
        self.input.line()
    }

    /// Shows `prompt` and reads a line that is a key (criterion 2.8):
    /// nothing of the answer is ever shown.
    fn ask_hidden(&mut self, prompt: &str) -> Option<String> {
        self.show(prompt);
        let line = self.input.key();
        // The answer brought no line break of its own, because nothing
        // echoed it.
        self.say("");
        line
    }

    /// The next answer where a number chooses; the end of the input counts as
    /// quitting.
    fn answer(&mut self, prompt: &str) -> Answer {
        self.ask(prompt).map_or(Answer::Quit, |line| parse(&line))
    }

    fn show(&mut self, prompt: &str) {
        let _ = write!(self.out, "{prompt} ");
        let _ = self.out.flush();
    }
}

/// Where the session goes next.
enum Go {
    /// Show this screen; the current one is kept to come back to.
    To(Screen),
    /// Show the current screen again.
    Stay,
    /// Go to the screen before.
    Back,
    /// Leave with this exit code.
    Exit(u8),
}

/// The screens, those of the menu (design.md §9).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Settings,
    Agents,
    Review,
    Removal,
    Progress,
}

/// What the user typed where a number chooses.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// Zero-based positions in the numbered list.
    Numbers(Vec<usize>),
    /// Nothing typed: go on.
    Enter,
    /// `b`: go to the screen before.
    Back,
    /// `q`: quit.
    Quit,
    /// Anything else.
    Bad,
}

/// What the user typed on the review screen.
#[derive(Debug, PartialEq, Eq)]
enum ReviewAnswer {
    Yes,
    Quit,
    Back,
    /// The zero-based position of the change whose difference was asked for.
    Diff(usize),
    Bad,
}

/// Reads one line and understands the common answers: numbers, apart or
/// with commas, name the numbered lines from 1.
fn parse(line: &str) -> Answer {
    match line.trim().to_lowercase().as_str() {
        "" => Answer::Enter,
        "q" | "quit" => Answer::Quit,
        "b" | "back" => Answer::Back,
        other => {
            let numbers: Option<Vec<usize>> = other
                .split([' ', ','])
                .filter(|word| !word.is_empty())
                .map(|word| word.parse::<usize>().ok().and_then(|n| n.checked_sub(1)))
                .collect();
            numbers.map_or(Answer::Bad, |mut numbers| {
                numbers.dedup();
                Answer::Numbers(numbers)
            })
        }
    }
}

/// Reads the answer of the review screen: `y` makes the changes, `n` and `q`
/// are a cancel, `b` goes back and `d <n>` asks for a difference.
fn parse_review(line: &str) -> ReviewAnswer {
    let lower = line.trim().to_lowercase();
    match lower.as_str() {
        "y" | "yes" => ReviewAnswer::Yes,
        "n" | "no" | "q" | "quit" => ReviewAnswer::Quit,
        "b" | "back" => ReviewAnswer::Back,
        other => other
            .strip_prefix('d')
            .and_then(|rest| rest.trim().parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .map_or(ReviewAnswer::Bad, ReviewAnswer::Diff),
    }
}

/// The numbered prompts for the dependencies of a run (criterion 5.6): the
/// flow is loaded, which writes nothing; the newest release is looked up away
/// from the thread that reads the console; then the session runs on the
/// terminal of this process. Gives the exit code (criterion 5.9).
pub(super) fn start(deps: super::Deps) -> u8 {
    let mut flow = Flow::load(deps);
    flow.set_newest(newest_within(flow.release_source(), NEWEST_WAIT));
    in_terminal(&mut flow)
}

/// The numbered prompts on the standard input and output of this process, for
/// a flow that is loaded: says first that the terminal cannot show the menu.
/// The full-screen menu comes here when it cannot start (task 7.3).
pub(super) fn in_terminal(flow: &mut Flow) -> u8 {
    let mut input = Terminal::new();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut console = Console::new(&mut input, &mut out);
    console.say(text::DUMB_TERMINAL);
    run(flow, &mut console)
}

/// The newest stable release, or [`Newest::Unknown`] when it cannot be looked
/// up (offline, rate limit, a platform without releases).
pub(super) fn newest_release(source: &ReleaseSource) -> Newest {
    Target::current()
        .ok()
        .and_then(|target| latest_release(source, target).ok())
        .map_or(Newest::Unknown, |latest| Newest::Known(latest.tag))
}

/// The answer of [`newest_release`] when it comes within `wait`, else
/// [`Newest::Unknown`]: the lookup runs on a thread of its own, so it never
/// holds the thread that reads the console.
pub(super) fn newest_within(source: ReleaseSource, wait: Duration) -> Newest {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(newest_release(&source));
    });
    receive.recv_timeout(wait).unwrap_or(Newest::Unknown)
}

/// Runs the numbered screens over `flow` and gives the exit code (criterion
/// 5.9); a cancel prints [`text::NOTHING_CHANGED`] alone (criterion 5.5).
pub(super) fn run(flow: &mut Flow, console: &mut Console) -> u8 {
    let code = session(flow, console);
    if code == EXIT_CANCELLED {
        console.say(text::NOTHING_CHANGED);
    }
    code
}

fn session(flow: &mut Flow, c: &mut Console) -> u8 {
    let (mut screen, mut back) = (Screen::Home, Vec::new());
    loop {
        let go = match screen {
            Screen::Home => home(flow, c),
            Screen::Settings => settings(flow, c),
            Screen::Agents => agents(flow, c),
            Screen::Review => review(flow, c),
            Screen::Removal => removal(flow, c),
            Screen::Progress => progress(flow, c),
        };
        match go {
            Go::To(next) => {
                back.push(screen);
                screen = next;
            }
            Go::Stay => {}
            Go::Back => match back.pop() {
                Some(previous) => screen = previous,
                None => return EXIT_CANCELLED,
            },
            Go::Exit(code) => return code,
        }
    }
}

/// The home screen: the state, the actions that apply, numbered from 1.
fn home(flow: &mut Flow, c: &mut Console) -> Go {
    let view = flow.home();
    c.say("");
    print_state(c, &view);
    c.say("");
    for (at, action) in view.actions.iter().enumerate() {
        c.say(&text::numbered(at + 1, &action.label()));
    }
    c.say(text::HELP_HOME);
    loop {
        let chosen = match c.answer(text::ANSWER_PROMPT) {
            Answer::Quit => return Go::Exit(EXIT_CANCELLED),
            Answer::Numbers(numbers) if numbers.len() == 1 => view.actions.get(numbers[0]),
            _ => None,
        };
        match chosen {
            Some(action) => {
                // The action is not copied: it is taken by reference, so that
                // one may carry a value.
                if let Some(line) = announcement(action) {
                    c.say(&line);
                }
                return after_begin(flow, action);
            }
            None => c.say(text::BAD_CHOICE),
        }
    }
}

/// The state of the home screen: the title, the versions, the two rows, one
/// line per agent and the notes.
fn print_state(c: &mut Console, view: &HomeView) {
    c.say(&view.title);
    c.say(&view.installed);
    c.say(&view.newest);
    c.say(&view.ragflow);
    c.say(&view.model);
    for row in &view.rows {
        c.say(&agent_row(row));
    }
    for note in &view.notes {
        c.say("");
        c.say(note);
    }
}

/// One line of an agent: its state, or its last check once there is one,
/// which says both (`OK (...)`, `failed (...)`, `set up, <step> (...)`). An
/// agent that was not found is listed with its reason.
fn agent_row(row: &AgentRow) -> String {
    if let Some(reason) = row.reason() {
        let state = format!("{} ({reason})", text::STATE_NOT_FOUND);
        return text::home_row(row.agent.label(), &state);
    }
    let shown = if row.last_check == text::CHECK_NEVER {
        row.state_text()
    } else {
        row.last_check.clone()
    };
    text::home_row(row.agent.label(), &shown)
}

/// What is said before an action of the home screen begins: one arm for every
/// action. The actions there are begin at once and say nothing; an action
/// that takes time, a download, is announced here first.
fn announcement(action: &HomeAction) -> Option<String> {
    match action {
        HomeAction::Install => None,
        HomeAction::Change => None,
        HomeAction::Check => None,
        HomeAction::Remove => None,
        HomeAction::Update(tag) => Some(text_update::downloading(tag.as_str())),
    }
}

/// Where an action of the home screen goes: one arm for every answer of
/// [`Flow::begin`]. What [`Flow::progress`] holds is shown on the progress
/// screen, as for any action.
fn after_begin(flow: &mut Flow, action: &HomeAction) -> Go {
    match flow.begin(action) {
        Next::Settings => Go::To(Screen::Settings),
        Next::Agents => Go::To(Screen::Agents),
        Next::Review => Go::To(Screen::Review),
        Next::Removal => Go::To(Screen::Removal),
        Next::Progress => Go::To(Screen::Progress),
    }
}

/// The settings screen, printed again after every answer, so that a question
/// that appears (the API base, the key of the model), a refusal and the
/// result of the test of the model are seen.
fn settings(flow: &mut Flow, c: &mut Console) -> Go {
    loop {
        let view = flow.settings();
        c.say("");
        c.say(text::TITLE_SETTINGS);
        c.say(text::KEEP_CURRENT);
        c.say(text::REMOVE_ANSWER);
        for line in view.model_test.iter().chain(view.problem.iter()) {
            c.say(line);
        }
        for (at, question) in view.questions.iter().enumerate() {
            c.say(&text::numbered(at + 1, question.prompt));
            c.say(&format!("{INDENT}{}", under(flow, question)));
        }
        c.say(text::HELP_SETTINGS);
        match c.answer(text::ANSWER_PROMPT) {
            Answer::Quit => return Go::Exit(EXIT_CANCELLED),
            Answer::Back => return Go::Back,
            Answer::Enter => {
                // The test of the model blocks for up to 30 seconds: its
                // sentence comes first, and its result follows (criterion
                // 2.7). The flow runs no second test when it is left.
                if view.test_pending {
                    c.say(text::MODEL_TESTING);
                    flow.test_model();
                    if let Some(line) = flow.settings().model_test {
                        c.say(&line);
                    }
                }
                return leave_settings(flow);
            }
            Answer::Numbers(numbers) if numbers.len() == 1 && numbers[0] < view.questions.len() => {
                let question = view.questions[numbers[0]].clone();
                if !ask_question(flow, c, numbers[0] + 1, &question) {
                    return Go::Exit(EXIT_CANCELLED);
                }
            }
            _ => c.say(text::BAD_CHOICE),
        }
    }
}

/// What a question shows under its number: the answer typed for it, when
/// that may be shown again, else what is set now. A key, and the client id of
/// Cloudflare Access, are never shown (criteria 2.8 and 10.2): the line only
/// says that the answer was taken.
fn under(flow: &Flow, question: &Question) -> String {
    let typed = || {
        flow.answers
            .get(&question.field)
            .map(String::as_str)
            .filter(|answer| !answer.is_empty())
    };
    if question.hidden || question.field == Field::CfClientId {
        return typed().map_or_else(
            || question.current.clone(),
            |_| text::ANSWER_HIDDEN.to_owned(),
        );
    }
    typed().map_or_else(|| question.current.clone(), text::answer_given)
}

/// Leaves the settings screen; a refusal brings the screen again, which says
/// why.
fn leave_settings(flow: &mut Flow) -> Go {
    match flow.leave_settings() {
        Next::Settings => Go::Stay,
        Next::Agents => Go::To(Screen::Agents),
        Next::Review => Go::To(Screen::Review),
        // The settings never lead to the removal.
        Next::Removal => Go::To(Screen::Home),
        Next::Progress => Go::To(Screen::Progress),
    }
}

/// The screen of the removal (task 8.2): what it takes out and the question
/// about the settings file (criterion 8.6). `y` deletes the settings file too,
/// `n` and Enter keep it, and the review follows; `b` goes back, `q` and the
/// end of the input leave, with nothing changed (criterion 8.8).
fn removal(flow: &mut Flow, c: &mut Console) -> Go {
    let view = flow.removal();
    c.say("");
    for line in &view.intro {
        c.say(line);
    }
    if let Some(agent) = &view.in_use_by {
        c.say(&text_remove::kept_in_use(agent));
    }
    loop {
        if let Some(question) = view.question {
            c.say(question);
            c.say(if view.delete_settings {
                text_remove::DELETE_SETTINGS
            } else {
                text_remove::KEEP_SETTINGS
            });
            c.say(text_remove::HELP);
        }
        let Some(line) = c.ask(text::ANSWER_PROMPT) else {
            return Go::Exit(EXIT_CANCELLED);
        };
        match line.trim().to_lowercase().as_str() {
            "y" | "yes" if view.question.is_some() => {
                flow.answer_removal(true);
                return leave_removal(flow);
            }
            "n" | "no" if view.question.is_some() => {
                flow.answer_removal(false);
                return leave_removal(flow);
            }
            "" => return leave_removal(flow),
            "b" | "back" => return Go::Back,
            "q" | "quit" => return Go::Exit(EXIT_CANCELLED),
            _ => c.say(text::BAD_CHOICE),
        }
    }
}

fn leave_removal(flow: &mut Flow) -> Go {
    match flow.leave_removal() {
        Next::Review => Go::To(Screen::Review),
        _ => Go::Back,
    }
}

/// Asks the question that is numbered `number` on the screen and hands the
/// answer to the flow, which keeps it or refuses it (the next screen says
/// why). A key is read without being shown, and nothing of any answer is
/// printed. `false` at the end of the input.
fn ask_question(flow: &mut Flow, c: &mut Console, number: usize, question: &Question) -> bool {
    c.say(&text::numbered(number, question.prompt));
    let answer = if question.hidden {
        c.ask_hidden(text::ANSWER_PROMPT)
    } else {
        c.ask(text::ANSWER_PROMPT)
    };
    let Some(answer) = answer else {
        return false;
    };
    let _ = flow.answer_settings(question.field, &answer);
    true
}

/// The lines of the agents screen: what can be switched is numbered from 1;
/// an agent that was not found is shown without a number. The second list
/// holds the choices the numbers name.
fn agent_lines(choices: &[Choice]) -> (Vec<String>, Vec<&Choice>) {
    let mut lines = Vec::new();
    let mut numbered = Vec::new();
    for choice in choices {
        match choice {
            Choice::Agent {
                label,
                available: false,
                ..
            } => lines.push(format!("{INDENT}{label}")),
            Choice::Agent { label, checked, .. } => {
                numbered.push(choice);
                lines.push(text::numbered(numbered.len(), &ticked(label, *checked)));
            }
            Choice::Profile { label, chosen, .. } => {
                numbered.push(choice);
                lines.push(text::numbered(numbered.len(), &ticked(label, *chosen)));
            }
        }
    }
    (lines, numbered)
}

/// A line of a checkbox with its mark: `[x]` when chosen, `[ ]` when not.
fn ticked(label: &str, chosen: bool) -> String {
    let mark = if chosen { text::TICKED } else { text::UNTICKED };
    format!("{mark} {label}")
}

/// The agents screen. What space in the menu toggles, a number toggles here.
fn agents(flow: &mut Flow, c: &mut Console) -> Go {
    loop {
        let choices = flow.agent_choices();
        let (lines, numbered) = agent_lines(&choices);
        c.say("");
        c.say(text::TITLE_AGENTS);
        lines.iter().for_each(|line| c.say(line));
        c.say(text::HELP_AGENTS);
        match c.answer(text::ANSWER_PROMPT) {
            Answer::Quit => return Go::Exit(EXIT_CANCELLED),
            Answer::Back => return Go::Back,
            Answer::Enter if flow.has_selection() => {
                return match flow.leave_agents() {
                    Next::Review => Go::To(Screen::Review),
                    _ => Go::Stay,
                };
            }
            Answer::Enter => c.say(text::NOTHING_SELECTED),
            Answer::Numbers(numbers) if numbers.iter().all(|at| *at < numbered.len()) => {
                numbers
                    .iter()
                    .for_each(|at| flow.toggle_choice(numbered[*at]));
            }
            _ => c.say(text::BAD_CHOICE),
        }
    }
}

/// The review screen: the intro, every change by file (numbered across the
/// files from 1 when `numbers` is set), the agents that will be skipped and
/// the notes.
pub(super) fn print_review(c: &mut Console, view: &ReviewView, numbers: bool) {
    c.say(text::TITLE_REVIEW);
    view.intro.iter().for_each(|line| c.say(line));
    let mut number = 0;
    for group in &view.groups {
        c.say(&group.file);
        for item in &group.items {
            number += 1;
            let line = format!("{} {}", item.mark, item.summary);
            if numbers {
                c.say(&text::numbered(number, &line));
            } else {
                c.say(&line);
            }
        }
    }
    if !view.problems.is_empty() {
        c.say(text::REVIEW_PROBLEMS);
        view.problems.iter().for_each(|line| c.say(line));
    }
    view.notes.iter().for_each(|line| c.say(line));
}

/// The difference of the change at `at`, the zero-based position among the
/// numbered changes. The flow answers for the settings file that its contents
/// are hidden (criterion 5.4): a key is never shown.
fn show_diff(flow: &Flow, c: &mut Console, view: &ReviewView, at: usize) {
    let Some(index) = view.items().get(at).map(|item| item.index) else {
        c.say(text::BAD_CHOICE);
        return;
    };
    c.say("");
    c.say(&flow.diff_file(index));
    c.say(&flow.diff(index));
}

/// The review screen. Nothing is written before `y`.
fn review(flow: &mut Flow, c: &mut Console) -> Go {
    let view = flow.review();
    c.say("");
    print_review(c, &view, true);
    c.say(text::HELP_REVIEW);
    loop {
        let answer = c
            .ask(text::CONFIRM)
            .map_or(ReviewAnswer::Quit, |line| parse_review(&line));
        match answer {
            ReviewAnswer::Quit => return Go::Exit(EXIT_CANCELLED),
            ReviewAnswer::Back => return Go::Back,
            ReviewAnswer::Diff(at) => show_diff(flow, c, &view, at),
            ReviewAnswer::Bad => c.say(text::BAD_CHOICE),
            ReviewAnswer::Yes => {
                // The apply and the check take a moment: the title of the
                // progress screen says that the run goes on.
                c.say("");
                c.say(text::TITLE_PROGRESS);
                flow.confirm();
                return Go::To(Screen::Progress);
            }
        }
    }
}

/// The progress screen: every line of the results, then the exit code.
fn progress(flow: &mut Flow, c: &mut Console) -> Go {
    if let Some(progress) = flow.progress() {
        progress.all_lines().iter().for_each(|line| c.say(line));
    }
    Go::Exit(flow.exit_code())
}
