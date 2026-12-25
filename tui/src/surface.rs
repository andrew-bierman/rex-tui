//! What every rex-tui surface shares: popup frames, key hints and measured text.
use crate::settings::Chrome;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Clears `bounds` for a popup and returns its frame.
pub(crate) fn overlay<'a>(
    frame: &mut Frame<'_>,
    bounds: Rect,
    title: impl Into<Line<'a>>,
    border: Color,
    chrome: Chrome,
) -> Block<'a> {
    frame.render_widget(Clear, bounds);
    // A wide character that starts just left of the popup also covers the
    // popup's border column, and the terminal would never be sent the border.
    if let Some(x) = bounds.x.checked_sub(1) {
        let buffer = frame.buffer_mut();
        for y in bounds.top()..bounds.bottom() {
            if let Some(cell) = buffer.cell_mut((x, y))
                && cell.symbol().width() > 1
            {
                cell.set_symbol(" ");
            }
        }
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title)
        .style(chrome.style())
        .border_style(Style::new().fg(border))
}

/// Fits `text` in `width` columns, ending in an ellipsis when it was cut.
/// Control characters become spaces.
pub(crate) fn ellipsize(text: &str, width: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.width() <= width {
        return text;
    }
    let Some(budget) = width.checked_sub(1) else {
        return String::new();
    };
    let mut used = 0;
    let mut cut: String = text
        .graphemes(true)
        .take_while(|grapheme| {
            used += grapheme.width();
            used <= budget
        })
        .collect();
    cut.push('…');
    cut
}

/// One key and what it does. When space runs out, the highest rank goes first.
pub(crate) struct Hint {
    pub key: String,
    pub label: &'static str,
    pub rank: u8,
}

impl Hint {
    pub fn new(key: &str, label: &'static str, rank: u8) -> Self {
        Self {
            key: key.into(),
            label,
            rank,
        }
    }
}

pub(crate) fn hints_width(hints: &[Hint], gap: usize) -> usize {
    hints
        .iter()
        .map(|hint| hint.key.width() + 1 + hint.label.width())
        .sum::<usize>()
        + gap * hints.len().saturating_sub(1)
}

/// Drops whole hints, least important first, until the rest fit.
pub(crate) fn fit_hints(mut hints: Vec<Hint>, gap: usize, width: usize) -> Vec<Hint> {
    while hints_width(&hints, gap) > width {
        let Some((index, _)) = hints.iter().enumerate().max_by_key(|(_, hint)| hint.rank) else {
            break;
        };
        hints.remove(index);
    }
    hints
}

pub(crate) fn hint_spans(hints: &[Hint], gap: usize, chrome: Chrome) -> Vec<Span<'static>> {
    let mut spans = Vec::with_capacity(hints.len() * 3);
    for (index, hint) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.push(Span::styled(
            hint.key.clone(),
            Style::new().fg(chrome.accent),
        ));
        spans.push(Span::raw(format!(" {}", hint.label)));
    }
    spans
}

/// The key line of a popup.
pub(crate) fn key_line(keys: &[(&str, &'static str)], chrome: Chrome) -> Line<'static> {
    let hints: Vec<_> = keys
        .iter()
        .map(|(key, label)| Hint::new(key, label, 0))
        .collect();
    Line::from(hint_spans(&hints, 2, chrome))
}

/// A list row that marks the chosen entry by glyph and by a full-width bar.
pub(crate) fn choice_line(text: &str, chosen: bool, width: usize, chrome: Chrome) -> Line<'static> {
    let marker = if chosen { "› " } else { "  " };
    let mut row = ellipsize(&format!("{marker}{text}"), width);
    if !chosen {
        return Line::raw(row);
    }
    row.push_str(&" ".repeat(width.saturating_sub(row.width())));
    Line::styled(row, chrome.selection())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, widgets::Paragraph};

    pub(crate) fn screen_rows(buffer: &Buffer) -> Vec<String> {
        buffer
            .content()
            .chunks(usize::from(buffer.area.width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    /// The first cell of `needle`, wherever it is on the screen.
    pub(crate) fn find(buffer: &Buffer, needle: &str) -> (u16, u16) {
        let wanted: Vec<_> = needle.graphemes(true).collect();
        for y in 0..buffer.area.height {
            for x in 0..(buffer.area.width + 1).saturating_sub(wanted.len() as u16) {
                if (0..wanted.len()).all(|i| buffer[(x + i as u16, y)].symbol() == wanted[i]) {
                    return (x, y);
                }
            }
        }
        panic!(
            "{needle:?} is not on screen:\n{}",
            screen_rows(buffer).join("\n")
        );
    }

    #[test]
    fn ellipsis_counts_columns_and_keeps_graphemes_whole() {
        assert_eq!(ellipsize("shell", 5), "shell");
        assert_eq!(ellipsize("shells", 5), "shel…");
        assert_eq!(ellipsize("日本語", 5), "日本…");
        assert_eq!(ellipsize("日本語", 4), "日…");
        assert_eq!(ellipsize("a\nb", 9), "a b");
        assert_eq!(ellipsize("shell", 0), "");
    }

    #[test]
    fn hints_leave_whole_and_least_important_first() {
        let hints = || {
            vec![
                Hint::new("F1", "Help", 0),
                Hint::new("F8", "Split", 2),
                Hint::new("F10", "Exit", 1),
            ]
        };
        let keys = |width| {
            fit_hints(hints(), 1, width)
                .into_iter()
                .map(|hint| hint.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(25), ["F1", "F8", "F10"]);
        assert_eq!(keys(24), ["F1", "F10"]);
        assert_eq!(keys(8), ["F1"]);
        assert!(keys(3).is_empty());
    }

    #[test]
    fn a_wide_character_beside_a_popup_does_not_swallow_its_border() {
        let mut terminal = Terminal::new(TestBackend::new(12, 3)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("日日日日日日\n日日日日日日"), frame.area());
                let bounds = Rect::new(3, 0, 6, 3);
                let block = overlay(frame, bounds, "", Color::Cyan, Chrome::default());
                frame.render_widget(block, bounds);
            })
            .unwrap();
        // The backend holds only what the diff sent, as a real terminal does.
        let sent = terminal.backend().buffer();
        assert_eq!(sent[(3, 0)].symbol(), "╭");
        assert_eq!(sent[(3, 1)].symbol(), "│");
        assert_eq!(sent[(3, 1)].fg, Color::Cyan);
    }
}
