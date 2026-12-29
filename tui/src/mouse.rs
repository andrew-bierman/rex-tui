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
use std::time::{Duration, Instant};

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
        let mut scope = targeted(state, "select_pane");
        scope["pane"] = json!(grid.pane);
        let target = Self { grid, scope };
        target.pane(state)?;
        Some(target)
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
                        at,
                        cursor: 0,
                        pressed: None,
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

pub(crate) struct Menu {
    pub target: Target,
    at: Position,
    cursor: usize,
    pressed: Option<usize>,
}

pub(crate) enum MenuAction {
    Keep,
    Dismiss,
    Choose(Choice),
}

impl Menu {
    fn bounds(&self, area: Rect) -> Rect {
        let width = area.width.min(34);
        let height = area.height.min(7);
        Rect::new(
            self.at.x.clamp(area.left(), area.right() - width),
            self.at.y.clamp(area.top(), area.bottom() - height),
            width,
            height,
        )
    }

    fn choose(&self, selected: bool, can_copy: bool) -> MenuAction {
        let choice = Choice::ITEMS[self.cursor].0;
        if choice.enabled(selected, can_copy) {
            MenuAction::Choose(choice)
        } else {
            MenuAction::Keep
        }
    }

    pub fn key(&mut self, event: KeyEvent, selected: bool, can_copy: bool) -> MenuAction {
        if event.kind != KeyEventKind::Press || !event.modifiers.is_empty() {
            return MenuAction::Keep;
        }
        match event.code {
            KeyCode::Esc => return MenuAction::Dismiss,
            KeyCode::Up => {
                if let Some(index) = (0..self.cursor)
                    .rev()
                    .find(|index| Choice::ITEMS[*index].0.enabled(selected, can_copy))
                {
                    self.cursor = index;
                }
            }
            KeyCode::Down => {
                if let Some(index) = (self.cursor + 1..Choice::ITEMS.len())
                    .find(|index| Choice::ITEMS[*index].0.enabled(selected, can_copy))
                {
                    self.cursor = index;
                }
            }
            KeyCode::Enter => return self.choose(selected, can_copy),
            _ => {}
        }
        MenuAction::Keep
    }

