//! Drawing the floor. Only what is happening or waits on the owner is drawn
//! bright: working rows spin, blocked ones show a pause mark. Everything else
//! (quiet threads, idle workers, workers busy elsewhere, a blueprint with no
//! run) is dimmed, so the eye goes straight to what matters.

use axel_i18n::t;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::blueprint::{self, SPINNER, StageMark, bold, dim, fit, gate, good, worker};
use super::{Floor, Presence, Row};
use axel_line::AskStatus;

use crate::model::{RequestKind, StatusState};
use crate::theme;


/// Spark cells per worker: the last ten minutes of the dashboard's series.
const SPARK_CELLS: usize = 10;
const SPARK_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub fn render(frame: &mut Frame, floor: &Floor, tick: u64) {
    let area = frame.area();
    let foot_rows = match (&floor.ask, &floor.ask_error) {
        (Some(_), Some(_)) => 4,
        (Some(_), None) => 3,
        (None, _) => 1,
    };
    let [head, body, foot] = Layout::vertical([Constraint::Length(2), Constraint::Min(1), Constraint::Length(foot_rows)]).areas(area);
    frame.render_widget(Paragraph::new(header(floor, tick)), head);
    let width = usize::from(body.width);
    let mut lines = Vec::new();
    let selected = floor.selected();
    needs_you(&mut lines, floor, selected.as_ref(), width);
    asks(&mut lines, floor, selected.as_ref(), tick, width);
    untracked(&mut lines, floor, selected.as_ref(), tick, width);
    workers(&mut lines, floor, selected.as_ref(), tick, width);
    blueprint_section(&mut lines, floor, tick, width);
    frame.render_widget(Paragraph::new(lines), body);
    if floor.ask.is_some() {
        ask_box(frame, floor, foot);
        return;
    }
    let keys = t!("n new ask · ↑↓ select · enter show in the panes · c close · r reopen · x drop · t track · q quit");
    frame.render_widget(Paragraph::new(Line::from(Span::styled(keys.to_string(), dim()))), foot);
}

/// The new ask being typed: which repository, the text, the keys.
fn ask_box(frame: &mut Frame, floor: &Floor, area: ratatui::layout::Rect) {
    let Some(draft) = &floor.ask else { return };
    let repo = floor.ask_repo().unwrap_or_default();
    let text = draft.input.text();
    let cursor = draft.input.cursor();
    let (before, after): (String, String) = (text.chars().take(cursor).collect(), text.chars().skip(cursor).collect());
    let mut lines = Vec::new();
    if let Some(error) = &floor.ask_error {
        lines.push(Line::from(Span::styled(format!("✗ {}", t!("could not start the ask: {error}", error = error)), theme::danger().add_modifier(Modifier::BOLD))));
    }
    lines.extend([
        Line::from(vec![Span::styled(format!("{}  ", t!("NEW ASK")), accent()), Span::styled(repo, worker().add_modifier(Modifier::BOLD))]),
        Line::from(vec![Span::styled("> ", accent()), Span::raw(before), Span::styled("▍", accent()), Span::raw(after)]),
        Line::from(Span::styled(t!("tab repository · enter hand it to the foreman · esc cancel").to_string(), dim())),
    ]);
    frame.render_widget(Paragraph::new(lines), area);
}

fn spinner(tick: u64) -> &'static str {
    SPINNER[(tick % SPINNER.len() as u64) as usize]
}

fn accent() -> Style {
    theme::accent().add_modifier(Modifier::BOLD)
}

