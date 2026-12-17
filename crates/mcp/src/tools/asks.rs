//! `ask_list` and `ask_update`: the factory's ledger of asks, for its foreman
//! (RFD 0011, "The assembly line"). Every session of the foreman reads the
//! same ledger, so any of them can say where any ask stands; each moves only
//! the ask its own thread belongs to. The ledger, not this module, decides
//! what is allowed: this only finds it, names the caller, and reports.

use std::path::{Path, PathBuf};

use axel_line::{Actor, AskId, AskStatus, Command, Ledger, State};
use rmcp::model::CallToolResult;
use rmcp::schemars;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Characters of an ask's text shown in a list; the full text is in its
/// thread and in `ask_update`'s view of the one ask.
const LIST_TEXT_CHARS: usize = 300;

/// Closed and dropped asks listed after the open ones, newest first.
const LIST_CLOSED_MAX: usize = 10;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListParams {
    #[schemars(description = "The factory's handle, as in its kickoff (e.g. \"machine-trading\")")]
    pub factory: String,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// The ask enters `stage` and a worker is on it.
    Stage,
    /// The ask's stage waits on the owner (a gate, a question).
    Wait,
    /// The ask is done; `note` says what was delivered.
    Finish,
    /// A note only.
    Note,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateParams {
    #[schemars(description = "The factory's handle")]
    pub factory: String,
    #[schemars(description = "The ask's number, from ask_list or your kickoff")]
    pub ask: u32,
    #[schemars(description = "stage (a worker starts a stage), wait (it waits on the owner), finish (done), or note")]
    pub action: Action,
    #[schemars(description = "For stage and wait: the blueprint stage's name")]
    #[serde(default)]
    pub stage: Option<String>,
    #[schemars(description = "What happened, in a sentence or two; for finish, what was delivered")]
    #[serde(default)]
    pub note: String,
}

/// Who calls, from where: what the server knows from its environment.
pub struct Caller<'a> {
    pub home: &'a Path,
    /// `$AXEL_AGENT`: the calling agent's public key; `None` for the owner.
    pub agent: Option<&'a str>,
    /// `$AXEL_THREAD`.
    pub thread: Option<&'a str>,
    pub now_ms: i64,
}

pub fn list(params: ListParams, caller: &Caller) -> Result<CallToolResult, rmcp::ErrorData> {
    let mut ledger = match open(&params.factory, caller) {
        Ok(ledger) => ledger,
        Err(message) => return Ok(super::tool_error(message)),
    };
    match ledger.state() {
        Ok(state) => super::json_success(&listing(state, caller.thread)),
        Err(error) => Ok(super::tool_error(error.to_string())),
    }
}

pub fn update(params: UpdateParams, caller: &Caller) -> Result<CallToolResult, rmcp::ErrorData> {
    let mut ledger = match open(&params.factory, caller) {
        Ok(ledger) => ledger,
        Err(message) => return Ok(super::tool_error(message)),
    };
    let Some(thread) = caller.thread else {
        return Ok(super::tool_error("no $AXEL_THREAD: ask_update is called from a foreman session on an ask's thread"));
    };
    let ask = AskId(params.ask);
    let command = match (params.action, params.stage) {
        (Action::Stage | Action::Wait, None) => return Ok(super::tool_error("stage and wait need the stage's name")),
        (Action::Stage, Some(stage)) => Command::Stage { ask, stage, waiting: false, note: params.note },
        (Action::Wait, Some(stage)) => Command::Stage { ask, stage, waiting: true, note: params.note },
        (Action::Finish, _) => Command::Finish { ask, summary: params.note },
        (Action::Note, _) => Command::Note { ask, text: params.note },
    };
    let actor = Actor::Foreman { thread: thread.to_string() };
    // Unique per call: two updates in one millisecond from one server must not
    // share a key, or the ledger would take the second for a retry of the first.
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let request = format!("tool-{}-{}-{call}", caller.now_ms, std::process::id());
    match ledger.execute(&request, &actor, &command, caller.now_ms) {
        Ok(_) => {
            let state = ledger.state().map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?;
            let entry = state.ask(ask).expect("an accepted update names an existing ask");
            super::json_success(&View::of(entry, Some(thread), usize::MAX))
        }
        Err(error) => Ok(super::tool_error(error.to_string())),
    }
}

/// Opens the factory's ledger and checks that the caller is its foreman.
fn open(factory: &str, caller: &Caller) -> Result<Ledger, String> {
    let valid = !factory.is_empty()
        && factory.len() <= 64
        && factory.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Err(format!("{factory:?} is not a factory handle (letters, digits, - and _)"));
    }
    let ledger = Ledger::open_existing(&axel_line::ledger_path(caller.home, factory)).map_err(|e| e.to_string())?;
    match caller.agent {
        Some(agent) if agent == ledger.config().foreman => Ok(ledger),
        Some(_) => Err(format!("only the {factory} factory's foreman uses its ledger")),
        None => Err("the owner moves asks from the floor, not through this tool".into()),
    }
}

/// Axel's home, as the store finds it: `$AXEL_HOME`, else `~/.axel`.
pub fn axel_home() -> PathBuf {
    if let Some(home) = std::env::var_os("AXEL_HOME") {
        return PathBuf::from(home);
    }
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(".axel")
}

