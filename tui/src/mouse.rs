use crate::{
    items,
    selection::Grid,
    settings::Chrome,
    style::{fit, popup},
    targeted, text,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::Style,
    text::Line,
    widgets::{Clear, Paragraph},
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct Target {
    grid: Grid,
    scope: Value,
}

impl Target {
    fn at(state: &Value, grids: &[Grid], at: Position) -> Option<Self> {
        let grid = grids.iter().find(|grid| grid.area.contains(at))?.clone();
        Self::for_grid(state, grid)
    }

    pub fn for_grid(state: &Value, grid: Grid) -> Option<Self> {
        if state["connected"] != true || state["hosts"]["pending"] == true {
            return None;
        }
        let exists = items(&state["panes"]).iter().any(|pane| {
            pane["pane"] == grid.pane
                && pane["terminal"]["connected"] == true
                && pane["terminal"]["generation"] == grid.generation
        });
        if !exists {
            return None;
        }
        let mut scope = targeted(state, "select_pane");
        scope["pane"] = json!(grid.pane);
        Some(Self { grid, scope })
    }

    pub fn pane<'a>(&self, state: &'a Value) -> Option<&'a Value> {
        if state["connected"] != true
            || state["hosts"]["pending"] == true
            || ["host", "epoch", "session", "window"]
                .iter()
                .any(|key| self.scope[*key] != state[*key])
        {
            return None;
        }
        items(&state["panes"]).iter().find(|pane| {
            pane["pane"] == self.grid.pane
                && pane["terminal"]["connected"] == true
                && pane["terminal"]["generation"] == self.grid.generation
        })
    }

    pub fn visible(&self, state: &Value, grids: &[Grid]) -> bool {
        self.pane(state).is_some() && grids.contains(&self.grid)
    }

    pub fn selected(&self, state: &Value) -> bool {
        state["pane"] == self.scope["pane"]
    }

    pub fn id(&self) -> &str {
        &self.grid.pane
    }
}

pub(crate) fn wheel(state: &Value, grids: &[Grid], event: MouseEvent) -> Option<Value> {
    if !event.modifiers.is_empty() {
        return None;
    }
    let direction = match event.kind {
        MouseEventKind::ScrollUp => -1,
        MouseEventKind::ScrollDown => 1,
        _ => return None,
    };
    let at = Position::new(event.column, event.row);
    let target = Target::at(state, grids, at)?;
    let pane = target.pane(state)?;
    let mut request = target.scope;
    if pane["frame"]["mouse_tracking"] == true && state["pane"] == request["pane"] {
        // The shared backend accepts remote wheel input only for its selected pane.
        request["op"] = json!("wheel");
        request["payload"] = json!({
            "x": at.x - target.grid.area.x,
            "y": at.y - target.grid.area.y,
            "delta_x": 0,
            "delta_y": direction,
        });
    } else {
        request["op"] = json!("scroll");
        request["lines"] = json!(3 * direction);
    }
    Some(request)
}

pub(crate) struct Focus {
    target: Target,
    request_id: u64,
    deadline: Instant,
}

pub(crate) enum FocusStatus {
    Pending,
    Selected,
    Rejected,
}

impl Focus {
    pub fn start(target: Target, request_id: u64) -> (Self, Value) {
        let mut request = target.scope.clone();
        request["request_id"] = json!(request_id);
        (
            Self {
                target,
                request_id,
                deadline: Instant::now() + Duration::from_secs(2),
            },
            request,
        )
    }

    pub fn status(&self, state: &Value, rejected: Option<u64>) -> FocusStatus {
        if rejected == Some(self.request_id) || self.target.pane(state).is_none() {
            FocusStatus::Rejected
        } else if self.target.selected(state) {
            FocusStatus::Selected
        } else if Instant::now() >= self.deadline {
            FocusStatus::Rejected
        } else {
            FocusStatus::Pending
        }
    }
}

struct Press {
    target: Target,
    event: MouseEvent,
    dragged: bool,
}

#[derive(Default)]
pub(crate) struct Pointer {
    press: Option<Press>,
}

