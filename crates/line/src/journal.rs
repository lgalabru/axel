//! The ledger on disk: a SQLite journal of accepted commands, replayed into
//! the state. Several processes share it (the floor, each foreman session's
//! tools), so every write takes an immediate transaction, catches up with
//! what others wrote, applies, and commits; every read catches up first.
//! Replay checks each command's receipt against the one recorded when it was
//! accepted, so a journal that disagrees with the rules is reported, not
//! silently reinterpreted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::reducer::apply;
use crate::types::*;
use crate::{Error, refuse};

/// A writer waits this long for another process's short transaction.
const BUSY_TIMEOUT_MS: u64 = 5_000;

/// The journal's format; a different one is refused before anything is read.
const FORMAT_VERSION: u32 = 1;

/// Where a factory's ledger lives under Axel's home.
pub fn ledger_path(home: &Path, factory: &str) -> PathBuf {
    home.join("line").join(factory).join("ledger.db")
}

#[derive(Serialize, Deserialize)]
struct Entry {
    version: u32,
    actor: Actor,
    command: Command,
    at_ms: i64,
    receipt: Receipt,
}

pub struct Ledger {
    connection: Connection,
    config: Config,
    state: State,
    /// The journal sequence the state includes.
    applied: i64,
}

impl Ledger {
    /// Opens the ledger at `path`, creating it when absent, and records
    /// `config` as what new commands are checked against. The owner's side
    /// (the floor) opens it this way, as the factory changes.
    pub fn open(path: &Path, config: &Config) -> Result<Ledger, Error> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let connection = connect(path)?;
        let body = serde_json::to_string(config)?;
        connection.execute("INSERT OR REPLACE INTO line_meta (key, value) VALUES ('config', ?1)", params![body])?;
        Self::with(connection, config.clone())
    }

    /// Opens an existing ledger with the config recorded in it: the foreman's
    /// tools, which do not load the factory.
    pub fn open_existing(path: &Path) -> Result<Ledger, Error> {
        if !path.exists() {
            return refuse(format!("no ledger at {}: the owner opens the factory's floor once to create it", path.display()));
        }
        let connection = connect(path)?;
        let body: Option<String> =
            connection.query_row("SELECT value FROM line_meta WHERE key = 'config'", [], |r| r.get(0)).optional()?;
        let config = serde_json::from_str(&body.ok_or_else(|| Error::Corrupt("no config recorded".into()))?)?;
        Self::with(connection, config)
    }

    fn with(connection: Connection, config: Config) -> Result<Ledger, Error> {
        let mut ledger = Ledger { connection, config, state: State::default(), applied: 0 };
        ledger.catch_up()?;
        Ok(ledger)
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The state, including what other processes wrote since the last read.
    pub fn state(&mut self) -> Result<&State, Error> {
        self.catch_up()?;
        Ok(&self.state)
    }

    /// Accepts `command` by `actor` under `request_id`, or refuses it whole.
    /// The same request key with the same command returns the first receipt
    /// and changes nothing; with a different command it is refused.
    pub fn execute(&mut self, request_id: &str, actor: &Actor, command: &Command, at_ms: i64) -> Result<Receipt, Error> {
        if request_id.is_empty() || request_id.len() > ID_BYTES_MAX {
            return refuse(format!("a request key is 1 to {ID_BYTES_MAX} bytes"));
        }
        let transaction = self.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, applied) = replay_into(&transaction, self.state.clone(), self.applied)?;
        let earlier: Option<String> = transaction
            .query_row("SELECT entry FROM line_commands WHERE request_id = ?1", params![request_id], |r| r.get(0))
            .optional()?;
        if let Some(earlier) = earlier {
            let entry: Entry = serde_json::from_str(&earlier)?;
            if entry.actor != *actor || entry.command != *command {
                return refuse("that request key was used for a different command");
            }
            self.state = state;
            self.applied = applied;
            return Ok(entry.receipt);
        }
        if applied >= COMMANDS_MAX as i64 {
            return refuse(format!("the ledger holds COMMANDS_MAX = {COMMANDS_MAX} commands"));
        }
        let mut next = state;
        let receipt = apply(&mut next, Some(&self.config), actor, command, at_ms)?;
        let entry = Entry { version: FORMAT_VERSION, actor: actor.clone(), command: command.clone(), at_ms, receipt };
        transaction.execute(
            "INSERT INTO line_commands (sequence, request_id, entry) VALUES (?1, ?2, ?3)",
            params![applied + 1, request_id, serde_json::to_string(&entry)?],
        )?;
        transaction.commit()?;
        self.state = next;
        self.applied = applied + 1;
        Ok(receipt)
    }

    fn catch_up(&mut self) -> Result<(), Error> {
        let (state, applied) = replay_into(&self.connection, std::mem::take(&mut self.state), self.applied)?;
        self.state = state;
        self.applied = applied;
        Ok(())
    }
}

fn connect(path: &Path) -> Result<Connection, Error> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
    connection.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         CREATE TABLE IF NOT EXISTS line_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS line_commands (
             sequence INTEGER PRIMARY KEY NOT NULL,
             request_id TEXT NOT NULL UNIQUE,
             entry TEXT NOT NULL);",
    )?;
    let version: Option<String> =
        connection.query_row("SELECT value FROM line_meta WHERE key = 'version'", [], |r| r.get(0)).optional()?;
    match version {
        None => {
            connection.execute("INSERT INTO line_meta (key, value) VALUES ('version', ?1)", params![FORMAT_VERSION.to_string()])?;
        }
        Some(v) if v == FORMAT_VERSION.to_string() => {}
        Some(v) => return Err(Error::Corrupt(format!("format {v}, this build reads {FORMAT_VERSION}"))),
    }
    Ok(connection)
}

/// Applies the journal past `applied` to `state`. Bounded by `COMMANDS_MAX`.
fn replay_into(connection: &Connection, mut state: State, applied: i64) -> Result<(State, i64), Error> {
    let mut statement =
        connection.prepare("SELECT sequence, entry FROM line_commands WHERE sequence > ?1 ORDER BY sequence LIMIT ?2")?;
    let rows = statement.query_map(params![applied, COMMANDS_MAX as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut last = applied;
    for row in rows {
        let (sequence, body) = row?;
        if sequence != last + 1 {
            return Err(Error::Corrupt(format!("sequence {sequence} follows {last}")));
        }
        let entry: Entry = serde_json::from_str(&body)?;
        if entry.version != FORMAT_VERSION {
            return Err(Error::Corrupt(format!("entry {sequence} has format {}", entry.version)));
        }
        let receipt = apply(&mut state, None, &entry.actor, &entry.command, entry.at_ms)
            .map_err(|error| Error::Corrupt(format!("entry {sequence} no longer applies: {error}")))?;
        // Paired with the receipt recorded at acceptance: replay must agree.
        if receipt != entry.receipt {
            return Err(Error::Corrupt(format!("entry {sequence} replays to {receipt:?}, recorded {:?}", entry.receipt)));
        }
        last = sequence;
    }
    Ok((state, last))
}
