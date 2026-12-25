use crate::{
    attention::{Attention, Status},
    input_prompt::InputPrompt,
    items,
    mouse::{Menu, Target},
    selection::{Grid, Selection},
    settings::{Action, Chrome, PaneDefaultColors, Panes, Settings, SidebarSide},
    surface::{
        Hint, choice_line, ellipsize, fit_hints, hint_spans, hints_width, key_line, overlay,
    },
    targeted, text,
};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const DEFAULT_COLOR: Color = Color::Reset;

#[derive(PartialEq, Eq)]
struct RowId<'a>(&'a str, &'a str, &'a str);

type SidebarId = (String, String, String);

impl RowId<'_> {
    fn owned(&self) -> SidebarId {
        (self.0.to_owned(), self.1.to_owned(), self.2.to_owned())
    }
}

#[derive(PartialEq, Eq)]
struct SidebarTarget {
    id: SidebarId,
    epoch: Value,
    disclosure: bool,
}

pub(crate) enum SidebarMouse {
    Ignore,
    Handled(Option<Value>),
}

struct Row<'a> {
    host: &'a Value,
    session: Option<&'a Value>,
    tab: Option<&'a Value>,
    expanded: Option<bool>,
}

impl Row<'_> {
    fn id(&self) -> RowId<'_> {
        RowId(
            text(self.host, "id"),
            self.session.map_or("", |session| text(session, "id")),
            self.tab.map_or("", |tab| text(tab, "id")),
        )
    }

    fn open(&self) -> Value {
        let (action, args) = match self.session {
            Some(session) => (
                "navigate",
                json!({"session": session["id"], "window": self.tab.map_or("", |tab| text(tab, "id"))}),
            ),
            None => ("activate", json!({})),
        };
        json!({"op":"host", "action":action, "args":args, "host":self.host["id"], "epoch":self.host["epoch"]})
    }

    fn active(&self, state: &Value) -> bool {
        self.host["active"] == true
            && self
                .session
                .is_none_or(|session| session["id"] == state["session"])
            && self.tab.is_none_or(|tab| tab["id"] == state["window"])
    }
}

fn rows<'a>(state: &'a Value, folded: &HashMap<String, HashSet<String>>) -> Vec<Row<'a>> {
    sidebar_rows(state, folded, None)
}

fn sidebar_rows<'a>(
    state: &'a Value,
    folded: &HashMap<String, HashSet<String>>,
    query: Option<&str>,
) -> Vec<Row<'a>> {
    let matches =
        |item: &Value| query.is_none_or(|query| label(item).to_lowercase().contains(query));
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

struct SidebarFilter {
    query: String,
    previous_selection: Option<SidebarId>,
}

