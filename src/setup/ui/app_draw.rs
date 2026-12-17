//! The drawing of the menu (task 7.3 of the spec `.kiro/specs/agent-setup`; design.md §9
//! "The menu"; criteria 5.1 to 5.4, 5.10 and 2.8): every screen of [`App`] as rows inside
//! a titled frame, scrolled so that the cursor stays visible, with the keys on the last
//! line of the terminal at all times (criterion 5.1). Ported after mmhmem,
//! `src/setup/ui/app_draw.rs` of that project (Apache-2.0), with the settings screen of
//! this crate.
//!
//! No terminal here: it draws on any ratatui [`Frame`], and the tests draw on a
//! `TestBackend`. Every sentence comes from [`super::text`] or from a view of the flow.
//! A key is never drawn: the answer to a question about a key is a star for each
//! character typed (criterion 2.8).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Padding, Paragraph};

use super::app::{App, Screen};
use super::flow::{Choice, Flow, HomeView};
use super::text;
use super::text_remove;

/// The column of the name of an agent in the table of the home screen.
const AGENT_COLUMN: usize = 16;
/// The column of the state of an agent in the same table; the last check takes the rest.
const STATE_COLUMN: usize = 12;
/// What stands before an answer, under its question.
const ANSWER_INDENT: usize = 2;
/// One for each character of a key that was typed (criterion 2.8).
const STAR: char = '*';

/// Which rows of a screen must be on the terminal.
enum Focus {
    /// The row under the cursor. It stays on the terminal, and the end of the screen is
    /// shown as soon as the cursor is near it.
    Row(usize),
    /// A screen that scrolls with the arrows, by as many rows.
    Scroll(usize),
}

/// Where the pen is: the row of the screen and the column inside the frame.
struct Pen {
    row: usize,
    column: usize,
}

/// What a screen shows between its borders, and where the pen is on it.
type Content = (Vec<Line<'static>>, Focus, Option<Pen>);

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

/// `text` wrapped to `width` columns: the first row starts with `first`, the others with
/// `indent` spaces. A word is never cut, unless it is longer than a row (a path): then it
/// is cut at the edge of the row and goes on under itself, so that nothing of a line is
/// lost at the edge of the screen.
fn wrap(text: &str, width: usize, first: &str, indent: usize) -> Vec<String> {
    let lead = text.len() - text.trim_start_matches(' ').len();
    let mut lines = Vec::new();
    let mut line = format!("{first}{}", &text[..lead]);
    let mut empty = true;
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        let mut rest = word;
        loop {
            // What still fits on this row after the line so far and the space before
            // the word.
            let room = width.saturating_sub(line.chars().count() + usize::from(!empty));
            if rest.chars().count() <= room {
                if !empty {
                    line.push(' ');
                }
                line.push_str(rest);
                empty = false;
                break;
            }
            if !empty {
                // The word goes on a row of its own.
                lines.push(std::mem::replace(&mut line, " ".repeat(indent)));
                empty = true;
                continue;
            }
            // The word is longer than a row: the part that fits goes on this row, one
            // character at least, so that a row too narrow for anything still moves on.
            let cut = rest
                .chars()
                .take(room.max(1))
                .map(char::len_utf8)
                .sum::<usize>();
            line.push_str(&rest[..cut]);
            rest = &rest[cut..];
            lines.push(std::mem::replace(&mut line, " ".repeat(indent)));
        }
    }
    lines.push(line);
    lines
}

/// `text` cut to `width` columns (with an ellipsis) and padded to them.
fn cell(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count < width {
        format!("{text}{}", " ".repeat(width - count))
    } else {
        let cut: String = text.chars().take(width.saturating_sub(2)).collect();
        format!("{cut}… ")
    }
}

fn marker(selected: bool) -> &'static str {
    if selected { "> " } else { "  " }
}

fn checkbox(on: bool) -> &'static str {
    if on { "[x] " } else { "[ ] " }
}

fn radio(on: bool) -> &'static str {
    if on { "(*) " } else { "( ) " }
}

/// `text` as rows under each other, wrapped to `width`.
fn push_wrapped(lines: &mut Vec<Line<'static>>, text: &str, width: usize, style: Style) {
    for line in wrap(text, width, "", 0) {
        lines.push(Line::styled(line, style));
    }
}

