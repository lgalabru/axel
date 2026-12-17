//! The ledger's types and bounds. Closed sets are enums; strings appear only
//! for text people and models write, each bounded.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Asks in one ledger over its life. A busy owner makes tens a day; this is
/// years of them. Past it, creating is refused (rotating a ledger is a
/// deliberate change, not a silent one).
pub const ASKS_MAX: u32 = 4096;

/// Commands in one ledger over its life: about sixteen per ask at the bound.
pub const COMMANDS_MAX: u64 = 65_536;

/// Bytes in an ask's text: equal to `axel-swarm`'s `REQUEST_BYTES_MAX`.
pub const ASK_TEXT_BYTES_MAX: usize = 16 * 1024;

/// Bytes in one note or summary. A stage report longer than this belongs in
/// the thread, referenced from the note.
pub const NOTE_BYTES_MAX: usize = 4 * 1024;

/// Bytes in a stage name or a repository key (`owner/name`).
pub const NAME_BYTES_MAX: usize = 128;

/// Bytes in a thread id or a request key (thread ids are 64 hex characters).
pub const ID_BYTES_MAX: usize = 128;

/// Threads one ask may span: its own, and a few the foreman or owner attach.
pub const THREADS_PER_ASK_MAX: usize = 16;

/// Notes kept on an ask, newest last. The journal keeps every one; the ask
/// carries the recent ones the floor and the foreman read.
pub const NOTES_KEPT: usize = 16;

/// An ask's number in its ledger, from 1, in the order asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AskId(pub u32);

impl std::fmt::Display for AskId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Who issues a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "actor", rename_all = "snake_case")]
pub enum Actor {
    /// The owner: the floor, or the CLI.
    Owner,
    /// A session of the factory's foreman, on `thread`.
    Foreman { thread: String },
}

impl Actor {
    pub fn is_owner(&self) -> bool {
        matches!(self, Actor::Owner)
    }
}

/// Where an ask stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskStatus {
    /// Asked; no stage started yet.
    Queued,
    /// A worker is on its stage.
    Running,
    /// Its stage waits on the owner (a gate, a question).
    Waiting,
    /// The foreman reports it done; the owner has not closed it yet.
    Done,
    /// The owner closed it: read and accepted. Terminal.
    Closed,
    /// The owner dropped it. Terminal.
    Dropped,
}

impl AskStatus {
    pub fn is_terminal(self) -> bool {
        match self {
            AskStatus::Closed | AskStatus::Dropped => true,
            AskStatus::Queued | AskStatus::Running | AskStatus::Waiting | AskStatus::Done => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AskStatus::Queued => "queued",
            AskStatus::Running => "running",
            AskStatus::Waiting => "waiting",
            AskStatus::Done => "done",
            AskStatus::Closed => "closed",
            AskStatus::Dropped => "dropped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub at_ms: i64,
    pub by_owner: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub id: AskId,
    /// The owner's words, verbatim.
    pub text: String,
    /// `owner/name`, one of the factory's repositories.
    pub repo: String,
    pub status: AskStatus,
    /// The stage it is on, or was last on.
    pub stage: Option<String>,
    /// The threads it spans; the first is its own.
    pub threads: Vec<String>,
    /// The most recent notes, newest last, at most `NOTES_KEPT`.
    pub notes: Vec<Note>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// What the ledger checks commands against. Written by the owner when the
/// floor opens (it follows the factory as it changes); replay does not
/// re-check against it, since a command was valid when it was accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The factory's handle.
    pub factory: String,
    /// The foreman agent's public key: only its sessions act as foreman.
    pub foreman: String,
    /// `owner/name` of each repository an ask may be for.
    pub repositories: BTreeSet<String>,
    /// The blueprint's stage names; empty when the factory has no blueprint,
    /// and then any short stage name is accepted.
    pub stages: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Owner: a new ask, queued, optionally with its thread.
    Create { text: String, repo: String, thread: Option<String> },
    /// Foreman: the ask enters `stage`, running, or waiting on the owner.
    Stage { ask: AskId, stage: String, waiting: bool, note: String },
    /// Foreman: the ask is done; `summary` says what was delivered.
    Finish { ask: AskId, summary: String },
    /// Owner or foreman: a note on an open ask.
    Note { ask: AskId, text: String },
    /// Owner or foreman: another thread this ask spans.
    Attach { ask: AskId, thread: String },
    /// Owner: a done ask is read and accepted.
    Close { ask: AskId },
    /// Owner: stop an open ask.
    Drop { ask: AskId, reason: String },
    /// Owner: a done ask needs more; back to queued.
    Reopen { ask: AskId, note: String },
}

/// What an accepted command did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "receipt", content = "ask", rename_all = "snake_case")]
pub enum Receipt {
    Created(AskId),
    Updated(AskId),
}

/// Every ask, in order: `asks[i].id == AskId(i + 1)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub asks: Vec<Ask>,
}

impl State {
    pub fn ask(&self, id: AskId) -> Option<&Ask> {
        let index = usize::try_from(id.0).ok()?.checked_sub(1)?;
        self.asks.get(index)
    }

    /// The asks not yet closed or dropped, in the order asked.
    pub fn open(&self) -> impl Iterator<Item = &Ask> {
        self.asks.iter().filter(|a| !a.status.is_terminal())
    }

    /// The ask a thread belongs to, if any.
    pub fn ask_of_thread(&self, thread: &str) -> Option<&Ask> {
        self.asks.iter().find(|a| a.threads.iter().any(|t| t == thread))
    }
}
