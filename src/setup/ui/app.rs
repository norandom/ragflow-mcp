//! The full-screen menu of `setup` (task 7.3 of the spec `.kiro/specs/agent-setup`;
//! design.md §9 "The menu"; criteria 5.1, 5.5, 5.9 and 5.10): the state that the keys
//! drive, over [`Flow`]. Ported after mmhmem, `src/setup/ui/app.rs` of that project
//! (Apache-2.0), with the settings screen of this crate in place of its screen of
//! features, and without its update and its removal.
//!
//! Nothing here knows a terminal. [`Input`] is what one key means to the menu,
//! [`App::key`] is the state machine, [`super::app_draw`] draws an [`App`] on any ratatui
//! backend (a `TestBackend` in the tests) and [`super::app_term`] has the real terminal.
//!
//! The screens are those of design.md §9. Home shows the state and the actions that
//! apply; Settings asks the questions of criterion 2.6 one after the other, and Esc goes
//! back one question; Agents ticks the agents; Review lists the changes and shows the
//! difference of one on `d`; Progress shows the results. The arrows move, space ticks,
//! Enter goes on, Esc goes back and `q` quits (criterion 5.1). Before a confirm every way
//! out is a cancel that changes nothing ([`super::EXIT_CANCELLED`], criterion 5.5); the
//! progress screen ends with the code of the results (criterion 5.9).
//!
//! Three steps of the flow can take long, and none runs on the thread of the screen: a
//! home action ("Check again" checks every agent in it), leaving the settings (the model
//! is tested there, criterion 2.7) and the confirm (apply and check). Each is a [`Job`]:
//! the front end takes it with the flow ([`App::take_job`]), runs it elsewhere
//! ([`Job::run`]) and hands the flow back ([`App::settled`]). Until then the flow is away:
//! [`App::is_working`] holds, the screen says that setup is working, and no key is taken.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Write;

use super::EXIT_CANCELLED;
use super::flow::{Flow, HomeAction, Newest, Next};
use super::flow_settings::{Field, ModelKind, Question};
use super::text;

/// A screen of the menu (design.md §9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    /// The state of the install and the actions that apply.
    Home,
    /// The questions of the settings, one after the other.
    Settings,
    /// One checkbox per agent.
    Agents,
    /// Every change, before the confirm.
    Review,
    /// The question about the settings file of a removal (task 8.2).
    Removal,
    /// The results.
    Progress,
}

/// What one key means to the menu ([`super::app_term`] maps the keys of the terminal to
/// it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// The left arrow: the pen moves left in an answer.
    Left,
    /// The right arrow: the pen moves right in an answer.
    Right,
    /// The space bar: it ticks on the agents screen and is a space in an answer.
    Space,
    /// Enter.
    Enter,
    /// Esc.
    Esc,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// A typed character.
    Char(char),
    /// Ctrl+C, on every screen.
    Quit,
    /// Any other key or event.
    Other,
}

/// What the front end does after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    /// Draw again and wait for the next key.
    Continue,
    /// Leave the menu with this exit code.
    Exit(u8),
}

/// A step of the flow that can take long, to run away from the thread of the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Job {
    /// Enter on an action of the home screen: [`Flow::begin`]. "Check again" checks every
    /// agent in it, and an install that goes straight to the review tests the model.
    Begin(HomeAction),
    /// Enter on the last question of the settings: [`Flow::leave_settings`], which tests
    /// the model when no outcome of a test is at hand (criterion 2.7).
    LeaveSettings,
    /// Enter on the review: [`Flow::confirm`], the only call that writes.
    Confirm,
}

/// What a thread gives back with the flow it took.
pub(super) struct Done {
    /// The flow after its step ran.
    pub(super) flow: Flow,
    /// The screen the step leads to; `None` when the menu stays where it is, because the
    /// flow was only loaded.
    pub(super) next: Option<Next>,
}

impl Done {
    /// The flow as it was loaded, for the home screen.
    pub(super) fn loaded(flow: Flow) -> Self {
        Self { flow, next: None }
    }
}

impl Job {
    /// The sentence the screen shows while the step runs.
    pub(super) fn line(&self) -> &'static str {
        match self {
            Self::Begin(action) => begin_line(action),
            Self::LeaveSettings => text::WORKING,
            Self::Confirm => text::CHECKING,
        }
    }

    /// Runs the step with `flow`. It can take a long time: call it on a thread of its
    /// own, never on the thread of the screen.
    pub(super) fn run(self, mut flow: Flow) -> Done {
        let next = match self {
            Self::Begin(action) => flow.begin(&action),
            Self::LeaveSettings => flow.leave_settings(),
            Self::Confirm => {
                flow.confirm();
                Next::Progress
            }
        };
        Done {
            flow,
            next: Some(next),
        }
    }
}

/// What the screen says while the home action `action` runs.
fn begin_line(action: &HomeAction) -> &'static str {
    match action {
        HomeAction::Install => text::WORKING,
        HomeAction::Change => text::WORKING,
        HomeAction::Check => text::CHECKING,
        HomeAction::Update(_) => text::WORKING,
        HomeAction::Remove => text::WORKING,
    }
}

/// What the menu leaves behind: the exit code and the lines to say on the normal screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Finished {
    /// The exit code (criterion 5.9).
    pub(super) code: u8,
    /// The lines of the results, or the one line of a cancel.
    pub(super) lines: Vec<String>,
}

impl Finished {
    /// Says the lines on the normal screen, so that the results stay to be read, and
    /// gives the code.
    pub(super) fn said(&self) -> u8 {
        let mut out = std::io::stdout().lock();
        for line in &self.lines {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
        self.code
    }
}

/// The menu: the flow, the screen, the cursor and what is typed.
pub(super) struct App {
    /// The flow. `None` from the start until it is loaded, and while a job runs elsewhere
    /// with it.
    pub(super) flow: Option<Flow>,
    /// The screen shown.
    pub(super) screen: Screen,
    /// The row under the cursor: an action, a question, an agent or a change.
    pub(super) cursor: usize,
    /// How far a difference or the results are scrolled down.
    pub(super) scroll: usize,
    /// How far the screen drawn last could scroll.
    pub(super) max_scroll: Cell<usize>,
    /// The change whose difference is shown, by its index in the plan.
    pub(super) diff: Option<usize>,
    /// The sentence under the rows after a key that could not do what it usually does.
    pub(super) note: Option<&'static str>,
    /// The answer typed for the question under the cursor.
    pub(super) typing: String,
    /// Where in `typing` the next character goes: a number of characters.
    pub(super) pen: usize,
    /// The first character of `typing` that fits on the screen; the answer scrolls when
    /// the pen leaves it.
    pub(super) shown_from: Cell<usize>,
    /// The answers of this pass through the settings as they were taken, to show them
    /// under their questions and to give them back when the user returns. The menu's own
    /// copy: a key is never drawn from it, only a star per character (criterion 2.8).
    pub(super) typed: BTreeMap<Field, String>,
    /// The job a key asked for; the front end takes it with the flow.
    pending: Option<Job>,
    /// The sentence the screen shows while the flow is away.
    pub(super) working: &'static str,
    /// The answer of the release lookup that came while the flow was away.
    newest: Option<Newest>,
}

impl App {
    /// The menu before the flow is loaded: the screen says that setup is looking at this
    /// computer, and no key is taken until [`App::settled`] brings the flow.
    pub(super) fn opening() -> Self {
        Self {
            flow: None,
            screen: Screen::Home,
            cursor: 0,
            scroll: 0,
            max_scroll: Cell::new(0),
            diff: None,
            note: None,
            typing: String::new(),
            pen: 0,
            shown_from: Cell::new(0),
            typed: BTreeMap::new(),
            pending: None,
            working: text::STARTING,
            newest: None,
        }
    }

