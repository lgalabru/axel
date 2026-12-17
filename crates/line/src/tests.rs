//! Deterministic tests: a fixed clock, temporary journals, no network.

use std::collections::BTreeSet;

use crate::*;

const T: i64 = 1_000;
const THREAD: &str = "thread-a";

fn config() -> Config {
    Config {
        factory: "machine-trading".into(),
        foreman: "FOREMAN-PK".into(),
        repositories: BTreeSet::from(["lgalabru/machine-trading".to_string(), "lgalabru/luthor".to_string()]),
        stages: BTreeSet::from(["triage".to_string(), "review".to_string()]),
    }
}

fn foreman(thread: &str) -> Actor {
    Actor::Foreman { thread: thread.into() }
}

fn create(thread: Option<&str>) -> Command {
    Command::Create { text: "add pagination".into(), repo: "lgalabru/luthor".into(), thread: thread.map(String::from) }
}

fn stage(ask: u32, name: &str, waiting: bool) -> Command {
    Command::Stage { ask: AskId(ask), stage: name.into(), waiting, note: String::new() }
}

/// A state with one ask on `THREAD`.
fn one_ask() -> State {
    let mut state = State::default();
    assert_eq!(apply(&mut state, Some(&config()), &Actor::Owner, &create(Some(THREAD)), T).unwrap(), Receipt::Created(AskId(1)));
    state
}

fn refused(state: &State, actor: &Actor, command: &Command) -> String {
    let mut copy = state.clone();
    match apply(&mut copy, Some(&config()), actor, command, T + 1) {
        Err(Error::Refused(reason)) => {
            assert_eq!(&copy, state, "a refused command changes nothing");
            reason
        }
        other => panic!("expected a refusal for {command:?}, got {other:?}"),
    }
}

fn ok(state: &mut State, actor: &Actor, command: &Command, at: i64) {
    apply(state, Some(&config()), actor, command, at).unwrap_or_else(|e| panic!("{command:?}: {e}"));
}

// --- the life of an ask -----------------------------------------------------

#[test]
fn an_ask_moves_from_queued_to_closed() {
    let mut state = one_ask();
    let ask = state.ask(AskId(1)).unwrap();
    assert_eq!((ask.status, ask.stage.as_deref(), ask.threads.as_slice()), (AskStatus::Queued, None, [THREAD.to_string()].as_slice()));
    ok(&mut state, &foreman(THREAD), &stage(1, "triage", false), T + 1);
    assert_eq!(state.ask(AskId(1)).unwrap().status, AskStatus::Running);
    ok(&mut state, &foreman(THREAD), &stage(1, "review", true), T + 2);
    let ask = state.ask(AskId(1)).unwrap();
    assert_eq!((ask.status, ask.stage.as_deref()), (AskStatus::Waiting, Some("review")));
    ok(&mut state, &foreman(THREAD), &Command::Finish { ask: AskId(1), summary: "PR #12".into() }, T + 3);
    assert_eq!(state.ask(AskId(1)).unwrap().status, AskStatus::Done);
    assert_eq!(state.ask(AskId(1)).unwrap().stage.as_deref(), Some("review"), "a done ask remembers its last stage");
    ok(&mut state, &Actor::Owner, &Command::Close { ask: AskId(1) }, T + 4);
    let ask = state.ask(AskId(1)).unwrap();
    assert_eq!((ask.status, ask.updated_at_ms), (AskStatus::Closed, T + 4));
    assert_eq!(state.open().count(), 0);
}

#[test]
fn a_done_ask_reopens_and_moves_again() {
    let mut state = one_ask();
    ok(&mut state, &foreman(THREAD), &Command::Finish { ask: AskId(1), summary: "answered".into() }, T + 1);
    assert!(refused(&state, &foreman(THREAD), &stage(1, "triage", false)).contains("reopens"));
    ok(&mut state, &Actor::Owner, &Command::Reopen { ask: AskId(1), note: "also the docs".into() }, T + 2);
    assert_eq!(state.ask(AskId(1)).unwrap().status, AskStatus::Queued);
    ok(&mut state, &foreman(THREAD), &stage(1, "triage", false), T + 3);
}

#[test]
fn ids_are_dense_and_in_order() {
    let mut state = State::default();
    for (n, thread) in ["t1", "t2", "t3"].iter().enumerate() {
        let receipt = apply(&mut state, Some(&config()), &Actor::Owner, &create(Some(thread)), T).unwrap();
        assert_eq!(receipt, Receipt::Created(AskId(n as u32 + 1)));
    }
    assert_eq!(state.ask_of_thread("t2").unwrap().id, AskId(2));
    assert!(state.ask(AskId(0)).is_none() && state.ask(AskId(4)).is_none());
}

// --- who may do what --------------------------------------------------------

