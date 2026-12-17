//! The rules: who may move an ask, from where to where. `apply` checks a
//! command whole before it changes anything, so a refusal leaves the state
//! as it was.

use crate::types::*;
use crate::{Error, refuse};

/// Applies `command` by `actor` at `at_ms`. `config` is `Some` for a new
/// command and `None` on replay: membership in the factory's repositories and
/// stages was checked when the command was accepted and is not checked again,
/// so a renamed stage cannot make an old journal unreadable. Every other rule
/// holds on replay too.
pub fn apply(state: &mut State, config: Option<&Config>, actor: &Actor, command: &Command, at_ms: i64) -> Result<Receipt, Error> {
    check(state, config, actor, command)?;
    let receipt = change(state, actor, command, at_ms);
    assert_holds(state);
    Ok(receipt)
}

fn check(state: &State, config: Option<&Config>, actor: &Actor, command: &Command) -> Result<(), Error> {
    match command {
        Command::Create { text, repo, thread } => {
            owner_only(actor, "create an ask")?;
            text_within(text, ASK_TEXT_BYTES_MAX, "the ask's text")?;
            name_within(repo, "the repository")?;
            if let Some(config) = config
                && !config.repositories.contains(repo)
            {
                return refuse(format!("{repo} is not one of the factory's repositories"));
            }
            if let Some(thread) = thread {
                thread_free(state, thread)?;
            }
            if state.asks.len() as u32 >= ASKS_MAX {
                return refuse(format!("the ledger holds ASKS_MAX = {ASKS_MAX} asks"));
            }
            Ok(())
        }
        Command::Stage { ask, stage, note, .. } => {
            let ask = movable(state, actor, *ask)?;
            foreman_only(actor, "move an ask through stages")?;
            if ask.status == AskStatus::Done {
                return refuse(format!("ask {} is done; the owner reopens it before it moves again", ask.id));
            }
            name_within(stage, "the stage")?;
            if let Some(config) = config
                && !config.stages.is_empty()
                && !config.stages.contains(stage)
            {
                return refuse(format!("{stage} is not a stage of the blueprint"));
            }
            bytes_within(note, NOTE_BYTES_MAX, "the note")
        }
        Command::Finish { ask, summary } => {
            let ask = movable(state, actor, *ask)?;
            foreman_only(actor, "report an ask done")?;
            if ask.status == AskStatus::Done {
                return refuse(format!("ask {} is already done", ask.id));
            }
            text_within(summary, NOTE_BYTES_MAX, "the summary")
        }
        Command::Note { ask, text } => {
            movable(state, actor, *ask)?;
            text_within(text, NOTE_BYTES_MAX, "the note")
        }
        Command::Attach { ask, thread } => {
            let ask = movable(state, actor, *ask)?;
            if ask.threads.len() >= THREADS_PER_ASK_MAX {
                return refuse(format!("ask {} spans THREADS_PER_ASK_MAX = {THREADS_PER_ASK_MAX} threads", ask.id));
            }
            thread_free(state, thread)
        }
        Command::Close { ask } => {
            owner_only(actor, "close an ask")?;
            let ask = existing(state, *ask)?;
            if ask.status != AskStatus::Done {
                return refuse(format!("ask {} is {}; only a done ask closes (drop it instead)", ask.id, ask.status.as_str()));
            }
            Ok(())
        }
        Command::Drop { ask, reason } => {
            owner_only(actor, "drop an ask")?;
            let ask = existing(state, *ask)?;
            if ask.status.is_terminal() {
                return refuse(format!("ask {} is already {}", ask.id, ask.status.as_str()));
            }
            bytes_within(reason, NOTE_BYTES_MAX, "the reason")
        }
        Command::Reopen { ask, note } => {
            owner_only(actor, "reopen an ask")?;
            let ask = existing(state, *ask)?;
            if ask.status != AskStatus::Done {
                return refuse(format!("ask {} is {}; only a done ask reopens", ask.id, ask.status.as_str()));
            }
            bytes_within(note, NOTE_BYTES_MAX, "the note")
        }
    }
}

