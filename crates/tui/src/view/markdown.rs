//! Agent prose as styled terminal lines: the Markdown agents write (bold,
//! code, italics, links, headings, lists, quotes, fenced blocks) shown as text
//! styles, the markers themselves dropped.  Plain terminal output: it wraps
//! to the width and scrolls natively, like everything in the stream.

use std::path::Path;
use std::sync::Arc;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::util::{Editor, char_width, pct_decode};

/// Inline code and fenced blocks.
pub const CODE: Color = Color::Blue;

/// One styled run on a rendered line, optionally carrying an OSC 8 hyperlink URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: Style,
    pub url: Option<String>,
}

/// One character, its style, and an optional hyperlink target.
#[derive(Clone, PartialEq, Eq)]
struct Cell {
    ch: char,
    style: Style,
    url: Option<Arc<str>>,
}

impl Cell {
    fn plain(ch: char, style: Style) -> Self {
        Self { ch, style, url: None }
    }
}

/// `text` as lines at most `width` columns wide.
pub fn md_lines(text: &str, width: usize, base: Style) -> Vec<Line<'static>> {
    md_rich_lines(text, width, base).into_iter().map(runs_to_line).collect()
}

/// `text` as styled runs at most `width` columns wide, keeping link targets
/// for terminals that support OSC 8 hyperlinks.
pub fn md_rich_lines(text: &str, width: usize, base: Style) -> Vec<Vec<Run>> {
    md_rich_lines_with(text, width, base, Editor::from_env())
}

pub(crate) fn md_rich_lines_with(text: &str, width: usize, base: Style, editor: Editor) -> Vec<Vec<Run>> {
    let width = width.max(8);
    let code = base.fg(CODE).bg(Color::Reset);
    let mut out = Vec::new();
    let mut fenced = false;
    let lines: Vec<&str> = text.split('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        i += 1;
        let trimmed = raw.trim_start();
        // | a | b |, then | --- | --- |: a table, up to its last `|` row.
        if !fenced && trimmed.starts_with('|') && lines.get(i).is_some_and(|l| is_rule(l)) {
            let mut end = i + 1;
            while lines.get(end).is_some_and(|l| l.trim_start().starts_with('|')) {
                end += 1;
            }
            out.extend(table(raw, lines[i], &lines[i + 1..end], width, base, code, editor));
            i = end;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            // Kept as written, spaces and all, broken only at the width.
            let cells: Vec<Cell> = raw.chars().map(|c| Cell::plain(c, code)).collect();
            for chunk in break_cells(&cells, width.saturating_sub(2).max(1)) {
                let mut line = vec![Cell::plain(' ', base), Cell::plain(' ', base)];
                line.extend_from_slice(chunk);
                out.push(to_runs(&line));
            }
            if cells.is_empty() {
                out.push(Vec::new());
            }
            continue;
        }
        let (prefix, body, style) = block(raw, base);
        let cells = inline(body, style, code, editor, true);
        out.extend(wrap_cells(&prefix, &cells, width));
    }
    out
}

fn runs_to_line(runs: Vec<Run>) -> Line<'static> {
    Line::from(runs.into_iter().map(|r| Span::styled(r.text, r.style)).collect::<Vec<_>>())
}

/// A line's block kind: what goes before it (and before each of its wrapped
/// lines), the text, and its style.
fn block(line: &str, base: Style) -> (Vec<Cell>, &str, Style) {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let pad = |n: usize| -> Vec<Cell> { (0..n).map(|_| Cell::plain(' ', base)).collect() };
    // # Heading
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && rest[hashes..].starts_with(' ') {
        return (Vec::new(), rest[hashes..].trim(), base.add_modifier(Modifier::BOLD));
    }
    // - item, * item, + item
    if let Some(item) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ ")) {
        let mut p = pad(indent);
        p.extend([Cell::plain('•', base), Cell::plain(' ', base)]);
        return (p, item, base);
    }
    // 1. item, 1) item
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && (rest[digits..].starts_with(". ") || rest[digits..].starts_with(") ")) {
        let mut p = pad(indent);
        p.extend(rest[..digits + 2].chars().map(|c| Cell::plain(c, base)));
        return (p, &rest[digits + 2..], base);
    }
    // > quote
    if let Some(q) = rest.strip_prefix("> ").or_else(|| rest.strip_prefix('>')) {
        let dim = base.add_modifier(Modifier::DIM);
        return (vec![Cell::plain('│', dim), Cell::plain(' ', dim)], q, dim);
    }
    (pad(indent), rest, base)
}