pub(crate) enum PointerAction {
    None,
    Selection(MouseEvent),
    BeginDrag(MouseEvent, MouseEvent),
    Focus(Target),
    Menu(Menu),
}

impl Pointer {
    pub fn cancel(&mut self) {
        self.press = None;
    }

    pub fn event(&mut self, state: &Value, grids: &[Grid], event: MouseEvent) -> PointerAction {
        // A modifier never starts a gesture, but a selection drag already
        // under way keeps its motion and release, or it could never finish.
        let active_selection_drag = matches!(
            event.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ) && self.press.as_ref().is_some_and(|press| press.dragged);
        if !event.modifiers.is_empty() && !active_selection_drag {
            self.cancel();
            return PointerAction::None;
        }
        let at = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.press = Target::at(state, grids, at).map(|target| Press {
                    target,
                    event,
                    dragged: false,
                });
                if self.press.is_none() {
                    return PointerAction::Selection(event);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(press) = &mut self.press
                    && press.target.visible(state, grids)
                {
                    if press.dragged {
                        return PointerAction::Selection(event);
                    }
                    if (press.event.column, press.event.row) != (event.column, event.row) {
                        press.dragged = true;
                        return PointerAction::BeginDrag(press.event, event);
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(press) = self.press.take()
                    && press.target.visible(state, grids)
                {
                    if press.dragged {
                        return PointerAction::Selection(event);
                    }
                    if (press.event.column, press.event.row) == (event.column, event.row) {
                        return PointerAction::Focus(press.target);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) if self.press.is_none() => {
                if let Some(target) = Target::at(state, grids, at) {
                    return PointerAction::Menu(Menu {
                        target,
                        list: List::new(at),
                    });
                }
            }
            _ => {}
        }
        PointerAction::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Focus,
    Copy,
    SplitRight,
    SplitDown,
}

impl Choice {
    const ITEMS: [(Self, &'static str); 4] = [
        (Self::Focus, "Focus pane"),
        (Self::Copy, "Copy selection"),
        (Self::SplitRight, "Split right"),
        (Self::SplitDown, "Split down"),
    ];

    fn enabled(self, selected: bool, can_copy: bool) -> bool {
        match self {
            Self::Focus => true,
            Self::Copy => can_copy,
            Self::SplitRight | Self::SplitDown => selected,
        }
    }
}

/// A short popup list at the pointer, shared by the pane and tab menus.
struct List {
    at: Position,
    cursor: usize,
    pressed: Option<usize>,
}

enum Pick {
    Keep,
    Dismiss,
    Choose(usize),
}

impl List {
    fn new(at: Position) -> Self {
        Self {
            at,
            cursor: 0,
            pressed: None,
        }
    }

    /// The rows, the dismiss hint and the border.
    fn bounds(&self, area: Rect, rows: usize) -> Rect {
        let width = area.width.min(36);
        let height = area.height.min(rows as u16 + 3);
        Rect::new(
            self.at.x.clamp(area.left(), area.right() - width),
            self.at.y.clamp(area.top(), area.bottom() - height),
            width,
            height,
        )
    }

    fn choose(&self, enabled: &[bool]) -> Pick {
        if enabled[self.cursor] {
            Pick::Choose(self.cursor)
        } else {
            Pick::Keep
        }
    }

    fn key(&mut self, event: KeyEvent, enabled: &[bool]) -> Pick {
        if event.kind != KeyEventKind::Press || !event.modifiers.is_empty() {
            return Pick::Keep;
        }
        match event.code {
            KeyCode::Esc => return Pick::Dismiss,
            KeyCode::Up => {
                if let Some(index) = (0..self.cursor).rev().find(|index| enabled[*index]) {
                    self.cursor = index;
                }
            }
            KeyCode::Down => {
                if let Some(index) = (self.cursor + 1..enabled.len()).find(|index| enabled[*index])
                {
                    self.cursor = index;
                }
            }
            KeyCode::Enter => return self.choose(enabled),
            _ => {}
        }
        Pick::Keep
    }

    fn mouse(&mut self, event: MouseEvent, area: Rect, enabled: &[bool]) -> Pick {
        if !event.modifiers.is_empty() {
            return Pick::Keep;
        }
        let bounds = self.bounds(area, enabled.len());
        let at = Position::new(event.column, event.row);
        let index = (bounds.contains(at) && at.x > bounds.x && at.x + 1 < bounds.right())
            .then(|| at.y.saturating_sub(bounds.y + 1) as usize)
            .filter(|index| event.row > bounds.y && *index < enabled.len());
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) if !bounds.contains(at) => {
                return Pick::Dismiss;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.pressed = index.filter(|index| enabled[*index]);
                if let Some(index) = self.pressed {
                    self.cursor = index;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed = self.pressed.take();
                if pressed.is_some() && index == pressed {
                    return self.choose(enabled);
                }
            }
            _ => {}
        }
        Pick::Keep
    }

    fn draw(&self, frame: &mut Frame<'_>, chrome: Chrome, title: &str, rows: &[(&str, bool)]) {
        let area = frame.area();
        if area.width < 38 || usize::from(area.height) < rows.len() + 3 {
            return;
        }
        let bounds = self.bounds(area, rows.len());
        let title: Cow<'_, str> = if title.chars().any(char::is_control) {
            Cow::Owned(title.chars().filter(|c| !c.is_control()).collect())
        } else {
            Cow::Borrowed(title)
        };
        let title = format!(" {} ", fit(&title, usize::from(bounds.width) - 4));
        let mut lines = Vec::with_capacity(rows.len() + 1);
        for (index, (label, enabled)) in rows.iter().enumerate() {
            let line = if !enabled {
                Line::styled(
                    format!("  {label} (unavailable)"),
                    Style::new().fg(chrome.muted),
                )
            } else if self.cursor == index {
                Line::styled(
                    format!("› {label:<width$}", width = usize::from(bounds.width) - 4),
                    chrome.selection(),
                )
            } else {
                Line::raw(format!("  {label}"))
            };
            lines.push(line);
        }
        lines.push(Line::styled("  Esc Dismiss", Style::new().bold()));
        frame.render_widget(Clear, bounds);
        frame.render_widget(
            Paragraph::new(lines).block(popup(chrome, &title, bounds.width)),
            bounds,
        );
    }
}

pub(crate) struct Menu {
    pub target: Target,
    list: List,
}

pub(crate) enum MenuAction {
    Keep,
    Dismiss,
    Choose(Choice),
}

impl Menu {
    fn enabled(selected: bool, can_copy: bool) -> [bool; 4] {
        Choice::ITEMS.map(|(choice, _)| choice.enabled(selected, can_copy))
    }

    fn action(pick: Pick) -> MenuAction {
        match pick {
            Pick::Keep => MenuAction::Keep,
            Pick::Dismiss => MenuAction::Dismiss,
            Pick::Choose(index) => MenuAction::Choose(Choice::ITEMS[index].0),
        }
    }

    pub fn key(&mut self, event: KeyEvent, selected: bool, can_copy: bool) -> MenuAction {
        Self::action(self.list.key(event, &Self::enabled(selected, can_copy)))
    }

    pub fn mouse(
        &mut self,
        event: MouseEvent,
        area: Rect,
        selected: bool,
        can_copy: bool,
    ) -> MenuAction {
        Self::action(
            self.list
                .mouse(event, area, &Self::enabled(selected, can_copy)),
        )
    }

    pub fn draw(&self, frame: &mut Frame<'_>, state: &Value, chrome: Chrome, can_copy: bool) {
        let Some(pane) = self.target.pane(state) else {
            return;
        };
        let selected = self.target.selected(state);
        let label = text(pane, "label");
        let title = if label.chars().all(char::is_control) {
            "Pane"
        } else {
            label
        };
        let rows = Choice::ITEMS.map(|(choice, label)| (label, choice.enabled(selected, can_copy)));
        self.list.draw(frame, chrome, title, &rows);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabChoice {
    Rename,
    MoveLeft,
    MoveRight,
    Mute,
    CloseOthers,
    Close,
}

impl TabChoice {
    const ITEMS: [(Self, &'static str); 6] = [
        (Self::Rename, "Rename tab…"),
        (Self::MoveLeft, "Move tab left"),
        (Self::MoveRight, "Move tab right"),
        (Self::Mute, "Mute or unmute tab"),
        (Self::CloseOthers, "Close other tabs…"),
        (Self::Close, "Close tab…"),
    ];
}

const TAB_SCOPE: [&str; 4] = ["host", "epoch", "session", "window"];

/// A right-click on the tab strip. The workspace actions work on the open tab, so a click on
/// another one opens it first and the menu follows.
pub(crate) struct TabMenu {
    scope: Value,
    deadline: Instant,
    list: List,
}

pub(crate) enum TabStatus {
    /// Waiting for the clicked tab to open.
    Pending,
    Open,
    Gone,
}

pub(crate) enum TabAction {
    Keep,
    Dismiss,
    Choose(TabChoice),
}

impl TabMenu {
    /// The menu for `window`, and the request that opens that tab if it is not the open one.
    pub fn open(state: &Value, window: &str, at: Position) -> Option<(Self, Option<Value>)> {
        if state["connected"] != true || state["hosts"]["pending"] == true {
            return None;
        }
        let mut scope = targeted(state, "select_window");
        scope["window"] = json!(window);
        let select = (state["window"] != window).then(|| scope.clone());
        let menu = Self {
            scope,
            deadline: Instant::now() + Duration::from_secs(2),
            list: List::new(at),
        };
        Some((menu, select))
    }

    pub fn status(&self, state: &Value) -> TabStatus {
        let same = |keys: &[&str]| keys.iter().all(|key| state[*key] == self.scope[*key]);
        if state["connected"] != true || !same(&TAB_SCOPE[..3]) {
            TabStatus::Gone
        } else if same(&TAB_SCOPE) && state["hosts"]["pending"] != true {
            TabStatus::Open
        } else if Instant::now() < self.deadline {
            TabStatus::Pending
        } else {
            TabStatus::Gone
        }
    }

    fn enabled(state: &Value) -> [bool; 6] {
        let tabs = items(&state["windows"]);
        let index = tabs.iter().position(|tab| tab["id"] == state["window"]);
        TabChoice::ITEMS.map(|(choice, _)| match choice {
            TabChoice::MoveLeft => index.is_some_and(|index| index > 0),
            TabChoice::MoveRight => index.is_some_and(|index| index + 1 < tabs.len()),
            TabChoice::CloseOthers => tabs.len() > 1,
            TabChoice::Rename | TabChoice::Mute | TabChoice::Close => true,
        })
    }

    fn action(pick: Pick) -> TabAction {
        match pick {
            Pick::Keep => TabAction::Keep,
            Pick::Dismiss => TabAction::Dismiss,
            Pick::Choose(index) => TabAction::Choose(TabChoice::ITEMS[index].0),
        }
    }

    pub fn key(&mut self, event: KeyEvent, state: &Value) -> TabAction {
        Self::action(self.list.key(event, &Self::enabled(state)))
    }

    pub fn mouse(&mut self, event: MouseEvent, area: Rect, state: &Value) -> TabAction {
        Self::action(self.list.mouse(event, area, &Self::enabled(state)))
    }

    pub fn draw(&self, frame: &mut Frame<'_>, state: &Value, chrome: Chrome) {
        if !matches!(self.status(state), TabStatus::Open) {
            return;
        }
        let title = items(&state["windows"])
            .iter()
            .find(|tab| tab["id"] == state["window"])
            .map(|tab| text(tab, "label"))
            .filter(|label| !label.trim().is_empty())
            .unwrap_or("Tab");
        let enabled = Self::enabled(state);
        let rows: [(&str, bool); 6] =
            std::array::from_fn(|index| (TabChoice::ITEMS[index].1, enabled[index]));
        self.list.draw(frame, chrome, title, &rows);
    }
}

const DIVIDER_SCOPE: [&str; 5] = ["host", "epoch", "session", "window", "pane"];
/// The smallest pane a drag leaves on either side: a border and a cell between.
const SMALLEST: u16 = 3;

/// A split divider held by the left button. The server is told once, on release.
pub(crate) struct DividerDrag {
    target: Value,
    divider: Value,
    /// The cells of the split this divider divides.
    split: Rect,
    /// The first column or row of the second side, at the press and now.
    from: u16,
    to: u16,
    /// How far the press was from that column or row.
    grab: u16,
}

impl DividerDrag {
    /// The divider under `at`. Only pane borders are draggable, never a pane's contents.
    pub fn start(state: &Value, grids: &[Grid], area: Rect, at: Position) -> Option<Self> {
        if state["connected"] != true
            || state["hosts"]["pending"] == true
            || grids.iter().any(|grid| grid.area.contains(at))
        {
            return None;
        }
        items(&state["dividers"])
            .iter()
            .filter_map(|divider| {
                let split = crate::ui::split_rectangle(area, &divider["rect"])?;
                let horizontal = divider["horizontal"].as_bool()?;
                let ratio = divider["ratio"].as_f64()?;
                let fraction = items(&divider["rect"]);
                // Rounded as `split_rectangle` rounds the second pane's edge.
                let (start, size, full) = if horizontal {
                    (0, 2, area.width)
                } else {
                    (1, 3, area.height)
                };
                let edge = fraction.get(start)?.as_f64()? + fraction.get(size)?.as_f64()? * ratio;
                let from = (edge * f64::from(full)).round() as u16
                    + if horizontal { area.x } else { area.y };
                let pointer = if horizontal { at.x } else { at.y };
                // Both borders that meet at the divider.
                let held = split.contains(at) && (pointer + 1 == from || pointer == from);
                held.then_some((divider, split, from, from - pointer))
            })
            // Where splits meet, the innermost one.
            .min_by_key(|(_, split, _, _)| u32::from(split.width) * u32::from(split.height))
            .map(|(divider, split, from, grab)| Self {
                target: targeted(state, "workspace"),
                divider: divider.clone(),
                split,
                from,
                to: from,
                grab,
            })
    }

    fn horizontal(&self) -> bool {
        self.divider["horizontal"] == true
    }

    /// The divider's first cell and length along the split.
    fn span(&self) -> (u16, u16) {
        if self.horizontal() {
            (self.split.x, self.split.width)
        } else {
            (self.split.y, self.split.height)
        }
    }

    pub fn valid(&self, state: &Value) -> bool {
        state["connected"] == true
            && state["hosts"]["pending"] != true
            && DIVIDER_SCOPE
                .iter()
                .all(|key| state[*key] == self.target[*key])
            && items(&state["dividers"]).contains(&self.divider)
    }

    pub fn drag(&mut self, at: Position) {
        let (start, length) = self.span();
        let low = start + SMALLEST.min(length / 2);
        let high = (start + length).saturating_sub(SMALLEST).max(low);
        let pointer = if self.horizontal() { at.x } else { at.y };
        self.to = pointer.saturating_add(self.grab).clamp(low, high);
    }

    /// The resize to ask for, unless the divider ends where it began.
    pub fn release(mut self, state: &Value, at: Position) -> Option<Value> {
        self.drag(at);
        if !self.valid(state) || self.to == self.from {
            return None;
        }
        let (start, length) = self.span();
        let mut request = self.target;
        request["action"] = json!("pane.resize_divider");
        request["args"] = json!({
            "before": self.divider["before"],
            "after": self.divider["after"],
            "ratio": f64::from(self.to - start) / f64::from(length),
        });
        Some(request)
    }

    /// Show where the divider would go while it is held.
    pub fn draw(&self, frame: &mut Frame<'_>, chrome: Chrome) {
        if self.to == self.from {
            return;
        }
        let (line, symbol) = if self.horizontal() {
            (Rect::new(self.to, self.split.y, 1, self.split.height), "┃")
        } else {
            (Rect::new(self.split.x, self.to, self.split.width, 1), "━")
        };
        let buffer = frame.buffer_mut();
        for y in line.top()..line.bottom() {
            for x in line.left()..line.right() {
                if let Some(cell) = buffer.cell_mut((x, y)) {
                    cell.set_symbol(symbol).set_fg(chrome.accent);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Value, Vec<Grid>) {
        let state = json!({
            "host":"h","epoch":1,"session":"s","window":"w","pane":"left","connected":true,
            "panes":[
                {"pane":"left","label":"Left shell","terminal":{"connected":true,"generation":2},"frame":{"cols":12,"rows":5}},
                {"pane":"right","label":"Right shell","terminal":{"connected":true,"generation":3},"frame":{"cols":15,"rows":5}}
            ]
        });
        let grids = vec![
            Grid::new(&state["panes"][0], Rect::new(20, 4, 15, 7)).unwrap(),
            Grid::new(&state["panes"][1], Rect::new(35, 4, 15, 7)).unwrap(),
        ];
        (state, grids)
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }
    }

    #[test]
    fn wheel_is_pane_scoped_and_only_selected_tracking_apps_receive_remote_ticks() {
        let (mut state, grids) = fixture();
        let up = mouse(MouseEventKind::ScrollUp, 37, 6);
        let request = wheel(&state, &grids, up).unwrap();
        assert_eq!(request["op"], "scroll");
        assert_eq!(request["lines"], -3);
        assert_eq!(request["pane"], "right");
        state["panes"][1]["frame"]["mouse_tracking"] = json!(true);
        assert_eq!(wheel(&state, &grids, up).unwrap()["op"], "scroll");
        state["pane"] = json!("right");
        let down = mouse(MouseEventKind::ScrollDown, 37, 6);
        let request = wheel(&state, &grids, down).unwrap();
        assert_eq!(request["op"], "wheel");
        assert_eq!(
            request["payload"],
            json!({"x":2,"y":2,"delta_x":0,"delta_y":1})
        );
        let mut shift = up;
        shift.modifiers = crossterm::event::KeyModifiers::SHIFT;
        assert!(wheel(&state, &grids, shift).is_none());
        assert!(wheel(&state, &grids, mouse(MouseEventKind::ScrollUp, 2, 6)).is_none());
        state["hosts"]["pending"] = json!(true);
        assert!(wheel(&state, &grids, up).is_none());
    }

    #[test]
    fn click_waits_for_acknowledgment_and_targets_the_clicked_pane() {
        let (mut state, grids) = fixture();
        let mut pointer = Pointer::default();
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 37, 7);
        assert!(matches!(
            pointer.event(&state, &grids, down),
            PointerAction::None
        ));
        let up = mouse(MouseEventKind::Up(MouseButton::Left), 37, 7);
        let PointerAction::Focus(target) = pointer.event(&state, &grids, up) else {
            panic!("Click should request focus");
        };
        let (focus, request) = Focus::start(target, 18);
        assert_eq!(request["pane"], "right");
        assert_eq!(request["request_id"], 18);
        assert!(matches!(focus.status(&state, None), FocusStatus::Pending));
        assert!(matches!(
            focus.status(&state, Some(18)),
            FocusStatus::Rejected
        ));
        state["pane"] = json!("right");
        assert!(matches!(focus.status(&state, None), FocusStatus::Selected));
        state["epoch"] = json!(2);
        assert!(matches!(focus.status(&state, None), FocusStatus::Rejected));
    }

    #[test]
    fn dragging_crosses_a_pane_without_retargeting_input() {
        let (state, grids) = fixture();
        let mut pointer = Pointer::default();
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 37, 7);
        pointer.event(&state, &grids, down);
        let drag = mouse(MouseEventKind::Drag(MouseButton::Left), 21, 7);
        assert!(
            matches!(pointer.event(&state, &grids, drag), PointerAction::BeginDrag(origin, _) if origin.column == 37)
        );
        let up = mouse(MouseEventKind::Up(MouseButton::Left), 37, 7);
        assert!(matches!(
            pointer.event(&state, &grids, up),
            PointerAction::Selection(_)
        ));
    }

    #[test]
    fn modifier_during_a_selection_drag_still_delivers_its_motion_and_release() {
        let (state, grids) = fixture();
        let control = crossterm::event::KeyModifiers::CONTROL;
        let mut pointer = Pointer::default();
        pointer.event(
            &state,
            &grids,
            mouse(MouseEventKind::Down(MouseButton::Left), 37, 7),
        );
        pointer.event(
            &state,
            &grids,
            mouse(MouseEventKind::Drag(MouseButton::Left), 39, 7),
        );
        let mut drag = mouse(MouseEventKind::Drag(MouseButton::Left), 41, 7);
        drag.modifiers = control;
        assert!(matches!(
            pointer.event(&state, &grids, drag),
            PointerAction::Selection(event) if event.column == 41
        ));
        let mut up = mouse(MouseEventKind::Up(MouseButton::Left), 41, 7);
        up.modifiers = control;
        assert!(matches!(
            pointer.event(&state, &grids, up),
            PointerAction::Selection(event) if event.kind == MouseEventKind::Up(MouseButton::Left)
        ));

        // A modified release of a press that never dragged is still not a click.
        pointer.event(
            &state,
            &grids,
            mouse(MouseEventKind::Down(MouseButton::Left), 37, 7),
        );
        up.column = 37;
        assert!(matches!(
            pointer.event(&state, &grids, up),
            PointerAction::None
        ));
        up.modifiers = crossterm::event::KeyModifiers::NONE;
        assert!(matches!(
            pointer.event(&state, &grids, up),
            PointerAction::None
        ));
    }

    #[test]
    fn stale_release_and_shift_never_focus_or_open_the_menu() {
        let (mut state, grids) = fixture();
        let mut pointer = Pointer::default();
        pointer.event(
            &state,
            &grids,
            mouse(MouseEventKind::Down(MouseButton::Left), 37, 7),
        );
        state["window"] = json!("other");
        assert!(matches!(
            pointer.event(
                &state,
                &grids,
                mouse(MouseEventKind::Up(MouseButton::Left), 37, 7)
            ),
            PointerAction::None
        ));
        let mut right = mouse(MouseEventKind::Down(MouseButton::Right), 37, 7);
        right.modifiers = crossterm::event::KeyModifiers::SHIFT;
        assert!(matches!(
            pointer.event(&state, &grids, right),
            PointerAction::None
        ));
    }

    #[test]
    fn menu_marks_unavailable_actions_and_cannot_execute_them() {
        let (state, grids) = fixture();
        let mut pointer = Pointer::default();
        let PointerAction::Menu(mut menu) = pointer.event(
            &state,
            &grids,
            mouse(MouseEventKind::Down(MouseButton::Right), 37, 7),
        ) else {
            panic!("Right-click should open menu");
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let frame = terminal
            .draw(|frame| menu.draw(frame, &state, Chrome::default(), false))
            .unwrap();
        let content: String = frame
            .buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(content.contains("Right shell"));
        assert!(content.contains("Split right (unavailable)"));
        let area = Rect::new(0, 0, 80, 24);
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 40, 10);
        let up = mouse(MouseEventKind::Up(MouseButton::Left), 40, 10);
        assert!(matches!(
            menu.mouse(down, area, false, false),
            MenuAction::Keep
        ));
        assert!(matches!(
            menu.mouse(up, area, false, false),
            MenuAction::Keep
        ));
        assert!(matches!(
            menu.mouse(down, area, true, false),
            MenuAction::Keep
        ));
        assert!(matches!(
            menu.mouse(up, area, true, false),
            MenuAction::Choose(Choice::SplitRight)
        ));
    }

    fn split_fixture(horizontal: bool) -> (Value, Vec<Grid>, Rect) {
        let rects = if horizontal {
            [json!([0.0, 0.0, 0.5, 1.0]), json!([0.5, 0.0, 0.5, 1.0])]
        } else {
            [json!([0.0, 0.0, 1.0, 0.5]), json!([0.0, 0.5, 1.0, 0.5])]
        };
        let pane = |id: &str, rect: &Value| {
            json!({"pane":id,"rect":rect,"terminal":{"connected":true,"generation":1},
                "frame":{"cols":200,"rows":100}})
        };
        let state = json!({
            "host":"h","epoch":1,"session":"s","window":"w","pane":"a","connected":true,
            "panes":[pane("a", &rects[0]), pane("b", &rects[1])],
            "dividers":[{"before":"a","after":"b","horizontal":horizontal,
                "rect":[0.0,0.0,1.0,1.0],"ratio":0.5}]
        });
        let area = Rect::new(10, 3, 40, 20);
        // Each pane's contents, inside its border.
        let grids = state["panes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pane| {
                let outer = crate::ui::split_rectangle(area, &pane["rect"]).unwrap();
                let inner = outer.inner(ratatui::layout::Margin::new(1, 1));
                Grid::new(pane, inner).unwrap()
            })
            .collect();
        (state, grids, area)
    }

    #[test]
    fn a_divider_is_held_by_either_border_and_resizes_on_release() {
        for (horizontal, presses, to, ratio) in [
            (true, [(29, 8), (30, 8)], (35, 8), [0.65, 0.625]),
            (false, [(20, 12), (20, 13)], (20, 18), [0.8, 0.75]),
        ] {
            let (state, grids, area) = split_fixture(horizontal);
            for (press, ratio) in presses.into_iter().zip(ratio) {
                let drag = DividerDrag::start(&state, &grids, area, press.into()).unwrap();
                let request = drag.release(&state, to.into()).unwrap();
                assert_eq!(request["op"], "workspace");
                assert_eq!(request["action"], "pane.resize_divider");
                assert_eq!(request["window"], "w");
                assert_eq!(
                    request["args"],
                    json!({"before":"a","after":"b","ratio":ratio})
                );
            }
        }
    }

    #[test]
    fn a_drag_is_clamped_and_dropped_when_nothing_moved_or_the_split_changed() {
        let (mut state, grids, area) = split_fixture(true);
        let press = Position::new(30, 8);
        let start = || DividerDrag::start(&state, &grids, area, press).unwrap();
        let ratio = |x| {
            start().release(&state, Position::new(x, 8)).unwrap()["args"]["ratio"]
                .as_f64()
                .unwrap()
        };
        assert_eq!(ratio(0), 3.0 / 40.0);
        assert_eq!(ratio(200), 37.0 / 40.0);
        assert!(start().release(&state, press).is_none());
        for at in [(20, 8), (31, 8), (28, 8), (30, 40)] {
            assert!(
                DividerDrag::start(&state, &grids, area, at.into()).is_none(),
                "{at:?}"
            );
        }
        let held = start();
        state["dividers"][0]["ratio"] = json!(0.6);
        assert!(held.release(&state, Position::new(35, 8)).is_none());
    }

    #[test]
    fn a_tab_menu_opens_the_clicked_tab_then_offers_its_actions() {
        let (mut state, _) = fixture();
        state["window"] = json!("one");
        state["windows"] = json!([{"id":"one","label":"One"},{"id":"two","label":"Two"}]);
        let at = Position::new(40, 2);
        let (menu, select) = TabMenu::open(&state, "one", at).unwrap();
        assert!(select.is_none());
        assert!(matches!(menu.status(&state), TabStatus::Open));
        let (mut menu, select) = TabMenu::open(&state, "two", at).unwrap();
        let select = select.unwrap();
        assert_eq!(select["op"], "select_window");
        assert_eq!(select["window"], "two");
        assert!(matches!(menu.status(&state), TabStatus::Pending));
        state["window"] = json!("two");
        assert!(matches!(menu.status(&state), TabStatus::Open));
        let press = |code| KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        // The last tab cannot move right, so Down passes over it.
        menu.key(press(KeyCode::Down), &state);
        menu.key(press(KeyCode::Down), &state);
        assert!(matches!(
            menu.key(press(KeyCode::Enter), &state),
            TabAction::Choose(TabChoice::Mute)
        ));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| menu.draw(frame, &state, Chrome::default()))
            .unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for row in ["Two", "Move tab right (unavailable)", "Close tab…"] {
            assert!(screen.contains(row), "{row}");
        }
        state["epoch"] = json!(9);
        assert!(matches!(menu.status(&state), TabStatus::Gone));
    }
}
