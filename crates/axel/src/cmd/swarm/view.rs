use super::{Plan, journal, load_plan};
use anyhow::Result;
use axel_swarm::{AttemptPhase, Run, RunPhase};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    text::Line,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use std::{
    io::{self, IsTerminal},
    time::{Duration, Instant},
};

/// One-second redraws show progress without adding animation or database churn.
const REFRESH: Duration = Duration::from_secs(1);
/// A panel never polls forever if its controller vanishes.
const WATCH_MAX: Duration = Duration::from_secs(61 * 60);

pub(super) fn open(run: &str, rex: Option<&axel_rex::Rex>) -> Result<()> {
    if let Some(rex) = rex {
        let command = vec![
            std::env::current_exe()?.to_string_lossy().into_owned(),
            "swarm".into(),
            "watch".into(),
            run.into(),
        ];
        let env = vec![(
            "AXEL_HOME".into(),
            crate::paths::home().to_string_lossy().into_owned(),
        )];
        rex.new_floating_terminal_with_focus(
            "swarm",
            [0.10, 0.10, 0.80, 0.75],
            &command,
            None,
            &env,
            true,
        )?;
        Ok(())
    } else {
        watch(run)
    }
}

pub(super) fn summary(state: &Run, plan: &Plan) -> String {
    let accepted = state.tasks.values().filter(|task| task.is_accepted).count();
    let heading = if accepted == state.tasks.len() {
        "Complete"
    } else if matches!(state.phase, RunPhase::Cancelling | RunPhase::Cancelled) {
        "Cancelled / stopping"
    } else if state
        .attempts
        .values()
        .any(|attempt| attempt.phase == AttemptPhase::Unknown)
    {
        "Needs attention: unknown worker outcome"
    } else if state.active() == 0 && !state.attempts.is_empty() {
        "Stopped: inspect worker reports and controller.log"
    } else {
        "Researching"
    };
    let mut text = format!(
        "{heading}\nThread {}\nReports {accepted}/{} · active {}/{}\nAccounted estimate ${:.4} / ${:.2}\n\n",
        state.spec.root_thread,
        state.tasks.len(),
        state.active(),
        state.spec.limits.active_max,
        state.committed_microusd() as f64 / 1_000_000.0,
        state.spec.limits.spend_microusd_max as f64 / 1_000_000.0
    );
    for (id, task) in &state.tasks {
        let index = usize::try_from(id.0 - 1).expect("bounded task id");
        let name = plan
            .agents
            .get(index)
            .map_or("synthesis", |agent| agent.name.as_str());
        let phase = if task.is_accepted {
            "report ready"
        } else {
            match task
                .current_attempt
                .and_then(|id| state.attempts.get(&id))
                .map(|attempt| &attempt.phase)
            {
                None => "queued",
                Some(AttemptPhase::Reserved) => "reserved",
                Some(AttemptPhase::Launching) => "starting",
                Some(AttemptPhase::Running { .. }) => "working",
                Some(AttemptPhase::Unknown) => "unknown: resources retained",
                Some(AttemptPhase::Exited { .. }) => "ended without accepted report",
            }
        };
        text.push_str(&format!("{}  {:<16} {phase}\n", id.0, safe_text(name)));
    }
    if let Some((_, task)) = state.tasks.last_key_value()
        && task.is_accepted
        && let Some(id) = task.current_attempt
        && let Some(evidence) = &state.attempts[&id].evidence
    {
        text.push_str(&format!(
            "\nFinal synthesis\n{}\n",
            evidence
                .chars()
                .filter(|c| !c.is_control() || *c == '\n')
                .collect::<String>()
        ));
    }
    text.push_str("\nEstimates include full reservations when usage is unavailable.\nNative provider children are not independently controlled.\n");
    text
}

pub(super) fn watch(run: &str) -> Result<()> {
    let plan = load_plan(run)?;
    let mut store = journal()?;
    if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        println!("{}", summary(&store.state(run)?, &plan));
        return Ok(());
    }
    terminal::enable_raw_mode()?;
    let guard = Screen;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let expires = Instant::now() + WATCH_MAX;
    let mut notice = String::new();
    while Instant::now() < expires {
        let state = store.state(run)?;
        terminal.draw(|frame| render(frame, &summary(&state, &plan), &notice))?;
        if event::poll(REFRESH)?
            && let Event::Key(key) = event::read()?
        {
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if key.code == KeyCode::Char('c')
                && key.modifiers.contains(event::KeyModifiers::CONTROL)
            {
                break;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c') => {
                    notice = match super::owner_only().and_then(|()| super::cancel(run)) {
                        Ok(()) => "Cancellation requested; waiting for confirmed exits".into(),
                        Err(error) => error.to_string(),
                    }
                }
                KeyCode::Char('t') if axel_rex::detect().is_some() => {
                    notice = match super::super::ui::open_split(run) {
                        Ok(()) => "Thread opened".into(),
                        Err(error) => error.to_string(),
                    }
                }
                KeyCode::Char('t') => {
                    notice = format!("Open another terminal: axel thread open {run}")
                }
                _ => {} // Other keys do not mutate a run.
            }
        }
    }
    drop(guard);
    Ok(())
}

fn render(frame: &mut ratatui::Frame, text: &str, notice: &str) {
    let [body, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(3)]).areas(frame.area());
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::default().title(" Swarm ").borders(Borders::ALL)),
        body,
    );
    let lines = vec![
        Line::styled(
            "q detach · c cancel · t open thread",
            axel_tui::theme::accent_bold(),
        ),
        Line::raw(safe_text(notice)),
    ];
    frame.render_widget(Paragraph::new(lines), footer);
}

fn safe_text(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .collect()
}

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        if let Err(error) = terminal::disable_raw_mode() {
            eprintln!("restoring terminal input: {error}");
        }
        if let Err(error) = execute!(io::stdout(), LeaveAlternateScreen) {
            eprintln!("restoring terminal screen: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_keeps_progress_and_controls_visible_in_a_small_terminal() {
        for (width, height) in [(40, 12), (80, 24)] {
            let mut terminal =
                Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            let frame = terminal.draw(|frame| render(frame, "Researching\nReports 1/3 · active 1/2\nscout  report ready\ncritic working", "Cancellation requested")).unwrap();
            let text: String = frame
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            for expected in [
                "Swarm",
                "Reports 1/3",
                "scout",
                "critic",
                "q detach",
                "c cancel",
                "Cancellation requested",
            ] {
                assert!(
                    text.contains(expected),
                    "missing {expected} at {width}x{height}: {text}"
                );
            }
        }
    }
}
