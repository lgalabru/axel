//! The floor fed scripted events, with no store, no files changing and no
//! terminal: what it shows and what keys make it do.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

/// The store's clock in these tests; threads default to `updated_at` 0, a long time before.
const NOW: i64 = 10 * RECENT_SECS;
use crate::model::{DashAgentRow, DashboardData, RequestKind, RequestRow, StatusState, ThreadRow};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../factory/tests/fixtures/warp").join(name)
}

/// Warp's default factory: workers `foreman`, `researcher` and `task-worker`.
fn factory_event() -> FloorEvent {
    FloorEvent::Factory(Box::new(axel_factory::load(&fixture("warp-default-blueprint"))))
}

fn agent(name: &str, state: StatusState, thread: Option<&str>) -> DashAgentRow {
    DashAgentRow {
        name: name.into(),
        state,
        thread_id: thread.map(String::from),
        thread_title: thread.map(|t| format!("title of {t}")),
        spark: vec![0, 1, 4, 2],
        ..DashAgentRow::default()
    }
}

fn request(id: &str, from: &str, thread: &str) -> RequestRow {
    RequestRow {
        id: id.into(),
        from_pubkey: String::new(),
        agent_name: from.into(),
        kind: RequestKind::Question,
        content: "keep the old flag?".into(),
        thread_id: Some(thread.into()),
        session_id: None,
        thread_title: None,
        created_at: 0,
    }
}

/// A thread in `repo` (`owner/name`), with these agents on it.
fn thread(id: &str, repo: &str, agents: &[&str], state: StatusState) -> ThreadRow {
    ThreadRow {
        id: id.into(),
        title: format!("title of {id}"),
        state,
        agents: agents.iter().map(|a| (a.to_string(), None)).collect(),
        repo_keys: vec![format!("github.com/{repo}")],
        ..ThreadRow::default()
    }
}

fn store_event() -> FloorEvent {
    FloorEvent::Store { data: Box::new(DashboardData {
        threads: vec![
            thread("t-work", "Acme/API-Service", &["task-worker"], StatusState::Working),
            // The same shared agent, on another factory's repository.
            thread("t-other", "lgalabru/luthor", &["foreman", "task-worker"], StatusState::Working),
            ThreadRow { settled: true, ..thread("t-done", "acme/api-service", &["task-worker"], StatusState::Done) },
        ],
        agents: vec![
            agent("foreman", StatusState::Working, Some("t-other")),
            agent("task-worker", StatusState::Working, Some("t-work")),
        ],
        requests: vec![request("r1", "task-worker", "t-work"), request("r2", "task-worker", "t-other")],
        ..DashboardData::default()
    }), now: NOW }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn loaded_floor() -> Floor {
    let mut floor = Floor::new(PathBuf::from("/f"), None);
    floor.apply(factory_event());
    floor.apply(store_event());
    floor
}

#[test]
fn threads_belong_to_the_factory_by_repository_not_by_agent() {
    let floor = loaded_floor();
    let requests: Vec<&str> = floor.requests().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(requests, ["r1"], "the same worker's question on another repository is not this factory's");
    let work: Vec<&str> = floor.untracked().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["t-work"], "another repository and a settled thread are left out; case does not matter");
    let workers: Vec<(&str, &str)> = floor
        .workers()
        .iter()
        .map(|(w, p)| {
            let place = match p {
                Presence::NoAgent => "none",
                Presence::Elsewhere => "elsewhere",
                Presence::Here(_) => "here",
            };
            (w.name.as_str(), place)
        })
        .collect();
    assert_eq!(workers, [("foreman", "elsewhere"), ("researcher", "none"), ("task-worker", "here")]);
}

#[test]
fn quiet_threads_are_counted_not_listed() {
    let mut floor = loaded_floor();
    let threads = vec![
        thread("t-live", "acme/api-service", &[], StatusState::Blocked),
        thread("t-idle", "acme/api-service", &[], StatusState::Idle),
        thread("t-failed", "acme/api-service", &[], StatusState::Error),
    ];
    floor.apply(FloorEvent::Store { data: Box::new(DashboardData { threads, ..DashboardData::default() }), now: NOW });
    let work: Vec<&str> = floor.untracked().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["t-live"]);
    assert_eq!(floor.quiet(), 2);
}