#[test]
fn the_owner_creates_closes_drops_and_reopens_and_the_foreman_does_not() {
    let state = one_ask();
    for command in [
        create(None),
        Command::Close { ask: AskId(1) },
        Command::Drop { ask: AskId(1), reason: String::new() },
        Command::Reopen { ask: AskId(1), note: String::new() },
    ] {
        assert!(refused(&state, &foreman(THREAD), &command).contains("only the owner"), "{command:?}");
    }
}

#[test]
fn the_foreman_moves_stages_and_finishes_and_the_owner_does_not() {
    let state = one_ask();
    assert!(refused(&state, &Actor::Owner, &stage(1, "triage", false)).contains("only the foreman"));
    assert!(refused(&state, &Actor::Owner, &Command::Finish { ask: AskId(1), summary: "x".into() }).contains("only the foreman"));
}

#[test]
fn a_foreman_session_moves_only_the_ask_of_its_thread() {
    let state = one_ask();
    let reason = refused(&state, &foreman("thread-b"), &stage(1, "triage", false));
    assert!(reason.contains("not on this thread"), "{reason}");
    refused(&state, &foreman("thread-b"), &Command::Note { ask: AskId(1), text: "hi".into() });
}

#[test]
fn notes_and_attachments_come_from_either_side() {
    let mut state = one_ask();
    ok(&mut state, &Actor::Owner, &Command::Note { ask: AskId(1), text: "from the owner".into() }, T + 1);
    ok(&mut state, &foreman(THREAD), &Command::Note { ask: AskId(1), text: "from the foreman".into() }, T + 2);
    let notes = &state.ask(AskId(1)).unwrap().notes;
    assert_eq!((notes[0].by_owner, notes[1].by_owner), (true, false));
    ok(&mut state, &foreman(THREAD), &Command::Attach { ask: AskId(1), thread: "child".into() }, T + 3);
    ok(&mut state, &Actor::Owner, &Command::Attach { ask: AskId(1), thread: "other".into() }, T + 4);
    assert_eq!(state.ask(AskId(1)).unwrap().threads.len(), 3);
}

// --- the transitions that are refused -----------------------------------------

#[test]
fn a_closed_or_dropped_ask_accepts_nothing() {
    let mut closed = one_ask();
    ok(&mut closed, &foreman(THREAD), &Command::Finish { ask: AskId(1), summary: "x".into() }, T + 1);
    ok(&mut closed, &Actor::Owner, &Command::Close { ask: AskId(1) }, T + 2);
    let mut dropped = one_ask();
    ok(&mut dropped, &Actor::Owner, &Command::Drop { ask: AskId(1), reason: "not needed".into() }, T + 1);
    for state in [&closed, &dropped] {
        for (actor, command) in [
            (foreman(THREAD), stage(1, "triage", false)),
            (foreman(THREAD), Command::Finish { ask: AskId(1), summary: "x".into() }),
            (foreman(THREAD), Command::Note { ask: AskId(1), text: "x".into() }),
            (Actor::Owner, Command::Attach { ask: AskId(1), thread: "z".into() }),
            (Actor::Owner, Command::Close { ask: AskId(1) }),
            (Actor::Owner, Command::Drop { ask: AskId(1), reason: String::new() }),
            (Actor::Owner, Command::Reopen { ask: AskId(1), note: String::new() }),
        ] {
            refused(state, &actor, &command);
        }
    }
}

#[test]
fn only_a_done_ask_closes_or_reopens_and_finishing_twice_is_refused() {
    let mut state = one_ask();
    assert!(refused(&state, &Actor::Owner, &Command::Close { ask: AskId(1) }).contains("only a done ask closes"));
    assert!(refused(&state, &Actor::Owner, &Command::Reopen { ask: AskId(1), note: String::new() }).contains("only a done ask reopens"));
    ok(&mut state, &foreman(THREAD), &Command::Finish { ask: AskId(1), summary: "x".into() }, T + 1);
    assert!(refused(&state, &foreman(THREAD), &Command::Finish { ask: AskId(1), summary: "y".into() }).contains("already done"));
}

#[test]
fn stages_and_repositories_come_from_the_factory() {
    let state = one_ask();
    assert!(refused(&state, &foreman(THREAD), &stage(1, "deploy", false)).contains("not a stage"));
    let wrong = Command::Create { text: "x".into(), repo: "someone/else".into(), thread: None };
    assert!(refused(&state, &Actor::Owner, &wrong).contains("not one of the factory's repositories"));
    // Without a blueprint, any short stage name goes.
    let mut free = state.clone();
    let open = Config { stages: BTreeSet::new(), ..config() };
    apply(&mut free, Some(&open), &foreman(THREAD), &stage(1, "anything", false), T + 1).unwrap();
}

