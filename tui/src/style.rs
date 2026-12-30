//! Shared chrome pieces, so every overlay and label truncates and frames alike.
use crate::settings::Chrome;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Padding},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[inline]
fn is_ascii_printable(text: &str) -> bool {
    text.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

/// Shortens `text` to at most `cells` columns, marking a cut with `…`.
pub(crate) fn fit(text: &str, cells: usize) -> String {
    if is_ascii_printable(text) {
        if text.len() <= cells {
            return text.to_owned();
        }
        let Some(room) = cells.checked_sub(1) else {
            return String::new();
        };
        let mut result = String::with_capacity(room + '…'.len_utf8());
        result.push_str(&text[..room]);
        result.push('…');
        return result;
    }
    if text.width() <= cells {
        return text.to_owned();
    }
    let Some(room) = cells.checked_sub(1) else {
        return String::new();
    };
    let mut result = String::with_capacity(text.len().min(room.saturating_mul(4)) + '…'.len_utf8());
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        used += grapheme.width();
        if used > room {
            break;
        }
        result.push_str(grapheme);
    }
    result.push('…');
    result
}

/// The end of `text` that fits in `cells`, for a field typed at its end.
pub(crate) fn tail(text: &str, cells: usize) -> &str {
    if is_ascii_printable(text) {
        return &text[text.len().saturating_sub(cells)..];
    }
    let mut start = text.len();
    let mut used = 0;
    for (index, grapheme) in text.grapheme_indices(true).rev() {
        used += grapheme.width();
        if used > cells {
            break;
        }
        start = index;
    }
    &text[start..]
}

pub(crate) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

/// The frame of an overlay. A heavy border always marks where keys go.
pub(crate) fn popup(chrome: Chrome, title: &str, width: u16) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Thick)
        .title(Line::styled(title.to_owned(), Style::new().bold()))
        .style(chrome.style())
        .border_style(Style::new().fg(chrome.accent))
        .padding(Padding::horizontal(u16::from(width >= 48)))
}

/// Only the marker takes the warning color: the message keeps the contrast of
/// ordinary text, whatever the palette.
pub(crate) fn alert(chrome: Chrome, message: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled("! ", Style::new().fg(chrome.warning).bold()),
        Span::styled(
            message.to_owned(),
            Style::new().fg(chrome.text).add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Under NO_COLOR crossterm writes color changes as `ESC[;m`, which also resets
/// reverse video and bold. With no colors left there is nothing to write.
pub(crate) fn strip_colors(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_truncates_with_ellipsis_and_handles_zero_width() {
        assert_eq!(fit("hello", 5), "hello");
        assert_eq!(fit("hello world", 5), "hell…");
        assert_eq!(fit("hello", 1), "…");
        assert_eq!(fit("hello", 0), "");
        assert_eq!(fit("世界abc", 5), "世界…");
        assert_eq!(fit("e\u{0301}fg", 2), "e\u{0301}…");
    }

    #[test]
    fn tail_keeps_trailing_graphemes_within_cell_budget() {
        assert_eq!(tail("abcdef", 4), "cdef");
        assert_eq!(tail("abc", 5), "abc");
        assert_eq!(tail("abc", 0), "");
        assert_eq!(tail("a世界b", 3), "界b");
    }

    #[test]
    fn centered_clamps_to_container_bounds() {
        let area = Rect::new(10, 5, 20, 10);
        assert_eq!(centered(area, 10, 4), Rect::new(15, 8, 10, 4));
        assert_eq!(centered(area, 40, 20), area);
    }

    #[test]
    fn strip_colors_resets_fg_and_bg() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer[(0, 0)].set_fg(Color::Red).set_bg(Color::Blue);
        strip_colors(&mut buffer);
        assert_eq!(buffer[(0, 0)].fg, Color::Reset);
        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
    }
}