/// The text with `**bold**`, `` `code` ``, `*italic*`, `_italic_` and
/// `[label](url)` styled and their markers dropped. A marker only counts when
/// it closes later on the line (and, for the single ones, sits on a word
/// boundary), so `snake_case`, `2*3*4` and a lone backtick stay as written.
fn inline(text: &str, base: Style, code: Style, editor: Editor, allow_links: bool) -> Vec<Cell> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::with_capacity(n);
    let (mut bold, mut italic) = (false, None::<char>);
    let mut i = 0;
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    let style = |bold: bool, italic: bool| {
        let mut s = base;
        if bold {
            s = s.add_modifier(Modifier::BOLD);
        }
        if italic {
            s = s.add_modifier(Modifier::ITALIC);
        }
        s
    };
    while i < n {
        let c = chars[i];
        // `code`: everything up to the next backtick, as written.
        if c == '`'
            && let Some(len) = chars[i + 1..].iter().position(|x| *x == '`')
            && len > 0
        {
            // Code inside bold is bold code.
            let st = if bold { code.add_modifier(Modifier::BOLD) } else { code };
            out.extend(chars[i + 1..i + 1 + len].iter().map(|c| Cell::plain(*c, st)));
            i += len + 2;
            continue;
        }
        // [label](url): compact clickable link; keeps line numbers from file://#L… fragments.
        if allow_links
            && c == '['
            && (i == 0 || chars[i - 1] != '!')
            && let Some((label, raw_url, next_i)) = parse_link(&chars, i)
            && let Some((display_label, target_url)) = resolve_link(&label, &raw_url, editor)
        {
            let mut link_style = style(bold, italic.is_some()).add_modifier(Modifier::UNDERLINED);
            if link_style.fg.is_none() {
                link_style = link_style.fg(CODE);
            }
            let code_link_style = code.add_modifier(Modifier::UNDERLINED);
            let url: Arc<str> = Arc::from(target_url);
            for mut cell in inline(&display_label, link_style, code_link_style, editor, false) {
                cell.url = Some(Arc::clone(&url));
                out.push(cell);
            }
            i = next_i;
            continue;
        }
        // **bold**
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            let opens = !bold && chars.get(i + 2).is_some_and(|c| !c.is_whitespace()) && find_pair(&chars, i + 2, "**").is_some();
            if opens || bold {
                bold = !bold;
                i += 2;
                continue;
            }
        }
        // *italic*, _italic_
        if (c == '*' || c == '_') && italic == Some(c) && !word(chars.get(i + 1)) {
            italic = None;
            i += 1;
            continue;
        }
        if (c == '*' || c == '_')
            && italic.is_none()
            && !word(if i == 0 { None } else { chars.get(i - 1) })
            && chars.get(i + 1).is_some_and(|c| !c.is_whitespace())
            && closes_single(&chars, i + 1, c)
        {
            italic = Some(c);
            i += 1;
            continue;
        }
        out.push(Cell::plain(c, style(bold, italic.is_some())));
        i += 1;
    }
    out
}

