//! The floor's loop, in surfpool's pattern: producers send events on a
//! channel; each frame drains what arrived, draws, and polls the keyboard for
//! at most one frame. The loop never waits on the store or the file system.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyEventKind};

use super::{Floor, FloorAction, FloorEvent};

/// One frame: the longest a key waits, and the spinners' pace.
const FRAME: Duration = Duration::from_millis(50);

/// Events applied per frame, so a burst cannot starve the keyboard. The
/// producers send a few events a second; the rest wait for the next frame.
const EVENTS_PER_FRAME_MAX: usize = 64;

/// What the floor asks of its host.
pub struct FloorHost<'a> {
    /// Show this thread in the conversation panes.
    pub focus: &'a dyn Fn(&str),
    /// Start an ask in a repository (`owner/name`); the new thread's id.
    pub ask: &'a dyn Fn(&str, &str) -> Result<String>,
    /// Record an owner's command in the factory's ledger.
    pub owner: &'a dyn Fn(&axel_line::Command) -> Result<()>,
}

/// Run the floor until the owner quits.
pub fn run(events: Receiver<FloorEvent>, mut floor: Floor, host: &FloorHost) -> Result<()> {
    let mut terminal = ratatui::init();
    let started = Instant::now();
    let result = (|| -> Result<()> {
        loop {
            for event in events.try_iter().take(EVENTS_PER_FRAME_MAX) {
                floor.apply(event);
            }
            let frame = (started.elapsed().as_millis() / FRAME.as_millis()) as u64;
            terminal.draw(|f| super::render(f, &floor, frame))?;
            if !event::poll(FRAME)? {
                continue;
            }
            let Event::Key(key) = event::read()? else { continue };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match floor.handle_key(key) {
                FloorAction::Nothing => {}
                FloorAction::Focus(thread) => (host.focus)(&thread),
                FloorAction::Ask { repo, text } => match (host.ask)(&repo, &text) {
                    Ok(thread) => {
                        (host.focus)(&thread);
                        floor.started(thread);
                    }
                    Err(error) => floor.ask_failed(&repo, &text, format!("{error:#}")),
                },
                FloorAction::Owner(command) => {
                    if let Err(error) = (host.owner)(&command) {
                        floor.owner_error = Some(format!("{error:#}"));
                    }
                }
                FloorAction::Quit => return Ok(()),
            }
        }
    })();
    ratatui::restore();
    result
}

/// How often a pane waiting for a pick reads the focus again.
const FOCUS_POLL: Duration = Duration::from_millis(250);

/// Until `current` names a thread other than `skip`, show a pane that asks
/// the owner to pick one on the floor. `None` when the owner closes it
/// (q, Esc or Ctrl+C).
pub fn wait_for_focus(current: &dyn Fn() -> Option<String>, skip: Option<&str>) -> Result<Option<String>> {
    let picked = |current: &dyn Fn() -> Option<String>| current().filter(|t| Some(t.as_str()) != skip);
    if let Some(thread) = picked(current) {
        return Ok(Some(thread));
    }
    let mut terminal = ratatui::init();
    let result = (|| -> Result<Option<String>> {
        loop {
            if let Some(thread) = picked(current) {
                return Ok(Some(thread));
            }
            terminal.draw(|f| {
                let text = axel_i18n::t!("Pick a worker or a thread on the floor to write to it here.");
                f.render_widget(ratatui::widgets::Paragraph::new(text.to_string()).style(super::blueprint::dim()), f.area());
            })?;
            if event::poll(FOCUS_POLL)?
                && let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
            {
                use crossterm::event::{KeyCode, KeyModifiers};
                let ctrl_c = key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
                if ctrl_c || matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    return Ok(None);
                }
            }
        }
    })();
    ratatui::restore();
    result
}