#[test]
fn work_rows_are_capped_and_the_rest_counted() {
    let mut floor = loaded_floor();
    let many: Vec<ThreadRow> =
        (0..WORK_ROWS_MAX + 5).map(|i| thread(&format!("t{i}"), "acme/api-service", &[], StatusState::Working)).collect();
    floor.apply(FloorEvent::Store { data: Box::new(DashboardData { threads: many, ..DashboardData::default() }), now: NOW });
    assert_eq!(floor.untracked().len(), WORK_ROWS_MAX + 5);
    let work_rows = floor.rows().iter().filter(|r| matches!(r, Row::Untracked(_))).count();
    assert_eq!(work_rows, WORK_ROWS_MAX);
    assert!(screen(&floor, 0, 100, 60).contains("+5"), "the hidden ones are counted");
}

#[test]
fn rows_run_requests_then_asks_then_untracked_then_workers() {
    let floor = loaded_floor();
    assert_eq!(
        floor.rows(),
        vec![
            Row::Request("r1".into()),
            Row::Untracked("t-work".into()),
            Row::Worker("foreman".into()),
            Row::Worker("researcher".into()),
            Row::Worker("task-worker".into()),
        ]
    );
}

#[test]
fn enter_focuses_the_selected_row_s_thread() {
    let mut floor = loaded_floor();
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Focus("t-work".into()), "the question's thread");
    floor.handle_key(key(KeyCode::Down));
    floor.handle_key(key(KeyCode::Down));
    assert_eq!(floor.selected(), Some(Row::Worker("foreman".into())));
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Nothing, "a worker busy elsewhere has no thread here");
    assert_eq!(floor.focus.as_deref(), Some("t-work"), "the focus stays");
}

#[test]
fn selection_stays_within_the_rows() {
    let mut floor = loaded_floor();
    for _ in 0..20 {
        floor.handle_key(key(KeyCode::Down));
    }
    assert_eq!(floor.selected(), Some(Row::Worker("task-worker".into())));
    for _ in 0..20 {
        floor.handle_key(key(KeyCode::Up));
    }
    assert_eq!(floor.selected(), Some(Row::Request("r1".into())));
    floor.apply(FloorEvent::Store { data: Box::default(), now: NOW });
    assert!(floor.selected().is_some_and(|r| matches!(r, Row::Worker(_))), "rows shrank; selection follows");
}

#[test]
fn a_broken_edit_keeps_the_last_good_factory() {
    let mut floor = loaded_floor();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("factory.yaml"), "schemaVersion: \"0.2.0\"\nname: [").unwrap();
    floor.apply(FloorEvent::Factory(Box::new(axel_factory::load(directory.path()))));
    assert!(floor.health.errors > 0);
    assert_eq!(floor.factory.as_ref().unwrap().name, "warp-default-blueprint");
}

#[test]
fn a_failure_shows_until_the_next_good_read() {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Failed("database is locked".into()));
    assert_eq!(floor.failure.as_deref(), Some("database is locked"));
    floor.apply(store_event());
    assert_eq!(floor.failure, None);
}

#[test]
fn q_esc_and_ctrl_c_quit() {
    for event in [key(KeyCode::Char('q')), key(KeyCode::Esc), KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)] {
        assert_eq!(loaded_floor().handle_key(event), FloorAction::Quit);
    }
}

fn screen(floor: &Floor, tick: u64, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render(f, floor, tick)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect()
}

#[test]
fn the_screen_shows_the_sections_and_a_spinning_worker() {
    let floor = loaded_floor();
    let first = screen(&floor, 0, 110, 60);
    assert!(first.contains("◆ warp-default-blueprint"), "{first}");
    assert!(first.contains("@task-worker"), "{first}");
    assert!(first.contains("★ foreman"), "{first}");
    assert!(!first.contains("t-other"), "another repository's thread is not drawn: {first}");
    assert!(first.contains("▶ start"), "the blueprint is drawn: {first}");
    let later = screen(&floor, 1, 110, 60);
    assert_ne!(first, later, "a working agent's spinner moves with the tick");
}

#[test]
fn spark_scales_to_the_peak() {
    assert_eq!(view_spark(&[0, 0]), "");
    assert_eq!(view_spark(&[0, 7]), "▁█");
    assert_eq!(view_spark(&(0..20).collect::<Vec<u64>>()).chars().count(), 10, "the last ten cells");
}

fn view_spark(series: &[u64]) -> String {
    super::view::spark(series)
}


