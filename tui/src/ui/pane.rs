use super::{DEFAULT_COLOR, frame_type, label, printable};
use crate::{
    items,
    settings::{Action, Chrome, PaneDefaultColors, Panes},
    style::fit,
    text,
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use serde_json::{Map, Value};
use std::borrow::Cow;
use unicode_width::UnicodeWidthStr;

pub(super) fn pane_rectangle(area: Rect, value: &Value) -> Option<Rect> {
    split_rectangle(area, value).filter(|rect| rect.width >= 3 && rect.height >= 3)
}

/// A pane's share of `area`, however small.
pub(crate) fn split_rectangle(area: Rect, value: &Value) -> Option<Rect> {
    let [x, y, width, height] = items(value) else {
        return None;
    };
    let (x, y, width, height) = (x.as_f64()?, y.as_f64()?, width.as_f64()?, height.as_f64()?);
    let axis = |fraction: f64, size| (fraction.clamp(0.0, 1.0) * f64::from(size)).round() as u16;
    let left = axis(x, area.width);
    let top = axis(y, area.height);
    let width = axis(x + width, area.width).saturating_sub(left);
    let height = axis(y + height, area.height).saturating_sub(top);
    Some(Rect::new(area.x + left, area.y + top, width, height))
}

pub(super) fn neighbor_rank(
    source: Rect,
    candidate: Rect,
    action: Action,
) -> Option<(u16, u32, std::cmp::Reverse<u16>)> {
    let (gap, from, to) = match action {
        Action::FocusLeft => (
            source.left().checked_sub(candidate.right())?,
            (source.top(), source.bottom()),
            (candidate.top(), candidate.bottom()),
        ),
        Action::FocusRight => (
            candidate.left().checked_sub(source.right())?,
            (source.top(), source.bottom()),
            (candidate.top(), candidate.bottom()),
        ),
        Action::FocusUp => (
            source.top().checked_sub(candidate.bottom())?,
            (source.left(), source.right()),
            (candidate.left(), candidate.right()),
        ),
        Action::FocusDown => (
            candidate.top().checked_sub(source.bottom())?,
            (source.left(), source.right()),
            (candidate.left(), candidate.right()),
        ),
        _ => return None,
    };
    let overlap = from.1.min(to.1).checked_sub(from.0.max(to.0))?;
    if overlap == 0 {
        return None;
    }
    // Compare doubled centers to keep half-cell positions exact.
    let center_distance =
        (u32::from(from.0) + u32::from(from.1)).abs_diff(u32::from(to.0) + u32::from(to.1));
    Some((gap, center_distance, std::cmp::Reverse(overlap)))
}

#[inline]
fn rgb(value: &Value, fallback: Color) -> Color {
    value.as_u64().map_or(fallback, |n| {
        Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
    })
}

#[inline]
fn ansi_color(code: Option<&u8>) -> Option<Color> {
    let index = char::from(*code?).to_digit(16)?;
    Some(Color::Indexed(index as u8))
}

#[inline]
fn is_ascii_printable_cell(symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    bytes.len() == 1 && (0x20..=0x7e).contains(&bytes[0])
}

#[inline]
fn bool_flag(obj: Option<&Map<String, Value>>, key: &str) -> bool {
    obj.and_then(|map| map.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[derive(Default)]
pub(super) struct PaneHighlights {
    /// The pane commands act on, even while the keyboard is elsewhere.
    pub(super) active: bool,
    pub(super) selection: bool,
    pub(super) search: bool,
}

fn search_span(hit: &Value) -> Option<std::ops::RangeInclusive<(u64, u64)>> {
    let position = |point: &Value| match items(point) {
        [x, y] => Some((y.as_u64()?, x.as_u64()?)),
        _ => None,
    };
    Some(position(&hit["start"])?..=position(&hit["end"])?)
}

/// Names a pane whose split is too small to show, so it does not look lost.
pub(super) fn draw_small_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    pane: &Value,
    active: bool,
    chrome: Chrome,
) {
    let name = format!("{} {}", if active { "▹" } else { "·" }, label(pane));
    let full = format!("{name} (too small)");
    let width = usize::from(area.width);
    let style = Style::new().fg(chrome.text);
    frame.render_widget(
        Paragraph::new(Line::styled(
            if full.width() <= width {
                full
            } else {
                fit(&name, width)
            },
            if active { style.bold() } else { style },
        )),
        Rect {
            height: area.height.min(1),
            ..area
        },
    );
}

pub(super) fn draw_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    pane: &Value,
    focused: bool,
    options: Panes,
    chrome: Chrome,
    highlights: PaneHighlights,
) -> Rect {
    let snapshot = &pane["frame"];
    let roles = &snapshot["color_roles"];
    let use_terminal_colors = options.default_colors == PaneDefaultColors::Terminal;
    let foreground = if use_terminal_colors && roles["inherit"][0] == true {
        DEFAULT_COLOR
    } else {
        rgb(&snapshot["fg"], DEFAULT_COLOR)
    };
    let background = if use_terminal_colors && roles["inherit"][1] == true {
        DEFAULT_COLOR
    } else {
        rgb(&snapshot["bg"], DEFAULT_COLOR)
    };
    let ansi_rows = if options.ansi_palette == PaneDefaultColors::Terminal {
        items(&roles["ansi_rows"])
    } else {
        &[]
    };
    let role_rows = if use_terminal_colors || !ansi_rows.is_empty() {
        items(&roles["rows"])
    } else {
        &[]
    };
    // The pane's own background is painted over the inner area below.
    let mut block = Block::default().style(chrome.style());
    if options.borders {
        block = block
            .borders(Borders::ALL)
            .border_type(frame_type(focused))
            .border_style(Style::new().fg(if focused {
                chrome.accent
            } else {
                chrome.border
            }));
    }
    if options.headers {
        let marker = match (focused, highlights.active) {
            (true, _) => "▸",
            (false, true) => "▹",
            (false, false) => "·",
        };
        let style = Style::new().fg(if focused { chrome.accent } else { chrome.text });
        let room = usize::from(area.width).saturating_sub(6);
        // Its last frame can outlive the connection and would look live.
        let status = if pane["terminal"]["connected"] == false {
            printable(text(&pane["terminal"], "status"))
        } else {
            Cow::Borrowed("")
        };
        let status = fit(&status, room.saturating_sub(8));
        let taken = if status.is_empty() {
            0
        } else {
            status.width() + 3
        };
        let mut title = vec![Span::styled(
            format!(
                " {marker} {} ",
                fit(&label(pane), room.saturating_sub(taken))
            ),
            if focused || highlights.active {
                style.bold()
            } else {
                style
            },
        )];
        if !status.is_empty() {
            title.push(Span::styled("! ", Style::new().fg(chrome.warning).bold()));
            title.push(Span::styled(
                format!("{status} "),
                Style::new().fg(chrome.text),
            ));
        }
        block = block.title(Line::from(title));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if !snapshot.is_object() {
        frame.render_widget(Paragraph::new("  Waiting for terminal…"), inner);
        return inner;
    }
    let selected_match = if highlights.search {
        search_span(&snapshot["search"]["selected"])
    } else {
        None
    };
    let buffer = frame.buffer_mut();
    buffer.set_style(inner, Style::new().bg(background));
    let columns = snapshot["cols"].as_u64().unwrap_or_default();
    let inner_width = usize::from(inner.width);
    let selection_rows = highlights
        .selection
        .then(|| items(&snapshot["selection_rows"]));
    let mut links = items(&snapshot["links"])
        .iter()
        .filter_map(|link| {
            (crate::platform::LINKS_SUPPORTED && crate::pane_links::web_url(text(link, "uri")))
                .then_some((link["start"].as_u64()?, link["end"].as_u64()?))
        })
        .peekable();
    for (y, row) in items(&snapshot["cells"])
        .iter()
        .take(inner.height.into())
        .enumerate()
    {
        let row_cells = items(row);
        let row_roles = role_rows
            .get(y)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .as_bytes();
        let ansi = ansi_rows
            .get(y)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .as_bytes();
        let selection = selection_rows.and_then(|rows| rows.get(y)).and_then(|row| {
            let [start, end] = items(row) else {
                return None;
            };
            Some(start.as_u64()?..=end.as_u64()?)
        });
        let row_base = (y as u64).saturating_mul(columns);
        for (x, cell) in row_cells.iter().take(inner_width).enumerate() {
            // `cols` is the server's word; a huge one must not overflow.
            let index = row_base.saturating_add(x as u64);
            while links.peek().is_some_and(|&(_, end)| end < index) {
                links.next();
            }
            let obj = cell.as_object();
            if bool_flag(obj, "spacer_tail") {
                continue;
            }
            let wide = row_cells
                .get(x + 1)
                .and_then(Value::as_object)
                .is_some_and(|next| bool_flag(Some(next), "spacer_tail"));
            // The legacy RGB fields already have inverse applied. Undo that
            // swap before asking the outer terminal to reverse logical roles.
            let roles = row_roles
                .get(x)
                .filter(|byte| (b'0'..=b'7').contains(byte))
                .map_or(0, |byte| byte - b'0');
            let reversed = roles & 4 != 0;
            let fg_color = if let Some(index) = ansi_color(ansi.get(2 * x)) {
                index
            } else if roles & 1 != 0 {
                foreground
            } else {
                let key = if reversed { "bg" } else { "fg" };
                obj.and_then(|map| map.get(key))
                    .map_or(foreground, |v| rgb(v, foreground))
            };
            let bg_color = if let Some(index) = ansi_color(ansi.get(2 * x + 1)) {
                index
            } else if roles & 2 != 0 {
                background
            } else {
                let key = if reversed { "fg" } else { "bg" };
                obj.and_then(|map| map.get(key))
                    .map_or(background, |v| rgb(v, background))
            };
            let mut style = Style::new().fg(fg_color).bg(bg_color);
            if reversed {
                style = style.add_modifier(Modifier::REVERSED);
            }
            if let Some(map) = obj {
                for (property, flag) in [
                    ("bold", Modifier::BOLD),
                    ("faint", Modifier::DIM),
                    ("italic", Modifier::ITALIC),
                    ("strikethrough", Modifier::CROSSED_OUT),
                ] {
                    if map.get(property).and_then(Value::as_bool).unwrap_or(false) {
                        style = style.add_modifier(flag);
                    }
                }
            }
            if links.peek().is_some_and(|&(start, _)| start <= index)
                || obj
                    .and_then(|map| map.get("underline"))
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind != "none")
            {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            let symbol = obj
                .and_then(|map| map.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            // No cell is wider than two columns: a longer symbol would be printed
            // over whatever follows, and a zero-width one would shift the rest of
            // the row. A two-column symbol the server counted as one is kept, as
            // the two may simply measure it differently.
            let symbol = if bool_flag(obj, "invisible") || (wide && x + 1 == inner_width) {
                " "
            } else if is_ascii_printable_cell(symbol) {
                symbol
            } else if !(1..=2).contains(&symbol.width()) || symbol.chars().any(char::is_control) {
                " "
            } else {
                symbol
            };
            if selected_match
                .as_ref()
                .is_some_and(|hit| hit.contains(&(y as u64, x as u64)))
            {
                style = if reversed {
                    style.remove_modifier(Modifier::REVERSED)
                } else {
                    style.add_modifier(Modifier::REVERSED)
                }
                .add_modifier(Modifier::BOLD);
            } else if selection
                .as_ref()
                .is_some_and(|range| range.contains(&(x as u64)))
            {
                style = match (chrome.selection_text, chrome.selection_background) {
                    (None, None) if reversed => style.remove_modifier(Modifier::REVERSED),
                    (None, None) => style.add_modifier(Modifier::REVERSED),
                    (text, background) => {
                        let (text, background) = if reversed {
                            (background, text)
                        } else {
                            (text, background)
                        };
                        if let Some(color) = text {
                            style = style.fg(color);
                        }
                        if let Some(color) = background {
                            style = style.bg(color);
                        }
                        style
                    }
                };
            }
            if let Some(target) = buffer.cell_mut((inner.x + x as u16, inner.y + y as u16)) {
                target.set_symbol(symbol).set_style(style);
            }
        }
    }
    if focused
        && let [x, y] = items(&snapshot["cursor"])
        && let (Some(x), Some(y)) = (x.as_u64(), y.as_u64())
        && x < u64::from(inner.width)
        && y < u64::from(inner.height)
    {
        frame.set_cursor_position(Position::new(inner.x + x as u16, inner.y + y as u16));
    }
    inner
}