/// The row the cursor row starts on: the first row that starts with the marker.
fn cursor_row(lines: &[Line<'static>]) -> Focus {
    let row = lines
        .iter()
        .position(|line| {
            line.spans
                .first()
                .is_some_and(|span| span.content.starts_with("> "))
        })
        .unwrap_or(0);
    Focus::Row(row)
}

/// A number of rows as the scroll of a paragraph takes it.
fn rows_on_screen(rows: usize) -> u16 {
    u16::try_from(rows).unwrap_or(u16::MAX)
}

/// The table of the agents of the home screen: one row per agent with its state and its
/// last check, and the reason under a row of an agent that was not found.
fn agent_table(home: &HomeView, width: usize) -> Vec<Line<'static>> {
    let header = format!(
        "{}{}{}",
        cell(text::COL_AGENT, AGENT_COLUMN),
        cell(text::COL_STATE, STATE_COLUMN),
        text::COL_CHECK
    );
    let mut lines = vec![Line::styled(header, bold())];
    for row in &home.rows {
        lines.push(Line::raw(format!(
            "{}{}{}",
            cell(row.agent.label(), AGENT_COLUMN),
            cell(&row.state_text(), STATE_COLUMN),
            row.last_check
        )));
        if let Some(reason) = row.reason() {
            let indent = " ".repeat(AGENT_COLUMN);
            for part in wrap(
                &format!("({reason})"),
                width.saturating_sub(AGENT_COLUMN),
                "",
                0,
            ) {
                lines.push(Line::styled(format!("{indent}{part}"), dim()));
            }
        }
    }
    lines
}

/// `answer` with a star for each of its characters.
fn stars(answer: &str) -> String {
    answer.chars().map(|_| STAR).collect()
}

/// The row of an answer under its question.
fn answer_row(shown: &str) -> String {
    format!("{}{}", " ".repeat(ANSWER_INDENT), text::answer_line(shown))
}

impl App {
    /// Draws the screen inside a frame and, on the last line of the terminal, its keys.
    /// `waited` is for how many seconds the step that runs has been running.
    pub(super) fn draw(&self, frame: &mut Frame, waited: Option<u64>) {
        let [body, legend] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(frame.area());
        let block = Block::bordered()
            .title(format!(" {} ", self.title()))
            .padding(Padding::horizontal(1));
        let inner = block.inner(body);
        frame.render_widget(block, body);
        let content = match self.flow.as_ref() {
            Some(flow) if !self.is_working() => self.content(flow, usize::from(inner.width)),
            _ => self.working_lines(usize::from(inner.width), waited),
        };
        let (lines, focus, pen) = content;
        let height = usize::from(inner.height).max(1);
        self.max_scroll.set(lines.len().saturating_sub(height));
        let end = self.max_scroll.get();
        let offset = match focus {
            Focus::Row(row) => {
                let row = row.min(lines.len().saturating_sub(1));
                if row >= end {
                    end
                } else {
                    (row + 1).saturating_sub(height)
                }
            }
            Focus::Scroll(scroll) => scroll.min(end),
        };
        frame.render_widget(
            Paragraph::new(lines).scroll((rows_on_screen(offset), 0)),
            inner,
        );
        if let Some(pen) = pen
            && (offset..offset + height).contains(&pen.row)
        {
            let x = inner.x.saturating_add(rows_on_screen(pen.column));
            let y = inner
                .y
                .saturating_add(rows_on_screen(pen.row.saturating_sub(offset)));
            if x < inner.right() && y < inner.bottom() {
                frame.set_cursor_position((x, y));
            }
        }
        frame.render_widget(Paragraph::new(self.legend()).style(dim()), legend);
    }

    /// The title of the frame.
    fn title(&self) -> String {
        if self.is_working() {
            return text::TITLE_WORKING.to_owned();
        }
        match self.screen {
            Screen::Home => self
                .flow
                .as_ref()
                .map_or_else(|| text::TITLE_WORKING.to_owned(), |flow| flow.home().title),
            Screen::Settings => text::TITLE_SETTINGS.to_owned(),
            Screen::Agents => text::TITLE_AGENTS.to_owned(),
            Screen::Review => match (self.diff, self.flow.as_ref()) {
                (Some(index), Some(flow)) => flow.diff_file(index),
                _ => text::TITLE_REVIEW.to_owned(),
            },
            Screen::Progress => text::TITLE_PROGRESS.to_owned(),
            Screen::Removal => text_remove::TITLE.to_owned(),
        }
    }