#[test]
fn quiet_things_are_dim_and_live_things_are_not() {
    let floor = loaded_floor();
    let mut terminal = Terminal::new(TestBackend::new(110, 60)).unwrap();
    terminal.draw(|f| render(f, &floor, 0)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let find = |needle: &str| {
        (0..60u16).find_map(|y| {
            let row: String = (0..110u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
            row.find(needle).map(|byte| (row[..byte].chars().count() as u16, y))
        })
    };
    let dim_at = |(x, y): (u16, u16)| buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM);
    let start = find("▶ start").expect("the blueprint is drawn");
    assert!(dim_at(start), "a blueprint with no run is dim");
    let elsewhere = find("foreman").expect("the foreman row");
    assert!(dim_at(elsewhere), "a worker busy elsewhere is dim");
    let working = find("task-worker").expect("the working worker");
    assert!(!dim_at(working), "a working worker is bright");
}


fn type_text(floor: &mut Floor, text: &str) {
    for c in text.chars() {
        floor.handle_key(key(KeyCode::Char(c)));
    }
}

#[test]
fn n_types_an_ask_and_enter_hands_it_over() {
    let mut floor = loaded_floor();
    assert_eq!(floor.handle_key(key(KeyCode::Char('n'))), FloorAction::Nothing);
    assert!(floor.ask.is_some());
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Nothing, "an empty ask is not sent");
    type_text(&mut floor, "add a quote cache");
    assert_eq!(floor.handle_key(key(KeyCode::Char('q'))), FloorAction::Nothing, "q types while asking; it does not quit");
    floor.handle_key(key(KeyCode::Backspace));
    let action = floor.handle_key(key(KeyCode::Enter));
    assert_eq!(action, FloorAction::Ask { repo: "acme/api-service".into(), text: "add a quote cache".into() });
    assert!(floor.ask.is_none(), "the draft closes once sent");
}

#[test]
fn esc_cancels_an_ask_and_tab_cycles_repositories() {
    let mut floor = loaded_floor();
    floor.handle_key(key(KeyCode::Char('n')));
    floor.handle_key(key(KeyCode::Tab));
    assert_eq!(floor.ask_repo().as_deref(), Some("acme/api-service"), "one repository: tab stays on it");
    type_text(&mut floor, "nope");
    floor.handle_key(key(KeyCode::Esc));
    assert!(floor.ask.is_none());
    assert_eq!(floor.handle_key(key(KeyCode::Char('q'))), FloorAction::Quit, "keys act on the floor again");
}

#[test]
fn starting_an_ask_focuses_its_thread() {
    let mut floor = loaded_floor();
    floor.ask_failed("acme/api-service", "x", "earlier failure".into());
    floor.started("t-new".into());
    assert_eq!(floor.focus.as_deref(), Some("t-new"));
    assert_eq!(floor.ask_error, None);
}

#[test]
fn a_failed_ask_keeps_its_text_and_its_reason_until_dismissed() {
    let mut floor = loaded_floor();
    floor.ask_failed("acme/api-service", "100x more arbs", "no local checkout".into());
    assert_eq!(floor.ask.as_ref().map(|d| d.input.text()).as_deref(), Some("100x more arbs"), "nothing typed is lost");
    floor.apply(store_event());
    assert_eq!(floor.ask_error.as_deref(), Some("no local checkout"), "a store refresh does not wipe it");
    assert!(screen(&floor, 0, 110, 40).contains("no local checkout"));
    floor.handle_key(key(KeyCode::Esc));
    assert!(floor.ask.is_none() && floor.ask_error.is_none());
}

#[test]
fn recently_quiet_untracked_threads_stay_listed_after_live_ones() {
    let mut floor = loaded_floor();
    let at = |id: &str, state, updated_at| ThreadRow { updated_at, ..thread(id, "acme/api-service", &[], state) };
    let threads = vec![
        at("old-done", StatusState::Done, NOW - RECENT_SECS - 1),
        at("done-1h", StatusState::Done, NOW - 3600),
        at("live", StatusState::Working, NOW - 9000),
        at("idle-5m", StatusState::Idle, NOW - 300),
    ];
    floor.apply(FloorEvent::Store { data: Box::new(DashboardData { threads, ..DashboardData::default() }), now: NOW });
    let work: Vec<&str> = floor.untracked().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["live", "idle-5m", "done-1h"], "live first, then the recent ones newest first");
    assert_eq!(floor.quiet(), 1, "only the day-old one is counted as quiet");
    assert!(screen(&floor, 0, 110, 40).contains("1h ago"));
}

