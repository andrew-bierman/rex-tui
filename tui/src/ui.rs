use crate::{
    attention::{Attention, Status},
    copy_mode::CopyMode,
    input_prompt::InputPrompt,
    items,
    mouse::{DividerDrag, Menu, TabMenu, Target},
    selection::{Grid, Selection},
    settings::{Action, Chrome, PaneDefaultColors, Panes, Settings, SidebarSide},
    style::{alert, centered, fit, popup, tail},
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
    widgets::{
        Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState, Wrap,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use unicode_width::UnicodeWidthStr;

const DEFAULT_COLOR: Color = Color::Reset;

/// A shortcut and what it does.
type Hint = (String, &'static str);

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
    pub copy_mode: Option<CopyMode>,
    pub pane_menu: Option<Menu>,
    pub tab_menu: Option<TabMenu>,
    pub divider_drag: Option<DividerDrag>,
    /// Where each drawn tab is, for the mouse.
    tab_areas: Vec<(Rect, String)>,
    /// A dialog drawn over this screen has the keyboard.
    pub modal: bool,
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
            copy_mode: None,
            tab_menu: None,
            divider_drag: None,
            tab_areas: Vec::new(),
            modal: false,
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
        self.tab_areas.clear();
        self.sidebar_inner = Rect::ZERO;
        frame.render_widget(Block::new().style(self.settings.chrome.style()), area);
        if area.width < 38 || area.height < 8 {
            frame.render_widget(
                Paragraph::new("Enlarge the terminal to use rex-tui.").wrap(Wrap { trim: true }),
                area,
            );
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
        self.draw_sidebar(frame, sidebar, state, &attention);
        let [tabs, terminal] =
            Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(work);
        self.pane_area = terminal;
        self.tab_areas = draw_tabs(frame, tabs, state, self.settings.chrome, &attention);
        let panes = items(&state["panes"]);
        if panes.is_empty() {
            self.draw_empty(frame, terminal, state);
        }
        for pane in panes {
            let active = pane["pane"] == state["pane"];
            let Some(rect) = pane_rectangle(terminal, &pane["rect"]) else {
                if let Some(rect) = split_rectangle(terminal, &pane["rect"]) {
                    draw_small_pane(frame, rect, pane, active, self.settings.chrome);
                }
                continue;
            };
            let inner = draw_pane(
                frame,
                rect,
                pane,
                active && !self.sidebar && !self.overlay(),
                self.settings.panes,
                self.settings.chrome,
                PaneHighlights {
                    active,
                    selection: (self.settings.mouse_selection
                        && self.selection.highlights(state, pane))
                        || self
                            .copy_mode
                            .as_ref()
                            .is_some_and(|mode| mode.highlights(pane)),
                    search: active
                        && self
                            .prompt
                            .as_ref()
                            .is_some_and(InputPrompt::showing_matches),
                },
            );
            if let Some(grid) = Grid::new(pane, inner) {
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
        if let Some(mode) = &self.copy_mode
            && !self.settings_open
            && let Some(at) = mode.cursor(&self.pane_grids)
        {
            if let Some(cell) = frame.buffer_mut().cell_mut(at) {
                cell.modifier.toggle(Modifier::REVERSED);
            }
            frame.set_cursor_position(at);
        }
        if let Some(drag) = &self.divider_drag {
            drag.draw(frame, self.settings.chrome);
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
        if let Some(menu) = &self.tab_menu {
            menu.draw(frame, state, self.settings.chrome);
        }
    }

    /// The tab drawn under `at`, by its ID.
    pub fn tab_at(&self, at: Position) -> Option<&str> {
        self.tab_areas
            .iter()
            .find_map(|(area, window)| area.contains(at).then_some(window.as_str()))
    }

    pub fn pane_area(&self) -> Rect {
        self.pane_area
    }

    /// Whether something other than the sidebar or a pane has the keyboard.
    fn overlay(&self) -> bool {
        self.modal
            || self.settings_open
            || self.prompt.is_some()
            || self.pane_menu.is_some()
            || self.copy_mode.is_some()
            || self.tab_menu.is_some()
    }

    fn hint(&self, action: Action, label: &'static str) -> Option<Hint> {
        self.settings
            .shortcut(action)
            .map(|key| (key.to_owned(), label))
    }

    fn draw_empty(&self, frame: &mut Frame<'_>, area: Rect, state: &Value) {
        let status = text(state, "status");
        let open = || {
            if self.sidebar {
                vec![("↑↓".into(), "Move"), ("↵".into(), "Open")]
            } else {
                Vec::from_iter(self.hint(Action::ToggleFocus, "Browse"))
            }
        };
        let (title, detail, hints) = if state["hosts"]["pending"] == true {
            ("Opening workspace…", "", vec![])
        } else if state["connected"] != true {
            let hosts = !items(&state["hosts"]["rows"]).is_empty();
            (
                "Waiting for Rex",
                status,
                if hosts { open() } else { vec![] },
            )
        } else if items(&state["sessions"]).is_empty() {
            (
                "No sessions on this host",
                "",
                Vec::from_iter(self.hint(Action::NewSession, "Create session")),
            )
        } else if text(state, "session").is_empty() {
            ("Choose a session from the sidebar", "", open())
        } else {
            ("No panes to show yet", "", open())
        };
        let mut lines = vec![Line::styled(title, Style::new().bold())];
        if !detail.is_empty() {
            lines.push(Line::raw(printable(detail)));
        }
        // The package smoke tests look for the action as contiguous bytes in the
        // terminal output. Bold spaces differ from the blanks they replace, so
        // the renderer writes them instead of skipping over them.
        let action = state["connected"] == true && items(&state["sessions"]).is_empty();
        let hints: Vec<_> = hints
            .into_iter()
            .map(|(key, label)| format!("{key} {label}"))
            .collect();
        lines.push(Line::styled(
            hints.join("  "),
            if action {
                Style::new().bold()
            } else {
                Style::new()
            },
        ));
        let columns = usize::from(area.width.max(1));
        let height: usize = lines
            .iter()
            .map(|line| line.width().div_ceil(columns).max(1))
            .sum();
        frame.render_widget(
            Paragraph::new(lines).centered().wrap(Wrap { trim: true }),
            area.centered_vertically(Constraint::Length(height as u16)),
        );
    }

    fn draw_help(&self, frame: &mut Frame<'_>) {
        let area = frame.area();
        let bounds = centered(area, 70, area.height.saturating_sub(2).min(28));
        let chrome = self.settings.chrome;
        let title = if self.command_query.is_some() {
            " Commands "
        } else {
            " Keyboard shortcuts "
        };
        let block = popup(chrome, title, bounds.width);
        let inner = block.inner(bounds);
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        let [top, list, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(inner);
        let rows = usize::from(list.height);
        let columns = usize::from(inner.width);
        let (heading, lines, footer) = if let Some(query) = &self.command_query {
            let commands = self.settings.palette_actions(query, self.sidebar);
            let offset = (self.command_index + 1).saturating_sub(rows);
            let label = "Search: ";
            let query = tail(query, columns.saturating_sub(label.width() + 1));
            frame.set_cursor_position(Position::new(
                top.x + (label.width() + query.width()) as u16,
                top.y,
            ));
            let lines = if commands.is_empty() {
                vec![Line::raw("No matching commands")]
            } else {
                commands
                    .iter()
                    .enumerate()
                    .skip(offset)
                    .take(rows)
                    .map(|(index, (_, key, label))| {
                        let selected = index == self.command_index;
                        let marker = if selected { "›" } else { " " };
                        let row = fit(&format!("{marker} {key:<17}{label}"), columns);
                        if selected {
                            Line::styled(format!("{row:<columns$}"), chrome.selection())
                        } else {
                            Line::raw(row)
                        }
                    })
                    .collect()
            };
            (
                Line::from(vec![
                    Span::styled(label, Style::new().fg(chrome.accent).bold()),
                    Span::raw(query.to_owned()),
                ]),
                lines,
                "↑↓ Select  Enter Run  Esc Back".to_owned(),
            )
        } else {
            let count = self.settings.shortcut_help().count();
            let offset = self.help_offset.min(count.saturating_sub(rows));
            (
                Line::styled("/ Search  ↑↓ Scroll  Tab Settings", Style::new().bold()),
                self.settings
                    .shortcut_help()
                    .skip(offset)
                    .take(rows)
                    .map(|(key, command)| {
                        Line::from(vec![
                            Span::styled(key, Style::new().bold()),
                            Span::raw(" ".repeat(19usize.saturating_sub(key.width()).max(1))),
                            Span::raw(command),
                        ])
                    })
                    .collect(),
                format!(
                    "{}–{} of {count}   Esc Close",
                    (offset + 1).min(count),
                    (offset + rows).min(count)
                ),
            )
        };
        frame.render_widget(Paragraph::new(heading), top);
        frame.render_widget(Paragraph::new(lines), list);
        frame.render_widget(Paragraph::new(footer).style(Style::new().bold()), bottom);
    }

    fn draw_settings(&self, frame: &mut Frame<'_>, path: &Path, problem: &str) {
        let area = frame.area();
        let chrome = self.settings.chrome;
        let width = self
            .settings
            .sidebar
            .width
            .map_or_else(|| "auto".into(), |width| width.to_string());
        let field = |name: &str, value: String| {
            Line::from(vec![
                Span::raw(format!("{name:<15}")),
                Span::styled(value, Style::new().bold()),
            ])
        };
        let mut lines = Vec::new();
        // The parser puts its explanation last, so an error comes first here and
        // keeps its own lines.
        for (index, line) in problem.lines().enumerate() {
            lines.push(if index == 0 {
                alert(chrome, line)
            } else {
                Line::styled(line.to_owned(), Style::new().bold())
            });
        }
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        lines.extend([
            Line::from(path.display().to_string()),
            Line::raw(""),
            field("Theme", self.settings.theme.clone()),
            field(
                "Sidebar",
                format!("{:?}, {width}", self.settings.sidebar.side),
            ),
            field(
                "Startup focus",
                format!("{:?}", self.settings.startup_focus),
            ),
            field(
                "ANSI palette",
                match self.settings.panes.ansi_palette {
                    PaneDefaultColors::Server => "Server",
                    PaneDefaultColors::Terminal if self.ansi_palette_started => "Terminal",
                    PaneDefaultColors::Terminal => "Terminal (restart required)",
                }
                .into(),
            ),
        ]);
        let width = area.width.min(70);
        let block = popup(chrome, " Settings ", width);
        let columns = usize::from(block.inner(Rect::new(0, 0, width, 3)).width.max(1));
        let content: usize = lines
            .iter()
            .map(|line| line.width().div_ceil(columns).max(1))
            .sum();
        // Borders, a blank line and the key hints.
        let height = u16::try_from(content + 4).unwrap_or(u16::MAX);
        let bounds = centered(area, width, height);
        let [body, keys] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)])
            .areas(block.inner(bounds));
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
        frame.render_widget(
            Paragraph::new("E Edit  R Reload  Tab Help  Esc Close").style(Style::new().bold()),
            keys,
        );
    }

    /// Hints for the focused area, then for the workspace. Without a state,
    /// every hint that focus can ever show.
    fn hints(&self, state: Option<&Value>, sidebar: bool) -> (Vec<Hint>, Vec<Hint>) {
        let several = |key: &str| state.is_none_or(|state| items(&state[key]).len() > 1);
        let pane = state.is_none_or(|state| state["pane"].is_string());
        let when = |shown: bool, action, label| shown.then(|| self.hint(action, label)).flatten();
        let mode = if sidebar {
            let mut hints = vec![
                ("↑↓".into(), "Move"),
                ("←→".into(), "Fold"),
                ("↵".into(), "Open"),
            ];
            hints.extend(self.hint(Action::FilterSidebar, "Filter"));
            hints.extend(when(pane, Action::ToggleFocus, "Type"));
            hints
        } else {
            [
                self.hint(Action::ToggleFocus, "Browse"),
                when(several("windows"), Action::PreviousTab, "Prev"),
                when(several("windows"), Action::NextTab, "Next"),
                when(several("panes"), Action::NextPane, "Pane"),
            ]
            .into_iter()
            .flatten()
            .collect()
        };
        let attention = state.is_some_and(|state| !Attention::from_state(state).is_empty());
        let actions = [
            self.hint(Action::Settings, "Help"),
            when(attention, Action::NextAttention, "Attention"),
            self.hint(Action::CopySelection, "Copy"),
            when(pane && !sidebar, Action::Find, "Find"),
            self.hint(Action::ComposeInput, "Compose"),
            self.hint(Action::NewSession, "Session"),
            self.hint(Action::NewTab, "Tab"),
            self.hint(Action::SplitRight, "Split →"),
            self.hint(Action::SplitDown, "Split ↓"),
            self.hint(Action::Quit, "Exit"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (mode, actions)
    }

    /// Depends only on the width and bindings. If it followed the focus or the
    /// status, each change would resize every pane.
    fn footer_rows(&self, width: usize) -> usize {
        let fits = |sidebar| {
            let (mut hints, actions) = self.hints(None, sidebar);
            hints.extend(actions);
            focus_label(sidebar).width() + hints_width(&hints, 1) <= width
        };
        if fits(true) && fits(false) { 1 } else { 2 }
    }

    fn footer(&self, state: &Value, problem: &str, width: u16) -> Vec<Line<'static>> {
        let chrome = self.settings.chrome;
        let width = usize::from(width);
        let status = printable(text(state, "status"));
        let message = if !problem.is_empty() {
            Some(alert(chrome, &printable(problem)))
        } else if state["hosts"]["pending"] == true {
            Some(Line::styled("Opening workspace…", Style::new().bold()))
        } else if state["connected"] != true && !status.is_empty() {
            Some(alert(chrome, &status))
        } else {
            None
        };
        // An overlay shows its own keys, and these would do nothing.
        let (mode, mut actions) = if self.copy_mode.is_some() {
            (
                vec![
                    ("hjkl".into(), "Move"),
                    ("v/V".into(), "Select"),
                    ("y".into(), "Copy"),
                    ("Esc".into(), "Leave"),
                ],
                vec![],
            )
        } else if self.overlay() {
            (vec![], vec![])
        } else if self.filtering() {
            (
                vec![
                    ("↑↓".into(), "Move"),
                    ("↵".into(), "Open"),
                    ("Ctrl+U".into(), "Clear"),
                    ("Esc".into(), "End filter"),
                ],
                vec![],
            )
        } else {
            self.hints(Some(state), self.sidebar)
        };
        let label = focus_label(self.sidebar);
        let mut first = vec![Span::styled(label, Style::new().fg(chrome.accent).bold())];
        let mut lines = Vec::new();
        let mut line = if self.footer_rows(width) == 1 {
            actions.splice(0..0, mode);
            first
        } else {
            first.extend(hint_spans(mode, width.saturating_sub(label.width())));
            lines.push(Line::from(first));
            vec![Span::raw(" ")]
        };
        let used = |line: &[Span<'_>]| line.iter().map(Span::width).sum::<usize>();
        let healthy = message.is_none();
        if let Some(message) = message {
            // Leave room for one hint, so a long message never hides them all.
            let hint = actions.first().map_or(0, |hint| hint_width(hint) + 2);
            let mut room = width.saturating_sub(used(&line) + hint);
            for span in message.spans {
                let content = fit(&span.content, room);
                room -= content.width();
                line.push(Span::styled(content, message.style.patch(span.style)));
            }
            line.push(Span::raw("  "));
        }
        let room = width.saturating_sub(used(&line));
        line.extend(hint_spans(actions, room));
        let gap = if used(&line) > 1 { "  " } else { "" };
        if healthy && used(&line) + gap.len() + status.width() <= width {
            line.extend([Span::raw(gap), Span::raw(status)]);
        }
        lines.push(Line::from(line));
        lines
    }

    fn draw_sidebar(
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
            let count_badge = if count == 0 {
                String::new()
            } else {
                format!("[{count}] ")
            };
            let mut spans = vec![Span::raw(if cursor { "› " } else { "  " })];
            let (badge, name) = if let Some(tab) = row.tab {
                spans.push(Span::raw("    "));
                spans.push(if selected {
                    Span::styled("▰ ", styled(accent))
                } else {
                    Span::raw("▫ ")
                });
                let badge = attention
                    .tab(host, session, window)
                    .map_or("", Status::badge);
                (badge.to_owned(), label(tab))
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
            spans.push(Span::styled(
                badge,
                styled(Style::new().fg(chrome.warning).bold()),
            ));
            let used: usize = spans.iter().map(Span::width).sum();
            let room = usize::from(inner.width).saturating_sub(used);
            let name = fit(&name, room);
            let rest = room - name.width();
            spans.push(Span::styled(
                name,
                if selected || row.session.is_none() {
                    Style::new().bold()
                } else {
                    Style::new()
                },
            ));
            let line = if cursor {
                spans.push(Span::raw(" ".repeat(rest)));
                Line::from(spans).style(chrome.selection())
            } else {
                Line::from(spans)
            };
            lines.push(line);
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn draw_tabs(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &Value,
    chrome: Chrome,
    attention: &Attention<'_>,
) -> Vec<(Rect, String)> {
    let active = items(&state["hosts"]["rows"])
        .iter()
        .find(|host| host["active"] == true);
    let host = active.map_or_else(|| "Workspace".into(), label);
    let session = items(&state["sessions"])
        .iter()
        .find(|session| !session["id"].is_null() && session["id"] == state["session"])
        .map(label)
        .filter(|session| !session.is_empty());
    let room = usize::from(area.width.saturating_sub(4));
    let mut title = vec![Span::raw(" ")];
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
    let tabs: Vec<Line<'_>> = windows
        .iter()
        .map(|tab| {
            let badge = attention
                .tab(text(state, "host"), text(state, "session"), text(tab, "id"))
                .map_or("", Status::badge);
            let name = fit(&label(tab), strip.min(28).saturating_sub(4 + badge.width()));
            if tab["id"] == state["window"] {
                Line::styled(format!(" ▰ {badge}{name} "), chrome.selection())
            } else {
                Line::from(vec![
                    Span::raw(" ▫ "),
                    Span::styled(badge, Style::new().fg(chrome.warning).bold()),
                    Span::raw(format!("{name} ")),
                ])
            }
        })
        .collect();
    let (mut start, mut end) = (0, tabs.len());
    if tabs.iter().map(Line::width).sum::<usize>() > width {
        start = windows
            .iter()
            .position(|tab| tab["id"] == state["window"])
            .unwrap_or_default();
        end = start + 1;
        let mut room = strip.saturating_sub(tabs[start].width());
        while start > 0 && tabs[start - 1].width() <= room {
            start -= 1;
            room -= tabs[start].width();
        }
        while end < tabs.len() && tabs[end].width() <= room {
            room -= tabs[end].width();
            end += 1;
        }
    }
    let mut spans = Vec::new();
    if start > 0 {
        spans.push(Span::styled("‹ ", Style::new().bold()));
    }
    let more = end < tabs.len();
    let mut areas = Vec::new();
    let mut x = inner.x + if start > 0 { 2 } else { 0 };
    for (tab, window) in tabs.into_iter().zip(windows).take(end).skip(start) {
        let width = (tab.width() as u16).min(inner.right().saturating_sub(x));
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

fn focus_label(sidebar: bool) -> &'static str {
    if sidebar { " Sidebar  " } else { " Terminal  " }
}

fn frame_type(focused: bool) -> BorderType {
    if focused {
        BorderType::Thick
    } else {
        BorderType::Rounded
    }
}

fn hint_width((key, label): &Hint) -> usize {
    key.width() + 1 + label.width()
}

fn hints_width(hints: &[Hint], gap: usize) -> usize {
    hints.iter().map(hint_width).sum::<usize>() + gap * hints.len().saturating_sub(1)
}

/// Whole hints only. The ones before the last give way first, because the last
/// is the way out.
fn hint_spans(mut hints: Vec<Hint>, width: usize) -> Vec<Span<'static>> {
    while hints_width(&hints, 1) > width {
        if hints.len() > 2 {
            hints.remove(hints.len() - 2);
        } else {
            hints.pop();
        }
    }
    let gap = if hints_width(&hints, 2) <= width {
        "  "
    } else {
        " "
    };
    let mut spans = Vec::new();
    for (key, label) in hints {
        if !spans.is_empty() {
            spans.push(Span::raw(gap));
        }
        spans.push(Span::styled(key, Style::new().bold()));
        spans.push(Span::raw(format!(" {label}")));
    }
    spans
}

fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn label(value: &Value) -> String {
    printable(text(value, "label"))
}

fn pane_rectangle(area: Rect, value: &Value) -> Option<Rect> {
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
    /// The pane commands act on, even while the keyboard is elsewhere.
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

/// Names a pane whose split is too small to show, so it does not look lost.
fn draw_small_pane(frame: &mut Frame<'_>, area: Rect, pane: &Value, active: bool, chrome: Chrome) {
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

fn draw_pane(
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
            String::new()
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
            // `cols` is the server's word; a huge one must not overflow.
            let index = (y as u64).saturating_mul(columns).saturating_add(x as u64);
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
            // No cell is wider than two columns: a longer symbol would be printed
            // over whatever follows, and a zero-width one would shift the rest of
            // the row. A two-column symbol the server counted as one is kept, as
            // the two may simply measure it differently.
            let symbol = if cell["invisible"] == true
                || !(1..=2).contains(&symbol.width())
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
#[path = "ui_render_tests.rs"]
mod render_tests;

#[cfg(test)]
mod tests {
    use super::*;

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
    fn pane_symbols_stay_inside_their_cells() {
        let pane = json!({"frame":{"cells":[[
            {"text":"overflowing"},
            {"text":"b"},
            {"text":"\u{301}"},
            {"text":"世"},
            {"text":"","spacer_tail":true},
            {"text":"e\u{301}"},
            {"text":"界"},
            {"text":"z"}
        ]]}});
        let options = Panes {
            borders: false,
            headers: false,
            ..Panes::default()
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(10, 3)).unwrap();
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
        let symbols: Vec<_> = rendered.buffer.content()[..8]
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(symbols, [" ", "b", " ", "世", " ", "e\u{301}", "界", "z"]);
    }

    #[test]
    fn pane_with_a_huge_column_count_still_draws() {
        let pane = json!({"frame":{"cols":u64::MAX, "cells":[
            [{"text":"a"},{"text":"b"}],
            [{"text":"c"},{"text":"d"}]
        ]}});
        let options = Panes {
            borders: false,
            headers: false,
            ..Panes::default()
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 3)).unwrap();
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
        let symbols: String = rendered.buffer.content()[..4]
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(symbols, "abcd");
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
        assert!(display.contains("Theme          terminal"));
        assert!(display.contains("Sidebar        Right, 27"));
        assert!(display.contains("Invalid color"));
        assert!(!display.contains("F12 Help"), "the panel has the keyboard");
        screen.settings_open = false;
        let footer = screen.footer(&Value::Null, "", 100);
        assert!(
            footer
                .iter()
                .any(|line| line.to_string().contains("F12 Help"))
        );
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