/// The factory, its health, and one line of what is going on right now.
fn header(floor: &Floor, tick: u64) -> Vec<Line<'static>> {
    let Some(factory) = &floor.factory else {
        let text = if floor.health.errors > 0 { t!("the factory has errors: run axel factory check") } else { t!("loading the factory…") };
        return vec![Line::from(vec![Span::styled("◆ ", gate()), Span::raw(text.to_string())])];
    };
    let mut title = vec![Span::styled("◆ ", good()), Span::styled(factory.name.clone(), bold())];
    if factory.handle != factory.name {
        title.push(Span::styled(format!("  @{}", factory.handle), dim()));
    }
    let health = &floor.health;
    if health.errors > 0 {
        title.push(Span::styled(format!("  ✗ {}", t!("{n} errors: showing the last good version", n = health.errors)), theme::danger()));
    } else if health.unsupported > 0 {
        title.push(Span::styled(format!("  ! {}", t!("{n} unsupported", n = health.unsupported)), gate()));
    }
    let count = |status: AskStatus| floor.asks().iter().filter(|a| a.status == status).count();
    let (running, done) = (count(AskStatus::Running), count(AskStatus::Done));
    let waiting = floor.requests().len() + count(AskStatus::Waiting);
    let mut now = Vec::new();
    if running > 0 {
        now.push(Span::styled(format!("  {} {}", spinner(tick), t!("{n} running", n = running)), accent()));
    }
    if waiting > 0 {
        now.push(Span::styled(format!("  ⏸ {}", t!("{n} waiting on you", n = waiting)), gate().add_modifier(Modifier::BOLD)));
    }
    if done > 0 {
        now.push(Span::styled(format!("  ✓ {}", t!("{n} ready for you", n = done)), good().add_modifier(Modifier::BOLD)));
    }
    let failed = floor.failed().len();
    if failed > 0 {
        now.push(Span::styled(format!("  ✗ {}", t!("{n} failed", n = failed)), theme::danger().add_modifier(Modifier::BOLD)));
    }
    if now.is_empty() {
        now.push(Span::styled(format!("  · {}", t!("all quiet")), dim()));
    }
    if let Some(failure) = &floor.failure {
        now.push(Span::styled(format!("  {failure}"), theme::danger()));
    }
    if let Some(error) = &floor.owner_error {
        now.push(Span::styled(format!("  ✗ {error}"), theme::danger().add_modifier(Modifier::BOLD)));
    }
    vec![Line::from(title), Line::from(now)]
}

/// The selection marker, and the name's style when its row is selected.
fn marker(selected: bool) -> Span<'static> {
    if selected { Span::styled("▸ ", accent()) } else { Span::raw("  ") }
}

/// A section heading: bright when it holds something to look at, dim when not.
fn heading(text: String, count: usize, style: Style, note: Option<String>) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{text}  {count}"), if count > 0 { style } else { dim() })];
    if let Some(note) = note {
        spans.push(Span::styled(format!("   {note}"), dim()));
    }
    Line::from(spans)
}

fn needs_you(lines: &mut Vec<Line<'static>>, floor: &Floor, selected: Option<&Row>, width: usize) {
    let requests = floor.requests();
    lines.push(heading(t!("NEEDS YOU").to_string(), requests.len(), gate().add_modifier(Modifier::BOLD), None));
    for request in requests {
        let row = Row::Request(request.id.clone());
        let icon = match request.kind {
            RequestKind::Question => "? ",
            RequestKind::Permission => "⏸ ",
        };
        let text = fit(&request.content, width.saturating_sub(request.agent_name.len() + 10));
        lines.push(Line::from(vec![
            marker(selected == Some(&row)),
            Span::styled(icon, gate()),
            Span::styled(format!("@{}  ", request.agent_name), worker()),
            Span::raw(text),
        ]));
    }
    lines.push(Line::default());
}