pub struct Screen {
    pub sidebar: bool,
    pub settings: Settings,
    pub ansi_palette_started: bool,
    pub settings_open: bool,
    pub help_tab: bool,
    pub help_offset: usize,
    pub command_query: Option<String>,
    pub command_index: usize,
    pub prompt: Option<InputPrompt>,
    pub dirty: bool,
    pub pane_sizes: Vec<(String, u16, u16)>,
    pub pane_grids: Vec<Grid>,
    pane_area: Rect,
    pub selection: Selection,
    pub pane_menu: Option<Menu>,
    /// A dialog drawn after this screen has the keyboard.
    pub covered: bool,
    selected: usize,
    filter: Option<SidebarFilter>,
    selected_id: Option<SidebarId>,
    sidebar_offset: usize,
    sidebar_scrolled: bool,
    sidebar_inner: Rect,
    sidebar_press: Option<SidebarTarget>,
    folded: HashMap<String, HashSet<String>>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            sidebar: true,
            settings: Settings::default(),
            ansi_palette_started: false,
            settings_open: false,
            help_tab: false,
            help_offset: 0,
            command_query: None,
            command_index: 0,
            prompt: None,
            dirty: true,
            pane_sizes: Vec::new(),
            pane_grids: Vec::new(),
            pane_area: Rect::ZERO,
            selection: Selection::default(),
            pane_menu: None,
            covered: false,
            selected: 0,
            filter: None,
            selected_id: None,
            sidebar_offset: 0,
            sidebar_scrolled: false,
            sidebar_inner: Rect::ZERO,
            sidebar_press: None,
            folded: HashMap::new(),
        }
    }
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
            for id in [
                RowId(host, session, tab),
                RowId(host, session, ""),
                RowId(host, "", ""),
            ] {
                if let Some(index) = rows.iter().position(|row| row.id() == id) {
                    self.selected = index;
                    return;
                }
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

    fn visible_rows<'a>(&self, state: &'a Value) -> Vec<Row<'a>> {
        let query = self.filter.as_ref().and_then(|filter| {
            let query = filter.query.trim();
            (!query.is_empty()).then(|| query.to_lowercase())
        });
        sidebar_rows(state, &self.folded, query.as_deref())
    }

    fn update_filter(&mut self, state: &Value) {
        let filter = self.filter.as_ref().unwrap();
        let query = filter.query.trim().to_lowercase();
        if query.is_empty() {
            self.selected_id = filter.previous_selection.clone();
        } else {
            let rows = self.visible_rows(state);
            let matched = |row: &Row<'_>| {
                label(row.tab.or(row.session).unwrap_or(row.host))
                    .to_lowercase()
                    .contains(query.as_str())
            };
            let index = rows.iter().position(|row| {
                matched(row)
                    && self
                        .selected_id
                        .as_ref()
                        .is_some_and(|id| row.id().owned() == *id)
            });
            self.selected = index.or_else(|| rows.iter().position(matched)).unwrap_or(0);
            self.remember_selection(&rows);
        }
        self.dirty = true;
    }

    pub fn filter_paste(&mut self, state: &Value, text: &str) {
        let filter = self.filter.as_mut().unwrap();
        let remaining = 256usize.saturating_sub(filter.query.chars().count());
        filter
            .query
            .extend(text.chars().filter(|c| !c.is_control()).take(remaining));
        self.update_filter(state);
    }

    pub fn filter_key(&mut self, state: &Value, key: KeyEvent) -> Option<Value> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) => self.stop_filter(),
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.filter.as_mut().unwrap().query.clear();
                self.update_filter(state);
            }
            (KeyCode::Backspace, KeyModifiers::NONE) => {
                self.filter.as_mut().unwrap().query.pop();
                self.update_filter(state);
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

    pub fn directional_pane(&self, state: &Value, action: Action) -> Option<Target> {
        let panes = items(&state["panes"]);
        let current = panes.iter().find(|pane| pane["pane"] == state["pane"])?;
        let source = pane_rectangle(self.pane_area, &current["rect"])?;
        panes
            .iter()
            .filter(|pane| pane["pane"] != state["pane"])
            .filter_map(|pane| {
                let area = pane_rectangle(self.pane_area, &pane["rect"])?;
                let rank = neighbor_rank(source, area, action)?;
                let target = Target::for_grid(state, Grid::new(pane, area)?)?;
                Some((rank, target))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, target)| target)
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        state: &Value,
        problem: &str,
        settings_path: &Path,
    ) {
        let area = frame.area();
        self.pane_sizes.clear();
        self.pane_grids.clear();
        self.pane_area = Rect::ZERO;
        self.sidebar_inner = Rect::ZERO;
        frame.render_widget(Block::new().style(self.settings.chrome.style()), area);
        if area.width < 38 || area.height < 8 {
            frame.render_widget(Paragraph::new("Enlarge the terminal to use rex-tui."), area);
            return;
        }
        let footer_problem = if self.settings_open { "" } else { problem };
        let footer_lines = self.footer(state, footer_problem, area.width);
        let attention = Attention::from_state(state);
        let [body, footer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(footer_lines.len() as u16),
        ])
        .areas(area);
        let sidebar_width = self
            .settings
            .sidebar
            .width
            .unwrap_or_else(|| (area.width / 4).clamp(18, 33))
            .min(area.width - 19);
        let sidebar_constraint = Constraint::Length(sidebar_width);
        let main_constraint = Constraint::Min(0);
        let (sidebar, work) = match self.settings.sidebar.side {
            SidebarSide::Left => {
                let [sidebar, work] =
                    Layout::horizontal([sidebar_constraint, main_constraint]).areas(body);
                (sidebar, work)
            }
            SidebarSide::Right => {
                let [work, sidebar] =
                    Layout::horizontal([main_constraint, sidebar_constraint]).areas(body);
                (sidebar, work)
            }
        };
        let [tabs, terminal] =
            Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(work);
        self.pane_area = terminal;
        let typing_elsewhere =
            self.settings_open || self.prompt.is_some() || self.pane_menu.is_some() || self.covered;
        self.draw_sidebar(frame, sidebar, state, &attention, typing_elsewhere);
        draw_tabs(frame, tabs, state, self.settings.chrome, &attention);
        let panes = items(&state["panes"]);
        if panes.is_empty() {
            let chrome = self.settings.chrome;
            let open = if self.sidebar {
                Some(Hint::new("Enter", "Open", 0))
            } else {
                self.hint(Action::ToggleFocus, "Browse", 0)
            };
            let status = text(state, "status");
            let (empty, detail, help) = if state["connected"] != true {
                ("Waiting for Rex", status, open)
            } else if items(&state["sessions"]).is_empty() {
                (
                    "No sessions on this host",
                    "",
                    self.hint(Action::NewSession, "Create session", 0),
                )
            } else {
                ("Choose a session from the sidebar", "", open)
            };
            let mut lines = vec![Line::raw(""); usize::from(terminal.height / 3).max(1)];
            lines.push(Line::styled(empty, Style::new().bold()));
            if !detail.is_empty() {
                lines.push(Line::styled(detail, chrome.muted()));
            }
            lines.push(Line::from(hint_spans(help.as_slice(), 2, chrome)));
            frame.render_widget(
                Paragraph::new(lines).centered().wrap(Wrap { trim: true }),
                terminal,
            );
        }
        for pane in panes {
            let Some(rect) = pane_rectangle(terminal, &pane["rect"]) else {
                continue;
            };
            let active = pane["pane"] == state["pane"];
            let inner = draw_pane(
                frame,
                rect,
                pane,
                active && !self.sidebar && !typing_elsewhere,
                self.settings.panes,
                self.settings.chrome,
                PaneHighlights {
                    active,
                    selection: self.settings.mouse_selection
                        && self.selection.highlights(state, pane),
                    search: active
                        && self
                            .prompt
                            .as_ref()
                            .is_some_and(InputPrompt::showing_matches),
                },
            );
            if (self.settings.mouse_selection || crate::platform::LINKS_SUPPORTED)
                && let Some(grid) = Grid::new(pane, inner)
            {
                self.pane_grids.push(grid);
            }
            if pane["terminal"]["owner"] == true
                && pane["terminal"]["connected"] == true
                && inner.width > 1
                && inner.height > 1
            {
                self.pane_sizes
                    .push((text(pane, "pane").to_owned(), inner.width, inner.height));
            }
        }
        if let Some(prompt) = &self.prompt
            && prompt.is_find()
        {
            prompt.draw_find(
                frame,
                Rect {
                    height: 1,
                    ..footer
                },
                state,
                self.settings.chrome,
            );
        } else {
            frame.render_widget(Paragraph::new(footer_lines), footer);
        }
        if self.settings_open {
            if self.help_tab {
                self.draw_help(frame);
            } else {
                self.draw_settings(frame, settings_path, problem);
            }
        }
        if let Some(prompt) = &self.prompt
            && !prompt.is_find()
        {
            prompt.draw(frame, self.settings.chrome);
        }
        if let Some(menu) = &self.pane_menu
            && menu.target.visible(state, &self.pane_grids)
        {
            menu.draw(
                frame,
                state,
                self.settings.chrome,
                self.selection.can_copy(menu.target.id()),
            );
        }
    }

    fn hint(&self, action: Action, label: &'static str, rank: u8) -> Option<Hint> {
        self.settings
            .shortcut(action)
            .map(|key| Hint::new(key, label, rank))
    }

    fn draw_help(&self, frame: &mut Frame<'_>) {
        let area = frame.area();
        let width = area.width.min(68);
        let height = area.height.saturating_sub(2).min(28);
        let bounds = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let rows = usize::from(height.saturating_sub(4));
        let chrome = self.settings.chrome;
        let lines = if let Some(query) = &self.command_query {
            let commands = self.settings.palette_actions(query, self.sidebar);
            let offset = (self.command_index + 1).saturating_sub(rows);
            let mut lines = vec![Line::from(vec![
                Span::styled("Search: ", Style::new().fg(chrome.accent)),
                Span::raw(query.as_str()),
            ])];
            if commands.is_empty() {
                lines.push(Line::styled("No matching commands", chrome.muted()));
            }
            lines.extend(commands.iter().enumerate().skip(offset).take(rows).map(
                |(index, (_, key, label))| {
                    choice_line(
                        &format!("{key:<19}{label}"),
                        index == self.command_index,
                        usize::from(width.saturating_sub(2)),
                        chrome,
                    )
                },
            ));
            lines.push(key_line(
                &[("↑↓", "Select"), ("Enter", "Run"), ("Esc", "Back")],
                chrome,
            ));
            lines
        } else {
            let count = self.settings.shortcut_help().count();
            let offset = self.help_offset.min(count.saturating_sub(rows));
            let mut lines = vec![key_line(
                &[("/", "Search"), ("↑↓", "Scroll"), ("Tab", "Settings")],
                chrome,
            )];
            lines.extend(self.settings.shortcut_help().skip(offset).take(rows).map(
                |(key, command)| {
                    Line::from(vec![
                        Span::styled(format!("{key:<19}"), Style::new().fg(chrome.accent)),
                        Span::raw(command),
                    ])
                },
            ));
            let mut position = Line::from(Span::styled(
                format!(
                    "{}–{} of {count}  ",
                    (offset + 1).min(count),
                    (offset + rows).min(count)
                ),
                chrome.muted(),
            ));
            position.extend(key_line(&[("Esc", "Close")], chrome));
            lines.push(position);
            lines
        };
        let title = if self.command_query.is_some() {
            " Commands "
        } else {
            " Keyboard shortcuts "
        };
        let block = overlay(frame, bounds, title, chrome.accent, chrome);
        frame.render_widget(Paragraph::new(lines).block(block), bounds);
    }

    fn draw_settings(&self, frame: &mut Frame<'_>, path: &Path, problem: &str) {
        let area = frame.area();
        let width = area.width.min(70);
        let chrome = self.settings.chrome;
        let sidebar_width = self
            .settings
            .sidebar
            .width
            .map_or_else(|| "auto".into(), |width| width.to_string());
        let mut lines = vec![key_line(
            &[
                ("E", "Edit"),
                ("R", "Reload"),
                ("Tab", "Help"),
                ("Esc", "Close"),
            ],
            chrome,
        )];
        // Problems come first: a short terminal cuts the end of this panel.
        lines.extend(
            problem
                .lines()
                .map(|line| Line::styled(line, chrome.alert())),
        );
        let row = |name: &'static str, value: String| {
            Line::from(vec![Span::styled(name, chrome.muted()), Span::raw(value)])
        };
        lines.extend([
            Line::raw(""),
            row("Theme  ", self.settings.theme.clone()),
            row(
                "Sidebar  ",
                format!("{:?}, {sidebar_width}", self.settings.sidebar.side),
            ),
            row(
                "Startup focus  ",
                format!("{:?}", self.settings.startup_focus),
            ),
            row(
                "ANSI palette  ",
                match self.settings.panes.ansi_palette {
                    PaneDefaultColors::Server => "Server",
                    PaneDefaultColors::Terminal if self.ansi_palette_started => "Terminal",
                    PaneDefaultColors::Terminal => "Terminal (restart required)",
                }
                .into(),
            ),
            Line::raw(""),
            Line::styled(path.display().to_string(), chrome.muted()),
        ]);
        // Word wrapping can need one row more than the columns alone suggest.
        let inner = usize::from(width - 2);
        let rows: usize = lines
            .iter()
            .map(|line| match line.width() {
                wide if wide > inner => wide.div_ceil(inner) + 1,
                _ => 1,
            })
            .sum();
        let height = area.height.min((rows + 2).clamp(12, 24) as u16);
        let bounds = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = overlay(frame, bounds, " Settings ", chrome.accent, chrome);
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: true }).block(block),
            bounds,
        );
    }

    fn focus_hints(&self, sidebar: bool, filtering: bool) -> (&'static str, Vec<Hint>) {
        if !sidebar {
            let hints = [
                self.hint(Action::ToggleFocus, "Browse", 0),
                self.hint(Action::PreviousTab, "Prev", 3),
                self.hint(Action::NextTab, "Next", 2),
                self.hint(Action::NextPane, "Pane", 1),
            ];
            return (" Terminal  ", hints.into_iter().flatten().collect());
        }
        let hints = if filtering {
            vec![
                Hint::new("↑↓", "Move", 2),
                Hint::new("↵", "Open", 1),
                Hint::new("Ctrl+U", "Clear", 3),
                Hint::new("Esc", "End filter", 0),
            ]
        } else {
            [
                Some(Hint::new("↑↓", "Move", 2)),
                Some(Hint::new("←→", "Fold", 4)),
                Some(Hint::new("↵", "Open", 1)),
                self.hint(Action::FilterSidebar, "Filter", 3),
                self.hint(Action::ToggleFocus, "Type", 0),
            ]
            .into_iter()
            .flatten()
            .collect()
        };
        (" Sidebar  ", hints)
    }

    fn action_hints(&self, find: bool) -> Vec<Hint> {
        let split_right = self.hint(Action::SplitRight, "Split →", 4);
        let down = if split_right.is_some() {
            "↓"
        } else {
            "Split ↓"
        };
        [
            self.hint(Action::Settings, "Help", 0),
            self.hint(Action::CopySelection, "Copy", 7),
            find.then(|| self.hint(Action::Find, "Find", 2)).flatten(),
            self.hint(Action::ComposeInput, "Compose", 8),
            self.hint(Action::NewSession, "Session", 5),
            self.hint(Action::NewTab, "Tab", 3),
            split_right,
            self.hint(Action::SplitDown, down, 6),
            self.hint(Action::Quit, "Exit", 1),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The footer's height decides the panes' sizes, so it depends only on the
    /// width and the bindings. Moving focus must not resize anyone's shell.
    fn footer_rows(&self, width: u16) -> u16 {
        let needed = [(true, false), (true, true), (false, false)]
            .into_iter()
            .map(|(sidebar, filtering)| {
                let (name, hints) = self.focus_hints(sidebar, filtering);
                // Only the terminal offers Find, whether or not a pane is open.
                let actions = self.action_hints(!sidebar);
                name.width() + hints_width(&hints, 2) + 2 + hints_width(&actions, 1)
            })
            .max()
            .unwrap_or_default();
        if needed <= usize::from(width) { 1 } else { 2 }
    }

    fn footer(&self, state: &Value, problem: &str, width: u16) -> Vec<Line<'static>> {
        let chrome = self.settings.chrome;
        let rows = self.footer_rows(width);
        let width = usize::from(width);
        let status = if state["hosts"]["pending"] == true {
            "Opening workspace…"
        } else {
            text(state, "status")
        };
        // The connection keeps its place and hints give way to it, except the
        // one that leaves the current focus.
        let (name, hints) = self.focus_hints(self.sidebar, self.filtering());
        let way_out = hints
            .iter()
            .find(|hint| hint.rank == 0)
            .map_or(0, |hint| hints_width(std::slice::from_ref(hint), 0) + 2);
        // On one row a notice outranks the other hints and most of the status.
        let notice = if rows == 1 && !problem.is_empty() {
            ellipsize(problem, width / 2).width() + 4
        } else {
            0
        };
        let status = ellipsize(
            status,
            (width / 2).min(width.saturating_sub(name.width() + way_out + notice)),
        );
        let reserved = match status.width() {
            0 => 0,
            columns => columns + 2,
        };
        let room = width.saturating_sub(reserved + name.width() + notice);
        let hints = fit_hints(hints, 2, room);
        let mut first = Line::from(Span::styled(name, Style::new().fg(chrome.accent).bold()));
        first.spans.extend(hint_spans(&hints, 2, chrome));
        let second = |room: usize| {
            if problem.is_empty() {
                let find = !self.sidebar && state["pane"].is_string();
                hint_spans(&fit_hints(self.action_hints(find), 1, room), 1, chrome)
            } else {
                let problem = ellipsize(&format!("! {problem}"), room);
                vec![Span::styled(problem, chrome.alert())]
            }
        };
        if rows == 1 {
            let room = width.saturating_sub(first.width() + 2 + reserved);
            first.spans.push(Span::raw("  "));
            first.spans.extend(second(room));
        }
        let gap = width.saturating_sub(first.width() + status.width());
        first.spans.push(Span::raw(" ".repeat(gap)));
        first.spans.push(Span::styled(
            status,
            if state["connected"] == true {
                chrome.muted()
            } else {
                Style::new()
            },
        ));
        let mut lines = vec![first];
        if rows == 2 {
            let mut line = vec![Span::raw(" ")];
            line.extend(second(width.saturating_sub(1)));
            lines.push(Line::from(line));
        }
        lines
    }

    fn draw_sidebar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        state: &Value,
        attention: &Attention<'_>,
        typing_elsewhere: bool,
    ) {
        let chrome = self.settings.chrome;
        let block = Block::default()
            .title(Line::styled(
                " rex-tui ",
                Style::new().fg(chrome.accent).bold(),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if self.sidebar {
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
            let width = usize::from(inner.width.saturating_sub(3));
            let tail = String::from_iter(
                filter
                    .query
                    .chars()
                    .rev()
                    .scan(width, |left, c| {
                        *left = left.checked_sub(c.width().unwrap_or(0))?;
                        Some(c)
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev(),
            );
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("/ ", Style::new().fg(chrome.accent).bold()),
                    Span::raw(tail.as_str()),
                ])),
                prompt,
            );
            if self.sidebar && !typing_elsewhere {
                let column = prompt.x + 2 + tail.width() as u16;
                frame.set_cursor_position(Position::new(column, prompt.y));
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
            self.sidebar_offset = self
                .sidebar_offset
                .min(self.selected)
                .max(self.selected.saturating_add(1).saturating_sub(capacity));
        }
        let fit_label = |prefix: String, value: &Value| {
            let room = usize::from(inner.width).saturating_sub(prefix.width());
            prefix + &ellipsize(text(value, "label"), room)
        };
        let mut lines = Vec::with_capacity(capacity);
        if rows.is_empty() && self.filtering() {
            lines.push(Line::styled("No matches", chrome.muted()));
        }
        for (index, row) in rows
            .iter()
            .enumerate()
            .skip(self.sidebar_offset)
            .take(capacity)
        {
            let cursor = self.sidebar && index == self.selected;
            let selected = row.active(state);
            let row_style = if cursor {
                chrome.selection()
            } else if selected {
                Style::new().fg(chrome.accent).bold()
            } else {
                Style::new()
            };
            let cursor_marker = if cursor { "› " } else { "  " };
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
            let count_badge = if count == 0 {
                String::new()
            } else {
                format!("[{count}] ")
            };
            let line = if let Some(tab) = row.tab {
                let badge = attention
                    .tab(host, session, window)
                    .map_or("", Status::badge);
                let prefix = format!(
                    "{cursor_marker}    {} {badge}",
                    if selected { "▰" } else { "▫" }
                );
                Line::styled(fit_label(prefix, tab), row_style)
            } else if let Some(session) = row.session {
                // Its open tab carries the marker unless that row is folded away.
                let marker = if selected && row.expanded != Some(true) {
                    "▰ "
                } else {
                    "  "
                };
                let prefix = format!("{cursor_marker}{marker}{branch}{count_badge}");
                Line::styled(fit_label(prefix, session), row_style)
            } else {
                Line::from(vec![
                    Span::raw(cursor_marker),
                    Span::raw(branch),
                    Span::styled(
                        if row.host["connected"] == true {
                            "● "
                        } else {
                            "○ "
                        },
                        if cursor {
                            row_style
                        } else {
                            row_style.patch(if row.host["connected"] == true {
                                Style::new().fg(chrome.accent)
                            } else {
                                chrome.muted()
                            })
                        },
                    ),
                    Span::styled(
                        // Six columns hold the cursor, disclosure and connection.
                        ellipsize(
                            &format!("{count_badge}{}", label(row.host)),
                            usize::from(inner.width).saturating_sub(6),
                        ),
                        row_style.bold(),
                    ),
                ])
                .style(row_style)
            };
            lines.push(line);
        }
        // Each row is its own widget so its style fills the whole width.
        for (line, area) in lines.into_iter().zip(inner.rows()) {
            frame.render_widget(line, area);
        }
    }
}