#[test]
fn a_failed_worker_on_this_factory_is_red_and_counted() {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Store { data: Box::new(DashboardData {
        threads: vec![thread("t-work", "acme/api-service", &["task-worker"], StatusState::Error)],
        agents: vec![agent("task-worker", StatusState::Error, Some("t-work")), agent("foreman", StatusState::Error, Some("elsewhere"))],
        ..DashboardData::default()
    }), now: NOW });
    let failed: Vec<&str> = floor.failed().iter().map(|a| a.name.as_str()).collect();
    assert_eq!(failed, ["task-worker"], "a failure on another factory's thread is not this floor's");
    let text = screen(&floor, 0, 110, 40);
    assert!(text.contains("✗ 1 failed"), "{text}");
    let mut terminal = Terminal::new(TestBackend::new(110, 40)).unwrap();
    terminal.draw(|f| render(f, &floor, 0)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let (x, y) = (0..40u16)
        .find_map(|y| {
            let row: String = (0..110u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
            row.find("task-worker").map(|byte| (row[..byte].chars().count() as u16, y))
        })
        .unwrap();
    assert!(!buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM), "a failed worker is not dimmed");
}






// --- the assembly line ----------------------------------------------------------

use axel_line::{Actor, AskId, AskStatus, Command};

fn line_config() -> axel_line::Config {
    axel_line::Config {
        factory: "acme".into(),
        foreman: "FOREMAN".into(),
        repositories: std::collections::BTreeSet::from(["acme/api-service".to_string()]),
        stages: std::collections::BTreeSet::new(),
    }
}

/// A ledger with one ask per `(thread, status, stage)`, in order.
fn ledger(asks: &[(&str, AskStatus, Option<&str>)]) -> axel_line::State {
    let mut state = axel_line::State::default();
    let config = line_config();
    for (n, (thread, status, stage)) in asks.iter().enumerate() {
        let id = AskId(n as u32 + 1);
        let create = Command::Create { text: format!("ask on {thread}"), repo: "acme/api-service".into(), thread: Some(thread.to_string()) };
        axel_line::apply(&mut state, Some(&config), &Actor::Owner, &create, 1).unwrap();
        let foreman = Actor::Foreman { thread: thread.to_string() };
        if let Some(stage) = stage {
            let waiting = *status == AskStatus::Waiting;
            let command = Command::Stage { ask: id, stage: stage.to_string(), waiting, note: String::new() };
            axel_line::apply(&mut state, Some(&config), &foreman, &command, 2).unwrap();
        }
        if matches!(status, AskStatus::Done | AskStatus::Closed) {
            axel_line::apply(&mut state, Some(&config), &foreman, &Command::Finish { ask: id, summary: "delivered".into() }, 3).unwrap();
        }
        if *status == AskStatus::Closed {
            axel_line::apply(&mut state, Some(&config), &Actor::Owner, &Command::Close { ask: id }, 4).unwrap();
        }
    }
    state
}

fn floor_with_line(asks: &[(&str, AskStatus, Option<&str>)]) -> Floor {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Line(Box::new(ledger(asks))));
    floor
}

fn select(floor: &mut Floor, row: Row) {
    for _ in 0..64 {
        if floor.selected() == Some(row.clone()) {
            return;
        }
        floor.handle_key(key(KeyCode::Down));
    }
    panic!("no row {row:?} in {:?}", floor.rows());
}

#[test]
fn asks_are_listed_by_what_needs_the_owner_first() {
    let floor = floor_with_line(&[
        ("q1", AskStatus::Queued, None),
        ("r1", AskStatus::Running, Some("triage")),
        ("d1", AskStatus::Done, Some("review")),
        ("w1", AskStatus::Waiting, Some("spec")),
        ("c1", AskStatus::Closed, Some("review")),
    ]);
    let order: Vec<u32> = floor.asks().iter().map(|a| a.id.0).collect();
    assert_eq!(order, [4, 3, 2, 1], "waiting, done, running, queued; closed is not listed");
    assert_eq!(floor.finished_asks(), 1);
}

#[test]
fn a_tracked_thread_leaves_not_tracked_and_an_ask_focuses_its_thread() {
    let mut floor = floor_with_line(&[("t-work", AskStatus::Running, Some("triage"))]);
    assert!(floor.untracked().is_empty(), "t-work belongs to ask #1");
    select(&mut floor, Row::Ask(AskId(1)));
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Focus("t-work".into()));
}

