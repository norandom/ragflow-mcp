//! The terminal under the full-screen menu (task 7.3 of the spec
//! `.kiro/specs/agent-setup`; design.md §9 "The menu"; criteria 5.1, 5.6 and 5.9): the
//! raw mode and the alternate screen through `ratatui::try_init` (which also installs a
//! panic hook that restores the terminal), a drop guard that restores it on every other
//! way out, and the event loop. Ported from mmhmem, `src/setup/ui/app_term.rs` of that
//! project (Apache-2.0).
//!
//! Kept apart from the state machine ([`super::app`]) and the drawing
//! ([`super::app_draw`]), so that the tests need no terminal: CI has none on Linux and
//! macOS. What runs here without a terminal is tested: what a key means ([`input_of`])
//! and the rule about keys typed ahead ([`discards_typed_ahead`]).
//!
//! Nothing that can block runs on the thread of the screen. The flow is loaded, each job
//! runs and the newest release is looked up on a thread of its own ([`Running`],
//! [`lookup_newest`]). While a job runs, the screen says that setup is working and is
//! drawn again every [`POLL`], and the keys typed meanwhile are thrown away, so that none
//! of them confirms a screen nobody saw.
//!
//! When the raw mode or the alternate screen is refused, the terminal is left as it was
//! and [`TerminalUnavailable`] gives the dependencies back: the menu then makes way for
//! the numbered prompts (criterion 5.6).
//!
//! **Keys typed ahead of the Review.** Enter on the Review makes the changes, so the
//! Review only takes keys pressed after it is on the screen: the keys that wait when it
//! is about to appear are dropped (a rule of mmhmem).

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use super::app::{App, Control, Done, Finished, Input, Job, Screen};
use super::flow::{Flow, Newest};
use super::text;
use super::{Deps, EXIT_ERROR};
use crate::setup::release::ReleaseSource;
use crate::setup::release_latest::latest_release_within;
use crate::setup::release_target::Target;
use crate::setup::update_check::LOOKUP_TIMEOUT;

/// How often the loop looks for a key, for the answer of the release lookup and for the
/// end of a job while nothing comes.
const POLL: Duration = Duration::from_millis(200);

/// How long one look for keys to throw away waits. Not zero: crossterm's `/dev/tty`
/// reader (macOS) does not look at the terminal at all for a zero timeout.
const DISCARD_POLL: Duration = Duration::from_millis(1);

/// The names of the threads of the menu.
const LOAD_THREAD: &str = "ragflow-setup-load";
const STEP_THREAD: &str = "ragflow-setup-step";
const LOOKUP_THREAD: &str = "ragflow-setup-release";

/// The terminal could not be entered: it has no raw mode, or it refused the alternate
/// screen. The dependencies come back as they were, for the numbered prompts (criterion
/// 5.6).
pub(super) struct TerminalUnavailable(pub(super) Deps);

/// Restores the terminal when dropped (normal exit, error, unwinding).
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = ratatui::try_restore();
    }
}

/// A step that runs on a thread of its own, with the flow.
struct Running {
    finished: Receiver<Done>,
    since: Instant,
}

impl Running {
    /// Starts the thread that loads the state for the home screen. `None` when the thread
    /// cannot start.
    fn loading(deps: Deps) -> Option<Self> {
        Self::spawn(LOAD_THREAD, move || Done::loaded(Flow::load(deps)))
    }

    /// Starts the thread that runs `job` with `flow`. `Err` when the thread cannot start;
    /// nothing ran then.
    fn start(job: Job, flow: Flow) -> io::Result<Self> {
        Self::spawn(STEP_THREAD, move || job.run(flow))
            .ok_or_else(|| io::Error::other("setup could not start its work in the background"))
    }

    fn spawn(name: &'static str, work: impl FnOnce() -> Done + Send + 'static) -> Option<Self> {
        let (sender, finished) = mpsc::channel();
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                // A menu that ended meanwhile is gone: the result is dropped here.
                let _ = sender.send(work());
            })
            .ok()?;
        Some(Self {
            finished,
            since: Instant::now(),
        })
    }

    /// Waits up to `tick` for the end of the step: what it gives back, or `None` while it
    /// runs on. `Err` when its thread ended without a result.
    fn wait(&self, tick: Duration) -> io::Result<Option<Done>> {
        match self.finished.recv_timeout(tick) {
            Ok(done) => Ok(Some(done)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(no_result()),
        }
    }

    /// Waits for the end of the step, however long it takes: the menu is closing, and a
    /// step may be writing a file.
    fn end(&self) -> io::Result<Option<Done>> {
        self.finished.recv().map(Some).map_err(|_| no_result())
    }

    /// For how many seconds the step has been running.
    fn seconds(&self) -> u64 {
        self.since.elapsed().as_secs()
    }
}

fn no_result() -> io::Error {
    io::Error::other("the work of setup ended without a result")
}

/// Starts the lookup of the newest release on a thread of its own, so that an offline
/// machine never blocks the menu (criterion 3.7): the answer comes through the receiver.
fn lookup_newest(source: ReleaseSource, target: Option<Target>) -> Receiver<Newest> {
    let (sender, receiver) = mpsc::channel();
    let from_thread = sender.clone();
    let spawned = thread::Builder::new()
        .name(LOOKUP_THREAD.to_owned())
        .spawn(move || {
            let _ = from_thread.send(newest_of(source, target));
        });
    if spawned.is_err() {
        // No thread for the lookup: the home screen goes on without the answer.
        let _ = sender.send(Newest::Unknown);
    }
    receiver
}

