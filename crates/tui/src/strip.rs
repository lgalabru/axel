//! The agents of a decluttered thread, on the rule above the message box
//! (RFD 0008): who is at work, who waits for you, who is done.  Tab moves
//! onto it; the agent you are on then shows its latest steps above it (the
//! peek), and Enter, Space and ↑ write to it, show more of it in the thread
//! and open its transcript.
//!
//! Who is on it, and how each is doing, is [`crate::declutter::crew`]'s.
//! What fits is decided here: at most [`CHIPS_MAX`] chips, fewer when the
//! pane is narrow, the ones that need you first in line to stay.

use axel_i18n::t;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::declutter::{self, Doing, Member, Step, StepKind};
use crate::model::{ItemBody, ItemStatus, ThreadItem, Visibility};
use crate::theme;
use crate::thread::{Focus, ThreadAction, ThreadView};
use crate::util::{cells, ellipsize, text_width};
use crate::view::help_line;
use crate::view::thread_view::{clean_text, fold_summary};

/// Chips shown before the rest fold into one.
pub const CHIPS_MAX: usize = 5;
/// A longer name is cut.
const NAME_COLS_MAX: usize = 18;
/// The latest steps the peek shows.
const PEEK_STEPS: usize = 4;
/// The peek's rows: what the agent was asked, its steps, a blank one, the keys.
const PEEK_ROWS: usize = PEEK_STEPS + 3;
/// Columns the count of the agents off one end of the strip takes: ` ! 12 › `.
const OFF_END_COLS: usize = 8;
/// Columns what an agent is doing needs after its name, to be worth showing.
const DOING_COLS_MIN: usize = 12;
const SPINNER: [&str; 4] = ["◐", "◓", "◑", "◒"];

/// One stop on the strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    Agent(String),
    /// The agents that are done, folded once the answer is in.
    Done,
    /// The agents there is no room for.
    More,
}

/// Where you are on the strip.
#[derive(Clone, Debug, Default)]
pub struct Strip {
    /// By name, not by place: agents come and go while you are on it.  Kept
    /// when you leave, to come back to.
    selected: Option<Chip>,
    /// A group was opened: every agent has its own chip until you leave.
    unfolded: bool,
}

impl Strip {
    /// Tab brought you onto the strip.
    pub(crate) fn enter(&mut self) {
        self.unfolded = false;
    }
}

/// A chip as it is drawn.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub chip: Chip,
    spans: Vec<Span<'static>>,
}

impl Drawn {
    /// The columns it takes, with a space on each side.
    fn cols(&self) -> usize {
        self.spans.iter().map(Span::width).sum::<usize>() + 2
    }

    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.content.as_ref()).collect()
    }
}

/// Which agents keep a chip of their own when not all fit, first to last.
fn rank(m: &Member, is_lead: bool) -> u8 {
    match m.doing {
        Doing::NeedsYou => 0,
        Doing::Stopped => 1,
        _ if is_lead => 2,
        Doing::Working => 3,
        Doing::Waiting | Doing::Paused => 4,
        Doing::Idle => 5,
        Doing::Done => 6,
    }
}

/// How an agent is doing, as a glyph.
fn glyph(v: &ThreadView, doing: Doing) -> Span<'static> {
    match doing {
        Doing::NeedsYou => Span::styled("!", Style::default().fg(Color::Yellow)),
        Doing::Stopped => Span::styled("×", theme::danger()),
        Doing::Working => Span::styled(SPINNER[v.tick % SPINNER.len()], theme::accent()),
        Doing::Done => Span::styled("✓", Style::default().fg(theme::OK)),
        Doing::Waiting | Doing::Paused | Doing::Idle => Span::styled("·", theme::dim()),
    }
}

/// What a level puts after an agent's name.
fn mark(level: Visibility) -> &'static str {
    match level {
        Visibility::Status => "",
        Visibility::Replies => "+",
        Visibility::Steps => "++",
    }
}

/// An agent's chip: `◐ nova`, `! vega needs you`; in its colour as `nova+`
/// when the thread shows its replies, `nova++` when also its steps.
/// Its name is cut to fit a pane `width` columns wide.
fn agent_chip(v: &ThreadView, m: &Member, width: usize) -> Drawn {
    let (style, word) = match m.doing {
        Doing::NeedsYou => (Style::default().fg(Color::Yellow), t!("needs you")),
        Doing::Stopped => (theme::danger(), t!("stopped")),
        Doing::Paused => (theme::dim(), t!("paused")),
        Doing::Working => (Style::default(), ""),
        Doing::Waiting | Doing::Done | Doing::Idle => (theme::dim(), ""),
    };
    let marks = mark(m.visibility);
    // Beside it: the rule and a space on both sides, the glyph, `++`, the word.
    let room = width.saturating_sub(8 + if word.is_empty() { 0 } else { text_width(word) + 1 });
    let name = ellipsize(&m.name.to_lowercase(), room.clamp(1, NAME_COLS_MAX));
    let name = if marks.is_empty() { Span::styled(name, style) } else { Span::styled(format!("{name}{marks}"), Style::default().fg(theme::agent_color(m.color))) };
    let mut spans = vec![glyph(v, m.doing), Span::raw(" "), name];
    if !word.is_empty() {
        spans.push(Span::styled(format!(" {word}"), style));
    }
    Drawn { chip: Chip::Agent(m.name.clone()), spans }
}

/// The chips in order, in a pane `width` columns wide.  An agent you are on
/// never folds away under you.
pub fn chips(v: &ThreadView, width: usize) -> Vec<Drawn> {
    let crew = v.crew();
    let everyone = || crew.members.iter().chain(&crew.done).map(|m| agent_chip(v, m, width)).collect::<Vec<_>>();
    if v.focus != Focus::Agents {
        return folded(v, width);
    }
    if v.strip.unfolded {
        return everyone();
    }
    let chips = folded(v, width);
    match &v.strip.selected {
        Some(chip @ Chip::Agent(_)) if !chips.iter().any(|d| d.chip == *chip) => {
            let all = everyone();
            if all.iter().any(|d| d.chip == *chip) { all } else { chips }
        }
        _ => chips,
    }
}

