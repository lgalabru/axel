//! The floor: a live view of one factory (RFD 0011, "The floor"). Pure state
//! fed by [`FloorEvent`]s from background producers and by keys; it answers
//! with [`FloorAction`]s. Drawing is in `view`, the loop in `run`.
//!
//! It shows the assembly line (RFD 0011, "The assembly line"): every ask in
//! the factory's ledger with its stage and status, the factory's threads no
//! ask accounts for, what waits on the owner, each worker's live state, and
//! the blueprint lit where the asks are. A worker is the agent of its name
//! (D3); since agents are shared across factories, a thread belongs to the
//! factory by its repositories, never by who is on it.

pub mod blueprint;
mod line;
pub mod producers;
mod run;
mod view;

use std::collections::BTreeSet;
use std::path::PathBuf;

use axel_factory::{EffectiveFactory, Loaded, Severity};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::{DashAgentRow, DashboardData, RequestRow, ThreadRow};

/// Work rows drawn, so the workers and the blueprint stay on screen; the rest
/// is counted ("+N more").
pub const WORK_ROWS_MAX: usize = 12;

/// How long a thread that went quiet stays listed: a day, so an ask that
/// finished while the owner was away is still there when they come back.
pub const RECENT_SECS: i64 = 24 * 60 * 60;

pub use run::{FloorHost, run, wait_for_focus};
pub use view::render;

/// What a producer tells the floor.
#[derive(Debug)]
pub enum FloorEvent {
    /// The factory tree was loaded again (it changed on disk).
    Factory(Box<Loaded>),
    /// A fresh read of the store, and when it was read (Unix seconds).
    Store { data: Box<DashboardData>, now: i64 },
    /// A fresh read of the factory's ledger of asks.
    Line(Box<axel_line::State>),
    /// A producer failed; the floor keeps its last good data and shows this.
    Failed(String),
}

/// What the floor asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FloorAction {
    Nothing,
    /// Show this thread in the conversation and composer panes.
    Focus(String),
    /// Start a new ask: a thread in `repo` (`owner/name`) handed to the
    /// factory's foreman.
    Ask { repo: String, text: String },
    /// Record the owner's command in the ledger (close, drop, reopen, track).
    Owner(axel_line::Command),
    Quit,
}

/// A new ask being typed (`n`): its text and which repository it is for.
#[derive(Debug, Default)]
pub struct AskDraft {
    pub input: crate::input::TextInput,
    /// Index into the factory's repositories.
    pub repo: usize,
}

/// A selectable row, in the order drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Request(String),
    Ask(axel_line::AskId),
    /// A factory thread no ask accounts for.
    Untracked(String),
    Worker(String),
}

/// Whether a thread has something happening: an agent working, or one
/// blocked on the owner. Idle, done and failed sessions are quiet.
pub(super) fn is_active(state: crate::model::StatusState) -> bool {
    use crate::model::StatusState;
    match state {
        StatusState::Working | StatusState::Blocked => true,
        StatusState::Idle | StatusState::Done | StatusState::Error => false,
    }
}

impl Floor {
    /// Workers whose latest session, on one of this factory's threads,
    /// failed: work is stuck until the owner looks.
    pub fn failed(&self) -> Vec<&DashAgentRow> {
        self.workers()
            .into_iter()
            .filter_map(|(_, presence)| match presence {
                Presence::Here(agent) if agent.state == crate::model::StatusState::Error => Some(agent),
                _ => None,
            })
            .collect()
    }
}

/// Where a worker's agent is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence<'a> {
    /// No agent has the worker's name yet.
    NoAgent,
    /// Its latest session is on a thread of another factory, or of none.
    Elsewhere,
    /// Its latest session is on one of this factory's threads.
    Here(&'a DashAgentRow),
}

/// The diagnostics of the last load, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub errors: usize,
    pub unsupported: usize,
    pub notes: usize,
}

#[derive(Debug)]
pub struct Floor {
    pub root: PathBuf,
    /// The last factory that loaded without error; kept while an edit breaks it.
    pub factory: Option<EffectiveFactory>,
    pub health: Health,
    pub store: DashboardData,
    /// The thread the conversation panes show.
    pub focus: Option<String>,
    pub failure: Option<String>,
    /// `Some` while the owner types a new ask.
    pub ask: Option<AskDraft>,
    /// Why the last ask could not start. Stays until the owner sends another
    /// ask or closes the box, so a failed ask is never lost silently.
    pub ask_error: Option<String>,
    /// When the store was last read (Unix seconds), to tell recent asks from old threads.
    pub now: i64,
    /// The factory's ledger of asks, as last read.
    pub line: axel_line::State,
    /// Why the owner's last command on an ask was refused; shown until the next key.
    pub owner_error: Option<String>,
    /// An ask `x` was pressed on once; a second `x` drops it.
    pub pending_drop: Option<axel_line::AskId>,
    selected: usize,
}

