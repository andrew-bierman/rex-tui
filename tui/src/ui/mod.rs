mod overlays;
mod pane;
mod sidebar;
mod tabs;

pub(crate) use pane::split_rectangle;
pub(crate) use sidebar::SidebarMouse;

use crate::{
    attention::Attention,
    copy_mode::CopyMode,
    input_prompt::InputPrompt,
    items,
    mouse::{DividerDrag, Menu, TabMenu, Target},
    selection::{Grid, Selection},
    settings::{Action, Settings, SidebarSide},
    text,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier},
    widgets::{Block, BorderType, Paragraph, Wrap},
};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::Path,
};

#[cfg(test)]
use crate::{
    settings::{Chrome, PaneDefaultColors, Panes},
    style::{fit, tail},
    targeted,
};
#[cfg(test)]
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use unicode_width::UnicodeWidthStr;

use pane::{PaneHighlights, draw_pane, draw_small_pane, neighbor_rank, pane_rectangle};
use sidebar::{SidebarFilter, SidebarId, SidebarTarget};
use tabs::draw_tabs;

#[cfg(test)]
use sidebar::rows;

const DEFAULT_COLOR: Color = Color::Reset;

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
        let attention = Attention::from_state(state);
        let footer_problem = if self.settings_open { "" } else { problem };
        let footer_lines =
            self.footer_with_attention(state, &attention, footer_problem, area.width);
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
}

fn frame_type(focused: bool) -> BorderType {
    if focused {
        BorderType::Thick
    } else {
        BorderType::Rounded
    }
}

fn printable(text: &str) -> Cow<'_, str> {
    if text.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) || !text.chars().any(char::is_control)
    {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect(),
    )
}

fn label(value: &Value) -> Cow<'_, str> {
    printable(text(value, "label"))
}

#[cfg(test)]
#[path = "../ui_render_tests.rs"]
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

    #[test]
    fn filter_methods_do_not_panic_when_filter_is_inactive() {
        let state = json!({"hosts":{"rows":[{"id":"h","label":"Host"}]}});
        let mut screen = Screen::default();
        screen.filter_paste(&state, "abc");
        assert!(
            screen
                .filter_key(
                    &state,
                    KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)
                )
                .is_none()
        );
        assert!(
            screen
                .filter_key(
                    &state,
                    KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
                )
                .is_none()
        );
        assert!(!screen.filtering());
    }
}