#[test]
fn replay_does_not_recheck_factory_membership_but_keeps_every_other_rule() {
    let mut state = one_ask();
    // Accepted earlier under a blueprint that had "deploy"; replayed after it was renamed.
    apply(&mut state, None, &foreman(THREAD), &stage(1, "deploy", false), T + 1).unwrap();
    assert!(matches!(apply(&mut state.clone(), None, &Actor::Owner, &stage(1, "deploy", false), T + 2), Err(Error::Refused(_))));
}

#[test]
fn a_thread_belongs_to_one_ask() {
    let mut state = one_ask();
    assert!(refused(&state, &Actor::Owner, &create(Some(THREAD))).contains("already belongs to ask #1"));
    ok(&mut state, &Actor::Owner, &create(Some("thread-b")), T + 1);
    assert!(refused(&state, &Actor::Owner, &Command::Attach { ask: AskId(2), thread: THREAD.into() }).contains("already belongs"));
    assert!(refused(&state, &Actor::Owner, &create(Some("../etc"))).contains("thread id"));
}

#[test]
fn unknown_asks_are_refused() {
    let state = one_ask();
    assert!(refused(&state, &Actor::Owner, &Command::Close { ask: AskId(9) }).contains("no ask #9"));
    refused(&state, &foreman(THREAD), &stage(0, "triage", false));
}

// --- bounds: at the limit is accepted, past it refused -------------------------

#[test]
fn ask_text_is_bounded() {
    let state = State::default();
    let at = Command::Create { text: "x".repeat(ASK_TEXT_BYTES_MAX), repo: "lgalabru/luthor".into(), thread: None };
    apply(&mut state.clone(), Some(&config()), &Actor::Owner, &at, T).unwrap();
    let past = Command::Create { text: "x".repeat(ASK_TEXT_BYTES_MAX + 1), repo: "lgalabru/luthor".into(), thread: None };
    assert!(refused(&state, &Actor::Owner, &past).contains("longer than"));
    let empty = Command::Create { text: "  ".into(), repo: "lgalabru/luthor".into(), thread: None };
    assert!(refused(&state, &Actor::Owner, &empty).contains("empty"));
}

#[test]
fn notes_are_bounded_and_the_window_keeps_the_newest() {
    let mut state = one_ask();
    let at = Command::Note { ask: AskId(1), text: "n".repeat(NOTE_BYTES_MAX) };
    ok(&mut state, &Actor::Owner, &at, T + 1);
    let past = Command::Note { ask: AskId(1), text: "n".repeat(NOTE_BYTES_MAX + 1) };
    refused(&state, &Actor::Owner, &past);
    for n in 0..NOTES_KEPT + 3 {
        ok(&mut state, &Actor::Owner, &Command::Note { ask: AskId(1), text: format!("note {n}") }, T + 2 + n as i64);
    }
    let notes = &state.ask(AskId(1)).unwrap().notes;
    assert_eq!(notes.len(), NOTES_KEPT);
    assert_eq!(notes.last().unwrap().text, format!("note {}", NOTES_KEPT + 2), "newest last");
}

#[test]
fn threads_per_ask_are_bounded() {
    let mut state = one_ask();
    for n in 1..THREADS_PER_ASK_MAX {
        ok(&mut state, &Actor::Owner, &Command::Attach { ask: AskId(1), thread: format!("extra-{n}") }, T + 1);
    }
    assert_eq!(state.ask(AskId(1)).unwrap().threads.len(), THREADS_PER_ASK_MAX);
    assert!(refused(&state, &Actor::Owner, &Command::Attach { ask: AskId(1), thread: "one-more".into() }).contains("THREADS_PER_ASK_MAX"));
}

#[test]
fn asks_are_bounded() {
    let mut state = State::default();
    for _ in 0..ASKS_MAX {
        ok(&mut state, &Actor::Owner, &create(None), T);
    }
    assert!(refused(&state, &Actor::Owner, &create(None)).contains("ASKS_MAX"));
}

#[test]
fn a_clock_that_steps_back_never_makes_an_ask_older() {
    let mut state = one_ask();
    ok(&mut state, &Actor::Owner, &Command::Note { ask: AskId(1), text: "later".into() }, T + 100);
    ok(&mut state, &Actor::Owner, &Command::Note { ask: AskId(1), text: "skewed".into() }, T + 50);
    assert_eq!(state.ask(AskId(1)).unwrap().updated_at_ms, T + 100);
}

// --- the journal ---------------------------------------------------------------

fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    ledger_path(dir.path(), "machine-trading")
}

#[test]
fn the_ledger_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    ledger.execute("r1", &Actor::Owner, &create(Some(THREAD)), T).unwrap();
    ledger.execute("r2", &foreman(THREAD), &stage(1, "triage", false), T + 1).unwrap();
    let before = ledger.state().unwrap().clone();
    drop(ledger);
    let mut again = Ledger::open_existing(&path(&dir)).unwrap();
    assert_eq!(again.state().unwrap(), &before);
    assert_eq!(again.config(), &config(), "the config is recorded for the foreman's tools");
}