/// The ledger: every open ask with its number, status, stage and words.
fn asks(lines: &mut Vec<Line<'static>>, floor: &Floor, selected: Option<&Row>, tick: u64, width: usize) {
    let asks = floor.asks();
    let finished = floor.finished_asks();
    let note = (finished > 0).then(|| t!("{n} closed", n = finished).to_string());
    lines.push(heading(t!("ASKS").to_string(), asks.len(), bold(), note));
    for ask in asks {
        let row = Row::Ask(ask.id);
        let is_selected = selected == Some(&row);
        let (glyph, state, style) = match ask.status {
            AskStatus::Running => (format!("{} ", spinner(tick)), String::new(), accent()),
            AskStatus::Waiting => ("⏸ ".to_string(), t!("waiting on you").to_string(), gate().add_modifier(Modifier::BOLD)),
            AskStatus::Done => ("✓ ".to_string(), t!("ready for you").to_string(), good().add_modifier(Modifier::BOLD)),
            AskStatus::Queued => ("○ ".to_string(), t!("queued").to_string(), dim()),
            AskStatus::Closed | AskStatus::Dropped => continue,
        };
        let stage = ask.stage.clone().unwrap_or_default();
        let mut spans = vec![
            marker(is_selected),
            Span::styled(glyph, style),
            Span::styled(format!("{:<4}", ask.id.to_string()), bold()),
            Span::styled(format!("{stage:<15} "), worker()),
        ];
        if !state.is_empty() {
            spans.push(Span::styled(format!("{state}  "), style));
        }
        spans.push(Span::raw(fit(&ask.text, width.saturating_sub(40))));
        if is_selected {
            let hint = match ask.status {
                AskStatus::Done => t!("c close · r reopen · x drop").to_string(),
                _ if floor.pending_drop == Some(ask.id) => t!("x again to drop").to_string(),
                _ => t!("x drop").to_string(),
            };
            spans.push(Span::styled(format!("   {hint}"), dim()));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::default());
}

/// The factory's threads no ask accounts for: work done off the books.
fn untracked(lines: &mut Vec<Line<'static>>, floor: &Floor, selected: Option<&Row>, tick: u64, width: usize) {
    let rows = floor.untracked();
    let quiet = floor.quiet();
    if rows.is_empty() {
        return;
    }
    let note = (quiet > 0).then(|| t!("{n} quiet", n = quiet).to_string());
    lines.push(heading(t!("NOT TRACKED").to_string(), rows.len(), gate(), note));
    let hidden = rows.len().saturating_sub(super::WORK_ROWS_MAX);
    for thread in rows.into_iter().take(super::WORK_ROWS_MAX) {
        let row = Row::Untracked(thread.id.clone());
        let is_selected = selected == Some(&row);
        let names: Vec<String> = thread.agents.iter().map(|(n, _)| n.clone()).collect();
        let mut spans = vec![
            marker(is_selected),
            state_icon(thread.state, tick),
            Span::raw(fit(&thread.title, width.saturating_sub(40))),
            Span::styled(format!("  {}", names.join(", ")), worker()),
        ];
        if !super::is_active(thread.state) {
            spans.push(Span::styled(format!("  {}", ago(floor.now, thread.updated_at)), dim()));
        }
        if is_selected {
            spans.push(Span::styled(format!("   {}", t!("t track")), dim()));
        }
        lines.push(Line::from(spans));
    }
    if hidden > 0 {
        lines.push(Line::from(Span::styled(format!("  {}", t!("+{n} more", n = hidden)), dim())));
    }
    lines.push(Line::default());
}

fn workers(lines: &mut Vec<Line<'static>>, floor: &Floor, selected: Option<&Row>, tick: u64, width: usize) {
    let workers = floor.workers();
    let busy = workers.iter().filter(|(_, p)| matches!(p, Presence::Here(a) if super::is_active(a.state) || a.state == StatusState::Error)).count();
    lines.push(heading(t!("WORKERS").to_string(), busy, bold(), None));
    let name_width = workers.iter().map(|(w, _)| w.name.chars().count()).max().unwrap_or(0);
    for (spec, presence) in workers {
        let row = Row::Worker(spec.name.clone());
        let star = if spec.role == axel_factory::WorkerRole::Foreman { "★ " } else { "  " };
        let name = format!("{:<name_width$}  ", spec.name);
        let line = match presence {
            Presence::Here(agent) if agent.state == StatusState::Error => {
                // Its latest session, on this factory's work, failed: stuck
                // until the owner looks. Enter opens the thread with the error.
                let title = agent.thread_title.clone().unwrap_or_default();
                Line::from(vec![
                    marker(selected == Some(&row)),
                    Span::styled(star, gate()),
                    Span::styled(name, theme::danger().add_modifier(Modifier::BOLD)),
                    Span::styled(format!("✗ {}  ", t!("failed")), theme::danger().add_modifier(Modifier::BOLD)),
                    Span::raw(fit(&title, width.saturating_sub(name_width + 24))),
                ])
            }
            Presence::Here(agent) if super::is_active(agent.state) => {
                let color = Style::default().fg(theme::state_color(agent.state));
                let title = agent.thread_title.clone().unwrap_or_default();
                Line::from(vec![
                    marker(selected == Some(&row)),
                    Span::styled(star, gate()),
                    Span::styled(name, worker().add_modifier(Modifier::BOLD)),
                    state_icon(agent.state, tick),
                    Span::raw(fit(&title, width.saturating_sub(name_width + 24))),
                    Span::styled(format!("  {}", spark(&agent.spark)), color),
                ])
            }
            quiet => {
                let what = match quiet {
                    Presence::NoAgent => t!("no agent of this name yet").to_string(),
                    Presence::Elsewhere => t!("elsewhere").to_string(),
                    Presence::Here(agent) => format!("{}  {}", agent.state.as_str(), agent.thread_title.clone().unwrap_or_default()),
                };
                Line::from(vec![marker(selected == Some(&row)), Span::styled(format!("{star}{name}· {}", fit(&what, width.saturating_sub(name_width + 8))), dim())])
            }
        };
        lines.push(line);
    }
    lines.push(Line::default());
}

/// The blueprint: the stages the workers report are drawn bright with their
/// mark (spinning while running); everything else is dim.
fn blueprint_section(lines: &mut Vec<Line<'static>>, floor: &Floor, tick: u64, width: usize) {
    let Some(factory) = &floor.factory else { return };
    let Some(drawn) = &factory.blueprint else { return };
    let reported = floor.stage_marks();
    let marks: Vec<(axel_factory::StageId, StageMark)> = reported.iter().map(|(s, m, _)| (*s, *m)).collect();
    let mut heading = vec![Span::styled(t!("BLUEPRINT").to_string(), if marks.is_empty() { dim() } else { bold() })];
    let now = reported.iter().find(|(_, m, _)| *m == StageMark::Running).or_else(|| reported.first());
    match now {
        Some((stage, mark, who)) => {
            let name = drawn.stage(*stage).name.clone();
            let style = if *mark == StageMark::Running { accent() } else { dim() };
            heading.push(Span::styled(format!("   {name} · {who}"), style));
        }
        None => heading.push(Span::styled(format!("   {}", t!("no stage reported yet")), dim())),
    }
    lines.push(Line::from(heading));
    for (owner, line) in blueprint::lines(factory, drawn, width, &marks, tick) {
        let lit = owner.is_some_and(|stage| marks.iter().any(|(s, _)| *s == stage));
        lines.push(if lit { line } else { dimmed(line) });
    }
}

/// `line` with every span dim, its text unchanged.
fn dimmed(line: Line<'static>) -> Line<'static> {
    Line::from(line.spans.into_iter().map(|s| Span::styled(s.content, dim())).collect::<Vec<_>>())
}

/// How long ago, roughly: "4m", "2h".
fn ago(now: i64, then: i64) -> String {
    let seconds = now.saturating_sub(then).max(0);
    if seconds < 60 {
        t!("just now").to_string()
    } else if seconds < 3600 {
        t!("{n}m ago", n = seconds / 60).to_string()
    } else {
        t!("{n}h ago", n = seconds / 3600).to_string()
    }
}

/// A spinner while working, a mark otherwise.
fn state_icon(state: StatusState, tick: u64) -> Span<'static> {
    let color = Style::default().fg(theme::state_color(state));
    match state {
        StatusState::Working => Span::styled(format!("{} ", spinner(tick)), color.add_modifier(Modifier::BOLD)),
        StatusState::Blocked => Span::styled("⏸ ", gate().add_modifier(Modifier::BOLD)),
        StatusState::Done => Span::styled("✓ ", color),
        StatusState::Error => Span::styled("✗ ", color),
        StatusState::Idle => Span::styled("· ", color),
    }
}

/// The last cells of a series as block characters, scaled to its peak.
pub(super) fn spark(series: &[u64]) -> String {
    let tail = &series[series.len().saturating_sub(SPARK_CELLS)..];
    let peak = tail.iter().copied().max().unwrap_or(0);
    if peak == 0 {
        return String::new();
    }
    tail.iter()
        .map(|&v| {
            let level = (v.saturating_mul(SPARK_LEVELS.len() as u64 - 1) / peak) as usize;
            SPARK_LEVELS[level]
        })
        .collect()
}