fn draw_tabs(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &Value,
    chrome: Chrome,
    attention: &Attention<'_>,
) {
    let active = items(&state["hosts"]["rows"])
        .iter()
        .find(|host| host["active"] == true);
    let title = active.map(label).unwrap_or_else(|| "Workspace".into());
    let block = Block::default()
        .title(Line::styled(
            format!(" {title} "),
            Style::new().fg(chrome.text).bold(),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(chrome.border));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let windows = items(&state["windows"]);
    let tabs = if windows.is_empty() {
        vec![Span::raw("  No tab selected")]
    } else {
        let selected = windows
            .iter()
            .position(|tab| tab["id"] == state["window"])
            .unwrap_or_default();
        let room = usize::from(inner.width);
        // Two columns each side can say that more tabs are out of view.
        let tab_width = room.saturating_sub(4).min(28);
        let titles: Vec<_> = windows
            .iter()
            .map(|tab| {
                let badge = attention
                    .tab(text(state, "host"), text(state, "session"), text(tab, "id"))
                    .map_or("", Status::badge);
                let marker = if tab["id"] == state["window"] {
                    "▰"
                } else {
                    "▫"
                };
                let name = ellipsize(
                    text(tab, "label"),
                    tab_width.saturating_sub(4 + badge.width()),
                );
                format!(" {marker} {badge}{name} ")
            })
            .collect();
        let shown = visible_tabs(
            &titles.iter().map(|title| title.width()).collect::<Vec<_>>(),
            selected,
            room,
        );
        let more = |hidden: bool, glyph| {
            hidden.then(|| Span::styled(glyph, Style::new().fg(chrome.accent).bold()))
        };
        let left = more(shown.start > 0, "‹ ");
        let right = more(shown.end < titles.len(), " ›");
        let strip = titles.into_iter().enumerate().filter_map(|(index, title)| {
            shown.contains(&index).then(|| {
                let active = windows[index]["id"] == state["window"];
                let style = if active {
                    chrome.selection()
                } else {
                    Style::new()
                };
                Span::styled(title, style)
            })
        });
        left.into_iter().chain(strip).chain(right).collect()
    };
    frame.render_widget(Paragraph::new(Line::from(tabs)), inner);
}

/// The run of tabs around `selected` that fits in `room` columns, leaving space
/// for the overflow marks when some do not.
fn visible_tabs(widths: &[usize], selected: usize, room: usize) -> std::ops::Range<usize> {
    if widths.iter().sum::<usize>() <= room {
        return 0..widths.len();
    }
    let room = room.saturating_sub(4);
    let (mut start, mut end) = (selected, selected + 1);
    let mut used = widths[selected];
    loop {
        let before = (start, end);
        if end < widths.len() && used + widths[end] <= room {
            used += widths[end];
            end += 1;
        }
        if start > 0 && used + widths[start - 1] <= room {
            start -= 1;
            used += widths[start];
        }
        if before == (start, end) {
            return start..end;
        }
    }
}

fn label(value: &Value) -> String {
    text(value, "label")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn pane_rectangle(area: Rect, value: &Value) -> Option<Rect> {
    let [x, y, width, height] = items(value) else {
        return None;
    };
    let (x, y, width, height) = (x.as_f64()?, y.as_f64()?, width.as_f64()?, height.as_f64()?);
    let axis = |fraction: f64, size| (fraction.clamp(0.0, 1.0) * f64::from(size)).round() as u16;
    let left = axis(x, area.width);
    let top = axis(y, area.height);
    let width = axis(x + width, area.width).saturating_sub(left);
    let height = axis(y + height, area.height).saturating_sub(top);
    (width >= 3 && height >= 3).then_some(Rect::new(area.x + left, area.y + top, width, height))
}

fn neighbor_rank(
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

fn rgb(value: &Value, fallback: Color) -> Color {
    value.as_u64().map_or(fallback, |n| {
        Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
    })
}

fn ansi_color(code: Option<&u8>) -> Option<Color> {
    let index = char::from(*code?).to_digit(16)?;
    Some(Color::Indexed(index as u8))
}

#[derive(Default)]
struct PaneHighlights {
    /// The pane commands act on, whether or not it has the keyboard.
    active: bool,
    selection: bool,
    search: bool,
}

fn search_span(hit: &Value) -> Option<std::ops::RangeInclusive<(u64, u64)>> {
    let position = |point: &Value| match items(point) {
        [x, y] => Some((y.as_u64()?, x.as_u64()?)),
        _ => None,
    };
    Some(position(&hit["start"])?..=position(&hit["end"])?)
}

fn draw_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    pane: &Value,
    focused: bool,
    options: Panes,
    chrome: Chrome,
    highlights: PaneHighlights,
) -> Rect {
    let active = focused || highlights.active;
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
    let mut block = Block::default().style(chrome.style());
    if options.borders {
        block = block
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if focused {
                chrome.accent
            } else {
                chrome.border
            }));
    }
    if options.headers {
        block = block.title(Line::styled(
            format!(
                " {} {} ",
                if active { "▸" } else { "·" },
                ellipsize(
                    text(pane, "label"),
                    usize::from(area.width).saturating_sub(6)
                )
            ),
            if focused {
                Style::new().fg(chrome.accent).bold()
            } else if active {
                Style::new().fg(chrome.text).bold()
            } else {
                chrome.muted()
            },
        ));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if !snapshot.is_object() {
        let mut lines = vec![Line::raw("  Waiting for terminal…")];
        let status = text(&pane["terminal"], "status");
        if !status.is_empty() {
            let status = ellipsize(status, usize::from(inner.width).saturating_sub(2));
            lines.push(Line::styled(format!("  {status}"), chrome.muted()));
        }
        frame.render_widget(Paragraph::new(lines), inner);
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
        let selection = highlights
            .selection
            .then(|| items(&snapshot["selection_rows"]).get(y))
            .flatten()
            .and_then(|row| {
                let [start, end] = items(row) else {
                    return None;
                };
                Some(start.as_u64()?..=end.as_u64()?)
            });
        for (x, cell) in items(row).iter().take(inner.width.into()).enumerate() {
            let index = y as u64 * columns + x as u64;
            while links.peek().is_some_and(|&(_, end)| end < index) {
                links.next();
            }
            let wide = items(row)
                .get(x + 1)
                .is_some_and(|next| next["spacer_tail"] == true);
            if cell["spacer_tail"] == true {
                continue;
            }
            // The legacy RGB fields already have inverse applied. Undo that
            // swap before asking the outer terminal to reverse logical roles.
            let roles = row_roles
                .get(x)
                .filter(|byte| (b'0'..=b'7').contains(byte))
                .map_or(0, |byte| byte - b'0');
            let reversed = roles & 4 != 0;
            let (fg, bg) = if reversed {
                (&cell["bg"], &cell["fg"])
            } else {
                (&cell["fg"], &cell["bg"])
            };
            let mut style = Style::new()
                .fg(if roles & 1 != 0 {
                    foreground
                } else {
                    rgb(fg, foreground)
                })
                .bg(if roles & 2 != 0 {
                    background
                } else {
                    rgb(bg, background)
                });
            if let Some(index) = ansi_color(ansi.get(2 * x)) {
                style = style.fg(index);
            }
            if let Some(index) = ansi_color(ansi.get(2 * x + 1)) {
                style = style.bg(index);
            }
            if reversed {
                style = style.add_modifier(Modifier::REVERSED);
            }
            for (property, flag) in [
                ("bold", Modifier::BOLD),
                ("faint", Modifier::DIM),
                ("italic", Modifier::ITALIC),
                ("strikethrough", Modifier::CROSSED_OUT),
            ] {
                if cell[property] == true {
                    style = style.add_modifier(flag);
                }
            }
            if links.peek().is_some_and(|&(start, _)| start <= index)
                || cell["underline"]
                    .as_str()
                    .is_some_and(|kind| kind != "none")
            {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            let symbol = text(cell, "text");
            let symbol = if cell["invisible"] == true
                || symbol.is_empty()
                || (wide && x + 1 == usize::from(inner.width))
                || symbol.chars().any(char::is_control)
            {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::tests::{find, screen_rows};
    use ratatui::{Terminal, backend::TestBackend};

    fn split_workspace() -> Value {
        json!({
            "host":"h","session":"s","window":"w","pane":"right","connected":true,"status":"Connected",
            "hosts":{"rows":[{"id":"h","label":"Laptop","epoch":1,"active":true,"connected":true,
                "sessions":[
                    {"id":"s","label":"Work","opened":true,"tabs":[
                        {"id":"w","label":"Editor"},
                        {"id":"x","label":"A tab name far too long for the sidebar"}]},
                    {"id":"other","label":"Notes"}]}]},
            "sessions":[{"id":"s"}],
            "windows":[{"id":"w","label":"Editor"},{"id":"x","label":"Logs"}],
            "panes":[
                {"pane":"left","label":"build","rect":[0,0,0.5,1],
                    "frame":{"cells":[[{"text":"L"}]],"cursor":[0,0]}},
                {"pane":"right","label":"shell","rect":[0.5,0,0.5,1],
                    "frame":{"cells":[[{"text":"R"}]],"cursor":[1,0]}}]
        })
    }

    fn paint(
        screen: &mut Screen,
        state: &Value,
        problem: &str,
        (width, height): (u16, u16),
    ) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| screen.draw(frame, state, problem, Path::new("settings.toml")))
            .unwrap();
        terminal
    }

    #[test]
    fn the_active_pane_stays_marked_and_only_the_focused_one_takes_the_accent() {
        let state = split_workspace();
        let mut screen = Screen::default();
        let chrome = screen.settings.chrome;
        assert_eq!(chrome.accent, Color::Cyan);

        let browsing = paint(&mut screen, &state, "", (80, 14));
        let buffer = browsing.backend().buffer();
        let (x, y) = find(buffer, "▸ shell");
        assert_eq!(buffer[(x, y)].fg, Color::Reset);
        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
        assert_eq!(buffer[(x - 2, y)].fg, chrome.border);
        let quiet = &buffer[find(buffer, "· build")];
        assert!(quiet.modifier.contains(Modifier::DIM));
        assert!(!quiet.modifier.contains(Modifier::BOLD));
        assert_eq!(buffer[(0, 0)].fg, chrome.accent, "the sidebar has focus");
        assert!(!browsing.backend().cursor_visible());

        screen.sidebar = false;
        let typing = paint(&mut screen, &state, "", (80, 14));
        let buffer = typing.backend().buffer();
        assert_eq!(find(buffer, "▸ shell"), (x, y));
        assert_eq!(buffer[(x, y)].fg, chrome.accent);
        assert_eq!(buffer[(x - 2, y)].fg, chrome.accent);
        assert_eq!(buffer[(0, 0)].fg, chrome.border);
        let (left, top) = find(buffer, "╭ · build");
        assert_eq!(buffer[(left, top)].fg, chrome.border);
        assert!(typing.backend().cursor_visible());
        let content = find(buffer, "R ");
        assert_eq!(
            typing.backend().cursor_position(),
            Position::new(content.0 + 1, content.1)
        );

        // A dialog drawn later owns the keyboard, so the shell cursor goes away.
        screen.covered = true;
        let covered = paint(&mut screen, &state, "", (80, 14));
        assert!(!covered.backend().cursor_visible());
        let buffer = covered.backend().buffer();
        assert_eq!(buffer[find(buffer, "▸ shell")].fg, Color::Reset);
    }

    #[test]
    fn named_theme_colors_reach_every_part_of_the_chrome() {
        let mut state = split_workspace();
        state["panes"][0]["frame"] = Value::Null;
        state["panes"][0]["terminal"]["status"] = json!("Renderer failed");
        let color = |n| Color::Rgb(n, n, n);
        let mut screen = Screen::default();
        screen.settings.chrome = Chrome {
            text: color(1),
            background: color(2),
            accent: color(3),
            border: color(4),
            muted: color(5),
            warning: color(6),
            selection_text: Some(color(7)),
            selection_background: Some(color(8)),
        };
        let terminal = paint(&mut screen, &state, "It broke", (80, 14));
        let buffer = terminal.backend().buffer();
        let at = |needle: &str| {
            let cell = &buffer[find(buffer, needle)];
            (cell.fg, cell.bg)
        };
        assert_eq!(at("rex-tui"), (color(3), color(2)));
        assert_eq!(at("› "), (color(7), color(8)));
        assert_eq!(at("▰ Editor  ▫"), (color(7), color(8)));
        assert_eq!(at("· build"), (color(5), color(2)));
        assert_eq!(at("Waiting for terminal"), (color(1), color(2)));
        assert_eq!(at("Renderer failed"), (color(5), color(2)));
        assert_eq!(at("! It broke"), (color(6), color(2)));
        assert_eq!(at("Connected"), (color(5), color(2)));
        assert_eq!(at("F6 Type"), (color(3), color(2)));
        assert_eq!(at("Type"), (color(1), color(2)));
    }

    #[test]
    fn moving_focus_never_changes_the_footer_height_or_pane_sizes() {
        let mut state = split_workspace();
        for pane in state["panes"].as_array_mut().unwrap() {
            pane["terminal"] = json!({"owner":true,"connected":true});
        }
        let mut heights = HashSet::new();
        for width in 38..=140 {
            let mut sizes = Vec::new();
            for (sidebar, filtering) in [(true, false), (true, true), (false, false)] {
                let mut screen = Screen {
                    sidebar,
                    ..Screen::default()
                };
                if filtering {
                    screen.start_filter();
                }
                for problem in ["", "Something went wrong"] {
                    paint(&mut screen, &state, problem, (width, 20));
                    sizes.push(screen.pane_sizes.clone());
                }
                heights.insert(screen.footer_rows(width));
            }
            assert_eq!(sizes[0].len(), 2);
            assert!(
                sizes.iter().all(|size| *size == sizes[0]),
                "width {width}: {sizes:?}"
            );
        }
        assert_eq!(heights, HashSet::from([1, 2]));
    }

    #[test]
    fn footer_keeps_the_status_and_drops_whole_hints() {
        let mut state = split_workspace();
        let mut screen = Screen {
            sidebar: false,
            ..Screen::default()
        };
        let footer = |screen: &mut Screen, state: &Value, problem: &str, width| {
            let terminal = paint(screen, state, problem, (width, 14));
            let rows = screen_rows(terminal.backend().buffer());
            rows[14 - usize::from(screen.footer_rows(width))..].to_vec()
        };
        let wide = footer(&mut screen, &state, "", 140);
        assert_eq!(wide.len(), 1);
        assert!(wide[0].contains("F9 ↓ F10 Exit") && wide[0].ends_with("  Connected"));

        let narrow = footer(&mut screen, &state, "", 40);
        assert_eq!(
            narrow,
            [
                " Terminal  F6 Browse  F7 Pane  Connected",
                " F1 Help Alt+/ Find F5 Tab F10 Exit     "
            ]
        );
        let failed = footer(&mut screen, &state, "Could not split", 80);
        assert!(failed[0].ends_with("  Connected"));
        assert!(failed[1].starts_with(" ! Could not split "));

        state["status"] = json!("Disconnected · the server closed the connection");
        let refused = "Wait for the shell to connect before pasting";
        let one_row = (38..)
            .find(|width| screen.footer_rows(*width) == 1)
            .unwrap();
        assert_eq!(one_row, 110, "no wider than the default hints need");
        for width in one_row..=160 {
            let rows = footer(&mut screen, &state, refused, width);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].contains(refused), "width {width}: {rows:?}");
            assert!(rows[0].contains("F6 Browse") && rows[0].contains("Disconnected"));
        }
        let lost = footer(&mut screen, &state, "", 40);
        assert!(lost[0].starts_with(" Terminal  F6 Browse  Disconnected"));
        assert!(lost[0].ends_with('…'));
    }

    #[test]
    fn tab_strip_fills_the_row_and_marks_tabs_out_of_view() {
        let strip = |count: usize, selected: usize| {
            let mut state = split_workspace();
            let tabs = (0..count).map(|i| json!({"id":i.to_string(),"label":format!("zsh{i}")}));
            state["windows"] = Value::Array(tabs.collect());
            state["window"] = json!(selected.to_string());
            let terminal = paint(&mut Screen::default(), &state, "", (80, 14));
            let row = screen_rows(terminal.backend().buffer())[1].clone();
            let active = &terminal.backend().buffer()
                [find(terminal.backend().buffer(), &format!("▰ zsh{selected}"))];
            assert!(
                active
                    .modifier
                    .contains(Modifier::REVERSED | Modifier::BOLD)
            );
            row
        };
        let all = strip(6, 5);
        assert!((0..6).all(|i| all.contains(&format!("zsh{i}"))));
        assert!(!all.contains('‹') && !all.contains('›'));
        let first = strip(9, 0);
        assert!(!first.contains('‹') && first.contains('›'));
        let middle = strip(20, 10);
        assert!(middle.contains('‹') && middle.contains('›'));
        assert!(middle.contains("zsh9") && middle.contains("zsh11"));
        let last = strip(9, 8);
        assert!(last.contains('‹') && !last.contains('›'));
    }

    #[test]
    fn sidebar_fills_the_selected_row_and_marks_a_folded_active_session() {
        let state = split_workspace();
        let mut screen = Screen::default();
        let terminal = paint(&mut screen, &state, "", (80, 14));
        let buffer = terminal.backend().buffer();
        let (_, y) = find(buffer, "› ");
        assert!((1..19).all(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED)));
        assert!(!buffer[(0, y)].modifier.contains(Modifier::REVERSED));
        find(buffer, "▫ A tab nam…│");

        screen.navigate(&state, KeyCode::Left);
        screen.navigate(&state, KeyCode::Left);
        let terminal = paint(&mut screen, &state, "", (80, 14));
        find(terminal.backend().buffer(), "› ▰ ▸ Work");
    }

    #[test]
    fn sidebar_filter_shows_one_selection_and_a_text_cursor() {
        let state = split_workspace();
        let mut screen = Screen::default();
        screen.start_filter();
        screen.filter_paste(&state, "edit");
        let mut terminal = paint(&mut screen, &state, "", (80, 14));
        let buffer = terminal.backend().buffer();
        let (x, y) = find(buffer, "/ edit");
        assert_eq!(buffer[(x, y)].fg, Color::Cyan);
        assert!(!buffer[(x + 2, y)].modifier.contains(Modifier::REVERSED));
        assert!(terminal.backend().cursor_visible());
        terminal.backend_mut().assert_cursor_position((x + 6, y));
    }

    #[test]
    fn command_palette_uses_the_theme_selection_and_a_marker() {
        let mut screen = Screen {
            settings_open: true,
            help_tab: true,
            command_query: Some("tab".into()),
            ..Screen::default()
        };
        screen.settings.chrome.selection_background = Some(Color::Blue);
        let terminal = paint(&mut screen, &split_workspace(), "", (80, 20));
        let buffer = terminal.backend().buffer();
        let (x, y) = find(buffer, "› F3");
        assert_eq!(buffer[(x, y)].bg, Color::Blue);
        assert_eq!(buffer[(x + 60, y)].bg, Color::Blue);
        assert_eq!(buffer[(x, y + 1)].bg, Color::Reset);
        assert_eq!(buffer[find(buffer, "Enter Run")].fg, Color::Cyan);
        assert_eq!(buffer[find(buffer, "╭ Commands")].fg, Color::Cyan);
    }

    #[test]
    fn settings_show_every_line_of_a_problem_on_the_smallest_terminal() {
        let mut screen = Screen {
            settings_open: true,
            ..Screen::default()
        };
        let problem = "Bad settings.toml\nunknown field";
        let terminal = paint(&mut screen, &Value::Null, problem, (38, 8));
        let buffer = terminal.backend().buffer();
        find(buffer, "Bad settings.toml");
        let reason = &buffer[find(buffer, "unknown field")];
        assert_eq!(reason.fg, Color::Yellow);
        assert!(reason.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn empty_workspace_wraps_and_offers_a_key_that_works() {
        let mut state = split_workspace();
        state["panes"] = json!([]);
        let mut screen = Screen::default();
        let terminal = paint(&mut screen, &state, "", (40, 12));
        let text = screen_rows(terminal.backend().buffer()).join("");
        assert!(text.contains("Choose a session") && text.contains("sidebar"));
        find(terminal.backend().buffer(), "Enter Open");

        state["connected"] = json!(false);
        state["status"] = json!("Host unreachable");
        screen.sidebar = false;
        let terminal = paint(&mut screen, &state, "", (100, 14));
        let buffer = terminal.backend().buffer();
        let (_, y) = find(buffer, "Waiting for Rex");
        let rows = screen_rows(buffer);
        assert!(rows[usize::from(y) + 1].contains("Host unreachable"));
        assert!(rows[usize::from(y) + 2].contains("F6 Browse"));
    }

    #[test]
    fn folded_host_keeps_attention_count_and_active_strip_marks_reported_tabs() {
        let state = json!({
            "host": "host", "session": "session", "window": "ask", "connected": true,
            "hosts": {"rows": [{"id":"host","label":"Team","active":true,"connected":true,"epoch":4,
                "sessions":[{"id":"session","label":"Work","opened":true,
                    "tabs":[{"id":"ask","label":"Review"},{"id":"failed","label":"Build"}]}]}]},
            "windows":[{"id":"ask","label":"Review"},{"id":"failed","label":"Build"}],
            "activity":{"rows":[
                {"host":"host","session":"session","window":"ask","epoch":4,"state":"blocked"},
                {"host":"host","session":"session","window":"failed","epoch":4,"state":"error"}
            ]}
        });
        let mut screen = Screen::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 18)).unwrap();
        let display = |buffer: &ratatui::buffer::Buffer| {
            buffer
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let draw = |screen: &mut Screen, frame: &mut Frame<'_>| {
            screen.draw(frame, &state, "", Path::new("settings.toml"));
        };
        let expanded = terminal.draw(|frame| draw(&mut screen, frame)).unwrap();
        let text = display(expanded.buffer);
        assert!(text.contains("[2] Team") && text.contains("[2] Work"));
        assert_eq!(text.matches("! Review").count(), 2);
        assert_eq!(text.matches("× Build").count(), 2);
        screen.navigate(&state, KeyCode::Home);
        screen.navigate(&state, KeyCode::Left);
        let folded = terminal.draw(|frame| draw(&mut screen, frame)).unwrap();
        let text = display(folded.buffer);
        assert!(text.contains("[2] Team") && !text.contains("[2] Work"));
        assert_eq!(text.matches("! Review").count(), 1);
        assert_eq!(text.matches("× Build").count(), 1);
    }

    #[test]
    fn sidebar_reorder_targets_the_highlighted_tab_and_keeps_its_identity() {
        let mut state = json!({
            "host":"h","session":"s","window":"current",
            "hosts":{"rows":[{"id":"h","epoch":7,"active":true,"connected":true,
                "sessions":[{"id":"s","opened":true,"tabs":[{"id":"current"},{"id":"other"}]}]}]}
        });
        let mut screen = Screen::default();
        screen.navigate(&state, KeyCode::Down);
        assert_eq!(
            screen.reorder_sidebar(&state, -1).unwrap(),
            json!({
                "op":"host","action":"reorder","host":"h","epoch":7,
                "args":{"direction":-1,"session":"s","window":"other"}
            })
        );
        state["hosts"]["rows"][0]["sessions"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        assert_eq!(
            screen.reorder_sidebar(&state, 1).unwrap()["args"]["window"],
            "other"
        );
        state["hosts"]["rows"][0]["sessions"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        assert!(screen.reorder_sidebar(&state, 1).is_none());
        screen.navigate(&state, KeyCode::Home);
        assert!(screen.reorder_sidebar(&state, 1).unwrap()["args"]["session"].is_null());
        screen.start_filter();
        assert!(screen.reorder_sidebar(&state, 1).is_none());
        screen.stop_filter();
        screen.sidebar = false;
        assert!(screen.reorder_sidebar(&state, 1).is_none());
    }

    fn sidebar_event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }
    }

    #[test]
    fn opt_in_ansi_preserves_rgb_and_inverse_and_supports_old_backends() {
        let pane = json!({"label":"Shell","frame":{
            "fg":0xaabbcc,"bg":0x112233,
            "cells":[[
                {"text":"A","fg":0xaa0000,"bg":0x112233,"bold":true},
                {"text":"B","fg":0xaabbcc,"bg":0x0000aa},
                {"text":"R","fg":0xaa0000,"bg":0x112233},
                {"text":"I","fg":0x112233,"bg":0xff0000}
            ]],
            "color_roles":{"inherit":[true,true],"rows":["2104"],"ansi_rows":["1..4..9."]}
        }});
        let server = Panes {
            borders: false,
            headers: false,
            default_colors: PaneDefaultColors::Server,
            ..Panes::default()
        };
        let terminal = Panes {
            ansi_palette: PaneDefaultColors::Terminal,
            ..server
        };
        let mut old = pane.clone();
        old["frame"]["color_roles"]
            .as_object_mut()
            .unwrap()
            .remove("ansi_rows");
        let mut screen = ratatui::Terminal::new(ratatui::backend::TestBackend::new(10, 3)).unwrap();
        for (fixture, options, inherited) in [
            (&pane, server, false),
            (&old, terminal, false),
            (&pane, terminal, true),
        ] {
            let drawn = screen
                .draw(|frame| {
                    draw_pane(
                        frame,
                        frame.area(),
                        fixture,
                        false,
                        options,
                        Chrome::default(),
                        PaneHighlights::default(),
                    );
                })
                .unwrap();
            let cells = drawn.buffer.content();
            let red = Color::Rgb(0xaa, 0, 0);
            assert_eq!(cells[0].fg, if inherited { Color::Indexed(1) } else { red });
            assert!(cells[0].modifier.contains(Modifier::BOLD));
            assert_eq!(
                cells[1].bg,
                if inherited {
                    Color::Indexed(4)
                } else {
                    Color::Rgb(0, 0, 0xaa)
                }
            );
            assert_eq!(cells[2].fg, red);
            assert_eq!(cells[3].modifier.contains(Modifier::REVERSED), inherited);
            if inherited {
                assert_eq!(cells[3].fg, Color::Indexed(9));
            }
        }
    }

    #[test]
    fn directional_focus_uses_visible_nested_split_neighbors_and_does_not_wrap() {
        let mut state = json!({
            "host":"h","epoch":1,"session":"s","window":"w","pane":"bottom","connected":true,
            "panes":[
                {"pane":"left","rect":[0,0,0.5,1],"terminal":{"connected":true,"generation":1},"frame":{"cols":30,"rows":20}},
                {"pane":"top","rect":[0.5,0,0.5,0.4],"terminal":{"connected":true,"generation":1},"frame":{"cols":30,"rows":8}},
                {"pane":"bottom","rect":[0.5,0.4,0.5,0.6],"terminal":{"connected":true,"generation":1},"frame":{"cols":30,"rows":12}}
            ]
        });
        let screen = Screen {
            pane_area: Rect::new(20, 3, 61, 25),
            ..Screen::default()
        };
        assert_eq!(
            screen
                .directional_pane(&state, Action::FocusLeft)
                .unwrap()
                .id(),
            "left"
        );
        assert_eq!(
            screen
                .directional_pane(&state, Action::FocusUp)
                .unwrap()
                .id(),
            "top"
        );
        assert!(
            screen
                .directional_pane(&state, Action::FocusRight)
                .is_none()
        );
        assert!(screen.directional_pane(&state, Action::FocusDown).is_none());
        state["pane"] = json!("left");
        assert_eq!(
            screen
                .directional_pane(&state, Action::FocusRight)
                .unwrap()
                .id(),
            "bottom"
        );
        state["panes"][2]["terminal"]["connected"] = json!(false);
        assert_eq!(
            screen
                .directional_pane(&state, Action::FocusRight)
                .unwrap()
                .id(),
            "top"
        );
        state["hosts"]["pending"] = json!(true);
        assert!(
            screen
                .directional_pane(&state, Action::FocusRight)
                .is_none()
        );
    }

    #[test]
    fn a_touching_corner_is_not_a_directional_neighbor() {
        let current = Rect::new(0, 0, 10, 10);
        let diagonal = Rect::new(10, 10, 10, 10);
        assert!(neighbor_rank(current, diagonal, Action::FocusRight).is_none());
        assert!(neighbor_rank(current, diagonal, Action::FocusDown).is_none());
    }

    #[test]
    fn sidebar_click_uses_the_same_row_as_keyboard_and_cancels_on_reorder() {
        let mut state = json!({
            "hosts":{"rows":[{"id":"h","epoch":1,"active":true,"sessions":[
                {"id":"s","opened":true,"tabs":[{"id":"a"},{"id":"b"}]}
            ]}]}
        });
        let mut screen = Screen {
            sidebar_inner: Rect::new(1, 1, 20, 12),
            sidebar: false,
            ..Screen::default()
        };
        let down = sidebar_event(MouseEventKind::Down(MouseButton::Left), 12, 3);
        let up = sidebar_event(MouseEventKind::Up(MouseButton::Left), 12, 3);
        assert!(matches!(
            screen.sidebar_mouse(&state, down),
            SidebarMouse::Handled(None)
        ));
        state["hosts"]["rows"][0]["sessions"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        assert!(matches!(
            screen.sidebar_mouse(&state, up),
            SidebarMouse::Handled(None)
        ));
        assert!(!screen.sidebar);
        screen.sidebar_mouse(&state, down);
        let SidebarMouse::Handled(Some(request)) = screen.sidebar_mouse(&state, up) else {
            panic!("Click should open its captured tab");
        };
        assert_eq!(request["args"]["window"], "b");
        assert_eq!(screen.navigate(&state, KeyCode::Enter), Some(request));
        assert!(screen.sidebar);
    }

    #[test]
    fn sidebar_disclosure_folds_and_wheel_leaves_typing_focus_unchanged() {
        let state = json!({"hosts":{"rows":[
            {"id":"h","epoch":2,"sessions":[{"id":"s","opened":true,"tabs":[{"id":"a"}]}]}
        ]}});
        let mut screen = Screen {
            sidebar_inner: Rect::new(1, 1, 20, 2),
            sidebar: false,
            ..Screen::default()
        };
        let wheel = sidebar_event(MouseEventKind::ScrollDown, 5, 1);
        assert!(matches!(
            screen.sidebar_mouse(&state, wheel),
            SidebarMouse::Handled(None)
        ));
        assert!(!screen.sidebar);
        assert_eq!(screen.sidebar_offset, 3);
        screen.sidebar_offset = 0;
        let down = sidebar_event(MouseEventKind::Down(MouseButton::Left), 3, 1);
        let up = sidebar_event(MouseEventKind::Up(MouseButton::Left), 3, 1);
        for expected in [true, false] {
            screen.sidebar_mouse(&state, down);
            assert!(matches!(
                screen.sidebar_mouse(&state, up),
                SidebarMouse::Handled(None)
            ));
            assert_eq!(
                screen.folded.get("h").is_some_and(|ids| ids.contains("")),
                expected
            );
        }
        assert!(matches!(
            screen.sidebar_mouse(&state, up),
            SidebarMouse::Ignore
        ));
    }

    #[test]
    fn pane_renders_native_colors_explicit_colors_and_inverted_cells() {
        use ratatui::backend::TestBackend;
        let (fg, bg) = (0x112233, 0x445566);
        let pane = json!({"frame": {
            "fg":fg, "bg":bg, "cells":[[
                {"text":"D", "fg":fg, "bg":bg},
                {"text":"E", "fg":fg, "bg":bg},
                {"text":"I", "fg":bg, "bg":fg},
                {"text":"M", "fg":bg, "bg":0x010203},
                {"text":"B", "fg":fg, "bg":bg}
            ]],
            "color_roles":{"inherit":[true,true],"rows":["32761"]}
        }});
        let mut terminal = ratatui::Terminal::new(TestBackend::new(7, 3)).unwrap();
        let options = Panes {
            borders: false,
            headers: false,
            ..Panes::default()
        };
        let colors = |cell: &ratatui::buffer::Cell| (cell.fg, cell.bg);
        let explicit_fg = Color::Rgb(17, 34, 51);
        let explicit_bg = Color::Rgb(68, 85, 102);
        let rendered = terminal
            .draw(|frame| {
                draw_pane(
                    frame,
                    frame.area(),
                    &pane,
                    false,
                    options,
                    Chrome::default(),
                    PaneHighlights::default(),
                );
            })
            .unwrap();
        let cells = rendered.buffer.content();
        assert_eq!(colors(&cells[0]), (Color::Reset, Color::Reset));
        assert_eq!(colors(&cells[1]), (explicit_fg, Color::Reset));
        assert_eq!(colors(&cells[2]), (Color::Reset, Color::Reset));
        assert!(cells[2].modifier.contains(Modifier::REVERSED));
        assert_eq!(colors(&cells[3]), (Color::Rgb(1, 2, 3), Color::Reset));
        assert!(cells[3].modifier.contains(Modifier::REVERSED));
        assert_eq!(colors(&cells[4]), (Color::Reset, explicit_bg));
        assert_eq!(
            cells[6].bg,
            Color::Reset,
            "untouched space inherits the outer background"
        );

        let mut selected = pane.clone();
        selected["frame"]["selection_rows"] = json!([[1, 2]]);
        let rendered = terminal
            .draw(|frame| {
                draw_pane(
                    frame,
                    frame.area(),
                    &selected,
                    false,
                    options,
                    Chrome::default(),
                    PaneHighlights {
                        selection: true,
                        ..PaneHighlights::default()
                    },
                );
            })
            .unwrap();
        let cells = rendered.buffer.content();
        assert!(cells[1].modifier.contains(Modifier::REVERSED));
        assert!(!cells[2].modifier.contains(Modifier::REVERSED));

        let mut found = pane.clone();
        found["frame"]["search"]["selected"] = json!({"start":[1,0], "end":[2,0]});
        let rendered = terminal
            .draw(|frame| {
                draw_pane(
                    frame,
                    frame.area(),
                    &found,
                    false,
                    options,
                    Chrome::default(),
                    PaneHighlights {
                        search: true,
                        ..PaneHighlights::default()
                    },
                );
            })
            .unwrap();
        let cells = rendered.buffer.content();
        assert!(
            cells[1]
                .modifier
                .contains(Modifier::REVERSED | Modifier::BOLD)
        );
        assert!(!cells[2].modifier.contains(Modifier::REVERSED));
        assert!(cells[2].modifier.contains(Modifier::BOLD));
        assert!(!cells[3].modifier.contains(Modifier::BOLD));

        let mut overridden = pane.clone();
        overridden["frame"]["color_roles"]["inherit"][1] = json!(false);
        let rendered = terminal
            .draw(|frame| {
                draw_pane(
                    frame,
                    frame.area(),
                    &overridden,
                    false,
                    options,
                    Chrome::default(),
                    PaneHighlights::default(),
                );
            })
            .unwrap();
        let cells = rendered.buffer.content();
        assert_eq!(colors(&cells[0]), (Color::Reset, explicit_bg));
        assert_eq!(colors(&cells[2]), (Color::Reset, explicit_bg));
        assert!(cells[2].modifier.contains(Modifier::REVERSED));

        let server = Panes {
            default_colors: PaneDefaultColors::Server,
            ..options
        };
        let mut old_backend = pane.clone();
        old_backend["frame"]
            .as_object_mut()
            .unwrap()
            .remove("color_roles");
        for (fixture, options) in [(&pane, server), (&old_backend, options)] {
            let rendered = terminal
                .draw(|frame| {
                    draw_pane(
                        frame,
                        frame.area(),
                        fixture,
                        false,
                        options,
                        Chrome::default(),
                        PaneHighlights::default(),
                    );
                })
                .unwrap();
            let cells = rendered.buffer.content();
            assert_eq!(colors(&cells[0]), (explicit_fg, explicit_bg));
            assert_eq!(colors(&cells[2]), (explicit_bg, explicit_fg));
            assert!(!cells[2].modifier.contains(Modifier::REVERSED));
        }
    }

    #[test]
    fn settings_panel_shows_effective_config_and_an_error() {
        let fixture = crate::settings::tests::Fixture::new();
        let path = fixture.0.join("settings.toml");
        std::fs::write(
            &path,
            "[sidebar]\nside = \"right\"\nwidth = 27\n[keys]\nsettings = \"F12\"",
        )
        .unwrap();
        let mut screen = Screen {
            settings: Settings::load(&path).unwrap(),
            settings_open: true,
            ..Screen::default()
        };
        let backend = ratatui::backend::TestBackend::new(100, 25);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let rendered = terminal
            .draw(|frame| {
                screen.draw(frame, &Value::Null, "Invalid color", &path);
            })
            .unwrap();
        let buffer = rendered.buffer;
        let display: String = buffer
            .content()
            .chunks(100)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n")
            .collect();
        assert!(display.contains("Theme  terminal"));
        assert!(display.contains("Sidebar  Right, 27"));
        assert!(display.contains("Invalid color"));
        assert!(display.contains("F12 Help"));
    }

    #[test]
    fn sidebar_filter_opens_matching_tab_and_restores_folds() {
        let state = json!({"hosts":{"rows":[
            {"id":"other","label":"Test rig"},
            {"id":"h","label":"Builds","epoch":4,"sessions":[
                {"id":"s","label":"Deploy","tabs":[
                    {"id":"a","label":"Scratch"}, {"id":"b","label":"Résumé"}
                ]},
                {"id":"unrelated","label":"Personal"}
            ]}
        ]}});
        let mut screen = Screen::default();
        screen.navigate(&state, KeyCode::End);
        screen.navigate(&state, KeyCode::Left);
        screen.navigate(&state, KeyCode::Left);
        let original = screen.selected_id.clone();
        let folds = screen.folded.clone();
        screen.start_filter();
        screen.filter_paste(&state, "RÉSUMÉ");
        assert_eq!(
            screen
                .visible_rows(&state)
                .iter()
                .map(|row| row.id().owned())
                .collect::<Vec<_>>(),
            [
                ("h".into(), "".into(), "".into()),
                ("h".into(), "s".into(), "".into()),
                ("h".into(), "s".into(), "b".into())
            ]
        );
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            screen.filter_key(&state, enter).unwrap(),
            json!({
                "op":"host", "action":"navigate", "host":"h","epoch":4,
                "args":{"session":"s","window":"b"}
            })
        );
        screen.filter_paste(&state, "x");
        assert!(screen.filter_key(&state, enter).is_none());
        screen.filter_key(
            &state,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        );
        assert_eq!(
            screen.filter_key(&state, enter).unwrap()["args"]["window"],
            "b"
        );
        screen.filter_key(
            &state,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        );
        assert_eq!(screen.visible_rows(&state).len(), 2);
        screen.filter_key(
            &state,
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
        );
        assert_eq!(screen.filter.as_ref().unwrap().query, "j");
        screen.filter_key(&state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!screen.filtering());
        assert_eq!(screen.selected_id, original);
        assert_eq!(screen.folded, folds);
    }

    #[test]
    fn sidebar_filter_keeps_matching_branches_and_selection_on_reorder() {
        let mut state = json!({"hosts":{"rows":[{"id":"h","label":"Laptop","sessions":[
            {"id":"s","label":"Build","tabs":[{"id":"a","label":"Alpha"},{"id":"b","label":"Beta"}]},
            {"id":"test","label":"Test"}
        ]}]}});
        let mut screen = Screen::default();
        screen.start_filter();
        screen.filter_paste(&state, "build");
        assert_eq!(screen.visible_rows(&state).len(), 4);
        screen.navigate(&state, KeyCode::End);
        state["hosts"]["rows"][0]["sessions"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .reverse();
        assert_eq!(
            screen.navigate(&state, KeyCode::Enter).unwrap()["args"]["window"],
            "b"
        );
        screen.filter_key(
            &state,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        );
        screen.filter_paste(&state, "laptop");
        assert_eq!(screen.visible_rows(&state).len(), 5);
        assert_eq!(
            screen.navigate(&state, KeyCode::Enter).unwrap()["action"],
            "activate"
        );
    }

    #[test]
    fn sidebar_cursor_tracks_tab_identity_across_inventory_updates() {
        let mut state = json!({
            "session": "s", "window": "a", "hosts": {"pending": true, "rows": [{
                "id": "h", "epoch": 4, "active": true, "sessions": [{
                    "id": "s", "opened": true, "tabs": [{"id": "a"}, {"id": "b"}]
                }]
            }]}
        });
        let mut screen = Screen::default();
        screen.navigate(&state, KeyCode::End);
        let host_rows = state["hosts"]["rows"].as_array_mut().unwrap();
        host_rows.insert(0, json!({"id": "new-host"}));
        let request = screen.navigate(&state, KeyCode::Enter).unwrap();

        assert_eq!(request["host"], "h");
        assert_eq!(request["args"], json!({"session": "s", "window": "b"}));
        let rows = rows(&state, &screen.folded);
        assert!(rows[3].active(&state));
        assert!(!rows[4].active(&state));
    }

    #[test]
    fn adjacent_splits_share_a_boundary_at_odd_sizes() {
        let area = Rect::new(5, 2, 19, 9);
        let left = pane_rectangle(area, &json!([0, 0, 0.5, 1])).unwrap();
        let right = pane_rectangle(area, &json!([0.5, 0, 0.5, 1])).unwrap();
        assert_eq!(left.right(), right.left());
        assert_eq!(right.right(), area.right());
    }

    #[test]
    fn sidebar_focus_follows_the_current_tab() {
        let mut state = json!({
            "session": "s", "window": "b", "hosts": {"rows": [{
                "id": "h", "epoch": 4, "active": true, "sessions": [{
                    "id": "s", "opened": true, "tabs": [{"id": "a"}, {"id": "b"}]
                }]
            }]}
        });
        let mut screen = Screen::default();
        let request = screen.navigate(&state, KeyCode::Enter).unwrap();
        assert_eq!(request["args"]["window"], "b");

        state["window"] = json!("a");
        screen.follow_active_row();
        let request = screen.navigate(&state, KeyCode::Enter).unwrap();
        assert_eq!(request["args"]["window"], "a");
    }

    #[test]
    fn footer_uses_one_row_when_the_shortcuts_fit() {
        let screen = Screen::default();
        let state = json!({"status": "Connected"});
        assert_eq!(screen.footer(&state, "", 120).len(), 1);
        assert_eq!(screen.footer(&state, "", 60).len(), 2);
    }

    #[test]
    fn folding_keeps_navigation_on_a_visible_parent() {
        let state = json!({
            "session": "s", "window": "a", "hosts": {"rows": [{
                "id": "h", "epoch": 1, "active": true, "sessions": [{
                    "id": "s", "opened": true, "tabs": [{"id": "a"}]
                }]
            }]}
        });
        let mut screen = Screen::default();
        assert!(screen.navigate(&state, KeyCode::Left).is_none());
        assert_eq!(screen.selected, 1);
        assert!(screen.navigate(&state, KeyCode::Left).is_none());
        assert_eq!(rows(&state, &screen.folded).len(), 2);
        screen.navigate(&state, KeyCode::Left);
        screen.navigate(&state, KeyCode::Left);
        assert_eq!(rows(&state, &screen.folded).len(), 1);
        screen.navigate(&state, KeyCode::Right);
        screen.navigate(&state, KeyCode::Right);
        screen.navigate(&state, KeyCode::Right);
        assert_eq!(rows(&state, &screen.folded).len(), 3);
        assert_eq!(screen.selected, 1);
    }
}
