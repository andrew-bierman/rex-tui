use super::{Screen, frame_type, label};
use crate::{
    attention::{Attention, Status},
    items,
    style::{fit, tail},
    text,
};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};
use unicode_width::UnicodeWidthStr;

#[derive(PartialEq, Eq)]
pub(super) struct RowId<'a>(pub(super) &'a str, pub(super) &'a str, pub(super) &'a str);

pub(super) type SidebarId = (String, String, String);

impl RowId<'_> {
    pub(super) fn owned(&self) -> SidebarId {
        (self.0.to_owned(), self.1.to_owned(), self.2.to_owned())
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct SidebarTarget {
    id: SidebarId,
    epoch: Value,
    disclosure: bool,
}

pub(crate) enum SidebarMouse {
    Ignore,
    Handled(Option<Value>),
}

pub(super) struct Row<'a> {
    host: &'a Value,
    session: Option<&'a Value>,
    tab: Option<&'a Value>,
    expanded: Option<bool>,
}

impl Row<'_> {
    pub(super) fn id(&self) -> RowId<'_> {
        RowId(
            text(self.host, "id"),
            self.session.map_or("", |session| text(session, "id")),
            self.tab.map_or("", |tab| text(tab, "id")),
        )
    }

    pub(super) fn open(&self) -> Value {
        let (action, args) = match self.session {
            Some(session) => (
                "navigate",
                json!({"session": session["id"], "window": self.tab.map_or("", |tab| text(tab, "id"))}),
            ),
            None => ("activate", json!({})),
        };
        json!({"op":"host", "action":action, "args":args, "host":self.host["id"], "epoch":self.host["epoch"]})
    }

    pub(super) fn active(&self, state: &Value) -> bool {
        self.host["active"] == true
            && self
                .session
                .is_none_or(|session| session["id"] == state["session"])
            && self.tab.is_none_or(|tab| tab["id"] == state["window"])
    }
}

fn contains_query(haystack: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if query.is_ascii() {
        let needle = query.as_bytes();
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle));
    }
    haystack.to_lowercase().contains(query)
}

fn normalized_query(raw: &str) -> Option<Cow<'_, str>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.is_ascii() {
        Some(Cow::Borrowed(trimmed))
    } else {
        Some(Cow::Owned(trimmed.to_lowercase()))
    }
}

pub(super) fn rows<'a>(
    state: &'a Value,
    folded: &HashMap<String, HashSet<String>>,
) -> Vec<Row<'a>> {
    sidebar_rows(state, folded, None)
}

fn sidebar_rows<'a>(
    state: &'a Value,
    folded: &HashMap<String, HashSet<String>>,
    query: Option<&str>,
) -> Vec<Row<'a>> {
    let matches = |item: &Value| query.is_none_or(|query| contains_query(&label(item), query));
    let mut result = Vec::new();
    for host in items(&state["hosts"]["rows"]) {
        let folded = folded.get(text(host, "id"));
        let sessions = items(&host["sessions"]);
        let host_matches = matches(host);
        let host_index = result.len();
        let host_expanded = query.is_some() || !folded.is_some_and(|ids| ids.contains(""));
        result.push(Row {
            host,
            session: None,
            tab: None,
            expanded: (!sessions.is_empty()).then_some(host_expanded),
        });
        if !host_expanded {
            continue;
        }
        for session in sessions {
            let session_matches = host_matches || matches(session);
            let session_index = result.len();
            let tabs = if query.is_some()
                || session["opened"] == true
                || (host["active"] == true && session["selected"] == true)
            {
                items(&session["tabs"])
            } else {
                &[]
            };
            let session_expanded =
                query.is_some() || !folded.is_some_and(|ids| ids.contains(text(session, "id")));
            result.push(Row {
                host,
                session: Some(session),
                tab: None,
                expanded: (!tabs.is_empty()).then_some(session_expanded),
            });
            if session_expanded {
                for tab in tabs.iter().filter(|tab| session_matches || matches(tab)) {
                    result.push(Row {
                        host,
                        session: Some(session),
                        tab: Some(tab),
                        expanded: None,
                    });
                }
            }
            if query.is_some() {
                if result.len() > session_index + 1 {
                    result[session_index].expanded = Some(true);
                } else if session_matches {
                    result[session_index].expanded = None;
                } else {
                    result.pop();
                }
            }
        }
        if query.is_some() {
            if result.len() > host_index + 1 {
                result[host_index].expanded = Some(true);
            } else if host_matches {
                result[host_index].expanded = None;
            } else {
                result.pop();
            }
        }
    }
    result
}

