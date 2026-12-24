//! Suggestions for the `/command` being typed, the way [`crate::mention`]
//! suggests `@name`s: type `/` at the start of the composer and press Tab to
//! show the agent's slash commands under the input; ↑/↓ pick one, Tab or
//! Enter puts it in, Esc hides the list.
//! Pure: it reads a [`TextInput`] and the command list, and edits the input.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::input::TextInput;
use crate::theme;
use crate::util::{cells, fuzzy_score, text_width};

/// The most suggestions shown at once.
pub const MAX_ROWS: usize = 5;

/// A slash command the agent offers (mirrors `axel_acp::socket::SlashCommand`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashCommand {
    /// Without the leading `/`.
    pub name: String,
    pub description: String,
    /// What the command takes after its name, when it takes anything.
    pub hint: Option<String>,
}

/// Commands matching `query`, best first: names starting with it, then fuzzy
/// matches. An empty query lists them all, in order.
pub fn matches<'a>(query: &str, commands: &'a [SlashCommand]) -> Vec<&'a SlashCommand> {
    let q = query.to_lowercase();
    let mut scored: Vec<(u8, u32, usize)> = commands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let lower = c.name.to_lowercase();
            if lower.starts_with(&q) {
                Some((0, 0, i))
            } else {
                fuzzy_score(&q, &lower).map(|s| (1, u32::MAX - s, i))
            }
        })
        .collect();
    scored.sort();
    scored.into_iter().map(|(_, _, i)| &commands[i]).collect()
}

/// The suggestion list's state: whether Tab opened it and which row is picked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashMenu {
    sel: usize,
    opened: bool,
}