    /// The menu on its home screen (where the tests start; the terminal starts with
    /// [`App::opening`]).
    #[cfg(test)]
    pub(super) fn new(flow: Flow) -> Self {
        Self {
            flow: Some(flow),
            working: text::WORKING,
            ..Self::opening()
        }
    }

    /// The screen shown.
    pub(super) fn screen(&self) -> Screen {
        self.screen
    }

    /// The row under the cursor.
    #[cfg(test)]
    pub(super) fn cursor(&self) -> usize {
        self.cursor
    }

    /// The flow; `None` while it is away (see [`App::is_working`]).
    #[cfg(test)]
    pub(super) fn flow(&self) -> Option<&Flow> {
        self.flow.as_ref()
    }

    /// Whether the flow is away: it is still being loaded, or a job waits for the front
    /// end or runs elsewhere. The screen then says that setup is working, and no key is
    /// taken.
    pub(super) fn is_working(&self) -> bool {
        self.pending.is_some() || self.flow.is_none()
    }

    /// Hands over the answer of the release lookup. While the flow is away it is kept and
    /// given with the flow.
    pub(super) fn set_newest(&mut self, newest: Newest) {
        match self.flow.as_mut() {
            Some(flow) => flow.set_newest(newest),
            None => self.newest = Some(newest),
        }
    }

    /// Takes the job a key asked for, with the flow, to run it on a thread of its own.
    /// `None` when no job waits.
    pub(super) fn take_job(&mut self) -> Option<(Job, Flow)> {
        let job = self.pending.take()?;
        let flow = self.flow.take()?;
        Some((job, flow))
    }

    /// Gives the flow back after its job ran, or once it is loaded: the screen goes where
    /// the step leads.
    pub(super) fn settled(&mut self, done: Done) {
        self.flow = Some(done.flow);
        self.pending = None;
        if let Some(newest) = self.newest.take()
            && let Some(flow) = self.flow.as_mut()
        {
            flow.set_newest(newest);
        }
        if let Some(next) = done.next {
            self.landed(next);
        }
    }

    /// What the menu leaves when it is left with `code`: the lines of the results, or the
    /// one line of a cancel.
    pub(super) fn finished(&self, code: u8) -> Finished {
        let lines = self
            .flow
            .as_ref()
            .and_then(Flow::progress)
            .map(|progress| progress.all_lines())
            .unwrap_or_else(|| {
                if code == EXIT_CANCELLED {
                    vec![text::NOTHING_CHANGED.to_owned()]
                } else {
                    Vec::new()
                }
            });
        Finished { code, lines }
    }

    /// Handles one key.
    pub(super) fn key(&mut self, input: Input) -> Control {
        if self.is_working() {
            return Control::Continue;
        }
        if input != Input::Other {
            self.note = None;
        }
        match self.screen {
            Screen::Home => self.home_key(input),
            Screen::Settings => self.settings_key(input),
            Screen::Agents => self.agents_key(input),
            Screen::Review => self.review_key(input),
            Screen::Removal => self.removal_key(input),
            Screen::Progress => self.progress_key(input),
        }
    }

    /// The question about the settings file of a removal (task 8.2; criterion 8.6): `y`
    /// deletes the file too, `n` keeps it, Enter goes on to the review, Esc goes back to
    /// the home screen and `q` leaves. Nothing changes before the confirm (criterion 8.8).
    fn removal_key(&mut self, input: Input) -> Control {
        if matches!(input, Input::Char('q') | Input::Char('Q') | Input::Quit) {
            return self.leave();
        }
        if let Some(flow) = self.flow.as_mut() {
            match input {
                Input::Char('y') if flow.removal().question.is_some() => {
                    flow.answer_removal(true);
                }
                Input::Char('n') if flow.removal().question.is_some() => {
                    flow.answer_removal(false);
                }
                Input::Enter => {
                    let next = flow.leave_removal();
                    self.landed(next);
                }
                Input::Esc => self.screen = Screen::Home,
                _ => {}
            }
        }
        Control::Continue
    }

    /// Notes that `job` must run elsewhere; from now on the screen says its sentence.
    fn ask(&mut self, job: Job) {
        // Leaving the settings tests the model first when no outcome of a test is at
        // hand: the screen says so, because that is the step that can take long.
        let testing = matches!(job, Job::LeaveSettings)
            && self
                .flow
                .as_ref()
                .is_some_and(|flow| flow.settings().test_pending);
        self.working = match job {
            Job::LeaveSettings if testing => text::MODEL_TESTING,
            _ => job.line(),
        };
        self.pending = Some(job);
    }

    /// Leaves the menu: with the code of the results when there are any, else with that
    /// of a cancel.
    fn leave(&self) -> Control {
        Control::Exit(self.flow.as_ref().map_or(EXIT_CANCELLED, Flow::exit_code))
    }

    /// Goes where the flow leads after a step.
    fn landed(&mut self, next: Next) {
        // A refusal to leave the settings keeps the cursor where it is, so that the
        // reason stays in view.
        let refused = self.screen == Screen::Settings && next == Next::Settings;
        self.screen = match next {
            Next::Settings => Screen::Settings,
            Next::Agents => Screen::Agents,
            Next::Review => Screen::Review,
            Next::Removal => Screen::Removal,
            Next::Progress => Screen::Progress,
        };
        if !refused {
            self.cursor = 0;
        }
        self.scroll = 0;
        self.diff = None;
        self.load_typing();
    }

    /// Moves the cursor among `rows` rows, stopping at both ends.
    fn step(&mut self, input: Input, rows: usize) {
        match input {
            Input::Up => self.cursor = self.cursor.saturating_sub(1),
            Input::Down => self.cursor = (self.cursor + 1).min(rows.saturating_sub(1)),
            _ => {}
        }
    }

    fn home_key(&mut self, input: Input) -> Control {
        match input {
            Input::Enter => {
                // The action under the cursor, as the flow lists the actions that apply.
                let action = self
                    .flow
                    .as_ref()
                    .and_then(|flow| flow.home().actions.into_iter().nth(self.cursor));
                if let Some(action) = action {
                    self.ask(Job::Begin(action));
                }
                Control::Continue
            }
            Input::Up | Input::Down => {
                let actions = self
                    .flow
                    .as_ref()
                    .map_or(0, |flow| flow.home().actions.len());
                self.step(input, actions);
                Control::Continue
            }
            Input::Quit | Input::Esc | Input::Char('q' | 'Q') => self.leave(),
            _ => Control::Continue,
        }
    }

