use crate::{
    items,
    mouse::Target,
    selection::Grid,
    settings::Chrome,
    style::{centered, fit, popup},
};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Position,
    style::Stylize,
    text::Line,
    widgets::{Clear, Paragraph},
};
use serde_json::Value;

// The shared backend canonicalizes URLs. Keep the desktop dispatch boundary
// narrower than the backend's policy and accept only HTTP(S) arguments.
pub(crate) fn web_url(uri: &str) -> bool {
    uri.strip_prefix("https://")
        .or_else(|| uri.strip_prefix("http://"))
        .is_some_and(|rest| {
            !rest.is_empty()
                && !rest.starts_with(['/', '?', '#', '\\'])
                && uri.bytes().all(|byte| byte.is_ascii_graphic())
        })
}

#[derive(Clone, PartialEq, Eq)]
struct Link {
    uri: String,
    start: usize,
    end: usize,
    columns: usize,
}

#[derive(Clone, Copy)]
struct LinkRef<'a> {
    uri: &'a str,
    start: usize,
    end: usize,
    columns: usize,
}

impl LinkRef<'_> {
    fn to_owned(self) -> Link {
        Link {
            uri: self.uri.to_owned(),
            start: self.start,
            end: self.end,
            columns: self.columns,
        }
    }

    fn matches(&self, owned: &Link) -> bool {
        self.start == owned.start
            && self.end == owned.end
            && self.columns == owned.columns
            && self.uri == owned.uri
    }
}

fn visible_link_refs<'a>(
    pane: &'a Value,
    grid: &'a Grid,
) -> impl Iterator<Item = LinkRef<'a>> + 'a {
    let snapshot = &pane["frame"];
    let width = usize::from(grid.area.width);
    let height = usize::from(grid.area.height);
    let dims = (|| -> Option<(usize, usize)> {
        let columns = usize::from(u16::try_from(snapshot["cols"].as_u64()?).ok()?);
        let rows = usize::from(u16::try_from(snapshot["rows"].as_u64()?).ok()?);
        (width > 0 && height > 0 && columns >= width).then_some((columns, rows))
    })();
    let entries = if dims.is_some() {
        items(&snapshot["links"])
    } else {
        &[]
    };
    entries.iter().filter_map(move |item| {
        let (columns, rows) = dims?;
        let start = usize::try_from(item["start"].as_u64()?).ok()?;
        let end = usize::try_from(item["end"].as_u64()?).ok()?;
        if start > end || end >= columns * rows {
            return None;
        }
        let uri = item["uri"].as_str().filter(|uri| web_url(uri))?;
        let first = start / columns;
        let visible = (first..=(end / columns).min(height - 1))
            .any(|row| start.max(row * columns) <= end.min(row * columns + width - 1));
        visible.then_some(LinkRef {
            uri,
            start,
            end,
            columns,
        })
    })
}

fn link_at<'a>(pane: &'a Value, grid: &'a Grid, at: Position) -> Option<LinkRef<'a>> {
    if !grid.area.contains(at) {
        return None;
    }
    let dx = usize::from(at.x - grid.area.x);
    let dy = usize::from(at.y - grid.area.y);
    visible_link_refs(pane, grid).find(|link| {
        let index = dy * link.columns + dx;
        (link.start..=link.end).contains(&index)
    })
}

struct Click {
    target: Target,
    grid: Grid,
    link: Link,
}

#[derive(Default)]
pub(crate) struct LinkClick {
    click: Option<Click>,
    // A Control press owns its drags and release, on a link or not.
    held: bool,
}

impl LinkClick {
    pub(crate) fn cancel(&mut self) {
        self.click = None;
    }

    pub(crate) fn event(
        &mut self,
        state: &Value,
        grids: &[Grid],
        event: MouseEvent,
    ) -> Option<Option<String>> {
        if !matches!(
            event.kind,
            MouseEventKind::Down(MouseButton::Left)
                | MouseEventKind::Up(MouseButton::Left)
                | MouseEventKind::Drag(MouseButton::Left)
        ) {
            return None;
        }
        let pressed = self.click.take();
        let held = std::mem::take(&mut self.held);
        if event.modifiers != KeyModifiers::CONTROL {
            return pressed.map(|_| None);
        }
        let at = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(_) => {
                self.held = true;
                self.click = grids
                    .iter()
                    .find(|grid| grid.area.contains(at))
                    .and_then(|grid| {
                        let target = Target::for_grid(state, grid.clone())?;
                        let link = link_at(target.pane(state)?, grid, at)?.to_owned();
                        Some(Click {
                            target,
                            grid: grid.clone(),
                            link,
                        })
                    });
                Some(None)
            }
            // Control pressed during a plain drag is still that drag: leave
            // its motion and release to the gesture that began it.
            _ if !held => None,
            MouseEventKind::Up(_) => Some(pressed.and_then(|click| {
                if !click.target.visible(state, grids) {
                    return None;
                }
                let current = link_at(click.target.pane(state)?, &click.grid, at)?;
                current.matches(&click.link).then(|| current.uri.to_owned())
            })),
            MouseEventKind::Drag(_) => {
                self.held = true;
                Some(None)
            }
            _ => None,
        }
    }
}