fn folded(v: &ThreadView, width: usize) -> Vec<Drawn> {
    let crew = v.crew();
    // A group of one is that agent.
    let (members, done): (Vec<&Member>, &[Member]) = match crew.done.as_slice() {
        [one] => (crew.members.iter().chain([one]).collect(), &[]),
        done => (crew.members.iter().collect(), done),
    };
    let done_chip = (!done.is_empty()).then(|| Drawn {
        chip: Chip::Done,
        spans: vec![glyph(v, Doing::Done), Span::styled(format!(" {}", t!("{n} done", n = done.len())), theme::dim())],
    });
    let mut by_rank: Vec<usize> = (0..members.len()).collect();
    by_rank.sort_by_key(|&i| rank(members[i], i == 0));
    let mut keep = members.len().min(CHIPS_MAX);
    loop {
        let (kept, rest) = by_rank.split_at(keep);
        let mut out: Vec<Drawn> = members.iter().enumerate().filter(|(i, _)| kept.contains(i)).map(|(_, m)| agent_chip(v, m, width)).collect();
        out.extend(done_chip.clone());
        if !rest.is_empty() {
            // Folded, but not out of sight: one of them waits for you.
            let needs_you = rest.iter().any(|&i| members[i].doing == Doing::NeedsYou);
            let mut spans = if needs_you { vec![glyph(v, Doing::NeedsYou), Span::raw(" ")] } else { Vec::new() };
            spans.push(Span::styled(t!("{n} more", n = rest.len()), theme::dim()));
            out.push(Drawn { chip: Chip::More, spans });
        }
        // The rule shows on both sides of them.
        let used = 2 + out.iter().map(Drawn::cols).sum::<usize>();
        if used <= width || keep <= 1 {
            return out;
        }
        keep -= 1;
    }
}

/// What fills the rule after the last chip, in `room` columns: the latest
/// step of the one agent at work; with several, what an agent that waits for
/// them last said.  Nothing the thread shows already.  After the chips, so
/// that they stay put when it changes.
fn doing(v: &ThreadView, room: usize) -> Option<Span<'static>> {
    if v.focus == Focus::Agents {
        return None;
    }
    let crew = v.crew();
    let mut working = crew.members.iter().filter(|m| m.doing == Doing::Working);
    let (m, text) = match (working.next(), working.next()) {
        (Some(m), None) if m.visibility == Visibility::Steps => return None,
        (Some(m), None) => {
            // Its own steps: what it was sent is not what it is doing.
            let steps = declutter::steps(&v.data, &m.name);
            let step = steps.last().filter(|s| !matches!(s.kind, StepKind::Got | StepKind::Yours))?;
            let line = step_line(&v.data.items, step, room);
            // A run of tool calls, or what it said, needs no mark after a name.
            let from = usize::from(matches!(step.kind, StepKind::Did | StepKind::Said));
            (m, line.spans[from..].iter().map(|s| s.content.as_ref()).collect::<String>())
        }
        _ => {
            let parts = declutter::parts(&v.data);
            let (m, note) = crew.members.iter().filter(|m| m.doing == Doing::Waiting).find_map(|m| Some((m, declutter::note(&v.data, &parts, &m.name)?)))?;
            let ItemBody::Text(text) = &note.body else { return None };
            (m, one_line(text))
        }
    };
    let name = format!("{}: ", ellipsize(&m.name.to_lowercase(), NAME_COLS_MAX));
    // Only a name, or a word cut in half, says nothing.
    let fits = room >= text_width(&name) + text_width(&text).min(DOING_COLS_MIN);
    fits.then(|| Span::styled(ellipsize(&format!("{name}{text}"), room), theme::dim()))
}

/// The chips a strip `width` columns wide shows at once: all of them, or the
/// page of them you are on.  Pages, so that moving along one moves nothing
/// else; the last is filled from its end.
fn page(chips: &[Drawn], on: Option<&Chip>, width: usize) -> std::ops::Range<usize> {
    let len = chips.len();
    let fits = |r: std::ops::Range<usize>| {
        let marks = usize::from(r.start > 0) + usize::from(r.end < len);
        2 + chips[r].iter().map(Drawn::cols).sum::<usize>() + marks * OFF_END_COLS <= width
    };
    if len == 0 || fits(0..len) {
        return 0..len;
    }
    let at = chips.iter().position(|d| Some(&d.chip) == on).unwrap_or(0);
    let mut start = 0;
    loop {
        let end = (start + 1..=len).rev().find(|&end| fits(start..end)).unwrap_or(start + 1);
        if end == len {
            return (0..len).find(|&start| fits(start..len)).unwrap_or(len - 1)..len;
        }
        if at < end {
            return start..end;
        }
        start = end;
    }
}

/// The chip you are on: the one you were on last, else the first.
fn selected(v: &ThreadView, chips: &[Drawn]) -> Option<Chip> {
    if v.focus != Focus::Agents {
        return None;
    }
    v.strip.selected.as_ref().filter(|s| chips.iter().any(|d| d.chip == **s)).or_else(|| chips.first().map(|d| &d.chip)).cloned()
}

/// Rows the strip takes: always one, or none while the thread isn't
/// decluttered or has no agents to show.
pub fn height(v: &ThreadView) -> u16 {
    u16::from(!v.crew().is_empty())
}

/// Rows the peek takes: the same whoever you are on, so moving along the
/// strip doesn't resize the pane.  None while you aren't on the strip.
pub fn peek_height(v: &ThreadView) -> u16 {
    if v.focus == Focus::Agents { cells(PEEK_ROWS) } else { 0 }
}