    fn settings_key(&mut self, input: Input) -> Control {
        match input {
            // A `q` is a letter of an answer here: only Ctrl+C quits.
            Input::Quit => return self.leave(),
            Input::Esc => self.back(),
            Input::Enter => self.answer(),
            Input::Char(character) => self.insert(character),
            Input::Space => self.insert(' '),
            Input::Backspace => self.delete_before_pen(),
            Input::Delete => self.delete_at_pen(),
            Input::Left => self.pen = self.pen.saturating_sub(1),
            Input::Right => self.pen = (self.pen + 1).min(self.typing.chars().count()),
            Input::Up | Input::Down | Input::Other => {}
        }
        Control::Continue
    }

    /// The questions of the settings as the flow lists them now.
    fn questions(&self) -> Vec<Question> {
        self.flow
            .as_ref()
            .map_or_else(Vec::new, |flow| flow.settings().questions)
    }

    /// Esc on the settings: back to the question before, or to the home screen from the
    /// first one.
    fn back(&mut self) {
        if self.cursor == 0 {
            self.screen = Screen::Home;
            self.typed.clear();
        } else {
            self.cursor -= 1;
        }
        self.load_typing();
    }

    /// Enter on a question: the flow takes the answer or refuses it and says why; then
    /// the next question comes, or, after the last one, the model is tested and the
    /// agents come.
    fn answer(&mut self) {
        let Some(question) = self.questions().into_iter().nth(self.cursor) else {
            return;
        };
        let kind_before = kind_in_effect(&self.typed, &self.questions());
        let taken = self
            .flow
            .as_mut()
            .map(|flow| flow.answer_settings(question.field, &self.typing));
        match taken {
            // Refused and not kept: the question stays, and the screen says why.
            Some(Err(_)) => {}
            Some(Ok(())) => {
                let answer = self.typing.trim().to_owned();
                self.typed.insert(question.field, answer.clone());
                // As the flow drops the key and the API base typed for the kind of the
                // model before, the menu forgets them.
                if question.field == Field::ModelKind
                    && !answer.is_empty()
                    && ModelKind::parse(&answer) != kind_before
                {
                    self.typed.remove(&Field::ApiBase);
                    self.typed.remove(&Field::ModelKey);
                }
                let more = self.cursor + 1 < self.questions().len();
                if more {
                    self.cursor += 1;
                    self.load_typing();
                } else {
                    self.ask(Job::LeaveSettings);
                }
            }
            None => {}
        }
    }

    /// Shows under the question under the cursor the answer that was taken for it, or an
    /// empty one.
    fn load_typing(&mut self) {
        let field = self
            .questions()
            .get(self.cursor)
            .map(|question| question.field);
        self.typing = field
            .and_then(|field| self.typed.get(&field))
            .cloned()
            .unwrap_or_default();
        self.pen = self.typing.chars().count();
        self.shown_from.set(0);
        self.note = None;
    }

    /// Types `character` at the pen.
    fn insert(&mut self, character: char) {
        if character.is_control() {
            return;
        }
        let at = self.pen_at();
        self.typing.insert(at, character);
        self.pen += 1;
    }

    /// Takes out the character before the pen.
    fn delete_before_pen(&mut self) {
        let Some(before) = self.character_before_pen() else {
            return;
        };
        let at = self.pen_at();
        self.typing.replace_range(at - before.len_utf8()..at, "");
        self.pen -= 1;
    }

    /// Takes out the character at the pen.
    fn delete_at_pen(&mut self) {
        let Some((at, character)) = self.typing.char_indices().nth(self.pen) else {
            return;
        };
        self.typing.replace_range(at..at + character.len_utf8(), "");
    }

    /// Where in `typing` the pen is, in bytes.
    fn pen_at(&self) -> usize {
        self.typing
            .char_indices()
            .nth(self.pen)
            .map_or(self.typing.len(), |(at, _)| at)
    }

    fn character_before_pen(&self) -> Option<char> {
        self.typing[..self.pen_at()].chars().next_back()
    }

    fn agents_key(&mut self, input: Input) -> Control {
        match input {
            Input::Quit | Input::Char('q' | 'Q') => return self.leave(),
            Input::Esc => {
                self.screen = Screen::Settings;
                self.cursor = 0;
                self.load_typing();
            }
            Input::Space => {
                let choice = self
                    .flow
                    .as_ref()
                    .and_then(|flow| flow.agent_choices().into_iter().nth(self.cursor));
                if let Some(choice) = choice
                    && let Some(flow) = self.flow.as_mut()
                {
                    flow.toggle_choice(&choice);
                }
                // Lines may have gone with the tick (the profiles of Claude Desktop).
                self.cursor = self.cursor.min(self.agent_rows().saturating_sub(1));
            }
            Input::Enter => {
                let next = self
                    .flow
                    .as_mut()
                    .filter(|flow| flow.has_selection())
                    .map(Flow::leave_agents);
                if next.is_none() {
                    self.note = Some(text::NOTHING_SELECTED);
                }
                if let Some(next) = next {
                    self.landed(next);
                }
            }
            Input::Up | Input::Down => self.step(input, self.agent_rows()),
            _ => {}
        }
        Control::Continue
    }

    /// The lines of the agents screen.
    fn agent_rows(&self) -> usize {
        self.flow
            .as_ref()
            .map_or(0, |flow| flow.agent_choices().len())
    }

    /// The change under the cursor, by its index in the plan.
    fn change_under_cursor(&self) -> Option<usize> {
        self.flow.as_ref().and_then(|flow| {
            flow.review()
                .items()
                .into_iter()
                .nth(self.cursor)
                .map(|item| item.index)
        })
    }

    fn review_key(&mut self, input: Input) -> Control {
        if self.diff.is_some() {
            return self.diff_key(input);
        }
        match input {
            // `q` and Esc are a cancel: nothing was written (criterion 5.5).
            Input::Quit | Input::Esc | Input::Char('q' | 'Q') => self.leave(),
            Input::Char('d' | 'D') => {
                self.diff = self.change_under_cursor();
                self.scroll = 0;
                Control::Continue
            }
            Input::Enter => {
                self.ask(Job::Confirm);
                Control::Continue
            }
            Input::Up | Input::Down => {
                let rows = self
                    .flow
                    .as_ref()
                    .map_or(0, |flow| flow.review().items().len());
                self.step(input, rows);
                Control::Continue
            }
            _ => Control::Continue,
        }
    }

    fn diff_key(&mut self, input: Input) -> Control {
        match input {
            Input::Quit | Input::Char('q' | 'Q') => return self.leave(),
            Input::Esc | Input::Char('d' | 'D') => self.diff = None,
            Input::Up => self.scroll = self.scroll.saturating_sub(1),
            Input::Down => self.scroll = (self.scroll + 1).min(self.max_scroll.get()),
            _ => {}
        }
        Control::Continue
    }