/// The answer of the release lookup (criterion 3.7): [`Newest::Unknown`] on a platform
/// without a release, and when nothing answered.
fn newest_of(source: ReleaseSource, target: Option<Target>) -> Newest {
    target
        .and_then(|target| latest_release_within(&source, target, LOOKUP_TIMEOUT).ok())
        .map_or(Newest::Unknown, |latest| Newest::Known(latest.tag))
}

/// Runs the menu on the real terminal and gives the exit code with the lines to say once
/// the normal screen is back. `Err` when the terminal could not be entered: nothing was
/// read or changed.
pub(super) fn run_terminal(deps: Deps) -> Result<Finished, Box<TerminalUnavailable>> {
    let mut terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(_) => {
            // The raw mode may have been entered before the alternate screen was refused.
            let _ = ratatui::try_restore();
            return Err(Box::new(TerminalUnavailable(deps)));
        }
    };
    let restore = Restore;
    let newest = lookup_newest(deps.releases.source.clone(), deps.releases.target);
    let mut app = App::opening();
    let mut running = Running::loading(deps.clone());
    if running.is_none() {
        // No thread for it: the state is read here, before the first screen.
        app.settled(Done::loaded(Flow::load(deps)));
    }
    let result = event_loop(&mut terminal, &mut app, &newest, &mut running);
    // A step that still runs must end before the process leaves: it may be writing a file.
    if let Some(step) = running.take()
        && let Ok(Some(done)) = step.end()
    {
        app.settled(done);
    }
    // ratatui hides the cursor with every frame that places none: the normal screen gets
    // it back.
    let _ = terminal.show_cursor();
    drop(restore);
    let code = match result {
        Ok(code) => code,
        Err(error) => {
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "{}", text::menu_stopped(&error.to_string()));
            EXIT_ERROR
        }
    };
    Ok(app.finished(code))
}

/// Draws, takes keys and hands over what the threads give back, until the menu is left.
fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    newest: &Receiver<Newest>,
    running: &mut Option<Running>,
) -> io::Result<u8> {
    let mut shown: Option<Screen> = None;
    let mut answered = false;
    loop {
        if !answered {
            match newest.try_recv() {
                Ok(answer) => {
                    app.set_newest(answer);
                    answered = true;
                }
                // The lookup is gone without an answer: the home screen goes on without
                // it.
                Err(TryRecvError::Disconnected) => {
                    app.set_newest(Newest::Unknown);
                    answered = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if !app.is_working()
            && let Some((job, flow)) = app.take_job()
        {
            *running = Some(Running::start(job, flow)?);
        }
        if let Some(step) = running.as_ref() {
            // The step runs elsewhere. A quick one ends before the screen says anything;
            // a slow one has the screen say that setup is working, drawn again and again.
            if let Some(done) = step.wait(POLL)? {
                discard_keys()?;
                app.settled(done);
                *running = None;
            } else {
                discard_keys()?;
                terminal.draw(|frame| app.draw(frame, Some(step.seconds())))?;
                continue;
            }
        }
        if discards_typed_ahead(shown, app.screen()) {
            discard_keys()?;
        }
        terminal.draw(|frame| app.draw(frame, None))?;
        shown = Some(app.screen());
        if !event::poll(POLL)? {
            continue;
        }
        let Event::Key(press) = event::read()? else {
            continue;
        };
        let Some(input) = input_of(press) else {
            continue;
        };
        if let Control::Exit(code) = app.key(input) {
            return Ok(code);
        }
    }
}

/// Whether the keys typed before `next` is drawn must be dropped: only when the Review is
/// about to appear, because Enter there makes the changes.
fn discards_typed_ahead(shown: Option<Screen>, next: Screen) -> bool {
    next == Screen::Review && shown != Some(Screen::Review)
}

/// Reads and drops every event that is already waiting.
fn discard_keys() -> io::Result<()> {
    while event::poll(DISCARD_POLL)? {
        let _ = event::read()?;
    }
    Ok(())
}

/// What `press` means to the menu; `None` for a key that is released (Windows reports
/// those too) and for any other kind of event.
fn input_of(press: KeyEvent) -> Option<Input> {
    if !matches!(press.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }
    Some(key_of(press))
}

/// What a key that was pressed means to the menu.
fn key_of(press: KeyEvent) -> Input {
    if press.code == KeyCode::Char('c') && press.modifiers.contains(KeyModifiers::CONTROL) {
        return Input::Quit;
    }
    // A character held with Ctrl, Alt, Super, Hyper or Meta is no text for an answer.
    let not_text = KeyModifiers::CONTROL
        | KeyModifiers::ALT
        | KeyModifiers::SUPER
        | KeyModifiers::HYPER
        | KeyModifiers::META;
    if press.modifiers.intersects(not_text) {
        return Input::Other;
    }
    match press.code {
        KeyCode::Up => Input::Up,
        KeyCode::Down => Input::Down,
        KeyCode::Left => Input::Left,
        KeyCode::Right => Input::Right,
        KeyCode::Enter => Input::Enter,
        KeyCode::Esc => Input::Esc,
        KeyCode::Backspace => Input::Backspace,
        KeyCode::Delete => Input::Delete,
        KeyCode::Char(' ') => Input::Space,
        KeyCode::Char(character) => Input::Char(character),
        _ => Input::Other,
    }
}
