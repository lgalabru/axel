//! Filled braille histories: input above zero, output below, oldest on the left.
use axel_i18n::t;
use ratatui::{style::{Color, Style}, text::{Line, Span}};
use crate::{theme, util::{format_tokens, text_width}};

// A one-hour history and a modest terminal panel bound every rendering pass.
const SAMPLES_MAX: usize = 60;
const WIDTH_MAX: usize = 240;
const HEIGHT_MAX: usize = 13;

#[derive(Clone, Copy)]
enum Direction { Up, Down }

pub(crate) fn lines(input: &[i64], output: &[i64], width: usize, height: usize) -> Vec<Line<'static>> {
    assert!(input.len() <= SAMPLES_MAX && output.len() <= SAMPLES_MAX);
    let (width, height) = (width.min(WIDTH_MAX), height.min(HEIGHT_MAX));
    if width < 2 || height < 5 { return Vec::new(); }
    let top = (height - 3) / 2;
    let bottom = height - 3 - top;
    let input_peak = input.iter().copied().max().unwrap_or(0).max(0);
    let output_peak = output.iter().copied().max().unwrap_or(0).max(0);
    let mut result = Vec::with_capacity(height);
    result.push(Line::from(Span::styled(t!("↑ input · peak {peak} tokens/min", peak = format_tokens(input_peak)), theme::dim())));
    result.extend(half(input, width, top, input_peak, Direction::Up));
    let left = t!("1h ago");
    let right = if input_peak == 0 && output_peak == 0 { t!("no usage · now") } else { t!("now") };
    result.push(Line::from(Span::styled(format!("{left}{}{right}", "─".repeat(width.saturating_sub(text_width(left) + text_width(right)))), theme::dim())));
    result.extend(half(output, width, bottom, output_peak, Direction::Down));
    result.push(Line::from(Span::styled(t!("↓ output · peak {peak} tokens/min", peak = format_tokens(output_peak)), theme::dim())));
    assert_eq!(result.len(), height);
    result
}

/// Fill the panel width without inventing intermediate measurements. Narrow
/// panels retain the peak in each interval so brief bursts remain visible.
fn levels(series: &[i64], columns: usize, dots: usize, peak: i64) -> Vec<usize> {
    assert!(columns <= WIDTH_MAX * 2 && dots <= HEIGHT_MAX * 4);
    (0..columns).map(|x| {
        if series.is_empty() || peak <= 0 { return 0; }
        let start = x * series.len() / columns;
        let end = ((x + 1) * series.len()).div_ceil(columns).min(series.len());
        let value = series[start..end].iter().copied().max().unwrap_or(0).max(0);
        // u128 keeps even saturated token counters safe during scaling.
        ((value as u128 * dots as u128).div_ceil(peak as u128) as usize).min(dots)
    }).collect()
}

fn half(series: &[i64], width: usize, height: usize, peak: i64, direction: Direction) -> Vec<Line<'static>> {
    assert!(width <= WIDTH_MAX && height <= HEIGHT_MAX);
    let heights = levels(series, width * 2, height * 4, peak);
    (0..height).map(|row| {
        let distance = match direction { Direction::Up => height - 1 - row, Direction::Down => row };
        let color = if distance * 3 >= height * 2 { Color::Rgb(211, 185, 102) }
            else if distance * 3 >= height { Color::Rgb(157, 192, 112) }
            else { Color::Rgb(107, 180, 132) };
        Line::from(heights.as_chunks::<2>().0.iter().map(|pair| {
            let left = pair[0].saturating_sub(distance * 4).min(4);
            let right = pair[1].saturating_sub(distance * 4).min(4);
            Span::styled(glyph(left, right, direction).to_string(), Style::default().fg(color))
        }).collect::<Vec<_>>())
    }).collect()
}

fn glyph(left: usize, right: usize, direction: Direction) -> char {
    assert!(left <= 4 && right <= 4);
    let (l, r) = match direction {
        Direction::Up => ([0x40, 0x04, 0x02, 0x01], [0x80, 0x20, 0x10, 0x08]),
        Direction::Down => ([0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]),
    };
    if left == 0 && right == 0 { return ' '; }
    char::from_u32(0x2800 + l[..left].iter().sum::<u32>() + r[..right].iter().sum::<u32>())
        .expect("eight braille bits always form a valid Unicode scalar")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bars_grow_outward_and_zero_is_blank() {
        assert_eq!(glyph(1, 1, Direction::Up), '⣀');
        assert_eq!(glyph(1, 1, Direction::Down), '⠉');
        assert_eq!(glyph(4, 4, Direction::Up), '⣿');
        assert_eq!(glyph(0, 0, Direction::Down), ' ');
        assert_eq!(levels(&[0, i64::MAX], 4, 20, i64::MAX), vec![0, 0, 20, 20]);
    }
    #[test]
    fn endpoints_scales_and_empty_history_are_honest() {
        assert_eq!(levels(&[10, 0, 0, 20], 2, 4, 20), vec![2, 4]);
        let graph = lines(&[0; 60], &[0; 60], 50, 11);
        assert_eq!(graph.len(), 11);
        assert!(graph[5].to_string().contains("no usage"));
        assert!(graph[1..5].iter().all(|line| line.to_string().trim().is_empty()));
        let graph = lines(&[100], &[10], 50, 11);
        assert!(graph[0].to_string().contains("100 tokens/min"));
        assert!(graph[10].to_string().contains("10 tokens/min"));
        assert!(lines(&[], &[], 1, 1).is_empty());
    }
}