/// Parse `[label](url)` starting at `chars[from] == '['`.
fn parse_link(chars: &[char], from: usize) -> Option<(String, String, usize)> {
    let n = chars.len();
    let mut j = from + 1;
    let mut depth = 0usize;
    let mut in_code = false;
    while j < n {
        match chars[j] {
            '`' => in_code = !in_code,
            '[' if !in_code => depth += 1,
            ']' if !in_code => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
        j += 1;
    }
    if j >= n || j == from + 1 || chars.get(j + 1) != Some(&'(') {
        return None;
    }
    let label: String = chars[from + 1..j].iter().collect();
    if label.trim().is_empty() {
        return None;
    }
    let url_start = j + 2;
    let (raw_url, next_i) = if chars.get(url_start) == Some(&'<') {
        let mut k = url_start + 1;
        while k < n && chars[k] != '>' {
            if chars[k].is_control() {
                return None;
            }
            k += 1;
        }
        if k >= n || chars.get(k + 1) != Some(&')') {
            return None;
        }
        (chars[url_start + 1..k].iter().collect::<String>(), k + 2)
    } else {
        let mut k = url_start;
        let mut parens = 0usize;
        while k < n {
            let ch = chars[k];
            if ch.is_whitespace() || ch.is_control() {
                return None;
            }
            match ch {
                '(' => parens += 1,
                ')' => {
                    if parens == 0 {
                        break;
                    }
                    parens -= 1;
                }
                _ => {}
            }
            k += 1;
        }
        if k >= n || k == url_start {
            return None;
        }
        (chars[url_start..k].iter().collect::<String>(), k + 1)
    };
    if raw_url.is_empty() {
        return None;
    }
    Some((label, raw_url, next_i))
}

/// Turn a parsed Markdown link into `(visible_label, target_url)`, only for
/// known safe URL schemes. `file:///path#L10-L20` links keep their line range
/// on the visible label and target `$EDITOR`'s URL scheme when available.
fn resolve_link(label: &str, raw_url: &str, editor: Editor) -> Option<(String, String)> {
    let lower = raw_url.to_ascii_lowercase();
    if lower.starts_with("file://") {
        let rest = &raw_url[7..];
        let rest = if rest.len() >= 10 && rest[..10].eq_ignore_ascii_case("localhost/") { &rest[9..] } else { rest };
        if !rest.starts_with('/') {
            return None;
        }
        let (encoded_path, frag) = rest.split_once('#').map_or((rest, None), |(p, f)| (p, Some(f)));
        let decoded = pct_decode(encoded_path).unwrap_or_else(|| encoded_path.to_string());
        let (line, suffix) = frag.and_then(parse_line_fragment).map_or((None, None), |(l, s)| (Some(l), Some(s)));
        let target = editor.url(Path::new(&decoded), line);
        let display = match (line, suffix) {
            (Some(start), Some(sfx)) => {
                let already = label.contains(&format!(":{start}")) || label.contains(&format!("#L{start}")) || label.contains(&format!("#l{start}"));
                if already {
                    label.to_string()
                } else if let Some(inner) = strip_single_backticks(label) {
                    format!("`{inner}{sfx}`")
                } else {
                    format!("{label}{sfx}")
                }
            }
            _ => label.to_string(),
        };
        return Some((display, target));
    }
    const SCHEMES: &[&str] = &["https://", "http://", "mailto:", "zed://", "vscode://", "cursor://", "axel-links://"];
    if SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Some((label.to_string(), raw_url.to_string()));
    }
    None
}

/// Strip matching outer single backticks when `s` is one inline code span.
fn strip_single_backticks(s: &str) -> Option<&str> {
    let inner = s.strip_prefix('`')?.strip_suffix('`')?;
    (!inner.is_empty() && !inner.contains('`')).then_some(inner)
}

/// Parse `#L10`, `#L10-L20`, `#L10-20`, or `#L10C5` into `(start_line, ":10" | ":10-20")`.
fn parse_line_fragment(frag: &str) -> Option<(usize, String)> {
    let rest = frag.strip_prefix('L').or_else(|| frag.strip_prefix('l'))?;
    let start_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if start_len == 0 {
        return None;
    }
    let start: usize = rest[..start_len].parse().ok()?;
    if start == 0 {
        return None;
    }
    let tail = &rest[start_len..];
    if tail.is_empty() {
        return Some((start, format!(":{start}")));
    }
    if let Some(after_dash) = tail.strip_prefix('-') {
        let after_l = after_dash.strip_prefix('L').or_else(|| after_dash.strip_prefix('l')).unwrap_or(after_dash);
        let end_len = after_l.bytes().take_while(u8::is_ascii_digit).count();
        if end_len > 0
            && end_len == after_l.len()
            && let Ok(end) = after_l[..end_len].parse::<usize>()
            && end >= start
        {
            return Some((start, format!(":{start}-{end}")));
        }
    }
    if let Some(after_c) = tail.strip_prefix('C').or_else(|| tail.strip_prefix('c'))
        && !after_c.is_empty()
        && after_c.bytes().all(|b| b.is_ascii_digit())
    {
        return Some((start, format!(":{start}")));
    }
    None
}