#[test]
fn c_closes_r_reopens_and_x_drops_only_when_pressed_twice() {
    let mut floor = floor_with_line(&[("t-work", AskStatus::Done, Some("review"))]);
    select(&mut floor, Row::Ask(AskId(1)));
    assert_eq!(floor.handle_key(key(KeyCode::Char('c'))), FloorAction::Owner(Command::Close { ask: AskId(1) }));
    assert_eq!(floor.handle_key(key(KeyCode::Char('r'))), FloorAction::Owner(Command::Reopen { ask: AskId(1), note: String::new() }));
    assert_eq!(floor.handle_key(key(KeyCode::Char('x'))), FloorAction::Nothing, "the first x only arms");
    assert_eq!(floor.pending_drop, Some(AskId(1)));
    assert_eq!(floor.handle_key(key(KeyCode::Char('x'))), FloorAction::Owner(Command::Drop { ask: AskId(1), reason: String::new() }));
    floor.handle_key(key(KeyCode::Char('x')));
    floor.handle_key(key(KeyCode::Up));
    assert_eq!(floor.pending_drop, None, "any other key disarms it");
}

#[test]
fn t_tracks_an_untracked_thread_in_its_repository() {
    let mut floor = loaded_floor();
    select(&mut floor, Row::Untracked("t-work".into()));
    let action = floor.handle_key(key(KeyCode::Char('t')));
    let create = Command::Create { text: "title of t-work".into(), repo: "acme/api-service".into(), thread: Some("t-work".into()) };
    assert_eq!(action, FloorAction::Owner(create));
    select(&mut floor, Row::Worker("foreman".into()));
    assert_eq!(floor.handle_key(key(KeyCode::Char('t'))), FloorAction::Nothing, "t on a worker does nothing");
}

#[test]
fn an_owner_refusal_shows_until_the_next_key() {
    let mut floor = loaded_floor();
    floor.owner_error = Some("only a done ask closes".into());
    assert!(screen(&floor, 0, 110, 40).contains("only a done ask closes"));
    floor.handle_key(key(KeyCode::Down));
    assert_eq!(floor.owner_error, None);
}

#[test]
fn stages_are_marked_from_the_asks_on_them() {
    use super::blueprint::StageMark;
    let floor = floor_with_line(&[
        ("q1", AskStatus::Queued, None),
        ("r1", AskStatus::Running, Some("review")),
        ("w1", AskStatus::Waiting, Some("review")),
        ("d1", AskStatus::Done, Some("triage")),
    ]);
    let drawn = floor.factory.as_ref().unwrap().blueprint.as_ref().unwrap();
    let mut marks: Vec<(String, StageMark)> = floor.stage_marks().iter().map(|(s, m, _)| (drawn.stage(*s).name.clone(), *m)).collect();
    marks.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(marks, [("review".to_string(), StageMark::Waiting), ("triage".to_string(), StageMark::Done)], "waiting beats running on one stage");
}

#[test]
fn a_running_ask_whose_thread_failed_marks_its_stage_failed() {
    use super::blueprint::StageMark;
    let mut floor = floor_with_line(&[("t-work", AskStatus::Running, Some("review"))]);
    let threads = vec![thread("t-work", "acme/api-service", &["task-worker"], StatusState::Error)];
    floor.apply(FloorEvent::Store { data: Box::new(DashboardData { threads, ..DashboardData::default() }), now: NOW });
    assert_eq!(floor.stage_marks()[0].1, StageMark::Failed);
}

#[test]
fn the_screen_shows_the_ledger_and_lights_the_running_stage() {
    let floor = floor_with_line(&[("t-work", AskStatus::Running, Some("review")), ("t-done", AskStatus::Done, Some("triage"))]);
    let text = screen(&floor, 0, 120, 80);
    assert!(text.contains("ASKS  2"), "{text}");
    assert!(text.contains("#1"), "{text}");
    assert!(text.contains("ready for you"), "{text}");
    assert!(text.contains("1 running"), "{text}");
    let mut terminal = Terminal::new(TestBackend::new(120, 80)).unwrap();
    terminal.draw(|f| render(f, &floor, 3)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let row_of = |needle: &str| -> (String, u16) {
        (0..80u16)
            .find_map(|y| {
                let row: String = (0..120u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
                row.contains(needle).then_some((row, y))
            })
            .unwrap_or_else(|| panic!("no row with {needle}"))
    };
    let (review, y) = row_of(" review  task-worker");
    assert!(review.contains(super::blueprint::SPINNER[3]), "the running stage spins: {review}");
    let x = review[..review.find("review").unwrap()].chars().count() as u16;
    assert!(!buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM));
    let (spec, y) = row_of(" spec  task-worker");
    let x = spec[..spec.find("spec").unwrap()].chars().count() as u16;
    assert!(buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM), "a stage no ask is on stays dim");
}