    fn progress_key(&mut self, input: Input) -> Control {
        match input {
            // After a confirm nothing can be cancelled: every way out gives the code of
            // the results (criterion 5.9).
            Input::Enter | Input::Quit | Input::Esc | Input::Char('q' | 'Q') => {
                return self.leave();
            }
            Input::Up => self.scroll = self.scroll.saturating_sub(1),
            Input::Down => self.scroll = (self.scroll + 1).min(self.max_scroll.get()),
            _ => {}
        }
        Control::Continue
    }
}

/// The kind of the model before an answer is taken, as the flow sees it: the one that was
/// answered before, else the one of the settings file.
fn kind_in_effect(typed: &BTreeMap<Field, String>, questions: &[Question]) -> Option<ModelKind> {
    let answered = typed
        .get(&Field::ModelKind)
        .and_then(|answer| ModelKind::parse(answer));
    answered.or_else(|| {
        let prefix = text::CURRENT_VALUE
            .split("{value}")
            .next()
            .unwrap_or_default();
        questions
            .iter()
            .find(|question| question.field == Field::ModelKind)
            .and_then(|question| question.current.strip_prefix(prefix))
            .and_then(ModelKind::parse)
    })
}

/// The helpers of the tests of the menu, in this file and in `app_draw.rs`: keys pressed
/// in order, a step run in place as a front end without a screen does, and the screen as
/// rows of text.
#[cfg(test)]
pub(super) mod testing {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::{App, Control, Input, Screen};
    use crate::setup::ui::fixtures::{MODEL_KEY, MODEL_NAME, RAGFLOW_ADDRESS, RAGFLOW_KEY};

    /// The terminals the screens are drawn on: a small one and a large one.
    pub(super) const SIZES: [(u16, u16); 2] = [(80, 24), (120, 40)];

    /// The answers of a first install, question by question; an empty one keeps what is
    /// set.
    pub(super) const FIRST_INSTALL: [&str; 7] = [
        RAGFLOW_ADDRESS,
        RAGFLOW_KEY,
        "",
        "",
        "openai",
        MODEL_NAME,
        MODEL_KEY,
    ];

    /// Presses `keys` in order, running in place each step a key asks for (the terminal
    /// runs it on a thread of its own). The first exit wins.
    pub(super) fn press(app: &mut App, keys: &[Input]) -> Control {
        for key in keys {
            if let exit @ Control::Exit(_) = app.key(*key) {
                return exit;
            }
            settle(app);
        }
        Control::Continue
    }

    /// Types `text` character by character.
    pub(super) fn type_text(app: &mut App, text: &str) {
        for character in text.chars() {
            app.key(Input::Char(character));
        }
    }

    /// Runs the step a key asked for in place and hands the flow back.
    pub(super) fn settle(app: &mut App) {
        if let Some((job, flow)) = app.take_job() {
            app.settled(job.run(flow));
        }
    }

    /// Answers `questions` one after the other, each with Enter.
    pub(super) fn answer(app: &mut App, questions: &[&str]) {
        for answer in questions {
            type_text(app, answer);
            press(app, &[Input::Enter]);
        }
    }

    /// Goes from the home screen to the settings.
    pub(super) fn at_settings(app: &mut App) {
        press(app, &[Input::Enter]);
        assert_eq!(app.screen(), Screen::Settings);
    }

    /// Types the answers of a first install and lands on the agents screen.
    pub(super) fn at_agents(app: &mut App) {
        at_settings(app);
        answer(app, &FIRST_INSTALL);
        assert_eq!(app.screen(), Screen::Agents);
    }

    /// Goes on to the review.
    pub(super) fn at_review(app: &mut App) {
        at_agents(app);
        press(app, &[Input::Enter]);
        assert_eq!(app.screen(), Screen::Review);
    }

    /// The screen as rows of text on a terminal of `width` × `height`, each row without
    /// the spaces after its last character.
    pub(super) fn rows(app: &App, width: u16, height: u16) -> Vec<String> {
        drawn(app, width, height, None).0
    }