/// The strip, in place of the rule above the message box.
pub fn render(frame: &mut Frame, v: &ThreadView, area: Rect) {
    frame.render_widget(Paragraph::new(strip_line(v, usize::from(area.width))), Rect { height: area.height.min(1), ..area });
}

fn strip_line(v: &ThreadView, width: usize) -> Line<'static> {
    let chips = chips(v, width);
    let on = selected(v, &chips);
    let page = page(&chips, on.as_ref(), width);
    // How many are off each end, and whether one of them waits for you.  A
    // pane with no room for that keeps the chip you are on.
    let mut room = width.saturating_sub(2 + chips[page.clone()].iter().map(Drawn::cols).sum::<usize>());
    let mut off_end = |off: &[Drawn], count: String| {
        let needs_you = glyph(v, Doing::NeedsYou);
        let mut spans = vec![Span::raw(" ")];
        if off.iter().any(|d| d.spans.first() == Some(&needs_you)) {
            spans.extend([needs_you, Span::raw(" ")]);
        }
        spans.push(Span::styled(format!("{count} "), theme::dim()));
        let cols: usize = spans.iter().map(Span::width).sum();
        if off.is_empty() || cols > room {
            return Vec::new();
        }
        room -= cols;
        spans
    };
    let before = off_end(&chips[..page.start], format!("‹ {}", page.start));
    let after = off_end(&chips[page.end..], format!("{} ›", chips.len() - page.end));
    let mut spans = vec![Span::styled("─", theme::dim())];
    spans.extend(before);
    for d in &chips[page.clone()] {
        if Some(&d.chip) == on.as_ref() {
            // One block in one colour, no agent's and no state's: inverted, each
            // part would get a background of its own.
            spans.push(Span::styled(format!(" {} ", d.text()), Style::default().add_modifier(Modifier::REVERSED)));
        } else {
            spans.push(Span::raw(" "));
            spans.extend(d.spans.iter().cloned());
            spans.push(Span::raw(" "));
        }
    }
    spans.extend(after);
    let used = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    // The rule goes on before it and after it, a space on each side.
    if page.len() == chips.len()
        && let Some(doing) = doing(v, width.saturating_sub(used(&spans) + 4))
    {
        spans.extend([Span::styled("─", theme::dim()), Span::raw(" "), doing, Span::raw(" ")]);
    }
    let rest = width.saturating_sub(used(&spans));
    spans.push(Span::styled("─".repeat(rest), theme::dim()));
    Line::from(spans)
}

/// What the agent you are on was asked, its latest steps, and what the keys
/// do; on a group, a line for each agent in it.
pub fn render_peek(frame: &mut Frame, v: &ThreadView, area: Rect) {
    let room = usize::from(area.width).saturating_sub(2);
    let Some(on) = selected(v, &chips(v, usize::from(area.width))) else { return };
    let (lines, keys) = match &on {
        Chip::Agent(name) => (agent_peek(v, name, room), agent_keys(v, name)),
        group => (group_peek(v, group, usize::from(area.width), room), help_line(&[("Enter", t!("expand"))])),
    };
    let inner = Rect { x: area.x + 1, width: area.width.saturating_sub(1), ..area };
    // Down on the keys, a blank row between: what is left over is above.
    let room = inner.height.saturating_sub(2);
    let height = cells(lines.len()).min(room);
    frame.render_widget(Paragraph::new(lines), Rect { y: inner.y + room - height, height, ..inner });
    if inner.height > 0 {
        frame.render_widget(Paragraph::new(keys), Rect { y: inner.y + inner.height - 1, height: 1, ..inner });
    }
}

/// The keys of the agent you are on.  Space's part is the three levels with
/// the marks they put on a chip, the one it is at lit: what the marks mean,
/// and where the next press goes.
fn agent_keys(v: &ThreadView, name: &str) -> Line<'static> {
    let needs_you = v.crew().members.iter().any(|m| m.name == name && m.doing == Doing::NeedsYou);
    let at = declutter::visibility(&v.data, name);
    // ↑ opens it too; it is only news where Enter does something else.
    let open: &[(&str, &str)] = if needs_you { &[("Enter", t!("answer")), ("↑", t!("open"))] } else { &[("Enter", t!("open"))] };
    let mut line = help_line(open);
    line.spans.extend([Span::styled(" · ", theme::dim()), Span::styled("Space", theme::accent())]);
    for (level, label) in [(Visibility::Status, t!("status")), (Visibility::Replies, t!("replies")), (Visibility::Steps, t!("steps"))] {
        line.spans.push(Span::raw(" "));
        line.spans.push(Span::styled(format!("{}{label}", mark(level)), if level == at { theme::bold() } else { theme::dim() }));
    }
    line
}

fn agent_peek(v: &ThreadView, name: &str, room: usize) -> Vec<Line<'static>> {
    let asked = declutter::asked(&v.data, name);
    let ask = match &asked {
        Some(a) => {
            let text = one_line(a.text);
            match a.by {
                Some(by) => t!("asked by {agent}: {text}", agent = by.to_lowercase(), text = text),
                None => t!("you asked: {text}", text = text),
            }
        }
        None => t!("nobody has asked it anything yet").to_string(),
    };
    let mut lines = vec![Line::from(Span::styled(ellipsize(&ask, room), theme::dim()))];
    let steps = declutter::steps(&v.data, name);
    // What it was asked is on the line above already.
    let is_ask = |s: &Step| asked.is_some_and(|a| s.items.iter().any(|&i| v.data.items[i].id == a.item));
    let steps: Vec<&Step> = steps.iter().filter(|s| !is_ask(s)).collect();
    lines.extend(steps[steps.len().saturating_sub(PEEK_STEPS)..].iter().map(|s| step_line(&v.data.items, s, room)));
    lines
}