    /// The keys of the screen, for the last line of the terminal.
    fn legend(&self) -> &'static str {
        if self.is_working() {
            return text::LEGEND_WORKING;
        }
        match self.screen {
            Screen::Home => text::LEGEND_HOME,
            Screen::Settings => text::LEGEND_SETTINGS,
            Screen::Agents => text::LEGEND_AGENTS,
            Screen::Review if self.diff.is_some() => text::LEGEND_DIFF,
            Screen::Review => text::LEGEND_REVIEW,
            Screen::Progress => text::LEGEND_PROGRESS,
            Screen::Removal => text_remove::LEGEND,
        }
    }

    /// What the screen shows between its borders.
    fn content(&self, flow: &Flow, width: usize) -> Content {
        let (mut lines, focus, pen) = match self.screen {
            Screen::Home => self.home_lines(flow, width),
            Screen::Settings => self.settings_lines(flow, width),
            Screen::Agents => self.agent_lines(flow, width),
            Screen::Review => match self.diff {
                Some(index) => self.diff_lines(flow, index, width),
                None => self.review_lines(flow, width),
            },
            Screen::Progress => self.progress_lines(flow, width),
            Screen::Removal => self.removal_lines(flow, width),
        };
        if let Some(note) = self.note {
            lines.push(Line::raw(""));
            push_wrapped(&mut lines, note, width, bold());
        }
        (lines, focus, pen)
    }

    /// The removal screen (task 8.2): what the removal takes out, the agent that still has
    /// the server running when one does, and the question about the settings file with its
    /// answer.
    fn removal_lines(&self, flow: &Flow, width: usize) -> Content {
        let view = flow.removal();
        let mut lines = Vec::new();
        for text in &view.intro {
            push_wrapped(&mut lines, text, width, Style::new());
        }
        if let Some(agent) = &view.in_use_by {
            lines.push(Line::raw(""));
            push_wrapped(&mut lines, &text_remove::kept_in_use(agent), width, bold());
        }
        if let Some(question) = view.question {
            lines.push(Line::raw(""));
            push_wrapped(&mut lines, question, width, Style::new());
            let answer = if view.delete_settings {
                text_remove::DELETE_SETTINGS
            } else {
                text_remove::KEEP_SETTINGS
            };
            lines.push(Line::styled(answer, bold()));
        }
        (lines, Focus::Row(0), None)
    }

    /// The home screen: what is installed and what is newest, the address and the model,
    /// the agents, the notes, and the actions of the flow with the cursor on one of them.
    fn home_lines(&self, flow: &Flow, width: usize) -> Content {
        let home = flow.home();
        let mut lines = vec![
            Line::raw(format!("{}{}", cell(&home.installed, 26), home.newest)),
            Line::raw(""),
        ];
        push_wrapped(&mut lines, &home.ragflow, width, Style::new());
        push_wrapped(&mut lines, &home.model, width, Style::new());
        lines.push(Line::raw(""));
        lines.extend(agent_table(&home, width));
        lines.push(Line::raw(""));
        for note in &home.notes {
            push_wrapped(&mut lines, note, width, Style::new());
        }
        if !home.notes.is_empty() {
            lines.push(Line::raw(""));
        }
        let first = lines.len();
        for (at, action) in home.actions.iter().enumerate() {
            let selected = at == self.cursor;
            let style = if selected { bold() } else { Style::new() };
            lines.push(Line::styled(
                format!("{}{}", marker(selected), action.label()),
                style,
            ));
        }
        (lines, Focus::Row(first + self.cursor), None)
    }

    /// The settings screen: each question with what is set now and the answer typed for
    /// it, the last refusal, and how an answer is taken.
    fn settings_lines(&self, flow: &Flow, width: usize) -> Content {
        let view = flow.settings();
        let mut lines = Vec::new();
        let mut focus = Focus::Row(0);
        let mut pen = None;
        for (at, question) in view.questions.iter().enumerate() {
            let selected = at == self.cursor;
            if selected {
                focus = Focus::Row(lines.len());
            }
            let style = if selected { bold() } else { Style::new() };
            for part in wrap(question.prompt, width, marker(selected), ANSWER_INDENT) {
                lines.push(Line::styled(part, style));
            }
            lines.push(Line::raw(format!("  {}", question.current)));
            let typed = self
                .typed
                .get(&question.field)
                .map(String::as_str)
                .unwrap_or_default();
            if selected {
                let (shown, column) = self.shown_answer(question.hidden, width);
                pen = Some(Pen {
                    row: lines.len(),
                    column,
                });
                lines.push(Line::raw(answer_row(&shown)));
            } else if !typed.is_empty() {
                let shown = if question.hidden {
                    stars(typed)
                } else {
                    typed.to_owned()
                };
                lines.push(Line::raw(answer_row(&shown)));
            }
            lines.push(Line::raw(""));
        }
        if let Some(problem) = &view.problem {
            push_wrapped(&mut lines, problem, width, bold());
            lines.push(Line::raw(""));
        }
        push_wrapped(&mut lines, text::KEEP_CURRENT, width, dim());
        push_wrapped(&mut lines, text::REMOVE_ANSWER, width, dim());
        (lines, focus, pen)
    }

    /// The answer under the pen as it fits on its row, and the column of the pen on it.
    /// The answer scrolls when the pen leaves the row.
    fn shown_answer(&self, hidden: bool, width: usize) -> (String, usize) {
        let answer = if hidden {
            stars(&self.typing)
        } else {
            self.typing.clone()
        };
        let before = ANSWER_INDENT + text::answer_line("").chars().count();
        let room = width.saturating_sub(before).max(1);
        let pen = self.pen;
        let from = match self.shown_from.get() {
            from if pen < from => pen,
            from if pen >= from + room => pen + 1 - room,
            from => from,
        };
        self.shown_from.set(from);
        let shown: String = answer.chars().skip(from).take(room).collect();
        (shown, before + pen - from)
    }

    /// The agents screen: one checkbox per agent, a line per profile of Claude Desktop
    /// when there are several, and the reason of an agent that was not found.
    fn agent_lines(&self, flow: &Flow, width: usize) -> Content {
        let mut lines = Vec::new();
        for (at, choice) in flow.agent_choices().iter().enumerate() {
            let at = marker(at == self.cursor);
            let (line, style) = match choice {
                Choice::Agent {
                    label,
                    available: true,
                    checked,
                    ..
                } => (format!("{at}{}{label}", checkbox(*checked)), Style::new()),
                // An agent that was not found cannot be chosen: it has no checkbox.
                Choice::Agent { label, .. } => (format!("{at}    {label}"), dim()),
                Choice::Profile { label, chosen, .. } => {
                    (format!("{at}    {}{label}", radio(*chosen)), Style::new())
                }
            };
            for part in wrap(&line, width, "", 8) {
                lines.push(Line::styled(part, style));
            }
        }
        let focus = cursor_row(&lines);
        (lines, focus, None)
    }

    /// The review screen: what happened before it, every change under its file, the
    /// agents that will be skipped, the notes, and what Enter does.
    fn review_lines(&self, flow: &Flow, width: usize) -> Content {
        let review = flow.review();
        let mut lines = Vec::new();
        for line in &review.intro {
            push_wrapped(&mut lines, line, width, bold());
        }
        if !review.intro.is_empty() {
            lines.push(Line::raw(""));
        }
        let mut at = 0;
        for group in &review.groups {
            lines.push(Line::styled(group.file.clone(), bold()));
            for item in &group.items {
                let first = format!("{}{} ", marker(at == self.cursor), item.mark);
                let summary = if item.drifted {
                    format!("{} {}", item.summary, text::DRIFTED_MARK)
                } else {
                    item.summary.clone()
                };
                for part in wrap(&summary, width, &first, 4) {
                    lines.push(Line::raw(part));
                }
                at += 1;
            }
        }
        if !review.problems.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(text::REVIEW_PROBLEMS, bold()));
            for problem in &review.problems {
                push_wrapped(&mut lines, problem, width, Style::new());
            }
        }
        lines.push(Line::raw(""));
        for note in &review.notes {
            push_wrapped(&mut lines, note, width, dim());
        }
        push_wrapped(&mut lines, text::REVIEW_ASK, width, bold());
        let focus = cursor_row(&lines);
        (lines, focus, None)
    }

    /// The difference of one change, under its file. A row longer than the screen (a
    /// path) is cut at the edge of the row and goes on under itself, four columns in, so
    /// that nothing of the difference is lost at the edge of the screen.
    fn diff_lines(&self, flow: &Flow, index: usize, width: usize) -> Content {
        let mut lines = Vec::new();
        for part in wrap(&flow.diff_file(index), width, "", 0) {
            lines.push(Line::styled(part, bold()));
        }
        for line in flow.diff(index).lines() {
            for part in wrap(line, width, "", 4) {
                lines.push(Line::raw(part));
            }
        }
        (lines, Focus::Scroll(self.scroll), None)
    }

    /// The progress screen: the results of the flow.
    fn progress_lines(&self, flow: &Flow, width: usize) -> Content {
        let mut lines = Vec::new();
        if let Some(progress) = flow.progress() {
            for line in progress.all_lines() {
                if line.is_empty() {
                    lines.push(Line::raw(""));
                } else {
                    push_wrapped(&mut lines, &line, width, Style::new());
                }
            }
        }
        (lines, Focus::Scroll(self.scroll), None)
    }

    /// The screen while the flow is away: what setup is doing, and for how long.
    fn working_lines(&self, width: usize, waited: Option<u64>) -> Content {
        let mut lines = Vec::new();
        push_wrapped(&mut lines, self.working, width, Style::new());
        if let Some(seconds) = waited {
            push_wrapped(&mut lines, &text::working_for(seconds), width, dim());
        }
        (lines, Focus::Scroll(0), None)
    }
}