impl Floor {
    pub fn new(root: PathBuf, focus: Option<String>) -> Floor {
        Floor { root, factory: None, health: Health::default(), store: DashboardData::default(), focus, failure: None, ask: None, ask_error: None, now: 0, line: axel_line::State::default(), owner_error: None, pending_drop: None, selected: 0 }
    }

    pub fn apply(&mut self, event: FloorEvent) {
        match event {
            FloorEvent::Factory(loaded) => {
                let count = |s: Severity| loaded.diagnostics.iter().filter(|d| d.severity == s).count();
                self.health = Health { errors: count(Severity::Error), unsupported: count(Severity::Unsupported), notes: count(Severity::Note) };
                if let Some(factory) = loaded.factory {
                    self.factory = Some(factory);
                }
                self.failure = None;
            }
            FloorEvent::Store { data, now } => {
                self.store = *data;
                self.now = now;
                self.failure = None;
            }
            FloorEvent::Line(line) => self.line = *line,
            FloorEvent::Failed(message) => self.failure = Some(message),
        }
        let rows = self.rows().len();
        self.selected = self.selected.min(rows.saturating_sub(1));
    }

    /// The factory's repositories as the suffix of a repository key
    /// (`host/owner/name`): `/owner/name`, lower case.
    fn repo_suffixes(&self) -> Vec<String> {
        let Some(factory) = &self.factory else { return Vec::new() };
        factory.repositories.iter().map(|r| format!("/{}/{}", r.owner, r.name).to_ascii_lowercase()).collect()
    }

    /// Every thread, open or settled, that works in one of the factory's repositories.
    fn factory_threads(&self) -> BTreeSet<&str> {
        let suffixes = self.repo_suffixes();
        let ours = |t: &&ThreadRow| t.repo_keys.iter().any(|k| suffixes.iter().any(|s| k.to_ascii_lowercase().ends_with(s.as_str())));
        self.store.threads.iter().filter(ours).map(|t| t.id.as_str()).collect()
    }

    /// Questions and permissions waiting on the owner in the factory's threads.
    pub fn requests(&self) -> Vec<&RequestRow> {
        let threads = self.factory_threads();
        self.store.requests.iter().filter(|r| r.thread_id.as_deref().is_some_and(|t| threads.contains(t))).collect()
    }

    pub(super) fn open_threads(&self) -> Vec<&ThreadRow> {
        let threads = self.factory_threads();
        self.store.threads.iter().filter(|t| !t.settled && threads.contains(t.id.as_str())).collect()
    }

    /// Each worker, in the factory's order, with where its agent is.
    pub fn workers(&self) -> Vec<(&axel_factory::Worker, Presence<'_>)> {
        let Some(factory) = &self.factory else { return Vec::new() };
        let threads = self.factory_threads();
        let presence = |name: &str| match self.store.agents.iter().find(|a| a.name == name) {
            None => Presence::NoAgent,
            Some(agent) if agent.thread_id.as_deref().is_some_and(|t| threads.contains(t)) => Presence::Here(agent),
            Some(_) => Presence::Elsewhere,
        };
        factory.workers.iter().map(|w| (w, presence(&w.name))).collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self.requests().iter().map(|r| Row::Request(r.id.clone())).collect();
        rows.extend(self.asks().iter().map(|a| Row::Ask(a.id)));
        rows.extend(self.untracked().iter().take(WORK_ROWS_MAX).map(|t| Row::Untracked(t.id.clone())));
        rows.extend(self.workers().iter().map(|(w, _)| Row::Worker(w.name.clone())));
        rows
    }

    pub fn selected(&self) -> Option<Row> {
        self.rows().into_iter().nth(self.selected)
    }

    /// The thread a row stands for, if it has one.
    pub fn thread_of(&self, row: &Row) -> Option<String> {
        match row {
            Row::Request(id) => self.store.requests.iter().find(|r| &r.id == id)?.thread_id.clone(),
            Row::Ask(id) => self.line.ask(*id)?.threads.first().cloned(),
            Row::Untracked(id) => Some(id.clone()),
            Row::Worker(name) => match self.workers().into_iter().find(|(w, _)| &w.name == name)?.1 {
                Presence::Here(agent) => agent.thread_id.clone(),
                Presence::NoAgent | Presence::Elsewhere => None,
            },
        }
    }