/// The agents behind a group's chip, each with the last thing it said or did.
fn group_peek(v: &ThreadView, group: &Chip, width: usize, room: usize) -> Vec<Line<'static>> {
    let crew = v.crew();
    let own: Vec<Chip> = folded(v, width).into_iter().map(|d| d.chip).collect();
    let inside: Vec<&Member> = match group {
        Chip::Done => crew.done.iter().collect(),
        _ => crew.members.iter().filter(|m| !own.contains(&Chip::Agent(m.name.clone()))).collect(),
    };
    let fits = PEEK_STEPS + 1;
    let shown = if inside.len() > fits { fits - 1 } else { inside.len() };
    let drawn: Vec<Vec<Span>> = inside[..shown].iter().map(|m| agent_chip(v, m, width).spans).collect();
    let cols = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let widest = drawn.iter().map(|spans| cols(spans)).max().unwrap_or(0);
    let mut lines: Vec<Line> = inside
        .iter()
        .zip(drawn)
        .map(|(m, mut spans)| {
            // What each last did, in a column of its own.
            if let Some(step) = declutter::steps(&v.data, &m.name).pop() {
                spans.push(Span::raw(" ".repeat(widest + 1 - cols(&spans))));
                spans.extend(step_line(&v.data.items, &step, room.saturating_sub(widest + 1)).spans.into_iter().map(|s| Span::styled(s.content, theme::dim())));
            }
            Line::from(spans)
        })
        .collect();
    if shown < inside.len() {
        lines.push(Line::from(Span::styled(t!("{n} more", n = inside.len() - shown), theme::dim())));
    }
    lines
}

/// The first line of a message that says something, its Markdown dropped.
pub(crate) fn one_line(text: &str) -> String {
    let first = clean_text(text).lines().find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or("").to_string();
    // Laid out wide: only the caller knows how much of it fits.
    let line = crate::view::markdown::md_lines(&first, 1_000, Style::default()).into_iter().next().unwrap_or_default();
    line.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim().to_string()
}

/// A step in one line, at most `room` columns wide.
fn step_line(items: &[ThreadItem], step: &Step, room: usize) -> Line<'static> {
    let it = &items[step.items[0]];
    let text = match &it.body {
        ItemBody::Text(t) => one_line(t),
        ItemBody::Choice { prompt, .. } => one_line(prompt),
        _ => String::new(),
    };
    let agent = |name: Option<&str>| name.unwrap_or_default().to_lowercase();
    let is_open = it.status == Some(ItemStatus::Pending);
    let (mark, text, style) = match step.kind {
        // Under the others' text, past their marks.
        StepKind::Said => ("  ", text, Style::default()),
        StepKind::Did => {
            let calls: Vec<&ThreadItem> = step.items.iter().map(|&i| &items[i]).collect();
            ("↗ ", fold_summary(&calls, room.saturating_sub(2)), theme::dim())
        }
        StepKind::Sent => ("→ ", format!("{}: {text}", agent(it.relay_to.as_deref())), theme::dim()),
        StepKind::Got => ("← ", format!("{}: {text}", agent(it.agent.as_ref().map(|(n, _)| n.as_str()))), theme::dim()),
        StepKind::Yours => ("> ", text, Style::default()),
        StepKind::Asked => ("! ", text, if is_open { Style::default().fg(Color::Yellow) } else { theme::dim() }),
        StepKind::Failed => ("× ", text, theme::danger()),
    };
    Line::from(vec![Span::styled(mark, style), Span::styled(ellipsize(&text, room.saturating_sub(text_width(mark))), style)])
}

/// The agent you are on; none in the message box, or on a group.
pub(crate) fn on_agent(v: &ThreadView) -> Option<String> {
    if v.focus != Focus::Agents {
        return None;
    }
    match selected(v, &chips(v, v.pane_width()))? {
        Chip::Agent(name) => Some(name),
        _ => None,
    }
}

/// Keys while you are on the strip.
pub(crate) fn handle_key(v: &mut ThreadView, key: KeyEvent) -> ThreadAction {
    let chips: Vec<Drawn> = chips(v, v.pane_width());
    let Some(on) = selected(v, &chips) else {
        v.focus = Focus::Composer;
        return ThreadAction::None;
    };
    let at = chips.iter().position(|d| d.chip == on).expect("the selection is one of the chips");
    let mut select = |i: usize| v.strip.selected = Some(chips[i].chip.clone());
    match (key.code, &on) {
        (KeyCode::Left, _) => select((at + chips.len() - 1) % chips.len()),
        (KeyCode::Right, _) => select((at + 1) % chips.len()),
        (KeyCode::Home, _) => select(0),
        (KeyCode::End, _) => select(chips.len() - 1),
        (KeyCode::Down | KeyCode::Esc, _) => v.focus = Focus::Composer,
        // A shortcut that isn't the strip's does nothing here.
        (KeyCode::Char(_), _) if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) => {}
        (KeyCode::Char(c), _) if c.is_ascii_digit() => {
            if let Some(i) = (c as usize).checked_sub('1' as usize).filter(|i| *i < chips.len()) {
                select(i);
            }
        }
        (KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Up, Chip::Done | Chip::More) => unfold(v, &on),
        (KeyCode::Enter, Chip::Agent(name)) if v.go_to_question(name) => {}
        (KeyCode::Char(' '), Chip::Agent(name)) => return v.next_visibility(name),
        (KeyCode::Enter | KeyCode::Up, Chip::Agent(name)) => return ThreadAction::OpenWork { agent: name.clone() },
        // Anything else you type is a message to the agent you are on; a
        // command or a mention says itself what it is for.
        (KeyCode::Char(c), _) => {
            match &on {
                Chip::Agent(name) if !matches!(c, '/' | '@') => v.write_to(name),
                _ => v.focus = Focus::Composer,
            }
            v.composer.handle_key(key);
        }
        _ => {}
    }
    ThreadAction::None
}