#[derive(Serialize)]
struct Listing {
    /// The ask your thread belongs to, if any.
    yours: Option<u32>,
    open: Vec<View>,
    recently_closed: Vec<View>,
}

#[derive(Serialize)]
struct View {
    ask: u32,
    status: &'static str,
    stage: Option<String>,
    repo: String,
    text: String,
    threads: Vec<String>,
    last_note: Option<String>,
    on_your_thread: bool,
}

impl View {
    fn of(ask: &axel_line::Ask, thread: Option<&str>, text_chars: usize) -> View {
        View {
            ask: ask.id.0,
            status: ask.status.as_str(),
            stage: ask.stage.clone(),
            repo: ask.repo.clone(),
            text: ask.text.chars().take(text_chars).collect(),
            threads: ask.threads.clone(),
            last_note: ask.notes.last().map(|n| n.text.clone()),
            on_your_thread: thread.is_some_and(|t| ask.threads.iter().any(|x| x == t)),
        }
    }
}

fn listing(state: &State, thread: Option<&str>) -> Listing {
    let open = state.open().map(|a| View::of(a, thread, LIST_TEXT_CHARS)).collect();
    let mut closed: Vec<&axel_line::Ask> = state.asks.iter().filter(|a| a.status.is_terminal()).collect();
    closed.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
    let recently_closed = closed.into_iter().take(LIST_CLOSED_MAX).map(|a| View::of(a, thread, LIST_TEXT_CHARS)).collect();
    let yours = thread.and_then(|t| state.ask_of_thread(t)).filter(|a| a.status != AskStatus::Closed).map(|a| a.id.0);
    Listing { yours, open, recently_closed }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axel_line::{Config, Receipt};

    use super::*;

    const FOREMAN: &str = "FOREMAN-PK";

    fn ledger_with_two_asks(home: &Path) {
        let config = Config {
            factory: "mt".into(),
            foreman: FOREMAN.into(),
            repositories: BTreeSet::from(["lgalabru/luthor".to_string()]),
            stages: BTreeSet::from(["triage".to_string()]),
        };
        let mut ledger = Ledger::open(&axel_line::ledger_path(home, "mt"), &config).unwrap();
        for (n, thread) in ["t1", "t2"].iter().enumerate() {
            let create = Command::Create { text: format!("ask {n}"), repo: "lgalabru/luthor".into(), thread: Some(thread.to_string()) };
            assert!(matches!(ledger.execute(&format!("c{n}"), &Actor::Owner, &create, 1).unwrap(), Receipt::Created(_)));
        }
    }

    fn caller<'a>(home: &'a Path, agent: Option<&'a str>, thread: Option<&'a str>) -> Caller<'a> {
        Caller { home, agent, thread, now_ms: 5 }
    }

    fn text(result: &CallToolResult) -> String {
        result.content[0].as_text().unwrap().text.clone()
    }

    #[test]
    fn the_foreman_lists_every_ask_and_learns_which_is_its_own() {
        let home = tempfile::tempdir().unwrap();
        ledger_with_two_asks(home.path());
        let result = list(ListParams { factory: "mt".into() }, &caller(home.path(), Some(FOREMAN), Some("t2"))).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text(&result)).unwrap();
        assert_eq!(json["yours"], 2);
        assert_eq!(json["open"].as_array().unwrap().len(), 2, "every session sees every ask");
    }

    #[test]
    fn the_foreman_moves_its_own_ask_and_a_refusal_comes_back_as_text() {
        let home = tempfile::tempdir().unwrap();
        ledger_with_two_asks(home.path());
        let from_t1 = caller(home.path(), Some(FOREMAN), Some("t1"));
        let stage = |ask, stage: &str| UpdateParams { factory: "mt".into(), ask, action: Action::Stage, stage: Some(stage.into()), note: String::new() };
        let ok = update(stage(1, "triage"), &from_t1).unwrap();
        assert_ne!(ok.is_error, Some(true), "{}", text(&ok));
        assert!(text(&ok).contains("\"running\""));
        let other = update(stage(2, "triage"), &from_t1).unwrap();
        assert_eq!(other.is_error, Some(true));
        assert!(text(&other).contains("not on this thread"));
        let unknown = update(stage(1, "deploy"), &from_t1).unwrap();
        assert!(text(&unknown).contains("not a stage"));
        let missing = UpdateParams { factory: "mt".into(), ask: 1, action: Action::Wait, stage: None, note: String::new() };
        assert!(text(&update(missing, &from_t1).unwrap()).contains("need the stage"));
    }

    #[test]
    fn only_the_factory_s_foreman_uses_its_ledger() {
        let home = tempfile::tempdir().unwrap();
        ledger_with_two_asks(home.path());
        let params = || ListParams { factory: "mt".into() };
        assert!(text(&list(params(), &caller(home.path(), Some("DEV-PK"), Some("t1"))).unwrap()).contains("only the mt factory's foreman"));
        assert!(text(&list(params(), &caller(home.path(), None, None)).unwrap()).contains("from the floor"));
        let traversal = ListParams { factory: "../etc".into() };
        assert!(text(&list(traversal, &caller(home.path(), Some(FOREMAN), None)).unwrap()).contains("not a factory handle"));
        let absent = ListParams { factory: "nope".into() };
        assert!(text(&list(absent, &caller(home.path(), Some(FOREMAN), None)).unwrap()).contains("no ledger"));
    }
}