#[test]
fn a_repeated_request_key_returns_the_first_receipt_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    let first = ledger.execute("same", &Actor::Owner, &create(Some(THREAD)), T).unwrap();
    let again = ledger.execute("same", &Actor::Owner, &create(Some(THREAD)), T + 9).unwrap();
    assert_eq!(first, again);
    assert_eq!(ledger.state().unwrap().asks.len(), 1);
    let other = ledger.execute("same", &Actor::Owner, &create(None), T);
    assert!(matches!(other, Err(Error::Refused(r)) if r.contains("different command")));
    assert!(matches!(ledger.execute("", &Actor::Owner, &create(None), T), Err(Error::Refused(_))));
}

#[test]
fn a_refused_command_is_not_journaled() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    assert!(ledger.execute("r1", &foreman(THREAD), &create(None), T).is_err());
    ledger.execute("r1", &Actor::Owner, &create(None), T).unwrap();
    assert_eq!(ledger.state().unwrap().asks.len(), 1, "the refused key was free to use");
}

#[test]
fn two_processes_see_each_other_and_never_collide() {
    let dir = tempfile::tempdir().unwrap();
    let mut floor = Ledger::open(&path(&dir), &config()).unwrap();
    let mut tools = Ledger::open_existing(&path(&dir)).unwrap();
    floor.execute("a", &Actor::Owner, &create(Some("t1")), T).unwrap();
    // The tools' handle is behind; its write catches up first, so ids stay dense.
    assert_eq!(tools.execute("b", &Actor::Owner, &create(Some("t2")), T).unwrap(), Receipt::Created(AskId(2)));
    tools.execute("c", &foreman("t1"), &stage(1, "triage", false), T + 1).unwrap();
    let seen = floor.state().unwrap();
    assert_eq!(seen.asks.len(), 2);
    assert_eq!(seen.ask(AskId(1)).unwrap().status, AskStatus::Running);
}

#[test]
fn opening_a_missing_ledger_for_the_tools_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(Ledger::open_existing(&path(&dir)), Err(Error::Refused(r)) if r.contains("opens the factory's floor")));
}

#[test]
fn a_tampered_journal_is_reported_not_reinterpreted() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    ledger.execute("r1", &Actor::Owner, &create(Some(THREAD)), T).unwrap();
    drop(ledger);
    let db = rusqlite::Connection::open(path(&dir)).unwrap();
    let entry: String = db.query_row("SELECT entry FROM line_commands WHERE sequence = 1", [], |r| r.get(0)).unwrap();
    let forged = entry.replace("\"created\"", "\"updated\"");
    assert_ne!(entry, forged);
    db.execute("UPDATE line_commands SET entry = ?1 WHERE sequence = 1", [&forged]).unwrap();
    assert!(matches!(Ledger::open_existing(&path(&dir)), Err(Error::Corrupt(r)) if r.contains("replays to")));
}

#[test]
fn another_format_is_refused_before_anything_is_read() {
    let dir = tempfile::tempdir().unwrap();
    drop(Ledger::open(&path(&dir), &config()).unwrap());
    let db = rusqlite::Connection::open(path(&dir)).unwrap();
    db.execute("UPDATE line_meta SET value = '99' WHERE key = 'version'", []).unwrap();
    assert!(matches!(Ledger::open_existing(&path(&dir)), Err(Error::Corrupt(r)) if r.contains("format 99")));
}

#[test]
fn the_journal_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    ledger.execute("seed", &Actor::Owner, &create(Some(THREAD)), T).unwrap();
    drop(ledger);
    // Fill the journal to its bound in one transaction (written as the ledger would).
    let mut db = rusqlite::Connection::open(path(&dir)).unwrap();
    let tx = db.transaction().unwrap();
    {
        let mut insert = tx.prepare("INSERT INTO line_commands (sequence, request_id, entry) VALUES (?1, ?2, ?3)").unwrap();
        let entry = r#"{"version":1,"actor":{"actor":"owner"},"command":{"command":"note","ask":1,"text":"n"},"at_ms":1000,"receipt":{"receipt":"updated","ask":1}}"#;
        for sequence in 2..=COMMANDS_MAX as i64 {
            insert.execute(rusqlite::params![sequence, format!("fill-{sequence}"), entry]).unwrap();
        }
    }
    tx.commit().unwrap();
    let mut ledger = Ledger::open(&path(&dir), &config()).unwrap();
    let past = ledger.execute("past", &Actor::Owner, &Command::Note { ask: AskId(1), text: "one more".into() }, T);
    assert!(matches!(past, Err(Error::Refused(r)) if r.contains("COMMANDS_MAX")));
}