/// Where `pat` next occurs at or after `from`.
fn find_pair(chars: &[char], from: usize, pat: &str) -> Option<usize> {
    let p: Vec<char> = pat.chars().collect();
    (from..chars.len().saturating_sub(p.len() - 1)).find(|&j| chars[j..j + p.len()] == p[..])
}

/// A single `marker` after `from` that closes an italic: not doubled, after a
/// non-space, before a non-word.
fn closes_single(chars: &[char], from: usize, marker: char) -> bool {
    (from..chars.len()).any(|j| {
        chars[j] == marker
            && chars.get(j + 1) != Some(&marker)
            && j > from
            && !chars[j - 1].is_whitespace()
            && !chars.get(j + 1).is_some_and(|c| c.is_alphanumeric())
    })
}

/// A table's `| --- | :---: |` line.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.contains('-') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// How a column lines up, from its rule cell.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Align {
    Left,
    Center,
    Right,
}

/// A table row's cells, split at the `|`s outside code (and not escaped).
fn row_cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut cells = vec![String::new()];
    let mut code = false;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cells.last_mut().unwrap().push('|');
                chars.next();
            }
            '`' => {
                code = !code;
                cells.last_mut().unwrap().push(c);
            }
            '|' if !code => cells.push(String::new()),
            _ => cells.last_mut().unwrap().push(c),
        }
    }
    // The closing `|` leaves an empty cell behind.
    if cells.len() > 1 && cells.last().is_some_and(|c| c.trim().is_empty()) {
        cells.pop();
    }
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

/// A table as aligned columns: the header bold, a rule under it, columns
/// split by `│`. Columns too wide for `width` share it, widest first, and
/// their text wraps within the column.
fn table(header: &str, rule: &str, body: &[&str], width: usize, base: Style, code: Style, editor: Editor) -> Vec<Vec<Run>> {
    let aligns: Vec<Align> = row_cells(rule)
        .iter()
        .map(|c| match (c.starts_with(':'), c.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        })
        .collect();
    let bold = base.add_modifier(Modifier::BOLD);
    let mut rows: Vec<Vec<Vec<Cell>>> = vec![row_cells(header).iter().map(|c| inline(c, bold, code.add_modifier(Modifier::BOLD), editor, true)).collect()];
    rows.extend(body.iter().map(|l| row_cells(l).iter().map(|c| inline(c, base, code, editor, true)).collect()));
    let n = rows.iter().map(Vec::len).max().unwrap_or(0).max(aligns.len());
    for r in &mut rows {
        r.resize(n, Vec::new());
    }
    if n == 0 {
        return Vec::new();
    }
    // Widths: each column's longest cell, then the widest ones shrunk until
    // the row fits (down to a few columns each).
    let mut widths: Vec<usize> = (0..n).map(|c| rows.iter().map(|r| cells_width(&r[c])).max().unwrap_or(0).max(1)).collect();
    let room = width.saturating_sub(3 * (n - 1));
    const MIN: usize = 6;
    while widths.iter().sum::<usize>() > room {
        let (at, w) = widths.iter().copied().enumerate().max_by_key(|(_, w)| *w).unwrap();
        if w <= MIN {
            break;
        }
        widths[at] -= 1;
    }
    let dim = base.add_modifier(Modifier::DIM);
    let mut out = Vec::new();
    for (ri, row) in rows.iter().enumerate() {
        let wrapped: Vec<Vec<Vec<Cell>>> = row.iter().zip(&widths).map(|(cell, w)| wrap_words(cell, *w)).collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        for li in 0..height {
            let mut line: Vec<Cell> = Vec::new();
            for (c, w) in widths.iter().enumerate() {
                if c > 0 {
                    line.extend([Cell::plain(' ', base), Cell::plain('│', dim), Cell::plain(' ', base)]);
                }
                let text = wrapped[c].get(li).map(Vec::as_slice).unwrap_or(&[]);
                let gap = w.saturating_sub(cells_width(text));
                let (before, after) = match aligns.get(c).copied().unwrap_or(Align::Left) {
                    Align::Left => (0, gap),
                    Align::Right => (gap, 0),
                    Align::Center => (gap / 2, gap - gap / 2),
                };
                line.extend((0..before).map(|_| Cell::plain(' ', base)));
                line.extend_from_slice(text);
                // No trailing spaces after the last column.
                if c + 1 < n {
                    line.extend((0..after).map(|_| Cell::plain(' ', base)));
                }
            }
            out.push(to_runs(&line));
        }
        if ri == 0 {
            let mut line: Vec<Cell> = Vec::new();
            for (c, w) in widths.iter().enumerate() {
                if c > 0 {
                    line.extend([Cell::plain('─', dim), Cell::plain('┼', dim), Cell::plain('─', dim)]);
                }
                line.extend((0..*w).map(|_| Cell::plain('─', dim)));
            }
            out.push(to_runs(&line));
        }
    }
    out
}