    /// The repository (`owner/name`) the ask being typed is for.
    pub fn ask_repo(&self) -> Option<String> {
        let draft = self.ask.as_ref()?;
        let repository = self.factory.as_ref()?.repositories.get(draft.repo)?;
        Some(repository.key())
    }

    /// The host started the ask on `thread`: show it beside the floor.
    pub fn started(&mut self, thread: String) {
        self.focus = Some(thread);
        self.ask_error = None;
    }

    /// The host could not start the ask: open the box again with its text,
    /// and say why, so nothing typed is lost.
    pub fn ask_failed(&mut self, repo: &str, text: &str, error: String) {
        let index = self.factory.as_ref().and_then(|f| f.repositories.iter().position(|r| r.key() == repo)).unwrap_or(0);
        self.ask = Some(AskDraft { input: crate::input::TextInput::with_text(text), repo: index });
        self.ask_error = Some(error);
    }

    fn handle_ask_key(&mut self, key: KeyEvent) -> FloorAction {
        let repositories = self.factory.as_ref().map_or(0, |f| f.repositories.len());
        let Some(draft) = self.ask.as_mut() else { return FloorAction::Nothing };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.ask = None;
                self.ask_error = None;
            }
            KeyCode::Char('c') if ctrl => {
                self.ask = None;
                self.ask_error = None;
            }
            KeyCode::Tab if repositories > 0 => draft.repo = (draft.repo + 1) % repositories,
            KeyCode::Enter if !draft.input.text().trim().is_empty() => {
                let text = draft.input.text().trim().to_string();
                let Some(repo) = self.ask_repo() else { return FloorAction::Nothing };
                self.ask = None;
                return FloorAction::Ask { repo, text };
            }
            KeyCode::Backspace => draft.input.backspace(),
            KeyCode::Left => draft.input.left(),
            KeyCode::Right => draft.input.right(),
            KeyCode::Char(c) if !ctrl => draft.input.insert_char(c),
            _ => {}
        }
        FloorAction::Nothing
    }

    /// `c`, `x`, `r` and `t` on the selected row: the owner's commands on asks.
    fn owner_key(&mut self, key: char) -> Option<FloorAction> {
        use axel_line::Command;
        let row = self.selected()?;
        let drop_armed = self.pending_drop.take();
        match (key, row) {
            ('c', Row::Ask(ask)) => Some(FloorAction::Owner(Command::Close { ask })),
            ('r', Row::Ask(ask)) => Some(FloorAction::Owner(Command::Reopen { ask, note: String::new() })),
            ('x', Row::Ask(ask)) if drop_armed == Some(ask) => Some(FloorAction::Owner(Command::Drop { ask, reason: String::new() })),
            ('x', Row::Ask(ask)) => {
                self.pending_drop = Some(ask);
                Some(FloorAction::Nothing)
            }
            ('t', Row::Untracked(id)) => {
                let thread = self.store.threads.iter().find(|t| t.id == id)?;
                let repo = self.repo_of(thread)?;
                Some(FloorAction::Owner(Command::Create { text: thread.title.clone(), repo, thread: Some(id) }))
            }
            _ => None,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FloorAction {
        if self.ask.is_some() {
            return self.handle_ask_key(key);
        }
        self.owner_error = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let KeyCode::Char(c @ ('c' | 'x' | 'r' | 't')) = key.code
            && !ctrl
        {
            return self.owner_key(c).unwrap_or(FloorAction::Nothing);
        }
        self.pending_drop = None;
        let rows = self.rows().len();
        match key.code {
            KeyCode::Char('n') => {
                // An ask needs a repository to work in.
                if self.factory.as_ref().is_some_and(|f| !f.repositories.is_empty()) {
                    self.ask = Some(AskDraft::default());
                }
                FloorAction::Nothing
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => FloorAction::Quit,
            KeyCode::Char('q') | KeyCode::Esc => FloorAction::Quit,
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(rows.saturating_sub(1));
                FloorAction::Nothing
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                FloorAction::Nothing
            }
            KeyCode::Enter => {
                let Some(thread) = self.selected().and_then(|row| self.thread_of(&row)) else { return FloorAction::Nothing };
                self.focus = Some(thread.clone());
                FloorAction::Focus(thread)
            }
            _ => FloorAction::Nothing,
        }
    }
}

#[cfg(test)]
mod tests;
