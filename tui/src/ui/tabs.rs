use super::{Screen, label};
use crate::{
    attention::{Attention, Status},
    items,
    settings::{Action, Chrome},
    style::fit,
    targeted, text,
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};
use serde_json::Value;
use std::borrow::Cow;
use unicode_width::UnicodeWidthStr;

impl Screen {
    pub fn cycle(&self, state: &Value, action: Action) -> Option<Value> {
        let (entries, current, field, op) = if action == Action::NextPane {
            (&state["panes"], &state["pane"], "pane", "select_pane")
        } else {
            (&state["windows"], &state["window"], "id", "select_window")
        };
        let entries = items(entries);
        if entries.len() < 2 || state["hosts"]["pending"] == true {
            return None;
        }
        let index = entries.iter().position(|entry| entry[field] == *current)?;
        let step = if action == Action::PreviousTab {
            entries.len() - 1
        } else {
            1
        };
        let next = &entries[(index + step) % entries.len()][field];
        let mut message = targeted(state, op);
        message[if field == "pane" { "pane" } else { "window" }] = next.clone();
        Some(message)
    }

    /// The tab drawn under `at`, by its ID.
    pub fn tab_at(&self, at: Position) -> Option<&str> {
        self.tab_areas
            .iter()
            .find_map(|(area, window)| area.contains(at).then_some(window.as_str()))
    }
}

pub(super) fn draw_tabs(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &Value,
    chrome: Chrome,
    attention: &Attention<'_>,
) -> Vec<(Rect, String)> {
    let active = items(&state["hosts"]["rows"])
        .iter()
        .find(|host| host["active"] == true);
    let host = active.map_or(Cow::Borrowed("Workspace"), label);
    let session = items(&state["sessions"])
        .iter()
        .find(|session| !session["id"].is_null() && session["id"] == state["session"])
        .map(label)
        .filter(|session| !session.is_empty());
    let room = usize::from(area.width.saturating_sub(4));
    let mut title = Vec::with_capacity(4);
    title.push(Span::raw(" "));
    if let Some(session) = session {
        let host = fit(&host, room / 2);
        let session = fit(&session, room.saturating_sub(host.width() + 3));
        title.push(Span::raw(format!("{host} › ")));
        title.push(Span::styled(session, Style::new().bold()));
    } else {
        title.push(Span::raw(fit(&host, room)));
    }
    title.push(Span::raw(" "));
    let block = Block::default()
        .title(Line::from(title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(chrome.border));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let windows = items(&state["windows"]);
    if windows.is_empty() {
        frame.render_widget(Paragraph::new("  No tab selected"), inner);
        return Vec::new();
    }
    let width = usize::from(inner.width);
    // Two columns at each end hold the marks for tabs out of view.
    let strip = width.saturating_sub(4);
    let state_host = text(state, "host");
    let state_session = text(state, "session");
    let mut tabs: Vec<(Line<'_>, usize)> = Vec::with_capacity(windows.len());
    let mut total_width = 0usize;
    let mut active_index = 0usize;
    for (index, tab) in windows.iter().enumerate() {
        let is_active = tab["id"] == state["window"];
        if is_active {
            active_index = index;
        }
        let badge = attention
            .tab(state_host, state_session, text(tab, "id"))
            .map_or("", Status::badge);
        let name = fit(&label(tab), strip.min(28).saturating_sub(4 + badge.width()));
        let line = if is_active {
            Line::styled(format!(" ▰ {badge}{name} "), chrome.selection())
        } else if badge.is_empty() {
            Line::raw(format!(" ▫ {name} "))
        } else {
            Line::from(vec![
                Span::raw(" ▫ "),
                Span::styled(badge, Style::new().fg(chrome.warning).bold()),
                Span::raw(format!("{name} ")),
            ])
        };
        let line_width = line.width();
        total_width += line_width;
        tabs.push((line, line_width));
    }
    let (mut start, mut end) = (0, tabs.len());
    if total_width > width {
        start = active_index;
        end = start + 1;
        let mut room = strip.saturating_sub(tabs[start].1);
        while start > 0 && tabs[start - 1].1 <= room {
            start -= 1;
            room -= tabs[start].1;
        }
        while end < tabs.len() && tabs[end].1 <= room {
            room -= tabs[end].1;
            end += 1;
        }
    }
    let mut spans = Vec::with_capacity((end - start) * 3 + 2);
    if start > 0 {
        spans.push(Span::styled("‹ ", Style::new().bold()));
    }
    let more = end < tabs.len();
    let mut areas = Vec::with_capacity(end - start);
    let mut x = inner.x + if start > 0 { 2 } else { 0 };
    for ((tab, tab_width), window) in tabs.into_iter().zip(windows).take(end).skip(start) {
        let width = (tab_width as u16).min(inner.right().saturating_sub(x));
        areas.push((
            Rect::new(x, inner.y, width, 1),
            text(window, "id").to_owned(),
        ));
        x += width;
        let style = tab.style;
        spans.extend(tab.spans.into_iter().map(|span| span.patch_style(style)));
    }
    if more {
        spans.push(Span::styled(" ›", Style::new().bold()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
    areas
}