/// Word-wrap styled text to `width`, `prefix` before the first line and as
/// much space before the rest (so a list item's lines line up under its text).
fn wrap_cells(prefix: &[Cell], cells: &[Cell], width: usize) -> Vec<Vec<Run>> {
    let hang: Vec<Cell> = prefix.iter().map(|c| Cell::plain(' ', c.style)).collect();
    let room = width.saturating_sub(cells_width(prefix)).max(4);
    wrap_words(cells, room)
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let mut full = if i == 0 { prefix.to_vec() } else { hang.clone() };
            full.extend(l);
            to_runs(&full)
        })
        .collect()
}

/// Styled text word-wrapped to lines of at most `room` terminal cells. A
/// word longer than the line breaks where it must, never inside a wide
/// character; a word with CJK in it, which needs no space to break, runs on
/// from where the line stands.
fn wrap_words(cells: &[Cell], room: usize) -> Vec<Vec<Cell>> {
    let room = room.max(1);
    let mut lines: Vec<Vec<Cell>> = Vec::new();
    let mut cur: Vec<Cell> = Vec::new();
    let mut used = 0usize;
    // Words, each with the space cell that came before it (its own style).
    let mut words: Vec<(Option<Cell>, Vec<Cell>)> = vec![(None, Vec::new())];
    for cell in cells {
        if cell.ch == ' ' {
            words.push((Some(cell.clone()), Vec::new()));
        } else {
            words.last_mut().unwrap().1.push(cell.clone());
        }
    }
    for (space, word) in words {
        let word_width = cells_width(&word);
        let is_cjk = word.iter().any(|c| char_width(c.ch) > 1);
        let first = word.first().map_or(0, |c| char_width(c.ch));
        let runs_on = is_cjk && used + 1 + first <= room;
        if !cur.is_empty() && used + 1 + word_width > room && !runs_on {
            lines.push(std::mem::take(&mut cur));
            used = 0;
        }
        if !cur.is_empty() {
            cur.push(space.unwrap_or_else(|| Cell::plain(' ', Style::default())));
            used += 1;
        }
        for cell in word {
            let w = char_width(cell.ch);
            if used + w > room && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                used = 0;
            }
            cur.push(cell);
            used += w;
        }
    }
    lines.push(cur);
    lines
}

/// `cells` cut into runs of at most `room` terminal cells, never inside a
/// wide character (one wider than `room` still takes a run of its own).
fn break_cells(cells: &[Cell], room: usize) -> Vec<&[Cell]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut used = 0usize;
    for (i, c) in cells.iter().enumerate() {
        let w = char_width(c.ch);
        if used + w > room && i > start {
            out.push(&cells[start..i]);
            start = i;
            used = 0;
        }
        used += w;
    }
    if start < cells.len() {
        out.push(&cells[start..]);
    }
    out
}

/// The terminal cells `cells` take.
fn cells_width(cells: &[Cell]) -> usize {
    cells.iter().map(|c| char_width(c.ch)).sum()
}