    pub fn mouse(
        &mut self,
        event: MouseEvent,
        area: Rect,
        selected: bool,
        can_copy: bool,
    ) -> MenuAction {
        if !event.modifiers.is_empty() {
            return MenuAction::Keep;
        }
        let bounds = self.bounds(area);
        let at = Position::new(event.column, event.row);
        let index = (bounds.contains(at) && at.x > bounds.x && at.x + 1 < bounds.right())
            .then(|| at.y.saturating_sub(bounds.y + 1) as usize)
            .filter(|index| event.row > bounds.y && *index < Choice::ITEMS.len());
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) if !bounds.contains(at) => {
                return MenuAction::Dismiss;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.pressed =
                    index.filter(|index| Choice::ITEMS[*index].0.enabled(selected, can_copy));
                if let Some(index) = self.pressed {
                    self.cursor = index;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed = self.pressed.take();
                if pressed.is_some() && index == pressed {
                    return self.choose(selected, can_copy);
                }
            }
            _ => {}
        }
        MenuAction::Keep
    }

    pub fn draw(&self, frame: &mut Frame<'_>, state: &Value, chrome: Chrome, can_copy: bool) {
        let Some(pane) = self.target.pane(state) else {
            return;
        };
        let area = frame.area();
        if area.width < 38 || area.height < 8 {
            return;
        }
        let bounds = self.bounds(area);
        let selected = self.target.selected(state);
        let label: String = text(pane, "label")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let title = if label.is_empty() {
            " Pane ".into()
        } else {
            format!(" {} ", fit(&label, usize::from(bounds.width) - 4))
        };
        let mut lines: Vec<_> = Choice::ITEMS
            .iter()
            .enumerate()
            .map(|(index, (choice, label))| {
                if !choice.enabled(selected, can_copy) {
                    return Line::styled(
                        format!("  {label} (unavailable)"),
                        Style::new().fg(chrome.muted),
                    );
                }
                if self.cursor == index {
                    Line::styled(
                        format!("› {label:<width$}", width = usize::from(bounds.width) - 4),
                        chrome.selection(),
                    )
                } else {
                    Line::raw(format!("  {label}"))
                }
            })
            .collect();
        lines.push(Line::styled("  Esc Dismiss", Style::new().bold()));
        frame.render_widget(Clear, bounds);
        frame.render_widget(
            Paragraph::new(lines).block(popup(chrome, &title, bounds.width)),
            bounds,
        );
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DividerAxis {
    /// A vertical border separating left and right panes (dragged horizontally).
    Vertical,
    /// A horizontal border separating top and bottom panes (dragged vertically).
    Horizontal,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DividerHit {
    pub axis: DividerAxis,
    pub first_pane: String,
    pub second_pane: String,
    pub span_start: u16,
    pub span_end: u16,
}

#[allow(dead_code)]
pub(crate) fn divider_at(grids: &[Grid], at: Position) -> Option<DividerHit> {
    for (i, a) in grids.iter().enumerate() {
        for b in &grids[i + 1..] {
            // Vertical divider between horizontally adjacent panes.
            let y_overlap = a.area.top() < b.area.bottom() && b.area.top() < a.area.bottom();
            if y_overlap {
                let (left, right) = if a.area.right() <= b.area.left() {
                    (a, b)
                } else if b.area.right() <= a.area.left() {
                    (b, a)
                } else {
                    continue;
                };
                if right.area.left() - left.area.right() <= 2
                    && (left.area.right()..=right.area.left()).contains(&at.x)
                    && (left.area.top().max(right.area.top())
                        ..left.area.bottom().min(right.area.bottom()))
                        .contains(&at.y)
                {
                    return Some(DividerHit {
                        axis: DividerAxis::Vertical,
                        first_pane: left.pane.clone(),
                        second_pane: right.pane.clone(),
                        span_start: left.area.left(),
                        span_end: right.area.right(),
                    });
                }
            }
            // Horizontal divider between vertically adjacent panes.
            let x_overlap = a.area.left() < b.area.right() && b.area.left() < a.area.right();
            if x_overlap {
                let (top, bottom) = if a.area.bottom() <= b.area.top() {
                    (a, b)
                } else if b.area.bottom() <= a.area.top() {
                    (b, a)
                } else {
                    continue;
                };
                if bottom.area.top() - top.area.bottom() <= 2
                    && (top.area.bottom()..=bottom.area.top()).contains(&at.y)
                    && (top.area.left().max(bottom.area.left())
                        ..top.area.right().min(bottom.area.right()))
                        .contains(&at.x)
                {
                    return Some(DividerHit {
                        axis: DividerAxis::Horizontal,
                        first_pane: top.pane.clone(),
                        second_pane: bottom.pane.clone(),
                        span_start: top.area.top(),
                        span_end: bottom.area.bottom(),
                    });
                }
            }
        }
    }
    None
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct DividerDrag {
    pub hit: DividerHit,
    pub origin: Position,
}

impl DividerDrag {
    pub fn start(hit: DividerHit, origin: Position) -> Self {
        Self { hit, origin }
    }

    pub fn delta(&self, at: Position) -> i32 {
        match self.hit.axis {
            DividerAxis::Vertical => i32::from(at.x) - i32::from(self.origin.x),
            DividerAxis::Horizontal => i32::from(at.y) - i32::from(self.origin.y),
        }
    }

    pub fn ratio(&self, at: Position) -> f64 {
        let total = f64::from(self.hit.span_end.saturating_sub(self.hit.span_start).max(1));
        let pos = match self.hit.axis {
            DividerAxis::Vertical => at.x,
            DividerAxis::Horizontal => at.y,
        };
        let offset = f64::from(pos.saturating_sub(self.hit.span_start));
        (offset / total).clamp(0.1, 0.9)
    }

    pub fn finish(&self, state: &Value, at: Position) -> Option<Value> {
        if state["connected"] != true || state["hosts"]["pending"] == true {
            return None;
        }
        if self.delta(at) == 0 {
            return None;
        }
        let mut request = targeted(state, "resize_pane");
        request["pane"] = json!(self.hit.first_pane);
        request["neighbor"] = json!(self.hit.second_pane);
        request["axis"] = json!(match self.hit.axis {
            DividerAxis::Vertical => "horizontal",
            DividerAxis::Horizontal => "vertical",
        });
        request["ratio"] = json!(self.ratio(at));
        Some(request)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabChoice {
    Rename,
    MoveLeft,
    MoveRight,
    Close,
    CloseOthers,
}

impl TabChoice {
    const ITEMS: [(Self, &'static str); 5] = [
        (Self::Rename, "Rename tab…"),
        (Self::MoveLeft, "Move tab left"),
        (Self::MoveRight, "Move tab right"),
        (Self::Close, "Close tab"),
        (Self::CloseOthers, "Close other tabs"),
    ];

    fn enabled(self, can_move_left: bool, can_move_right: bool, can_close_others: bool) -> bool {
        match self {
            Self::Rename | Self::Close => true,
            Self::MoveLeft => can_move_left,
            Self::MoveRight => can_move_right,
            Self::CloseOthers => can_close_others,
        }
    }
}

#[allow(dead_code)]
pub(crate) struct TabMenu {
    pub window_id: String,
    pub label: String,
    at: Position,
    cursor: usize,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabMenuAction {
    Keep,
    Dismiss,
    Choose(TabChoice),
}

impl TabMenu {
    pub fn new(window_id: impl Into<String>, label: impl Into<String>, at: Position) -> Self {
        Self {
            window_id: window_id.into(),
            label: label.into(),
            at,
            cursor: 0,
        }
    }

    fn bounds(&self, area: Rect) -> Rect {
        let width = area.width.min(32);
        let height = area.height.min(8);
        Rect::new(
            self.at.x.clamp(area.left(), area.right() - width),
            self.at.y.clamp(area.top(), area.bottom() - height),
            width,
            height,
        )
    }

    pub fn key(
        &mut self,
        event: KeyEvent,
        can_move_left: bool,
        can_move_right: bool,
        can_close_others: bool,
    ) -> TabMenuAction {
        if event.kind != KeyEventKind::Press || !event.modifiers.is_empty() {
            return TabMenuAction::Keep;
        }
        match event.code {
            KeyCode::Esc => TabMenuAction::Dismiss,
            KeyCode::Up => {
                if let Some(index) = (0..self.cursor).rev().find(|index| {
                    TabChoice::ITEMS[*index].0.enabled(
                        can_move_left,
                        can_move_right,
                        can_close_others,
                    )
                }) {
                    self.cursor = index;
                }
                TabMenuAction::Keep
            }
            KeyCode::Down => {
                if let Some(index) = ((self.cursor + 1)..TabChoice::ITEMS.len()).find(|index| {
                    TabChoice::ITEMS[*index].0.enabled(
                        can_move_left,
                        can_move_right,
                        can_close_others,
                    )
                }) {
                    self.cursor = index;
                }
                TabMenuAction::Keep
            }
            KeyCode::Enter => {
                let choice = TabChoice::ITEMS[self.cursor].0;
                if choice.enabled(can_move_left, can_move_right, can_close_others) {
                    TabMenuAction::Choose(choice)
                } else {
                    TabMenuAction::Keep
                }
            }
            _ => TabMenuAction::Keep,
        }
    }

    pub fn draw(
        &self,
        frame: &mut Frame<'_>,
        chrome: Chrome,
        can_move_left: bool,
        can_move_right: bool,
        can_close_others: bool,
    ) {
        let area = frame.area();
        if area.width < 34 || area.height < 9 {
            return;
        }
        let bounds = self.bounds(area);
        let title = if self.label.trim().is_empty() {
            " Tab ".to_owned()
        } else {
            format!(" {} ", fit(self.label.trim(), 24))
        };
        let mut lines: Vec<_> = TabChoice::ITEMS
            .iter()
            .enumerate()
            .map(|(index, (choice, label))| {
                if !choice.enabled(can_move_left, can_move_right, can_close_others) {
                    return Line::styled(
                        format!("  {label} (unavailable)"),
                        Style::new().fg(chrome.muted),
                    );
                }
                if self.cursor == index {
                    Line::styled(format!("› {label}"), chrome.selection())
                } else {
                    Line::raw(format!("  {label}"))
                }
            })
            .collect();
        lines.push(Line::styled("  Esc Dismiss", Style::new().bold()));
        frame.render_widget(Clear, bounds);
        frame.render_widget(
            Paragraph::new(lines).block(popup(chrome, &title, bounds.width)),
            bounds,
        );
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

    #[test]
    fn divider_hit_and_drag_compute_clamped_resize_requests() {
        let (mut state, grids) = fixture();
        assert!(divider_at(&grids, Position::new(25, 6)).is_none());
        let hit = divider_at(&grids, Position::new(35, 6)).expect("divider at border");
        assert_eq!(hit.axis, DividerAxis::Vertical);
        assert_eq!(hit.first_pane, "left");
        assert_eq!(hit.second_pane, "right");

        let drag = DividerDrag::start(hit, Position::new(35, 6));
        assert!(drag.finish(&state, Position::new(35, 6)).is_none());

        let req = drag
            .finish(&state, Position::new(40, 6))
            .expect("non-zero drag emits resize");
        assert_eq!(req["op"], "resize_pane");
        assert_eq!(req["pane"], "left");
        assert_eq!(req["neighbor"], "right");
        assert_eq!(req["axis"], "horizontal");
        let ratio = req["ratio"].as_f64().unwrap();
        assert!((0.1..=0.9).contains(&ratio));

        // Extreme drag clamps ratio to [0.1, 0.9].
        assert_eq!(drag.ratio(Position::new(0, 6)), 0.1);
        assert_eq!(drag.ratio(Position::new(200, 6)), 0.9);

        state["connected"] = json!(false);
        assert!(drag.finish(&state, Position::new(40, 6)).is_none());
    }

    #[test]
    fn tab_menu_navigates_enabled_choices_and_renders() {
        let mut menu = TabMenu::new("win-1", "Main Tab", Position::new(4, 2));
        let press = |code| KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);

        assert_eq!(
            menu.key(press(KeyCode::Enter), false, true, false),
            TabMenuAction::Choose(TabChoice::Rename)
        );
        // Down skips disabled MoveLeft and lands on MoveRight.
        assert_eq!(
            menu.key(press(KeyCode::Down), false, true, false),
            TabMenuAction::Keep
        );
        assert_eq!(
            menu.key(press(KeyCode::Enter), false, true, false),
            TabMenuAction::Choose(TabChoice::MoveRight)
        );
        assert_eq!(
            menu.key(press(KeyCode::Esc), false, true, false),
            TabMenuAction::Dismiss
        );

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let frame = terminal
            .draw(|frame| menu.draw(frame, Chrome::default(), false, true, false))
            .unwrap();
        let content: String = frame
            .buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(content.contains("Main Tab"));
        assert!(content.contains("Move tab left (unavailable)"));
        assert!(content.contains("Close other tabs (unavailable)"));
    }
}
