//! A blueprint drawn as a flow: each scope's start, its stages with their
//! worker, gates and edges, nested scopes on their own rail, its end. One
//! drawing for both `axel factory check` (as ANSI text) and the floor.

use axel_factory::{Blueprint, EdgeTarget, EffectiveFactory, NextChooser, ScopeId, StageBody, StageId};
use axel_i18n::t;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Braille spinner frames for something in progress.
pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Where a stage stands, when something is known about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageMark {
    /// Its worker is on it now.
    Running,
    /// Its worker waits on the owner.
    Waiting,
    /// Its worker's session failed on it.
    Failed,
    /// Its worker finished it, and nothing later is known.
    Done,
}

/// The lines of `blueprint`, each at most `width` columns wide, each with the
/// stage it belongs to (its heading and its edges; `None` for a scope's start
/// and end). Marked stages show their mark; a running one spins with `tick`.
pub fn lines(
    factory: &EffectiveFactory,
    blueprint: &Blueprint,
    width: usize,
    marks: &[(StageId, StageMark)],
    tick: u64,
) -> Vec<(Option<StageId>, Line<'static>)> {
    let drawing = Drawing { factory, blueprint, width, marks, tick };
    let mut out = Vec::new();
    drawing.scope(&mut out, blueprint.root, "  ");
    out
}

/// A line's text without its styles.
pub fn plain(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

pub(crate) fn bold() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}
pub(crate) fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}
pub(crate) fn worker() -> Style {
    Style::default().fg(Color::Cyan)
}
pub(crate) fn gate() -> Style {
    Style::default().fg(Color::Yellow)
}
pub(crate) fn good() -> Style {
    Style::default().fg(Color::Green)
}
fn owner() -> Style {
    Style::default().fg(Color::Magenta)
}

struct Drawing<'a> {
    factory: &'a EffectiveFactory,
    blueprint: &'a Blueprint,
    width: usize,
    marks: &'a [(StageId, StageMark)],
    tick: u64,
}

type Tagged = Vec<(Option<StageId>, Line<'static>)>;

impl Drawing<'_> {
    /// One scope. Nested scopes recurse; the depth is bounded by the loader's
    /// `SCOPE_DEPTH_MAX`.
    fn scope(&self, out: &mut Tagged, id: ScopeId, prefix: &str) {
        let scope = self.blueprint.scope(id);
        out.push((None, Line::from(vec![Span::raw(prefix.to_string()), Span::styled("▶ ", good()), Span::styled("start", bold())])));
        let start: Vec<(EdgeTarget, Option<String>)> = scope.start.iter().map(|e| (e.target, e.when.clone())).collect();
        self.edges(out, None, &format!("{prefix}│"), &start);
        for &stage in &scope.stages {
            self.stage(out, stage, prefix);
        }
        out.push((None, Line::from(vec![Span::raw(prefix.to_string()), Span::styled("■ end", good())])));
    }

    fn dot(&self, id: StageId) -> Span<'static> {
        let mark = self.marks.iter().find(|(stage, _)| *stage == id).map(|(_, mark)| *mark);
        match mark {
            Some(StageMark::Running) => {
                let frame = SPINNER[(self.tick % SPINNER.len() as u64) as usize];
                Span::styled(format!("{frame} "), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))
            }
            Some(StageMark::Waiting) => Span::styled("⏸ ", gate().add_modifier(Modifier::BOLD)),
            Some(StageMark::Failed) => Span::styled("✗ ", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)),
            Some(StageMark::Done) => Span::styled("✓ ", good().add_modifier(Modifier::BOLD)),
            None => Span::styled("● ", bold()),
        }
    }

    fn stage(&self, out: &mut Tagged, id: StageId, prefix: &str) {
        let stage = self.blueprint.stage(id);
        let dot = self.dot(id);
        let mut spans = vec![Span::raw(prefix.to_string()), dot, Span::styled(stage.name.clone(), bold())];
        if let Some(display) = &stage.display_name {
            spans.push(Span::styled(format!(" {display}"), dim()));
        }
        spans.push(Span::styled(format!("  {}", self.factory.worker(stage.worker).name), worker()));
        if self.blueprint.runs_inline(id) && matches!(stage.body, StageBody::Leaf { .. }) {
            spans.push(Span::styled(format!(" {}", t!("(same session)")), dim()));
        }
        for gate_ in &stage.gates {
            let mark = if gate_.when.is_some() { format!("  ⏸ {}?", gate_.name) } else { format!("  ⏸ {}", gate_.name) };
            spans.push(Span::styled(mark, gate()));
        }
        if stage.next == NextChooser::Owner && stage.to.len() > 1 {
            spans.push(Span::styled(format!("  {}", t!("⇄ you pick the next step")), owner()));
        }
        if let Some(visits) = stage.visits_max {
            spans.push(Span::styled(format!("  {}", t!("at most {n} visits", n = visits)), dim()));
        }
        out.push((Some(id), Line::from(spans)));
        if let StageBody::Scope { scope } = stage.body {
            self.scope(out, scope, &format!("{prefix}│ "));
        }
        let to: Vec<(EdgeTarget, Option<String>)> = stage.to.iter().map(|e| (e.target, e.when.clone())).collect();
        self.edges(out, Some(id), &format!("{prefix}│"), &to);
    }

    fn edges(&self, out: &mut Tagged, owner: Option<StageId>, rail: &str, edges: &[(EdgeTarget, Option<String>)]) {
        let names: Vec<String> = edges.iter().map(|(t, _)| self.target_name(*t)).collect();
        let name_width = names.iter().map(|n| n.width()).max().unwrap_or(0);
        for (index, ((target, when), name)) in edges.iter().zip(&names).enumerate() {
            let branch = if index + 1 == edges.len() { "└─▶" } else { "├─▶" };
            let lead = format!("{rail}   {branch} ");
            let style = if *target == EdgeTarget::End { good() } else { bold() };
            let mut spans = vec![Span::raw(lead.clone()), Span::styled(format!("{name:<name_width$}"), style)];
            if let Some(when) = when {
                let room = self.width.saturating_sub(lead.width() + name_width + 2);
                spans.push(Span::styled(format!("  {}", fit(when, room)), dim()));
            }
            out.push((owner, Line::from(spans)));
        }
    }

    fn target_name(&self, target: EdgeTarget) -> String {
        match target {
            EdgeTarget::End => "end".to_string(),
            EdgeTarget::Stage(id) => self.blueprint.stage(id).name.clone(),
        }
    }
}

/// `text` on one line, cut to `width` columns with an ellipsis when cut.
pub fn fit(text: &str, width: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.width() <= width {
        return flat;
    }
    let mut out = String::new();
    for c in flat.chars() {
        if out.width() + c.to_string().width() + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}