pub(super) struct SidebarFilter {
    pub(super) query: String,
    previous_selection: Option<SidebarId>,
}

impl Screen {
    pub fn follow_active_row(&mut self) {
        self.selected_id = None;
        self.sidebar_scrolled = false;
    }

    fn remember_selection(&mut self, rows: &[Row<'_>]) {
        self.selected_id = rows.get(self.selected).map(|row| row.id().owned());
    }

    fn restore_selection(&mut self, rows: &[Row<'_>], state: &Value) {
        if let Some((host, session, tab)) = &self.selected_id {
            let exact = RowId(host, session, tab);
            let session_fallback = RowId(host, session, "");
            let host_fallback = RowId(host, "", "");
            let mut session_idx = None;
            let mut host_idx = None;
            for (index, row) in rows.iter().enumerate() {
                let id = row.id();
                if id == exact {
                    self.selected = index;
                    return;
                }
                if session_idx.is_none() && id == session_fallback {
                    session_idx = Some(index);
                }
                if host_idx.is_none() && id == host_fallback {
                    host_idx = Some(index);
                }
            }
            if let Some(index) = session_idx.or(host_idx) {
                self.selected = index;
                return;
            }
        } else if let Some(index) = rows.iter().rposition(|row| row.active(state)) {
            self.selected = index;
            self.remember_selection(rows);
            return;
        }
        self.selected = self.selected.min(rows.len().saturating_sub(1));
    }

    pub fn start_filter(&mut self) {
        self.filter = Some(SidebarFilter {
            query: String::new(),
            previous_selection: self.selected_id.clone(),
        });
        self.sidebar_scrolled = false;
        self.sidebar_press = None;
        self.dirty = true;
    }

    pub fn filtering(&self) -> bool {
        self.filter.is_some()
    }

    pub fn stop_filter(&mut self) {
        if let Some(filter) = self.filter.take() {
            self.selected_id = filter.previous_selection;
            self.sidebar_scrolled = false;
            self.dirty = true;
        }
    }

    pub(super) fn visible_rows<'a>(&self, state: &'a Value) -> Vec<Row<'a>> {
        let query = self
            .filter
            .as_ref()
            .and_then(|filter| normalized_query(&filter.query));
        sidebar_rows(state, &self.folded, query.as_deref())
    }