pub(crate) struct Picker {
    target: Target,
    grid: Grid,
    links: Vec<Link>,
    cursor: usize,
}

pub(crate) enum Pick {
    Continue,
    Close,
    Changed,
    Open(String),
}

impl Picker {
    pub(crate) fn new(state: &Value, grids: &[Grid]) -> Option<Self> {
        let grid = grids
            .iter()
            .find(|grid| state["pane"] == grid.pane)?
            .clone();
        let target = Target::for_grid(state, grid.clone())?;
        let links: Vec<_> = visible_link_refs(target.pane(state)?, &grid)
            .map(LinkRef::to_owned)
            .collect();
        (!links.is_empty()).then_some(Self {
            target,
            grid,
            links,
            cursor: 0,
        })
    }

    pub(crate) fn key(
        &mut self,
        state: &Value,
        grids: &[Grid],
        key: KeyEvent,
        visible: bool,
    ) -> Pick {
        if key.kind == KeyEventKind::Release || !key.modifiers.is_empty() {
            return Pick::Continue;
        }
        match key.code {
            KeyCode::Esc => return Pick::Close,
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(self.links.len() - 1),
            KeyCode::Enter if key.kind == KeyEventKind::Press && visible => {
                let current = &self.links[self.cursor];
                if self.target.selected(state)
                    && self.target.visible(state, grids)
                    && self.target.pane(state).is_some_and(|pane| {
                        visible_link_refs(pane, &self.grid).any(|link| link.matches(current))
                    })
                {
                    return Pick::Open(current.uri.clone());
                }
                return Pick::Changed;
            }
            _ => {}
        }
        Pick::Continue
    }

