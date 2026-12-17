//! The factory's assembly line (RFD 0011, "The assembly line"): every ask the
//! owner makes is a record that code keeps, not something a foreman has to
//! remember. One ledger per factory holds them, each with its exact text,
//! its repository, its stage, its status and its threads.
//!
//! Who may move what is fixed here, in a pure reducer: the owner creates,
//! closes, drops and reopens asks; the foreman (any of its sessions) moves an
//! ask it is working on through stages and reports it done. A session of the
//! foreman may move only an ask its own thread belongs to. Every command is
//! journaled with a request key, replayed to rebuild the state, and refused
//! whole when it breaks a rule: nothing half-applies.

mod journal;
mod reducer;
mod types;

pub use journal::{Ledger, ledger_path};
pub use reducer::apply;
pub use types::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The command breaks a rule; nothing changed. The text says which, for
    /// the actor to correct (a foreman reads it as a tool result).
    #[error("refused: {0}")]
    Refused(String),
    #[error("the ledger is corrupt: {0}")]
    Corrupt(String),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub(crate) fn refuse<T>(reason: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(reason.into()))
}

#[cfg(test)]
mod tests;