    fn update_filter(&mut self, state: &Value) {
        let Some(filter) = self.filter.as_ref() else {
            return;
        };
        let Some(query) = normalized_query(&filter.query) else {
            self.selected_id = filter.previous_selection.clone();
            self.dirty = true;
            return;
        };
        let rows = sidebar_rows(state, &self.folded, Some(query.as_ref()));
        let matched = |row: &Row<'_>| {
            contains_query(
                &label(row.tab.or(row.session).unwrap_or(row.host)),
                query.as_ref(),
            )
        };
        let index = rows.iter().position(|row| {
            matched(row)
                && self
                    .selected_id
                    .as_ref()
                    .is_some_and(|(h, s, t)| row.id() == RowId(h, s, t))
        });
        self.selected = index.or_else(|| rows.iter().position(matched)).unwrap_or(0);
        self.remember_selection(&rows);
        self.dirty = true;
    }

    pub fn filter_paste(&mut self, state: &Value, text: &str) {
        let Some(filter) = self.filter.as_mut() else {
            return;
        };
        let remaining = 256usize.saturating_sub(filter.query.chars().count());
        filter
            .query
            .extend(text.chars().filter(|c| !c.is_control()).take(remaining));
        self.update_filter(state);
    }

    pub fn filter_key(&mut self, state: &Value, key: KeyEvent) -> Option<Value> {
        if key.kind == KeyEventKind::Release || !self.filtering() {
            return None;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) => self.stop_filter(),
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                if let Some(filter) = self.filter.as_mut() {
                    filter.query.clear();
                    self.update_filter(state);
                }
            }
            (KeyCode::Backspace, KeyModifiers::NONE) => {
                if let Some(filter) = self.filter.as_mut() {
                    filter.query.pop();
                    self.update_filter(state);
                }
            }
            (KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                self.filter_paste(state, c.encode_utf8(&mut [0; 4]));
            }
            (KeyCode::Enter, KeyModifiers::NONE) if key.kind == KeyEventKind::Press => {
                return self.navigate(state, key.code);
            }
            (
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown,
                KeyModifiers::NONE,
            ) => {
                return self.navigate(state, key.code);
            }
            _ => {}
        }
        None
    }

    pub fn reorder_sidebar(&mut self, state: &Value, direction: i8) -> Option<Value> {
        if !self.sidebar || self.filtering() || state["hosts"]["pending"] == true {
            return None;
        }
        let rows = rows(state, &self.folded);
        let row = if let Some((host, session, tab)) = &self.selected_id {
            rows.iter()
                .find(|row| row.id() == RowId(host, session, tab))?
        } else {
            self.restore_selection(&rows, state);
            rows.get(self.selected)?
        };
        if row.session.is_some() && row.host["connected"] != true {
            return None;
        }
        self.sidebar_scrolled = false;
        self.sidebar_press = None;
        self.dirty = true;
        Some(json!({
            "op":"host","action":"reorder","host":row.host["id"],"epoch":row.host["epoch"],
            "args":{ "direction":direction, "session":row.session.map(|session| text(session,"id")),
                     "window":row.tab.map(|tab| text(tab,"id")) }
        }))
    }

    pub fn navigate(&mut self, state: &Value, key: KeyCode) -> Option<Value> {
        let rows = self.visible_rows(state);
        let last = rows.len().saturating_sub(1);
        self.restore_selection(&rows, state);
        if matches!(
            key,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Enter
                | KeyCode::Char('j' | 'k')
        ) {
            self.sidebar_scrolled = false;
            self.sidebar_press = None;
        }
        match key {
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.selected = (self.selected + 1).min(last),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = last,
            KeyCode::PageUp => {
                self.selected = self
                    .selected
                    .saturating_sub(usize::from(self.sidebar_inner.height.max(1)))
            }
            KeyCode::PageDown => {
                self.selected =
                    (self.selected + usize::from(self.sidebar_inner.height.max(1))).min(last)
            }
            KeyCode::Left | KeyCode::Right => {
                let row = rows.get(self.selected)?;
                let RowId(host, session, tab) = row.id();
                match (key, row.expanded) {
                    (KeyCode::Left, Some(true)) => {
                        self.folded
                            .entry(host.into())
                            .or_default()
                            .insert(session.into());
                    }
                    (KeyCode::Right, Some(false)) => {
                        if let Some(ids) = self.folded.get_mut(host) {
                            ids.remove(session);
                        }
                    }
                    (KeyCode::Right, Some(true)) => self.selected += 1,
                    (KeyCode::Left, _) if !session.is_empty() => {
                        let parent = RowId(host, if tab.is_empty() { "" } else { session }, "");
                        if let Some(index) = rows.iter().position(|row| row.id() == parent) {
                            self.selected = index;
                        }
                    }
                    _ => return None,
                }
            }
            KeyCode::Enter => {
                self.dirty = true;
                return rows.get(self.selected).map(Row::open);
            }
            _ => return None,
        }
        self.dirty = true;
        self.remember_selection(&rows);
        None
    }

    pub fn cancel_sidebar_mouse(&mut self) {
        self.sidebar_press = None;
    }

    pub fn sidebar_mouse(&mut self, state: &Value, event: MouseEvent) -> SidebarMouse {
        if !event.modifiers.is_empty() {
            self.cancel_sidebar_mouse();
            return SidebarMouse::Ignore;
        }
        let at = Position::new(event.column, event.row);
        let inside = self.sidebar_inner.contains(at);
        if inside
            && matches!(
                event.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            )
        {
            self.cancel_sidebar_mouse();
            self.sidebar_scrolled = true;
            self.sidebar_offset = if event.kind == MouseEventKind::ScrollUp {
                self.sidebar_offset.saturating_sub(3)
            } else {
                self.sidebar_offset.saturating_add(3)
            };
            self.dirty = true;
            return SidebarMouse::Handled(None);
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => {}
            MouseEventKind::Drag(MouseButton::Left) if self.sidebar_press.is_some() => {
                self.cancel_sidebar_mouse();
                return SidebarMouse::Handled(None);
            }
            _ => return SidebarMouse::Ignore,
        }
        if event.kind == MouseEventKind::Up(MouseButton::Left) && self.sidebar_press.is_none() {
            return SidebarMouse::Ignore;
        }
        if !inside && self.sidebar_press.is_none() {
            return SidebarMouse::Ignore;
        }
        let rows = rows(state, &self.folded);
        let row = inside
            .then(|| {
                let index = self.sidebar_offset + usize::from(at.y - self.sidebar_inner.y);
                rows.get(index).map(|row| {
                    let indent = if row.session.is_some() { 4 } else { 2 };
                    let disclosure =
                        row.expanded.is_some() && at.x == self.sidebar_inner.x + indent;
                    (
                        index,
                        row,
                        SidebarTarget {
                            id: row.id().owned(),
                            epoch: row.host["epoch"].clone(),
                            disclosure,
                        },
                    )
                })
            })
            .flatten();

        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            self.sidebar_press = row.map(|(_, _, target)| target);
            return SidebarMouse::Handled(None);
        }
        let pressed = self.sidebar_press.take();
        if let Some((index, row, target)) = row
            && pressed.as_ref() == Some(&target)
        {
            self.sidebar = true;
            self.selected = index;
            self.selected_id = Some(target.id);
            self.sidebar_scrolled = false;
            self.dirty = true;
            if target.disclosure {
                return SidebarMouse::Handled(self.navigate(
                    state,
                    if row.expanded == Some(true) {
                        KeyCode::Left
                    } else {
                        KeyCode::Right
                    },
                ));
            }
            return SidebarMouse::Handled(Some(row.open()));
        }
        SidebarMouse::Handled(None)
    }

    pub(super) fn draw_sidebar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        state: &Value,
        attention: &Attention<'_>,
    ) {
        let chrome = self.settings.chrome;
        let block = Block::default()
            .title(Line::styled(
                " rex-tui ",
                Style::new().fg(chrome.accent).bold(),
            ))
            .borders(Borders::ALL)
            .border_type(frame_type(self.sidebar && !self.overlay()))
            .border_style(Style::new().fg(if self.sidebar && !self.overlay() {
                chrome.accent
            } else {
                chrome.border
            }));
        let mut inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(filter) = &self.filter
            && inner.height > 1
        {
            let prompt = Rect::new(inner.x, inner.y, inner.width, 1);
            let query = tail(&filter.query, usize::from(inner.width.saturating_sub(3)));
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("/ ", Style::new().fg(chrome.accent).bold()),
                    Span::raw(query),
                ])),
                prompt,
            );
            if !self.overlay() {
                frame.set_cursor_position(Position::new(
                    inner.x + 2 + query.width() as u16,
                    inner.y,
                ));
            }
            inner.y += 1;
            inner.height -= 1;
        }
        let rows = self.visible_rows(state);
        self.restore_selection(&rows, state);
        let capacity = usize::from(inner.height);
        self.sidebar_inner = inner;
        self.sidebar_offset = self.sidebar_offset.min(rows.len().saturating_sub(capacity));
        if !self.sidebar_scrolled {
            // While typing in a pane, keep the current tab in view instead of
            // the row the sidebar cursor was left on.
            let shown = (!self.sidebar && !self.filtering())
                .then(|| rows.iter().rposition(|row| row.active(state)))
                .flatten()
                .unwrap_or(self.selected);
            self.sidebar_offset = self
                .sidebar_offset
                .min(shown)
                .max(shown.saturating_add(1).saturating_sub(capacity));
        }
        let hidden = rows.len().saturating_sub(capacity);
        if hidden > 0 && capacity > 0 {
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None)
                    .track_symbol(None)
                    .thumb_symbol("█")
                    .thumb_style(Style::new().fg(chrome.accent)),
                Rect::new(area.right() - 1, inner.y, 1, inner.height),
                &mut ScrollbarState::new(hidden + 1)
                    .position(self.sidebar_offset)
                    .viewport_content_length(capacity),
            );
        }
        let mut lines = Vec::with_capacity(capacity);
        if rows.is_empty() && self.filtering() {
            lines.push(Line::raw("No matches"));
        }
        for (index, row) in rows
            .iter()
            .enumerate()
            .skip(self.sidebar_offset)
            .take(capacity)
        {
            let cursor = self.sidebar && index == self.selected;
            let selected = row.active(state);
            let styled = |style: Style| if cursor { chrome.selection() } else { style };
            let accent = Style::new().fg(chrome.accent).bold();
            let branch = match row.expanded {
                Some(true) => "▾ ",
                Some(false) => "▸ ",
                None => "  ",
            };
            let RowId(host, session, window) = row.id();
            let count = if row.tab.is_none() {
                attention.count(host, session)
            } else {
                0
            };
            let count_badge: Cow<'static, str> = if count == 0 {
                Cow::Borrowed("")
            } else {
                Cow::Owned(format!("[{count}] "))
            };
            let mut spans = Vec::with_capacity(6);
            spans.push(Span::raw(if cursor { "› " } else { "  " }));
            let (badge, name): (Cow<'static, str>, Cow<'_, str>) = if let Some(tab) = row.tab {
                spans.push(Span::raw("    "));
                spans.push(if selected {
                    Span::styled("▰ ", styled(accent))
                } else {
                    Span::raw("▫ ")
                });
                let badge = attention
                    .tab(host, session, window)
                    .map_or("", Status::badge);
                (Cow::Borrowed(badge), label(tab))
            } else if let Some(session) = row.session {
                // A visible tab row carries the marker for its own session.
                spans.push(if selected && row.expanded != Some(true) {
                    Span::styled("▰ ", styled(accent))
                } else {
                    Span::raw("  ")
                });
                spans.push(Span::raw(branch));
                (count_badge, label(session))
            } else {
                spans.push(Span::raw(branch));
                spans.push(if row.host["connected"] == true {
                    Span::styled("● ", styled(Style::new().fg(chrome.accent)))
                } else {
                    Span::styled("○ ", styled(Style::new().fg(chrome.muted)))
                });
                (count_badge, label(row.host))
            };
            if !badge.is_empty() {
                spans.push(Span::styled(
                    badge,
                    styled(Style::new().fg(chrome.warning).bold()),
                ));
            }
            let used: usize = spans.iter().map(Span::width).sum();
            let room = usize::from(inner.width).saturating_sub(used);
            let name = fit(&name, room);
            let rest = room.saturating_sub(name.width());
            spans.push(Span::styled(
                name,
                if selected || row.session.is_none() {
                    Style::new().bold()
                } else {
                    Style::new()
                },
            ));
            let line = if cursor {
                if rest > 0 {
                    const SPACES: &str =
                        "                                                                ";
                    let pad: Cow<'static, str> = if rest <= SPACES.len() {
                        Cow::Borrowed(&SPACES[..rest])
                    } else {
                        Cow::Owned(" ".repeat(rest))
                    };
                    spans.push(Span::raw(pad));
                }
                Line::from(spans).style(chrome.selection())
            } else {
                Line::from(spans)
            };
            lines.push(line);
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