    /// The rows of the screen, and where the cursor of the terminal is when it is shown.
    /// `waited` is for how many seconds the step that runs has been running.
    pub(super) fn drawn(
        app: &App,
        width: u16,
        height: u16,
        waited: Option<u64>,
    ) -> (Vec<String>, Option<(u16, u16)>) {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("a terminal for the test");
        terminal
            .draw(|frame| app.draw(frame, waited))
            .expect("a frame");
        let backend = terminal.backend();
        let buffer = backend.buffer();
        let rows = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect();
        let cursor = backend.cursor_visible().then(|| {
            let position = backend.cursor_position();
            (position.x, position.y)
        });
        (rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};

    use super::super::{Deps, EXIT_OK};
    use super::testing::{
        FIRST_INSTALL, SIZES, answer, at_agents, at_review, at_settings, drawn, press, rows,
        settle, type_text,
    };
    use super::*;
    use crate::setup::agents::AgentId;
    use crate::setup::check::SessionReport;
    use crate::setup::check_agent::McpProbe;
    use crate::setup::check_session::ServerEntry;
    use crate::setup::model_check::{ModelInput, ModelOutcome};
    use crate::setup::ui::fixtures::{
        Fx, MODEL_KEY, MODEL_NAME, RAGFLOW_ADDRESS, RAGFLOW_KEY, install, with_clis,
    };
    use crate::setup::ui::flow_settings::ModelTester;
    use Input::{Backspace, Char, Delete, Down, Enter, Esc, Left, Quit, Right, Space, Up};

    /// A step of the test waits here until the test drops the sender.
    type Gate = Mutex<Receiver<()>>;

    fn gate() -> (mpsc::Sender<()>, Gate) {
        let (send, receive) = mpsc::channel();
        (send, Mutex::new(receive))
    }

    /// A check that waits until the test lets it go, then passes.
    struct SlowProbe {
        gate: Gate,
    }

    impl McpProbe for SlowProbe {
        fn probe(&self, _entry: &ServerEntry) -> SessionReport {
            let _ = self.gate.lock().expect("the gate").recv();
            SessionReport::passed_with(None)
        }
    }

    /// A test of the model that waits until the test lets it go, then answers.
    struct SlowModel {
        gate: Gate,
        asked: Mutex<Vec<ModelInput>>,
    }

    impl ModelTester for SlowModel {
        fn test(&self, input: &ModelInput) -> ModelOutcome {
            self.asked.lock().expect("asked").push(input.clone());
            let _ = self.gate.lock().expect("the gate").recv();
            ModelOutcome::Ok
        }
    }

    /// The dependencies of `fx` with a check that waits.
    fn with_slow_probe(fx: &Fx) -> (mpsc::Sender<()>, Deps) {
        let (release, gate) = gate();
        let mut deps = fx.deps.clone();
        deps.probe = Arc::new(SlowProbe { gate });
        (release, deps)
    }

    /// The dependencies of `fx` with a test of the model that waits.
    fn with_slow_model(fx: &Fx) -> (mpsc::Sender<()>, Arc<SlowModel>, Deps) {
        let (release, gate) = gate();
        let model = Arc::new(SlowModel {
            gate,
            asked: Mutex::new(Vec::new()),
        });
        let mut deps = fx.deps.clone();
        deps.model = model.clone();
        (release, model, deps)
    }

    /// `fx` with the entry of Codex changed outside the installer: the home screen
    /// offers Install, which goes straight to the review. The file of Claude Code hides
    /// its difference (design.md 7), so the file of Codex is the one edited.
    fn edited_outside(fx: &Fx) {
        install(fx);
        let file = fx.home.home().join(".codex").join("config.toml");
        let text = std::fs::read_to_string(&file).expect("the file of Codex");
        std::fs::write(&file, text.replace("ragflow-claude-mcp", "another-server"))
            .expect("the edit outside the installer");
    }

    fn assert_cancels(fx: &Fx, before: &str, reach: impl Fn(&mut App), tail: &[Input]) {
        let mut app = App::new(fx.flow(Newest::Unknown));
        reach(&mut app);
        let screen = app.screen();
        assert_eq!(
            press(&mut app, tail),
            Control::Exit(EXIT_CANCELLED),
            "{tail:?} on {screen:?}"
        );
        assert!(
            app.flow().is_some_and(|flow| flow.progress().is_none()),
            "{tail:?} on {screen:?}: nothing was confirmed"
        );
        assert_eq!(fx.digest(), before, "{tail:?} on {screen:?} changed a file");
    }

    #[test]
    fn enter_through_every_screen_installs_and_closes_with_the_code_0() {
        let fx = with_clis();
        let before = fx.digest();
        let mut app = App::new(fx.flow(Newest::Unknown));
        assert_eq!(app.screen(), Screen::Home);
        // Home → Settings: the action under the cursor starts on a thread of its own.
        assert_eq!(press(&mut app, &[Enter]), Control::Continue);
        assert_eq!(app.screen(), Screen::Settings);
        answer(&mut app, &FIRST_INSTALL);
        assert_eq!(app.screen(), Screen::Agents);
        assert_eq!(press(&mut app, &[Enter]), Control::Continue);
        assert_eq!(app.screen(), Screen::Review);
        // Nothing was written before the confirm (criterion 5.4).
        assert_eq!(fx.digest(), before, "the way to the review wrote nothing");
        // Enter on the review is the confirm: it starts, and no key is taken meanwhile.
        assert_eq!(app.key(Enter), Control::Continue);
        assert!(app.is_working());
        assert_eq!(
            app.key(Enter),
            Control::Continue,
            "no key is taken while setup works"
        );
        settle(&mut app);
        assert_eq!(app.screen(), Screen::Progress);
        assert!(!app.is_working());
        assert_eq!(app.flow().expect("the flow").exit_code(), 0);
        assert!(fx.settings().is_file());
        assert!(fx.deps.store.load().expect("the record").is_some());
        // The model was tested once, before the review (criterion 2.7).
        assert_eq!(fx.model.asked().len(), 1);
        // The progress screen ends with the code of the results (criterion 5.9).
        assert_eq!(app.key(Enter), Control::Exit(0));
    }

    #[test]
    fn a_second_install_through_the_keys_changes_no_file_and_gives_the_code_0() {
        let fx = with_clis();
        install(&fx);
        let mut files = Vec::new();
        for rel in [
            ".claude.json",
            ".config/Claude/claude_desktop_config.json",
            ".codex/config.toml",
            ".config/opencode/opencode.jsonc",
            ".gemini/config/mcp_config.json",
        ] {
            files.push(fx.home.home().join(rel));
        }
        files.push(fx.settings());
        let bytes: Vec<Vec<u8>> = files
            .iter()
            .map(|file| std::fs::read(file).expect("read the file"))
            .collect();
        let mut app = App::new(fx.flow(Newest::Unknown));
        assert_eq!(
            app.flow().expect("the flow").home().actions,
            [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
        );
        // Change: the settings come with what is set now; every empty answer keeps it.
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Settings);
        let view = app.flow().expect("the flow").settings();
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
        answer(&mut app, &[""; 7]);
        assert_eq!(app.screen(), Screen::Agents);
        assert_eq!(app.agent_rows(), 5);
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Review);
        assert_eq!(
            app.flow().expect("the flow").review().notes,
            [text::REVIEW_NOTHING.to_owned()]
        );
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Progress);
        assert_eq!(app.flow().expect("the flow").exit_code(), 0);
        // The model was tested once more, before this review (criterion 2.7), and no
        // file of an agent and not the settings file changed.
        assert_eq!(fx.model.asked().len(), 2);
        for (file, bytes) in files.iter().zip(&bytes) {
            assert_eq!(
                std::fs::read(file).expect("read the file again"),
                *bytes,
                "{}",
                file.display()
            );
        }
    }