impl SlashMenu {
    /// What the list shows for `input` now: empty when the cursor isn't on a
    /// leading `/command`, Tab hasn't opened it, or the name is typed in full.
    pub fn options<'a>(&self, input: &TextInput, commands: &'a [SlashCommand]) -> Vec<&'a SlashCommand> {
        if !self.opened {
            return Vec::new();
        }
        Self::matching_options(input, commands)
    }

    fn matching_options<'a>(input: &TextInput, commands: &'a [SlashCommand]) -> Vec<&'a SlashCommand> {
        let Some(query) = input.command_at_cursor() else { return Vec::new() };
        let found = matches(&query, commands);
        if let [only] = found.as_slice()
            && only.name.eq_ignore_ascii_case(&query)
        {
            return Vec::new();
        }
        found
    }

    /// Whether Tab would open the list for `input` (a leading `/command`
    /// with something to suggest).
    pub fn can_open(&self, input: &TextInput, commands: &[SlashCommand]) -> bool {
        !self.opened && !Self::matching_options(input, commands).is_empty()
    }

    /// Open the list (after the caller fetched `commands` for a Tab press).
    pub fn open(&mut self) {
        self.opened = true;
        self.sel = 0;
    }

    /// The highlighted row, within `n` options.
    pub fn selected(&self, n: usize) -> usize {
        self.sel.min(n.saturating_sub(1))
    }

    /// Feed a key: `true` when the list took it (open, move, accept, hide). Any
    /// other key is the input's, and starts the pick over at the top.
    pub fn handle_key(&mut self, key: KeyEvent, input: &mut TextInput, commands: &[SlashCommand]) -> bool {
        if input.command_at_cursor().is_none() {
            self.opened = false;
        }
        if key.code == KeyCode::Tab && key.modifiers.is_empty() && self.can_open(input, commands) {
            self.open();
            return true;
        }
        let options = self.options(input, commands);
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        if !options.is_empty() {
            let n = options.len();
            let sel = self.selected(n);
            match key.code {
                KeyCode::Up if plain => self.sel = sel.checked_sub(1).unwrap_or(n - 1),
                KeyCode::Char('p') if ctrl => self.sel = sel.checked_sub(1).unwrap_or(n - 1),
                KeyCode::Down if plain => self.sel = (sel + 1) % n,
                KeyCode::Char('n') if ctrl => self.sel = (sel + 1) % n,
                KeyCode::Tab | KeyCode::Enter if key.modifiers.is_empty() => {
                    let name = options[sel].name.clone();
                    input.complete_command(&name);
                    self.opened = false;
                    self.sel = 0;
                }
                KeyCode::Esc => {
                    self.opened = false;
                    self.sel = 0;
                }
                _ => {
                    self.sel = 0;
                    return false;
                }
            }
            return true;
        }
        self.sel = 0;
        false
    }

    /// Rows for the list, `width` wide, indented by `indent`: `/name`, then
    /// the hint and description dimmed; the picked one highlighted, scrolled
    /// to keep it in view; at most [`MAX_ROWS`].
    pub fn lines(&self, input: &TextInput, commands: &[SlashCommand], indent: usize, width: usize) -> Vec<Line<'static>> {
        let options = self.options(input, commands);
        let sel = self.selected(options.len());
        let first = sel.saturating_sub(MAX_ROWS - 1);
        let room = width.saturating_sub(indent + 1).max(1);
        // Names line up: as wide as the widest shown, within half the room.
        let name_w = options.iter().map(|c| text_width(&c.name) + 1).max().unwrap_or(0).min(room / 2);
        options
            .iter()
            .enumerate()
            .skip(first)
            .take(MAX_ROWS)
            .map(|(i, c)| {
                let name = crate::util::ellipsize(&format!("/{}", c.name), name_w.max(1));
                let pad = " ".repeat(name_w.saturating_sub(text_width(&name)));
                let about = match &c.hint {
                    Some(h) if c.description.is_empty() => h.clone(),
                    Some(h) => format!("{h} · {}", c.description),
                    None => c.description.clone(),
                };
                let about_room = room.saturating_sub(name_w + 4);
                let about = crate::util::ellipsize(about.lines().next().unwrap_or(""), about_room.max(1));
                let style = Style::default();
                let (mark, style) = if i == sel { ("›", style.bold().reversed()) } else { (" ", style) };
                let mut spans = vec![
                    Span::raw(" ".repeat(indent.saturating_sub(2))),
                    Span::styled(format!("{mark} "), theme::accent()),
                    Span::styled(format!(" {name}{pad} "), style),
                ];
                if about_room > 0 && !about.is_empty() {
                    spans.push(Span::styled(format!(" {about}"), theme::dim()));
                }
                Line::from(spans)
            })
            .collect()
    }

    /// Rows the list takes for `input`.
    pub fn height(&self, input: &TextInput, commands: &[SlashCommand]) -> u16 {
        cells(self.options(input, commands).len().min(MAX_ROWS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<SlashCommand> {
        [("model", "Switch the model", Some("<name>")), ("compact", "Compact the conversation", None), ("context", "Show context use", None), ("review", "Review a PR", None)]
            .iter()
            .map(|(n, d, h)| SlashCommand { name: n.to_string(), description: d.to_string(), hint: h.map(str::to_string) })
            .collect()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_str(m: &mut SlashMenu, input: &mut TextInput, s: &str) {
        for c in s.chars() {
            if !m.handle_key(key(KeyCode::Char(c)), input, &commands()) {
                input.handle_key(key(KeyCode::Char(c)));
            }
        }
    }

    fn shown(m: &SlashMenu, input: &TextInput) -> Vec<String> {
        m.options(input, &commands()).into_iter().map(|c| c.name.clone()).collect()
    }

    #[test]
    fn tab_opens_the_list_and_letters_narrow_it() {
        let (mut m, mut input) = (SlashMenu::default(), TextInput::new());
        type_str(&mut m, &mut input, "/");
        assert!(shown(&m, &input).is_empty(), "no list until Tab: the composer keeps its height");
        assert_eq!(m.height(&input, &commands()), 0);
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        assert_eq!(shown(&m, &input), ["model", "compact", "context", "review"]);
        type_str(&mut m, &mut input, "co");
        assert_eq!(shown(&m, &input), ["compact", "context"]);
        type_str(&mut m, &mut input, "m");
        assert_eq!(shown(&m, &input), ["compact"]);
    }

    #[test]
    fn tab_or_enter_puts_the_picked_command_in_with_a_space() {
        let (mut m, mut input) = (SlashMenu::default(), TextInput::new());
        type_str(&mut m, &mut input, "/co");
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        assert!(m.handle_key(key(KeyCode::Down), &mut input, &commands()));
        assert!(m.handle_key(key(KeyCode::Enter), &mut input, &commands()));
        assert_eq!(input.text(), "/context ");
        assert!(shown(&m, &input).is_empty(), "the list closes once the command is in");
        assert!(!m.handle_key(key(KeyCode::Enter), &mut input, &commands()), "the next Enter sends");
    }

    #[test]
    fn completing_replaces_the_whole_first_word_and_keeps_the_rest() {
        let mut input = TextInput::with_text("/mxx sonnet");
        input.text_start();
        input.right();
        input.right();
        let mut m = SlashMenu::default();
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        assert_eq!(input.text(), "/model sonnet");
        assert_eq!(input.cursor(), "/model ".len());
    }

    #[test]
    fn only_a_leading_slash_word_is_a_command() {
        for text in ["see /model", "a/b", "/model now", "plain"] {
            let mut m = SlashMenu::default();
            let mut input = TextInput::with_text(text);
            assert!(!m.handle_key(key(KeyCode::Tab), &mut input, &commands()), "{text}");
            assert_eq!(input.text(), text);
        }
        let mut m = SlashMenu::default();
        let mut input = TextInput::with_text("/model");
        assert!(!m.handle_key(key(KeyCode::Tab), &mut input, &commands()), "nothing left to complete");
    }

    #[test]
    fn esc_hides_the_list_and_arrows_wrap() {
        let (mut m, mut input) = (SlashMenu::default(), TextInput::new());
        type_str(&mut m, &mut input, "/");
        assert!(!m.handle_key(key(KeyCode::Up), &mut input, &commands()), "closed lists leave arrows to the editor");
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        assert!(m.handle_key(key(KeyCode::Up), &mut input, &commands()));
        assert_eq!(m.selected(4), 3, "up from the top wraps to the bottom");
        assert!(m.handle_key(key(KeyCode::Esc), &mut input, &commands()));
        assert!(shown(&m, &input).is_empty());
        type_str(&mut m, &mut input, "c");
        assert!(shown(&m, &input).is_empty(), "still hidden until Tab");
    }

    #[test]
    fn rows_show_the_hint_and_description() {
        let (mut m, mut input) = (SlashMenu::default(), TextInput::with_text("/mo"));
        assert!(m.handle_key(key(KeyCode::Tab), &mut input, &commands()));
        let rows: Vec<String> = m.lines(&input, &commands(), 2, 60).iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("/model") && rows[0].contains("<name> · Switch the model"), "{}", rows[0]);
    }
}