/// Give every agent its own chip, and move to the first one that was inside
/// the group `on`.
fn unfold(v: &mut ThreadView, on: &Chip) {
    let own: Vec<Chip> = folded(v, v.pane_width()).into_iter().map(|d| d.chip).collect();
    let crew = v.crew();
    let inside = if *on == Chip::Done { &crew.done } else { &crew.members };
    let first = inside.iter().map(|m| Chip::Agent(m.name.clone())).find(|c| !own.contains(c));
    v.strip.unfolded = true;
    v.strip.selected = first;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::SendCommand;
    use crate::thread::fixtures::Story;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// The composer pane at the height it asks for.
    fn screen(v: &ThreadView, width: u16) -> Vec<String> {
        let height = crate::compose::desired_height(v, width);
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| crate::compose::render(f, v)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..height).map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect()
    }

    fn text(v: &ThreadView) -> String {
        screen(v, 60).join("\n")
    }
    /// The strip.
    fn strip_row(v: &ThreadView) -> String {
        screen(v, 60).into_iter().find(|l| l.starts_with("─ ")).unwrap_or_default()
    }
    fn press(v: &mut ThreadView, codes: &[KeyCode]) -> ThreadAction {
        codes.iter().fold(ThreadAction::None, |_, c| v.handle_compose_key(key(*c)))
    }
    fn on(v: &ThreadView) -> String {
        selected(v, &chips(v, 60)).map(|c| format!("{c:?}")).unwrap_or_default()
    }
    /// Eight agents: more than fit.
    fn crowd() -> Story {
        let names = ["atlas", "nova", "vega", "lyra", "orion", "a-very-long-agent-name-here", "juno", "mira"];
        let story = names[1..].iter().fold(Story::new(&names).you("atlas", "Everything at once"), |s, n| s.ask("atlas", n, "Do your part"));
        story.say("atlas", "All seven are on it.").end("atlas")
    }

    #[test]
    fn the_strip_replaces_the_rule_and_says_how_everyone_is_doing() {
        let story = Story::team();
        assert_eq!(strip_row(&story.view()), "─ · atlas  ◐ nova  ◐ vega ──────────────────────────────────");
        let story = story.wants("vega", "run cargo install");
        assert!(strip_row(&story.view()).starts_with("─ · atlas  ◐ nova  ! vega needs you ──"));
        let story = story.end_as("vega", ItemStatus::Failed);
        assert!(strip_row(&story.view()).starts_with("─ · atlas  ◐ nova  × vega stopped ──"));
        // Off, or alone with nothing decluttered: the pane as it always was.
        let mut data = story.data;
        data.declutter = false;
        let mut v = ThreadView::new("T1", data);
        v.compose_only = true;
        assert_eq!((height(&v), peek_height(&v)), (0, 0));
        assert_ne!(v.handle_compose_key(key(KeyCode::Tab)), ThreadAction::Back);
        assert_ne!(v.focus, Focus::Agents, "nothing to go to");
    }

    #[test]
    fn the_rest_of_the_rule_says_what_the_one_at_work_does_or_what_the_lead_last_said() {
        let story = Story::team().say("nova", "Fixed.").end("nova").answer("nova", "atlas", "Fixed.").say("atlas", "The reader is **done**.").end("atlas");
        let story = story.tool("vega", "Read exporter.rs");
        assert!(strip_row(&story.view()).contains(" ✓ nova  ◐ vega ─ vega: Read exporter.rs ──"), "{}", strip_row(&story.view()));
        // nova is back at work: with two at it, what atlas said is the news.
        let story = story.you("nova", "And the docs?");
        assert!(strip_row(&story.view()).contains(" atlas: The reader is done. ─"), "{}", strip_row(&story.view()));
        // With hardly any room, nothing: a name alone says nothing.
        let row = |width| screen(&story.view(), width).into_iter().find(|l| l.starts_with("─ ")).unwrap_or_default();
        assert!(row(49).contains("atlas: The reader") && !row(48).contains("atlas:"), "{}\n{}", row(49), row(48));
        // What the thread shows of atlas isn't said twice.
        assert!(!strip_row(&Story::team().view()).contains("reader"));
        // On the strip, the peek says it all.
        let mut v = story.view();
        press(&mut v, &[KeyCode::Tab]);
        assert!(!strip_row(&v).contains("atlas:"));
    }

    #[test]
    fn tab_goes_to_the_agents_and_back_and_the_peek_shows_the_one_you_are_on() {
        let story = Story::team().tool("nova", "Read reader.rs").tool("nova", "Read rows.rs").say("nova", "The buffer is never flushed.");
        let mut v = story.view();
        let rows = screen(&v, 60).len();
        assert_eq!(press(&mut v, &[KeyCode::Tab]), ThreadAction::None);
        assert_eq!((v.focus, on(&v)), (Focus::Agents, r#"Agent("atlas")"#.into()));
        press(&mut v, &[KeyCode::Right]);
        let shown = text(&v);
        for line in [" asked by atlas: Fix the reader\n", " ↗ Read reader.rs, rows.rs\n", "   The buffer is never flushed.\n\n", " Enter open · Space status +replies ++steps\n"] {
            assert!(shown.contains(line), "{line:?} in\n{shown}");
        }
        // Moving along the strip never changes the pane's height.
        let with_peek = screen(&v, 60).len();
        assert_eq!(with_peek, rows + PEEK_ROWS);
        for code in [KeyCode::Right, KeyCode::Right, KeyCode::Left, KeyCode::End, KeyCode::Home] {
            press(&mut v, &[code]);
            assert_eq!(screen(&v, 60).len(), with_peek);
        }
        // Out with Esc or down, and back in where you were.
        press(&mut v, &[KeyCode::Char('2'), KeyCode::Esc]);
        assert_eq!((v.focus, screen(&v, 60).len()), (Focus::Composer, rows));
        press(&mut v, &[KeyCode::Tab]);
        assert_eq!(on(&v), r#"Agent("nova")"#);
        press(&mut v, &[KeyCode::Down]);
        assert_eq!(v.focus, Focus::Composer);
    }

    #[test]
    fn enter_opens_the_agent_and_typing_writes_to_it() {
        let mut v = Story::team().view();
        let nova = [KeyCode::Tab, KeyCode::Char('2')];
        press(&mut v, &nova);
        assert!(text(&v).contains("› type to write to nova"), "{}", text(&v));
        assert_eq!(press(&mut v, &[KeyCode::Enter]), ThreadAction::OpenWork { agent: "nova".into() });
        assert_eq!(v.focus, Focus::Agents, "you stay on it");
        press(&mut v, &[KeyCode::Char('h'), KeyCode::Char('i')]);
        assert_eq!((v.focus, v.composer.text().as_str()), (Focus::Composer, "@nova hi"));
        // A message you had begun goes on, to whom it was.
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('3'), KeyCode::Char('!')]);
        assert_eq!((v.focus, v.composer.text().as_str()), (Focus::Composer, "@nova hi!"));
        // So do pasted text; a command, another mention, and a group aren't to nova.
        let on_nova = |then: &dyn Fn(&mut ThreadView)| {
            let mut v = Story::team().view();
            press(&mut v, &nova);
            then(&mut v);
            v.composer.text()
        };
        assert_eq!(on_nova(&|v| v.handle_paste("two\nlines")), "@nova two\nlines");
        assert_eq!(on_nova(&|v| { press(v, &[KeyCode::Char('/')]); }), "/");
        assert_eq!(on_nova(&|v| { press(v, &[KeyCode::Char('@')]); }), "@");
        let mut v = crowd().view();
        press(&mut v, &[KeyCode::Tab, KeyCode::End, KeyCode::Char('h')]);
        assert_eq!(v.composer.text(), "h");
    }

    #[test]
    fn enter_on_an_agent_that_asks_you_goes_to_its_question() {
        // vega asked first; nova's is the one you go to.
        let mut v = Story::team().wants("vega", "run cargo install").wants("nova", "delete old.rs").view();
        assert!(text(&v).contains("vega asks permission"));
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('2')]);
        assert!(text(&v).contains(" Enter answer · ↑ open · Space "), "{}", text(&v));
        assert_eq!(press(&mut v, &[KeyCode::Up]), ThreadAction::OpenWork { agent: "nova".into() }, "to read before you answer");
        press(&mut v, &[KeyCode::Enter]);
        assert_eq!((v.focus, v.composer.text().as_str()), (Focus::Composer, ""));
        assert!(text(&v).contains("nova asks permission"), "{}", text(&v));
        // Typing redirects the one you are on, not the one that asked first.
        let mut v = Story::team().wants("vega", "run cargo install").wants("nova", "delete old.rs").view();
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('2'), KeyCode::Char('n')]);
        assert_eq!(v.composer.text(), "@nova n");
        assert!(text(&v).contains("nova asks permission"), "{}", text(&v));
        let sent = press(&mut v, &[KeyCode::Enter]);
        assert!(matches!(&sent, ThreadAction::Send { session_id, cmd: SendCommand::Prompt { steer: true, .. } } if session_id == "S-nova"), "{sent:?}");
    }

    #[test]
    fn a_message_to_one_agent_leaves_what_another_asks_open_and_interrupts_nobody() {
        let story = Story::team().wants("vega", "run cargo install");
        let send = |message: &str| {
            let mut v = story.view();
            message.chars().for_each(|c| { press(&mut v, &[KeyCode::Char(c)]); });
            let label = v.help()[0].1;
            let ThreadAction::Send { session_id, cmd: SendCommand::Prompt { steer, .. } } = press(&mut v, &[KeyCode::Enter]) else { panic!("{message} isn't sent") };
            (session_id, steer, label)
        };
        assert_eq!(send("@nova hi"), ("S-nova".into(), false, "send into turn"));
        assert_eq!(send("and the docs?"), ("S-atlas".into(), false, "send"));
        assert_eq!(send("@vega no"), ("S-vega".into(), true, "decline & redirect"));
        let v = story.view();
        assert!(text(&v).contains("↑↓ and Enter answer · a message goes to atlas"), "{}", text(&v));
    }

    #[test]
    fn the_footer_and_its_keys_are_about_the_agent_you_write_to() {
        let mut story = Story::team();
        story.data.live_sessions.iter_mut().for_each(|s| s.mode = crate::model::RuntimeMode::Supervised);
        let mut v = story.view();
        let about = |v: &ThreadView| (v.target().unwrap(), v.mode_session().unwrap().agent_name.clone());
        assert_eq!(about(&v), ("atlas".into(), "atlas".into()));
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('2')]);
        assert_eq!(about(&v), ("nova".into(), "nova".into()), "on it, with nothing typed");
        assert!(text(&v).contains("→ nova"), "{}", text(&v));
        press(&mut v, &[KeyCode::Char('h')]);
        assert_eq!(about(&v), ("nova".into(), "nova".into()), "and while you write to it");
        let changed = v.handle_compose_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert!(format!("{changed:?}").contains("S-nova") && !format!("{changed:?}").contains("S-atlas"), "{changed:?}");
        // Back on vega, the message goes on being nova's.
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('3')]);
        assert_eq!(about(&v), ("nova".into(), "nova".into()));
    }

    #[test]
    fn tab_on_a_mention_is_about_the_name_and_never_goes_to_the_agents() {
        let after = |keys: &str| {
            let mut v = Story::team().view();
            for c in keys.chars() {
                press(&mut v, &[if c == '\t' { KeyCode::Tab } else { KeyCode::Char(c) }]);
            }
            (v.focus, v.composer.text(), v.data.visibility.clone())
        };
        let typed = |text: &str| (Focus::Composer, text.to_string(), Vec::new());
        assert_eq!(after("@n\t\tfix it"), typed("@nova fix it"), "listed, then picked");
        assert_eq!(after("@nova\tfix it"), typed("@nova fix it"), "typed in full");
        assert_eq!(after("ask @NOVA\tfirst"), typed("ask @nova first"), "anywhere in it");
        assert_eq!(after("@zzz\t fix it"), typed("@zzz fix it"), "nobody's name");
        // Past the name it goes to the agents again, and what you type goes on.
        assert_eq!(after("@nova hi\t").0, Focus::Agents);
        assert_eq!(after("@nova hi\t!"), typed("@nova hi!"));
    }

    #[test]
    fn space_shows_more_of_an_agent_and_then_only_its_status_and_up_opens_its_work() {
        let story = Story::team().tool("nova", "Read reader.rs").say("nova", "Fixed.").end("nova").answer("nova", "atlas", "Fixed.");
        let mut v = story.view();
        let rows = v.rows().len();
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('2')]);
        // The level it is at is the one that is lit, never the next one.
        let lit = |v: &ThreadView| agent_keys(v, "nova").spans.iter().filter(|s| s.style == theme::bold()).map(|s| s.content.to_string()).collect::<Vec<_>>();
        assert_eq!(lit(&v), ["status"]);
        let mut space = |to, chip: &str, level: &str| {
            assert_eq!(press(&mut v, &[KeyCode::Char(' ')]), ThreadAction::Visibility { agent: "nova".into(), to });
            assert!(strip_row(&v).contains(chip) && lit(&v) == [level], "{:?}\n{}", lit(&v), text(&v));
            assert_eq!(v.focus, Focus::Agents, "you stay on it");
            v.rows().len()
        };
        // At once, before the store is read again: what it came to, then also
        // what it was asked and its calls.
        assert_eq!(space(Visibility::Replies, "✓ nova+  ◐", "+replies"), rows + 1);
        assert_eq!(space(Visibility::Steps, "✓ nova++  ◐", "++steps"), rows + 3);
        assert_eq!(space(Visibility::Status, "✓ nova  ◐", "status"), rows);
        assert_eq!(agent_keys(&v, "nova").to_string(), "Enter open · Space status +replies ++steps");
        assert_eq!(press(&mut v, &[KeyCode::Up]), ThreadAction::OpenWork { agent: "nova".into() });
    }

    #[test]
    fn what_the_thread_shows_of_an_agent_the_rule_does_not_say_again() {
        let mut story = Story::team().say("nova", "Fixed.").end("nova").answer("nova", "atlas", "Fixed.").say("atlas", "The reader is done.").end("atlas").tool("vega", "Read exporter.rs");
        let mut row = |who: &str, v| {
            story.data.visibility = vec![(who.into(), v)];
            strip_row(&story.view())
        };
        assert!(row("vega", Visibility::Replies).contains(" vega: Read exporter.rs "), "its calls don't show");
        assert!(!row("vega", Visibility::Steps).contains("exporter"));
        let mut story = story.you("nova", "And the docs?");
        assert!(strip_row(&story.view()).contains(" atlas: The reader is done. "));
        story.data.visibility = vec![("atlas".into(), Visibility::Replies)];
        assert!(!strip_row(&story.view()).contains("The reader is done"));
    }

    #[test]
    fn a_crowd_folds_and_whoever_needs_you_stays_in_sight() {
        let v = crowd().view();
        assert_eq!(strip_row(&v), "─ · atlas  ◐ nova  ◐ vega  ◐ lyra  ◐ orion  3 more ─────────");
        // The two at the end come before the ones that just work.
        let story = crowd().wants("mira", "push").end_as("juno", ItemStatus::Failed);
        let mut v = story.view();
        let row = strip_row(&v);
        assert!(row.contains("× juno stopped") && row.contains("! mira needs you") && row.contains("5 more"), "{row}");
        // Opened, everyone has a chip, a page at a time; it folds when you leave.
        press(&mut v, &[KeyCode::Tab, KeyCode::End]);
        assert_eq!(on(&v), "More");
        assert!(text(&v).contains(" ◐ a-very-long-agent… ← atlas: Do your part"), "{}", text(&v));
        press(&mut v, &[KeyCode::Enter]);
        assert_eq!((on(&v), height(&v), chips(&v, 60).len()), (r#"Agent("nova")"#.into(), 1, 8));
        press(&mut v, &[KeyCode::Esc]);
        assert_eq!(strip_row(&v), row);
    }

    #[test]
    fn done_agents_fold_into_a_group_once_the_answer_is_in() {
        let story = Story::team().say("nova", "a").end("nova").answer("nova", "atlas", "a").say("vega", "b").end("vega").say("atlas", "x").end("atlas").answer("vega", "atlas", "b");
        assert!(strip_row(&story.view()).starts_with("─ ◐ atlas  ✓ nova  ✓ vega ──"), "{}", strip_row(&story.view()));
        let mut v = story.say("atlas", "Both fixed.").end("atlas").view();
        assert_eq!(strip_row(&v), "─ · atlas  ✓ 2 done ────────────────────────────────────────");
        press(&mut v, &[KeyCode::Tab, KeyCode::Right]);
        assert!(text(&v).contains(" ✓ nova   a\n ✓ vega   b\n"), "{}", text(&v));
        press(&mut v, &[KeyCode::Up]);
        assert_eq!(on(&v), r#"Agent("nova")"#, "every key opens the group");
    }

    #[test]
    fn the_agent_you_are_on_stays_yours_while_others_come_and_go() {
        let story = Story::team();
        let mut v = story.view();
        press(&mut v, &[KeyCode::Tab, KeyCode::Char('3')]);
        let story = story.say("nova", "a").end("nova").answer("nova", "atlas", "a").say("vega", "b").end("vega").say("atlas", "x").end("atlas").answer("vega", "atlas", "b").say("atlas", "Done.").end("atlas");
        v.set_data(story.data.clone());
        assert_eq!(on(&v), r#"Agent("vega")"#, "though it would be in the done group now");
        // The next request starts without it: the first one, then.
        v.set_data(story.you("atlas", "Tag it").data);
        assert_eq!(on(&v), r#"Agent("atlas")"#);
    }

    #[test]
    fn nothing_is_wider_than_the_pane_however_narrow() {
        let stories = [crowd().wants("mira", "push"), Story::team().tool("nova", "Read reader.rs"), Story::team().say("nova", "a").end("nova")];
        for story in stories {
            for width in [20_u16, 30, 40, 60, 100] {
                let mut v = story.view();
                v.set_composer_width(width);
                // Opened up, and along everyone on it.
                let keys = [KeyCode::Tab, KeyCode::End, KeyCode::Enter, KeyCode::Tab, KeyCode::Tab, KeyCode::Home].into_iter().chain([KeyCode::Right; 9]);
                for code in keys {
                    let line = strip_line(&v, usize::from(width));
                    assert_eq!(line.width(), usize::from(width), "{line}");
                    let drawn = chips(&v, usize::from(width));
                    if let Some(on) = selected(&v, &drawn) {
                        let chip = drawn.iter().find(|d| d.chip == on).unwrap();
                        assert!(line.to_string().contains(&format!(" {} ", chip.text())), "{width}: you are on {:?}: {line}", chip.text());
                    }
                    assert_eq!(screen(&v, width).iter().filter(|l| l.starts_with("─ ")).count(), 1, "one row");
                    v.handle_compose_key(key(code));
                }
            }
        }
    }

    #[test]
    fn the_chip_you_are_on_is_one_block_and_nothing_else_is() {
        // At work, done, asking you, stopped, and each level: every colour a chip has.
        let mut story = crowd().say("nova", "a").end("nova").wants("vega", "push").end_as("lyra", ItemStatus::Failed);
        story.data.visibility = vec![("nova".into(), Visibility::Replies), ("juno".into(), Visibility::Steps)];
        let mut v = story.view();
        press(&mut v, &[KeyCode::Tab, KeyCode::End, KeyCode::Enter, KeyCode::Home]);
        let mut seen = Vec::new();
        for _ in 0..8 {
            let on = chips(&v, 60).into_iter().find(|d| Some(&d.chip) == selected(&v, &chips(&v, 60)).as_ref()).unwrap();
            let height = crate::compose::desired_height(&v, 60);
            let mut term = Terminal::new(TestBackend::new(60, height)).unwrap();
            term.draw(|f| crate::compose::render(f, &v)).unwrap();
            let lit: Vec<_> = term.backend().buffer().content().iter().filter(|c| c.modifier.contains(Modifier::REVERSED)).cloned().collect();
            assert_eq!(lit.iter().map(|c| c.symbol()).collect::<String>(), format!(" {} ", on.text()));
            assert!(lit.iter().all(|c| c.style() == lit[0].style() && c.fg == Color::Reset && c.bg == Color::Reset), "{}", on.text());
            seen.push(on.text());
            press(&mut v, &[KeyCode::Right]);
        }
        for part in ["✓ nova+", "! vega needs you", "× lyra stopped", "◐ juno++"] {
            assert!(seen.iter().any(|s| s == part), "{part} in {seen:?}");
        }
        press(&mut v, &[KeyCode::Esc]);
        assert!(strip_line(&v, 60).spans.iter().all(|s| !s.style.add_modifier.contains(Modifier::REVERSED)), "nothing, in the message box");
    }

    #[test]
    fn more_agents_than_fit_come_a_page_at_a_time_and_none_that_needs_you_is_lost() {
        let mut v = crowd().wants("mira", "push").view();
        press(&mut v, &[KeyCode::Tab, KeyCode::End, KeyCode::Enter, KeyCode::Home]);
        // Along a page nothing but the highlight moves, and one step turns it.
        let mut pages: Vec<String> = Vec::new();
        for _ in 0..8 {
            let row = strip_row(&v);
            if pages.last() != Some(&row) {
                pages.push(row);
            }
            press(&mut v, &[KeyCode::Right]);
        }
        assert_eq!(pages, [
            "─ · atlas  ◐ nova  ◐ vega  ◐ lyra  ◐ orion  ! 3 › ──────────",
            "─ ‹ 5  ◐ a-very-long-agent…  ◐ juno  ! mira needs you ──────",
        ]);
        // Every page is full, the last one too, at any width: no chip off its
        // end, or off its start, would still fit.
        let all = chips(&v, 200);
        for width in 40..100 {
            for on in &all {
                let page = page(&all, Some(&on.chip), width);
                let cols = |r: std::ops::Range<usize>| 2 + 2 * OFF_END_COLS + all[r].iter().map(Drawn::cols).sum::<usize>();
                assert!(all[page.clone()].iter().any(|d| d.chip == on.chip), "{width}: {page:?}");
                let next = if page.end < all.len() { page.start..page.end + 1 } else { page.start.saturating_sub(1)..page.end };
                assert!(next == page || cols(next) > width, "{width}: {page:?} on {}", on.text());
            }
        }
    }

    #[test]
    fn a_short_pane_drops_the_peek_before_the_strip_and_the_message_box_last() {
        let mut v = Story::team().view();
        press(&mut v, &[KeyCode::Tab]);
        let at = |rows: u16| {
            let mut term = Terminal::new(TestBackend::new(60, rows)).unwrap();
            term.draw(|f| crate::compose::render(f, &v)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..rows).flat_map(|y| (0..60).map(move |x| (x, y))).map(|p| buf[p].symbol().to_string()).collect::<String>()
        };
        let short = at(6);
        assert!(short.contains("◐ nova") && short.contains("type to write to atlas") && !short.contains("you asked"), "{short}");
        assert!(at(2).contains("type to write to atlas"));
    }
}