    #[test]
    fn the_removal_screen_asks_about_the_settings_file_and_goes_to_the_review() {
        let fx = with_clis();
        install(&fx);
        let before = fx.digest();
        let mut app = App::new(fx.flow(Newest::Unknown));
        assert_eq!(
            app.flow().expect("the flow").home().actions,
            [HomeAction::Change, HomeAction::Check, HomeAction::Remove]
        );
        // Remove is the third action.
        press(&mut app, &[Down, Down, Enter]);
        assert_eq!(app.screen(), Screen::Removal);
        assert_eq!(
            app.flow().expect("the flow").removal().question,
            Some(crate::setup::ui::text_remove::ASK_SETTINGS)
        );
        for (width, height) in SIZES {
            let size = format!("{width}x{height}");
            let (rows, _) = drawn(&app, width, height, None);
            assert_on_screen(
                &rows,
                &[
                    "Remove what setup added",
                    "This takes out everything setup added",
                    "Delete your settings file too?",
                    "RAGFlow address and keys.",
                    "Your settings file stays.",
                    "enter see the review",
                ],
                &size,
            );
            assert_no_key(&rows, &size);
        }
        // `n` is the answer of Enter; `y` deletes the settings file with the removal.
        press(&mut app, &[Char('n')]);
        assert!(!app.flow().expect("the flow").removal().delete_settings);
        press(&mut app, &[Char('y')]);
        assert!(app.flow().expect("the flow").removal().delete_settings);
        let (rows, _) = drawn(&app, 80, 24, None);
        assert_on_screen(&rows, &["Your settings file is deleted too."], "80x24");
        // Enter goes to the review; nothing is written before its confirm (criterion 8.8).
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Review);
        assert_eq!(fx.digest(), before);
    }

    #[test]
    fn a_cancel_at_the_removal_screen_changes_nothing() {
        let fx = with_clis();
        install(&fx);
        let before = fx.digest();
        let to_removal = |app: &mut App| {
            press(app, &[Down, Down, Enter]);
            assert_eq!(app.screen(), Screen::Removal);
        };
        // `q` and Ctrl+C leave; Esc goes back to the home screen, from where `q` leaves.
        for tail in [
            &[Quit][..],
            &[Char('q')],
            &[Char('Q')],
            &[Esc, Char('q')],
            &[Char('y'), Esc, Quit],
        ] {
            assert_cancels(&fx, &before, to_removal, tail);
        }
    }

    #[test]
    fn a_cancel_at_every_screen_before_the_confirm_changes_nothing() {
        let fx = with_clis();
        let before = fx.digest();
        // Home.
        for tail in [
            &[Quit][..],
            &[Char('q')],
            &[Char('Q')],
            &[Esc],
            &[Down, Up, Quit],
        ] {
            assert_cancels(&fx, &before, |_| {}, tail);
        }
        // Settings: a `q` is typed there, so Ctrl+C quits and Esc goes back to the home
        // screen.
        for tail in [
            &[Quit][..],
            &[Char('q'), Char('Q'), Quit],
            &[Esc, Char('q')],
            &[Esc, Esc],
            &[Char('x'), Esc, Esc, Char('q')],
        ] {
            assert_cancels(&fx, &before, at_settings, tail);
        }
        // Agents: Esc goes back to the settings.
        for tail in [
            &[Quit][..],
            &[Char('q')],
            &[Down, Space, Char('q')],
            &[Esc, Quit],
            &[Esc, Esc, Char('q')],
        ] {
            assert_cancels(&fx, &before, at_agents, tail);
        }
        // Review: `q` and Esc are a cancel, with or without a difference on the screen.
        for tail in [
            &[Quit][..],
            &[Char('q')],
            &[Esc],
            &[Down, Esc],
            &[Char('d'), Char('q')],
            &[Char('d'), Esc, Esc],
            &[Char('d'), Char('d'), Char('q')],
        ] {
            assert_cancels(&fx, &before, at_review, tail);
        }
    }

    #[test]
    fn esc_goes_back_one_question_on_the_settings_and_then_to_the_home_screen() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_settings(&mut app);
        assert_eq!(app.cursor(), 0);
        type_text(&mut app, RAGFLOW_ADDRESS);
        press(&mut app, &[Enter]);
        assert_eq!(app.cursor(), 1);
        press(&mut app, &[Esc]);
        assert_eq!(app.screen(), Screen::Settings);
        assert_eq!(app.cursor(), 0, "back to the question before");
        // The answer typed before is there again, to be corrected.
        assert_eq!(app.typing, RAGFLOW_ADDRESS);
        press(&mut app, &[Backspace, Esc]);
        assert_eq!(app.screen(), Screen::Home, "from the first question");
        assert!(app.typing.is_empty() && app.typed.is_empty());
        // Nothing of the answers is kept for the next pass.
        press(&mut app, &[Enter]);
        assert_eq!(app.cursor(), 0);
        assert!(app.typing.is_empty());
    }

    #[test]
    fn esc_on_the_agents_screen_goes_back_to_the_settings() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_agents(&mut app);
        assert_eq!(app.screen(), Screen::Agents);
        press(&mut app, &[Esc]);
        assert_eq!(app.screen(), Screen::Settings);
        assert_eq!(app.cursor(), 0);
        // The answers are still there: coming back from the agents shows the one typed
        // before. Leaving the settings from its first question goes home, and nothing of
        // the answers is kept for the next pass.
        assert_eq!(
            app.typed.get(&Field::RagflowAddress).map(String::as_str),
            Some(RAGFLOW_ADDRESS)
        );
        assert_eq!(app.typing, RAGFLOW_ADDRESS);
        press(&mut app, &[Esc, Enter]);
        assert_eq!(app.screen(), Screen::Settings);
        assert_eq!(app.cursor(), 0);
        assert!(app.typing.is_empty() && app.typed.is_empty());
    }

    #[test]
    fn the_arrows_move_the_cursor_and_stop_at_the_ends() {
        let fx = with_clis();
        install(&fx);
        let mut app = App::new(fx.flow(Newest::Unknown));
        assert_eq!(app.cursor(), 0);
        press(&mut app, &[Up]);
        assert_eq!(app.cursor(), 0);
        press(&mut app, &[Down, Down, Down]);
        assert_eq!(app.cursor(), 2, "the last action");
        press(&mut app, &[Up, Up]);
        assert_eq!(app.cursor(), 0);
        // Agents: one row per agent.
        at_agents(&mut app);
        assert_eq!(app.agent_rows(), 5);
        press(&mut app, &[Down, Down]);
        assert_eq!(app.cursor(), 2);
        press(&mut app, &[Down, Down, Down, Down]);
        assert_eq!(app.cursor(), 4);
        press(&mut app, &[Up]);
        assert_eq!(app.cursor(), 3);
        // Review: one row per change, on a computer where nothing is installed yet (on an
        // installed one the same answers plan nothing).
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_agents(&mut app);
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Review);
        let changes = app.flow().expect("the flow").review().items().len();
        assert!(changes > 3);
        press(&mut app, &[Down, Down]);
        assert_eq!(app.cursor(), 2);
        for _ in 0..changes {
            press(&mut app, &[Down]);
        }
        assert_eq!(app.cursor(), changes - 1);
    }

    #[test]
    fn space_ticks_and_unticks_an_agent_and_one_that_was_not_found_cannot_be_ticked() {
        let fx = with_clis();
        // Codex is found through its folder `~/.codex` or through its program: both go.
        std::fs::remove_dir_all(fx.home.home().join(".codex"))
            .expect("take the folder of Codex away");
        let codex = fx
            .home
            .bin()
            .join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::remove_file(&codex).expect("take Codex off the PATH");
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_agents(&mut app);
        let chosen = |app: &App| app.flow().expect("the flow").selection().agents();
        assert_eq!(chosen(&app).len(), 4, "every detected agent is ticked");
        // Codex is the third row; it was not found, so space does nothing.
        press(&mut app, &[Down, Down]);
        assert_eq!(app.cursor(), 2);
        press(&mut app, &[Space, Space]);
        assert!(!chosen(&app).contains(&AgentId::Codex));
        // OpenCode is the fourth row.
        press(&mut app, &[Down, Space]);
        assert!(!chosen(&app).contains(&AgentId::OpenCode));
        press(&mut app, &[Space]);
        assert!(chosen(&app).contains(&AgentId::OpenCode));
    }

    #[test]
    fn enter_with_no_agent_ticked_stays_on_the_agents_screen() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_agents(&mut app);
        for _ in 0..app.agent_rows() {
            press(&mut app, &[Space, Down]);
        }
        assert!(!app.flow().expect("the flow").has_selection());
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Agents);
        assert_eq!(app.note, Some(text::NOTHING_SELECTED));
        // Another key clears the sentence.
        press(&mut app, &[Space]);
        assert_eq!(app.note, None);
    }

    #[test]
    fn a_refused_answer_keeps_its_question_and_says_why() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_settings(&mut app);
        type_text(&mut app, "ragflow.example");
        press(&mut app, &[Enter]);
        assert_eq!(app.cursor(), 0, "the question stays");
        assert_eq!(
            app.flow().expect("the flow").settings().problem.as_deref(),
            Some(text::PROBLEM_RAGFLOW_ADDRESS)
        );
        // Corrected, the refusal goes and the next question comes.
        press(&mut app, &[Backspace; 16]);
        assert!(app.typing.is_empty());
        type_text(&mut app, RAGFLOW_ADDRESS);
        press(&mut app, &[Enter]);
        assert_eq!(app.cursor(), 1);
        assert_eq!(app.flow().expect("the flow").settings().problem, None);

        // Without the key of RAGFlow, leaving is refused: the screen stays on its last
        // question and says why.
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_settings(&mut app);
        answer(
            &mut app,
            &[RAGFLOW_ADDRESS, "", "", "", "openai", MODEL_NAME, MODEL_KEY],
        );
        assert_eq!(app.screen(), Screen::Settings);
        assert!(!app.is_working());
        assert_eq!(app.cursor() + 1, app.questions().len(), "the last question");
        assert_eq!(
            app.flow().expect("the flow").settings().problem.as_deref(),
            Some(text::PROBLEM_RAGFLOW_KEY)
        );
        // With the key, the agents come: back to the question of the key of RAGFlow,
        // answer it, and keep the answers of the questions after it.
        press(&mut app, &[Esc; 5]);
        assert_eq!(app.cursor(), 1, "the question of the key of RAGFlow");
        type_text(&mut app, RAGFLOW_KEY);
        press(&mut app, &[Enter; 6]);
        assert_eq!(app.screen(), Screen::Agents);
        assert_eq!(app.flow().expect("the flow").settings().problem, None);
    }

    #[test]
    fn q_is_a_letter_of_an_answer_on_the_settings_screen() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_settings(&mut app);
        type_text(&mut app, "q");
        assert_eq!(app.typing, "q");
        assert_eq!(app.key(Char('Q')), Control::Continue);
        assert_eq!(app.typing, "qQ");
        assert_eq!(app.screen(), Screen::Settings);
        // Ctrl+C still leaves, with the code of a cancel.
        assert_eq!(app.key(Quit), Control::Exit(EXIT_CANCELLED));
    }

    #[test]
    fn the_pen_moves_inside_an_answer_and_backspace_and_delete_take_out_one_character() {
        let fx = with_clis();
        let mut app = App::new(fx.flow(Newest::Unknown));
        at_settings(&mut app);
        type_text(&mut app, "abcde");
        assert_eq!((app.typing.as_str(), app.pen), ("abcde", 5));
        press(&mut app, &[Left, Left]);
        assert_eq!(app.pen, 3);
        press(&mut app, &[Backspace]);
        assert_eq!((app.typing.as_str(), app.pen), ("abde", 2));
        press(&mut app, &[Delete]);
        assert_eq!(app.typing, "abe");
        press(&mut app, &[Right, Right, Right, Delete]);
        assert_eq!(app.typing, "abe", "nothing is at the pen at the end");
        press(&mut app, &[Left, Left, Left, Backspace]);
        assert_eq!(app.typing, "abe", "nothing is before the pen at the start");
        assert_eq!(app.pen, 0);
        press(&mut app, &[Space, Char('x')]);
        assert_eq!(app.typing, " xabe");
        // The arrows do not move between the questions: Enter goes on and Esc goes back.
        press(&mut app, &[Down, Up]);
        assert_eq!(app.cursor(), 0);
    }

    /// Every needle is on the screen, in a row of its own or inside one.
    fn assert_on_screen(rows: &[String], needles: &[&str], size: &str) {
        for needle in needles {
            assert!(
                rows.iter().any(|row| row.contains(needle)),
                "{size}: {needle:?} is not on the screen:\n{}",
                rows.join("\n")
            );
        }
    }

    /// No key is on the screen (criterion 10.2).
    fn assert_no_key(rows: &[String], size: &str) {
        for key in [RAGFLOW_KEY, MODEL_KEY] {
            assert!(
                !rows.iter().any(|row| row.contains(key)),
                "{size}: a key is on the screen:\n{}",
                rows.join("\n")
            );
        }
    }

    #[test]
    fn every_screen_shows_its_rows_and_its_legend_at_both_sizes() {
        for (width, height) in SIZES {
            let size = format!("{width}x{height}");
            let fx = with_clis();
            let mut app = App::new(fx.flow(Newest::Unknown));

            // Home, before anything is installed: the state, one row per agent and the
            // actions that apply, numbered (criterion 5.2).
            let home = rows(&app, width, height);
            assert_on_screen(
                &home,
                &[
                    &text::title("v0.4.0", false),
                    text::INSTALLED_NOTHING,
                    text::NEWEST_UNKNOWN,
                    "Claude Code",
                    "Antigravity",
                    text::ACTION_INSTALL,
                    text::LEGEND_HOME,
                ],
                &size,
            );
            assert!(
                !home.iter().any(|row| row.contains(text::ACTION_CHANGE)),
                "{size}"
            );
            assert_no_key(&home, &size);

            // Home on an installed computer: Change and Check again apply.
            let fx = with_clis();
            install(&fx);
            let installed = App::new(fx.flow(Newest::Unknown));
            let home = rows(&installed, width, height);
            assert_on_screen(
                &home,
                &[text::ACTION_CHANGE, text::ACTION_CHECK, text::LEGEND_HOME],
                &size,
            );
            assert_no_key(&home, &size);

            // Settings: the questions, and a key typed as a row of stars (criterion 2.8).
            at_settings(&mut app);
            type_text(&mut app, FIRST_INSTALL[0]);
            press(&mut app, &[Enter]);
            type_text(&mut app, RAGFLOW_KEY);
            let settings = rows(&app, width, height);
            assert_on_screen(
                &settings,
                &[
                    text::TITLE_SETTINGS,
                    "Your RAGFlow key (not shown while you type it)",
                    "The kind of the model",
                    &"*".repeat(RAGFLOW_KEY.chars().count()),
                    text::LEGEND_SETTINGS,
                ],
                &size,
            );
            assert_no_key(&settings, &size);

            // Agents: a checkbox per agent (criterion 5.3). The rest of the answers
            // follows the key typed above.
            // The key typed above is submitted by its Enter, then the rest follows.
            press(&mut app, &[Enter]);
            answer(&mut app, &FIRST_INSTALL[2..]);
            assert_eq!(app.screen(), Screen::Agents);
            press(&mut app, &[Down, Space]);
            let agents = rows(&app, width, height);
            assert_on_screen(
                &agents,
                &[
                    text::TITLE_AGENTS,
                    "[x] Claude Code",
                    "[ ] Claude Desktop",
                    "[x] Antigravity",
                    text::LEGEND_AGENTS,
                ],
                &size,
            );
            assert_no_key(&agents, &size);

            // Review: every change with its mark; the difference of the settings file is
            // hidden (criterion 5.4).
            press(&mut app, &[Enter]);
            assert_eq!(app.screen(), Screen::Review);
            let review = rows(&app, width, height);
            assert_on_screen(
                &review,
                &[
                    text::TITLE_REVIEW,
                    "Let Claude Code use RAGFlow",
                    "Let Antigravity use ragflow",
                    text::REVIEW_BACKUP,
                    text::LEGEND_REVIEW,
                ],
                &size,
            );
            assert_no_key(&review, &size);
            press(&mut app, &[Char('d')]);
            let hidden = rows(&app, width, height);
            assert_on_screen(
                &hidden,
                &[crate::setup::plan::HIDDEN_DIFF, text::LEGEND_DIFF],
                &size,
            );

            // While the step runs elsewhere: its sentence, and no key works.
            press(&mut app, &[Esc]);
            assert_eq!(app.key(Input::Enter), Control::Continue);
            assert!(app.is_working());
            let working = rows(&app, width, height);
            assert_on_screen(
                &working,
                &[text::TITLE_WORKING, text::CHECKING, text::LEGEND_WORKING],
                &size,
            );
            assert_no_key(&working, &size);

            // Progress: the results, the steps left to the user and how to end.
            settle(&mut app);
            assert_eq!(app.screen(), Screen::Progress);
            let progress = rows(&app, width, height);
            assert_on_screen(
                &progress,
                &[
                    text::TITLE_PROGRESS,
                    text::CHECKING,
                    "Claude Code: OK",
                    "Codex: set up, approve the server in Codex",
                    text::DONE,
                    text::LEGEND_PROGRESS,
                ],
                &size,
            );
            assert_no_key(&progress, &size);
        }
    }

    #[test]
    fn a_step_runs_away_from_the_screen_and_no_key_is_taken_meanwhile() {
        let fx = with_clis();
        let (release, deps) = with_slow_probe(&fx);
        let mut app = App::new(Flow::load(deps));
        at_review(&mut app);
        assert_eq!(app.key(Input::Enter), Control::Continue);
        assert!(app.is_working());
        for key in [
            Input::Quit,
            Input::Esc,
            Input::Char('q'),
            Input::Enter,
            Input::Down,
        ] {
            assert_eq!(
                app.key(key),
                Control::Continue,
                "{key:?} is not taken while setup works"
            );
        }
        assert!(app.is_working(), "a key does not end the wait");
        // The front end takes the step, with the flow, and runs it on a thread of its own.
        let (job, flow) = app.take_job().expect("the confirm waits for a thread");
        assert!(app.is_working(), "the flow is away");
        let worker = std::thread::spawn(move || job.run(flow));
        drop(release);
        app.settled(worker.join().expect("the thread of the step"));
        assert!(!app.is_working());
        assert_eq!(app.screen(), Screen::Progress);
        assert_eq!(app.key(Input::Enter), Control::Exit(EXIT_OK));
    }

    #[test]
    fn the_test_of_the_model_runs_away_from_the_screen_thread() {
        let fx = with_clis();
        let (release, model, deps) = with_slow_model(&fx);
        let mut app = App::new(Flow::load(deps));
        at_settings(&mut app);
        for answer in &FIRST_INSTALL[..6] {
            type_text(&mut app, answer);
            press(&mut app, &[Enter]);
        }
        type_text(&mut app, FIRST_INSTALL[6]);
        // Enter on the last question asks for the step that tests the model: the step
        // does not run here, and nothing ran on the thread of the screen.
        assert_eq!(app.key(Input::Enter), Control::Continue);
        assert!(app.is_working());
        let waiting = rows(&app, 80, 24);
        assert_on_screen(&waiting, &[text::MODEL_TESTING], "80x24");
        assert!(
            model.asked.lock().expect("asked").is_empty(),
            "the test ran on the thread of the screen"
        );
        let (job, flow) = app.take_job().expect("the step waits for a thread");
        let worker = std::thread::spawn(move || job.run(flow));
        drop(release);
        app.settled(worker.join().expect("the thread of the step"));
        assert_eq!(app.screen(), Screen::Agents);
        assert_eq!(model.asked.lock().expect("asked").len(), 1);
    }

    #[test]
    fn a_front_end_hands_the_outcome_of_the_model_test_back_before_the_install_that_skips_the_settings()
     {
        let fx = with_clis();
        edited_outside(&fx);
        let (release, model, deps) = with_slow_model(&fx);
        let tester = deps.model.clone();
        let mut flow = Flow::load(deps);
        let input = flow.model_test_input().expect("the settings are complete");
        drop(release);
        // The front end tests the model while the home screen is shown, then hands the
        // outcome back: `begin` uses it and does not block.
        let outcome = tester.test(&input);
        assert!(flow.set_model_test_outcome(&input, outcome));
        let mut app = App::new(flow);
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Review);
        assert_eq!(
            model.asked.lock().expect("asked").len(),
            1,
            "begin did not test the model again"
        );
    }

    /// The rows of a screen as one line, without the spaces and the frame: what the
    /// screen says when a line wraps or a long line goes on under itself.
    fn squeezed(rows: &[String]) -> String {
        rows.iter()
            .map(|row| {
                row.chars()
                    .filter(|character| !character.is_whitespace() && *character != '│')
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn an_entry_changed_outside_is_marked_in_the_review_and_shows_its_difference_alone() {
        let fx = with_clis();
        edited_outside(&fx);
        let mut app = App::new(fx.flow(Newest::Unknown));
        // The home screen offers Install, which goes straight to the review.
        press(&mut app, &[Enter]);
        assert_eq!(app.screen(), Screen::Review);
        // The review names the file and marks its change. The mark can wrap onto the
        // next row, so the screen is read without its spaces.
        let review = rows(&app, 80, 24);
        assert_on_screen(
            &review,
            &[
                "was changed outside setup",
                "Update ragflow in Codex's server list",
            ],
            "80x24",
        );
        assert!(
            squeezed(&review).contains(&text::DRIFTED_MARK.replace(' ', "")),
            "the mark of the change made outside is not on the screen:\n{}",
            review.join("\n")
        );
        let drifted = app
            .flow()
            .expect("the flow")
            .review()
            .items()
            .iter()
            .position(|item| item.drifted)
            .expect("the change of the entry edited outside is marked");
        for _ in 0..drifted {
            press(&mut app, &[Down]);
        }
        press(&mut app, &[Char('d')]);
        let rows = rows(&app, 80, 24);
        // A line longer than a row goes on under itself, so nothing is lost at the edge
        // of the screen: read without its spaces, the screen holds the entry before (as
        // it was edited outside) and after (as planned), and nothing of the other server
        // of the file (criterion 6.4, criterion 10.2).
        let shown = squeezed(&rows);
        for needle in [
            "-\"command\":\"",
            "+\"command\":\"",
            "another-server",
            "ragflow-claude-mcp",
        ] {
            assert!(
                shown.contains(needle),
                "{needle:?} is not on the screen:\n{}",
                rows.join("\n")
            );
        }
        assert!(
            !shown.contains("npx"),
            "the other server is on the screen:\n{}",
            rows.join("\n")
        );
    }
}