/// Cells as styled runs, grouping adjacent cells with identical style and URL.
fn to_runs(cells: &[Cell]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut text = String::new();
    let mut style: Option<Style> = None;
    let mut url: Option<Arc<str>> = None;
    for cell in cells {
        if (style != Some(cell.style) || url != cell.url) && !text.is_empty() {
            runs.push(Run {
                text: std::mem::take(&mut text),
                style: style.unwrap_or_default(),
                url: url.as_deref().map(str::to_string),
            });
        }
        style = Some(cell.style);
        url = cell.url.clone();
        text.push(cell.ch);
    }
    if !text.is_empty() {
        runs.push(Run {
            text,
            style: style.unwrap_or_default(),
            url: url.as_deref().map(str::to_string),
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn span<'a>(lines: &'a [Line], content: &str) -> &'a Span<'a> {
        lines.iter().flat_map(|l| l.spans.iter()).find(|s| s.content == content).unwrap_or_else(|| panic!("no span {content:?} in {:?}", text(lines)))
    }

    #[test]
    fn bold_and_code_lose_their_markers_and_keep_their_look() {
        let l = md_lines("- **`rust/Cargo.lock`:** my interrupted `cargo update` changed it", 200, Style::default());
        assert_eq!(text(&l), vec!["• rust/Cargo.lock: my interrupted cargo update changed it"]);
        let path = span(&l, "rust/Cargo.lock").style;
        assert!(path.fg == Some(CODE) && path.add_modifier.contains(Modifier::BOLD), "code inside bold is bold code");
        assert!(span(&l, ":").style.add_modifier.contains(Modifier::BOLD), "the colon is still bold");
        assert_eq!(span(&l, "cargo update").style.fg, Some(CODE));
    }

    #[test]
    fn markers_that_arent_markdown_stay() {
        let l = md_lines("use snake_case and 2*3*4, a lone ` and **unclosed", 200, Style::default());
        assert_eq!(text(&l), vec!["use snake_case and 2*3*4, a lone ` and **unclosed"]);
        let l = md_lines("an *emphasised* word and _another_ one", 200, Style::default());
        assert_eq!(text(&l), vec!["an emphasised word and another one"]);
        assert!(span(&l, "emphasised").style.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn headings_lists_and_quotes() {
        let l = md_lines("## What I would do\n1. first\n> quoted", 200, Style::default());
        assert_eq!(text(&l), vec!["What I would do", "1. first", "│ quoted"]);
        assert!(span(&l, "What I would do").style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_list_item_wraps_under_its_text() {
        let l = md_lines("- one two three four five six", 14, Style::default());
        assert_eq!(text(&l), vec!["• one two", "  three four", "  five six"]);
    }

    #[test]
    fn a_fenced_block_keeps_its_spacing_and_drops_its_fences() {
        let l = md_lines("run:\n```sh\n  cargo test  -p axel\n```\nthen", 40, Style::default());
        assert_eq!(text(&l), vec!["run:", "    cargo test  -p axel", "then"]);
        let code = span(&l, "  cargo test  -p axel").style;
        assert_eq!((code.fg, code.bg), (Some(CODE), Some(Color::Reset)), "use the terminal's background");
    }

    #[test]
    fn a_table_is_drawn_as_aligned_columns() {
        let md = "before\n| | Message | Thinking |\n| --- | --- | ---: |\n| Who sees it | The user | **Nobody** |\n| Here | `text` | pill |\nafter";
        let l = md_lines(md, 200, Style::default());
        assert_eq!(
            text(&l),
            vec![
                "before",
                "            │ Message  │ Thinking",
                "────────────┼──────────┼─────────",
                "Who sees it │ The user │   Nobody",
                "Here        │ text     │     pill",
                "after",
            ]
        );
        assert!(span(&l, "Message").style.add_modifier.contains(Modifier::BOLD), "the header is bold");
        assert!(span(&l, "Nobody").style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(span(&l, "text").style.fg, Some(CODE));
    }

    #[test]
    fn a_table_too_wide_wraps_within_its_columns() {
        let md = "| a | b |\n| - | - |\n| one | the quick brown fox jumps over the lazy dog |";
        let l = md_lines(md, 20, Style::default());
        assert!(text(&l).iter().all(|r| r.chars().count() <= 20), "{:?}", text(&l));
        assert_eq!(text(&l)[2], "one │ the quick");
        assert_eq!(text(&l)[3], "    │ brown fox");
    }

    #[test]
    fn chinese_prose_tables_and_code_fit_the_width_in_cells() {
        let width = crate::util::text_width;
        let l = md_lines("- 修复**登录**页面的错误，然后运行 `cargo test` 检查结果", 20, Style::default());
        assert!(text(&l).iter().all(|r| width(r) <= 20), "{:?}", text(&l));
        assert_eq!(text(&l)[0], "• 修复登录页面的错误");
        assert!(text(&l)[1].starts_with("  "), "the item's lines hang under its text: {:?}", text(&l));
        let md = "| 文件 | 说明 |\n| - | - |\n| a.rs | 修复登录页面的错误并添加测试 |";
        let l = md_lines(md, 20, Style::default());
        assert!(text(&l).iter().all(|r| width(r) <= 20), "{:?}", text(&l));
        assert_eq!(text(&l)[0], "文件 │ 说明");
        let l = md_lines("```\n修复登录页面的错误并添加测试\n```", 11, Style::default());
        assert_eq!(text(&l), vec!["  修复登录", "  页面的错", "  误并添加", "  测试"]);
    }

    #[test]
    fn pipes_in_code_or_escaped_stay_in_their_cell() {
        assert_eq!(row_cells("| `a|b` | c \\| d |"), vec!["`a|b`", "c | d"]);
        // A lone `|` line with no rule under it is just text.
        assert_eq!(text(&md_lines("| not a table", 80, Style::default())), vec!["| not a table"]);
    }

    #[test]
    fn markdown_links_collapse_to_their_label_and_keep_line_numbers() {
        let md = "修复：在 [index.html](file:///Users/me/apms/index.html#L1028-L1034) 和 [init.lua](file:///Users/me/init.lua#L12) 里，见 [Docs](https://axel.md/docs)。";
        let rich = md_rich_lines_with(md, 200, Style::default(), Editor::Zed);
        let plain: String = rich[0].iter().map(|r| r.text.as_str()).collect();
        assert_eq!(plain, "修复：在 index.html:1028-1034 和 init.lua:12 里，见 Docs。");
        let links: Vec<(&str, &str)> = rich[0].iter().filter_map(|r| r.url.as_deref().map(|u| (r.text.as_str(), u))).collect();
        assert_eq!(
            links,
            vec![
                ("index.html:1028-1034", "zed://file/Users/me/apms/index.html:1028"),
                ("init.lua:12", "zed://file/Users/me/init.lua:12"),
                ("Docs", "https://axel.md/docs"),
            ]
        );
        // Existing line numbers on the label aren't duplicated.
        let dup = md_rich_lines_with("[index.html:1028-1034](file:///Users/me/index.html#L1028-L1034)", 200, Style::default(), Editor::Cursor);
        assert_eq!(dup[0][0].text, "index.html:1028-1034");
        assert_eq!(dup[0][0].url.as_deref(), Some("cursor://file/Users/me/index.html:1028"));
        // File editor drops the `#L` fragment so macOS `open` doesn't choke.
        let file = md_rich_lines_with("[a b.rs](file:///w/my%20repo/a%20b.rs#L7)", 200, Style::default(), Editor::File);
        assert_eq!(file[0][0].text, "a b.rs:7");
        assert_eq!(file[0][0].url.as_deref(), Some("file:///w/my%20repo/a%20b.rs"));
    }

    #[test]
    fn links_stay_literal_in_code_and_unknown_schemes() {
        let md = "code `[a](file:///x)` and note [foo](bar) and ![img](https://example.com/a.png)";
        let rich = md_rich_lines_with(md, 200, Style::default(), Editor::Zed);
        let plain: String = rich[0].iter().map(|r| r.text.as_str()).collect();
        assert_eq!(plain, "code [a](file:///x) and note [foo](bar) and ![img](https://example.com/a.png)");
        assert!(rich[0].iter().all(|r| r.url.is_none()), "{:?}", rich[0]);
    }

    #[test]
    fn links_wrap_cleanly_and_keep_table_columns_compact() {
        let md = "| 文件 | 说明 |\n| - | - |\n| [index.html](file:///Users/me/very/long/path/index.html#L10-L20) | 修复 |";
        let rich = md_rich_lines_with(md, 40, Style::default(), Editor::VsCode);
        let rows: Vec<String> = rich.iter().map(|r| r.iter().map(|x| x.text.as_str()).collect()).collect();
        assert_eq!(rows[2], "index.html:10-20 │ 修复");
        assert!(rich[2].iter().any(|r| r.url.as_deref() == Some("vscode://file/Users/me/very/long/path/index.html:10")));
        // Parentheses inside URLs stay intact.
        let wiki = md_rich_lines_with("[Rust](https://en.wikipedia.org/wiki/Rust_(programming_language))", 200, Style::default(), Editor::File);
        assert_eq!(wiki[0][0].text, "Rust");
        assert_eq!(wiki[0][0].url.as_deref(), Some("https://en.wikipedia.org/wiki/Rust_(programming_language)"));
    }
}