/// Makes the checked change. Cannot fail: `check` has passed.
fn change(state: &mut State, actor: &Actor, command: &Command, at_ms: i64) -> Receipt {
    let by_owner = actor.is_owner();
    match command {
        Command::Create { text, repo, thread } => {
            let id = AskId(u32::try_from(state.asks.len() + 1).expect("asks are bounded by ASKS_MAX"));
            state.asks.push(Ask {
                id,
                text: text.clone(),
                repo: repo.clone(),
                status: AskStatus::Queued,
                stage: None,
                threads: thread.iter().cloned().collect(),
                notes: Vec::new(),
                created_at_ms: at_ms,
                updated_at_ms: at_ms,
            });
            Receipt::Created(id)
        }
        Command::Stage { ask, stage, waiting, note } => {
            let entry = ask_mut(state, *ask);
            entry.status = if *waiting { AskStatus::Waiting } else { AskStatus::Running };
            entry.stage = Some(stage.clone());
            push_note(entry, at_ms, by_owner, note);
            touch(entry, at_ms)
        }
        Command::Finish { ask, summary } => {
            let entry = ask_mut(state, *ask);
            entry.status = AskStatus::Done;
            push_note(entry, at_ms, by_owner, summary);
            touch(entry, at_ms)
        }
        Command::Note { ask, text } => {
            let entry = ask_mut(state, *ask);
            push_note(entry, at_ms, by_owner, text);
            touch(entry, at_ms)
        }
        Command::Attach { ask, thread } => {
            let entry = ask_mut(state, *ask);
            entry.threads.push(thread.clone());
            touch(entry, at_ms)
        }
        Command::Close { ask } => {
            let entry = ask_mut(state, *ask);
            entry.status = AskStatus::Closed;
            touch(entry, at_ms)
        }
        Command::Drop { ask, reason } => {
            let entry = ask_mut(state, *ask);
            entry.status = AskStatus::Dropped;
            push_note(entry, at_ms, by_owner, reason);
            touch(entry, at_ms)
        }
        Command::Reopen { ask, note } => {
            let entry = ask_mut(state, *ask);
            entry.status = AskStatus::Queued;
            push_note(entry, at_ms, by_owner, note);
            touch(entry, at_ms)
        }
    }
}

fn ask_mut(state: &mut State, id: AskId) -> &mut Ask {
    let index = usize::try_from(id.0).expect("checked").checked_sub(1).expect("checked: ids start at 1");
    &mut state.asks[index]
}

fn push_note(ask: &mut Ask, at_ms: i64, by_owner: bool, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    ask.notes.push(Note { at_ms, by_owner, text: text.to_string() });
    if ask.notes.len() > NOTES_KEPT {
        // The journal keeps every note; the ask carries the recent window.
        ask.notes.remove(0);
    }
}

fn touch(ask: &mut Ask, at_ms: i64) -> Receipt {
    // A clock that steps back must not make an ask look older than it is.
    ask.updated_at_ms = ask.updated_at_ms.max(at_ms);
    Receipt::Updated(ask.id)
}

/// The invariants every state holds.
fn assert_holds(state: &State) {
    assert!(state.asks.len() as u32 <= ASKS_MAX, "asks stay within ASKS_MAX");
    for (index, ask) in state.asks.iter().enumerate() {
        assert_eq!(ask.id.0 as usize, index + 1, "ask ids are dense from 1");
        assert!(ask.notes.len() <= NOTES_KEPT, "notes stay within NOTES_KEPT");
        assert!(ask.threads.len() <= THREADS_PER_ASK_MAX, "threads stay within THREADS_PER_ASK_MAX");
        assert!(ask.updated_at_ms >= ask.created_at_ms, "an ask is never updated before it was created");
    }
}

fn existing(state: &State, id: AskId) -> Result<&Ask, Error> {
    match state.ask(id) {
        Some(ask) => Ok(ask),
        None => refuse(format!("there is no ask {id}")),
    }
}

/// An ask the actor may change: it exists, it is not closed or dropped, and
/// a foreman session may touch it only from one of the ask's own threads.
fn movable<'a>(state: &'a State, actor: &Actor, id: AskId) -> Result<&'a Ask, Error> {
    let ask = existing(state, id)?;
    if ask.status.is_terminal() {
        return refuse(format!("ask {id} is {}", ask.status.as_str()));
    }
    if let Actor::Foreman { thread } = actor
        && !ask.threads.iter().any(|t| t == thread)
    {
        return refuse(format!("ask {id} is not on this thread; a foreman session moves only its own ask"));
    }
    Ok(ask)
}

fn owner_only(actor: &Actor, what: &str) -> Result<(), Error> {
    if actor.is_owner() { Ok(()) } else { refuse(format!("only the owner may {what}")) }
}

fn foreman_only(actor: &Actor, what: &str) -> Result<(), Error> {
    if actor.is_owner() { refuse(format!("only the foreman may {what}")) } else { Ok(()) }
}

fn thread_free(state: &State, thread: &str) -> Result<(), Error> {
    if thread.is_empty() || thread.len() > ID_BYTES_MAX || !thread.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return refuse("a thread id is 1 to 128 letters, digits, - or _");
    }
    if let Some(ask) = state.ask_of_thread(thread) {
        return refuse(format!("that thread already belongs to ask {}", ask.id));
    }
    Ok(())
}

fn text_within(text: &str, max: usize, what: &str) -> Result<(), Error> {
    if text.trim().is_empty() {
        return refuse(format!("{what} is empty"));
    }
    bytes_within(text, max, what)
}

fn bytes_within(text: &str, max: usize, what: &str) -> Result<(), Error> {
    if text.len() > max { refuse(format!("{what} is longer than {max} bytes")) } else { Ok(()) }
}

fn name_within(name: &str, what: &str) -> Result<(), Error> {
    if name.trim().is_empty() || name.len() > NAME_BYTES_MAX || name.contains(char::is_control) {
        return refuse(format!("{what} must be 1 to {NAME_BYTES_MAX} bytes of plain text"));
    }
    Ok(())
}