    pub(crate) fn draw(&self, frame: &mut Frame<'_>, chrome: Chrome) {
        let area = frame.area();
        if area.width < 38 || area.height < 8 {
            return;
        }
        let count = self.links.len().min(usize::from(area.height - 4));
        let bounds = centered(area, 92, count as u16 + 3);
        let block = popup(chrome, " Pane links ", bounds.width);
        let columns = usize::from(block.inner(bounds).width);
        let start = self.cursor.saturating_add(1).saturating_sub(count);
        let mut lines = Vec::with_capacity(count + 1);
        for (index, link) in self.links.iter().enumerate().skip(start).take(count) {
            let selected = index == self.cursor;
            let marker = if selected { "›" } else { " " };
            let row = fit(&format!("{marker} {}", link.uri), columns);
            lines.push(if selected {
                Line::styled(format!("{row:<columns$}"), chrome.selection())
            } else {
                Line::raw(row)
            });
        }
        lines.push(Line::from("↑↓ Choose  Enter Open  Esc Close").bold());
        frame.render_widget(Clear, bounds);
        frame.render_widget(Paragraph::new(lines).block(block), bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use serde_json::json;

    fn fixture() -> (Value, [Grid; 1]) {
        let state = json!({
            "host":"h","epoch":2,"session":"s","window":"w","pane":"p","connected":true,
            "panes":[{"pane":"p","terminal":{"connected":true,"generation":1},
                "frame":{"cols":10,"rows":3,"links":[
                    {"uri":"https://example.test/label","start":1,"end":3},
                    {"uri":"http://example.test/wrapped","start":8,"end":11},
                    {"uri":"file:///tmp/no","start":12,"end":13},
                    {"uri":"https://example.test/clipped","start":19,"end":19}
                ]}}]
        });
        let grid = Grid::new(&state["panes"][0], Rect::new(3, 5, 5, 2)).unwrap();
        (state, [grid])
    }

    fn mouse(kind: MouseEventKind, modifiers: KeyModifiers) -> MouseEvent {
        MouseEvent {
            kind,
            column: 4,
            row: 5,
            modifiers,
        }
    }

    #[test]
    fn control_click_requires_an_unchanged_visible_link_and_leaves_selection_gestures_alone() {
        let (state, grids) = fixture();
        let mut click = LinkClick::default();
        let left_down = MouseEventKind::Down(MouseButton::Left);
        let left_up = MouseEventKind::Up(MouseButton::Left);
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(
            click.event(&state, &grids, mouse(left_down, KeyModifiers::NONE)),
            None
        );
        assert_eq!(
            click.event(&state, &grids, mouse(left_down, KeyModifiers::SHIFT | ctrl)),
            None
        );

        assert_eq!(
            click.event(&state, &grids, mouse(left_down, ctrl)),
            Some(None)
        );
        assert_eq!(
            click.event(&state, &grids, mouse(left_up, ctrl)),
            Some(Some("https://example.test/label".into()))
        );
        click.event(&state, &grids, mouse(left_down, ctrl));
        let mut changed = state.clone();
        changed["panes"][0]["frame"]["links"][0]["uri"] = json!("https://example.test/replacement");
        assert_eq!(
            click.event(&changed, &grids, mouse(left_up, ctrl)),
            Some(None)
        );
        click.event(&state, &grids, mouse(left_down, ctrl));
        click.event(
            &state,
            &grids,
            mouse(MouseEventKind::Drag(MouseButton::Left), ctrl),
        );
        assert_eq!(
            click.event(&state, &grids, mouse(left_up, ctrl)),
            Some(None)
        );
        click.event(&state, &grids, mouse(left_down, ctrl));
        changed["epoch"] = json!(3);
        assert_eq!(
            click.event(&changed, &grids, mouse(left_up, ctrl)),
            Some(None)
        );
    }

    #[test]
    fn control_added_to_a_plain_drag_is_left_to_that_drag() {
        let (state, grids) = fixture();
        let mut click = LinkClick::default();
        let ctrl = KeyModifiers::CONTROL;
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let left_up = MouseEventKind::Up(MouseButton::Left);
        // No Control press began these, so they are not a link gesture.
        assert_eq!(click.event(&state, &grids, mouse(drag, ctrl)), None);
        assert_eq!(click.event(&state, &grids, mouse(left_up, ctrl)), None);

        // A Control press off any link still owns its own drag and release.
        let mut away = mouse(MouseEventKind::Down(MouseButton::Left), ctrl);
        away.column = 7;
        assert_eq!(click.event(&state, &grids, away), Some(None));
        assert_eq!(click.event(&state, &grids, mouse(drag, ctrl)), Some(None));
        assert_eq!(
            click.event(&state, &grids, mouse(left_up, ctrl)),
            Some(None)
        );
        assert_eq!(click.event(&state, &grids, mouse(left_up, ctrl)), None);

        // Cancelling a pressed link keeps its release away from other gestures.
        click.event(
            &state,
            &grids,
            mouse(MouseEventKind::Down(MouseButton::Left), ctrl),
        );
        click.cancel();
        assert_eq!(
            click.event(&state, &grids, mouse(left_up, ctrl)),
            Some(None)
        );
    }

    #[test]
    fn picker_only_offers_visible_web_links_and_revalidates_before_opening() {
        let (state, grids) = fixture();
        let mut picker = Picker::new(&state, &grids).unwrap();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(matches!(
            picker.key(&state, &grids, key(KeyCode::Down), true),
            Pick::Continue
        ));
        assert!(matches!(
            picker.key(&state, &grids, key(KeyCode::Enter), true),
            Pick::Open(uri) if uri == "http://example.test/wrapped"
        ));
        picker.key(&state, &grids, key(KeyCode::Down), true);
        assert!(
            matches!(picker.key(&state, &grids, key(KeyCode::Enter), true), Pick::Open(uri) if uri == "http://example.test/wrapped")
        );
        let mut changed = state.clone();
        changed["pane"] = json!("other");
        assert!(matches!(
            picker.key(&changed, &grids, key(KeyCode::Enter), true),
            Pick::Changed
        ));
        for uri in [
            "file:///tmp/no",
            "javascript:alert(1)",
            "--help",
            "mailto:a@example.test",
            "https://",
            "https://x.test/\x1b",
            "https://x.test/a b",
        ] {
            assert!(!web_url(uri), "{uri:?}");
        }
    }
}
