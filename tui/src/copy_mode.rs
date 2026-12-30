//! Keyboard copy mode: a cursor over the focused pane that selects and copies without a mouse.
//!
//! The terminal core owns the selection, so wide characters, wrapped rows and scrollback copy
//! exactly as a mouse selection does. This only moves the cursor and says where it is.

use crate::{
    items,
    selection::{Grid, Selection},
    targeted,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Position;
use serde_json::{Value, json};

const COPY_SCOPE: [&str; 5] = ["host", "epoch", "session", "window", "pane"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visual {
    Char,
    Line,
}

pub(crate) enum Step {
    Send(Vec<Value>),
    Exit,
}

pub(crate) struct CopyMode {
    grid: Grid,
    target: Value,
    /// Relative to the grid's top left corner.
    cursor: Position,
    visual: Option<Visual>,
    /// The revision of the first selection request, once something is selected.
    selected: Option<u64>,
    /// The revision whose text is to be copied.
    copying: Option<u64>,
}

impl CopyMode {
    pub fn enter(state: &Value, grids: &[Grid]) -> Result<Self, &'static str> {
        const UNAVAILABLE: &str = "Wait for the shell to connect before copying";
        if state["connected"] != true || state["hosts"]["pending"] == true {
            return Err(UNAVAILABLE);
        }
        let grid = grids
            .iter()
            .find(|grid| state["pane"] == grid.pane.as_str())
            .ok_or(UNAVAILABLE)?;
        // Start where the shell's cursor is, or bottom left when it is scrolled out of view.
        let shell = pane_of(state, grid).and_then(|pane| {
            let at = items(&pane["frame"]["cursor"]);
            Some(Position::new(
                u16::try_from(at.first()?.as_u64()?).ok()?,
                u16::try_from(at.get(1)?.as_u64()?).ok()?,
            ))
        });
        let area = grid.area;
        let cursor = shell.map_or(Position::new(0, area.height - 1), |at| {
            Position::new(at.x.min(area.width - 1), at.y.min(area.height - 1))
        });
        let mut target = targeted(state, "selection");
        target["pane"] = json!(grid.pane);
        Ok(Self {
            grid: grid.clone(),
            target,
            cursor,
            visual: None,
            selected: None,
            copying: None,
        })
    }

    /// Whether the pane the mode was entered on is still the focused one, unchanged.
    pub fn active(&self, state: &Value, grids: &[Grid]) -> bool {
        state["connected"] == true
            && state["hosts"]["pending"] != true
            && COPY_SCOPE
                .iter()
                .all(|key| state[*key] == self.target[*key])
            && grids.contains(&self.grid)
            && pane_of(state, &self.grid).is_some()
    }

    /// The screen cell the cursor is drawn on.
    pub fn cursor(&self, grids: &[Grid]) -> Option<Position> {
        grids.contains(&self.grid).then(|| {
            Position::new(
                self.grid.area.x + self.cursor.x,
                self.grid.area.y + self.cursor.y,
            )
        })
    }

    pub fn highlights(&self, pane: &Value) -> bool {
        pane["pane"] == self.grid.pane.as_str()
            && self.selected.is_some_and(|first| {
                pane["frame"]["selection_revision"]
                    .as_u64()
                    .is_some_and(|revision| revision >= first)
            })
    }

    /// The text to put on the clipboard, once the core has caught up with the request.
    pub fn copied<'a>(&self, state: &'a Value) -> Option<Result<&'a str, &'static str>> {
        let wanted = self.copying?;
        let frame = &pane_of(state, &self.grid)?["frame"];
        let actual = frame["selection_revision"].as_u64()?;
        if actual < wanted {
            return None;
        }
        Some(if actual != wanted || !frame["selection_error"].is_null() {
            Err("This pane selection could not be copied")
        } else {
            frame["selection_text"]
                .as_str()
                .filter(|text| !text.is_empty())
                .ok_or("There is no text to copy there")
        })
    }

    pub fn key(&mut self, event: KeyEvent, selection: &mut Selection) -> Step {
        let ignored = Step::Send(Vec::new());
        if event.kind == KeyEventKind::Release
            || self.copying.is_some() && event.code != KeyCode::Esc
        {
            return ignored;
        }
        let half = i32::from((self.grid.area.height / 2).max(1));
        let control = event.modifiers == KeyModifiers::CONTROL;
        if !control && !(event.modifiers - KeyModifiers::SHIFT).is_empty() {
            return ignored;
        }
        let (right, bottom) = (self.grid.area.width - 1, self.grid.area.height - 1);
        let mut requests = Vec::new();
        match event.code {
            KeyCode::Char('u') if control => requests.push(self.scroll(-half)),
            KeyCode::Char('d') if control => requests.push(self.scroll(half)),
            _ if control => return ignored,
            KeyCode::PageUp => requests.push(self.scroll(-half)),
            KeyCode::PageDown => requests.push(self.scroll(half)),
            KeyCode::Left | KeyCode::Char('h') => self.cursor.x = self.cursor.x.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') => self.cursor.x = (self.cursor.x + 1).min(right),
            KeyCode::Up | KeyCode::Char('k') => match self.cursor.y.checked_sub(1) {
                Some(row) => self.cursor.y = row,
                None => requests.push(self.scroll(-1)),
            },
            KeyCode::Down | KeyCode::Char('j') if self.cursor.y < bottom => self.cursor.y += 1,
            KeyCode::Down | KeyCode::Char('j') => requests.push(self.scroll(1)),
            KeyCode::Home | KeyCode::Char('0') => self.cursor.x = 0,
            KeyCode::End | KeyCode::Char('$') => self.cursor.x = right,
            KeyCode::Char('g') => self.cursor.y = 0,
            KeyCode::Char('G') => self.cursor.y = bottom,
            KeyCode::Char(key @ ('v' | 'V')) => {
                if event.kind != KeyEventKind::Press {
                    return ignored;
                }
                let kind = if key == 'v' {
                    Visual::Char
                } else {
                    Visual::Line
                };
                if self.visual == Some(kind) {
                    return Step::Send(vec![self.drop_selection(selection)]);
                }
                if self.visual.is_none() {
                    requests.push(self.mark(selection));
                }
                self.visual = Some(kind);
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                // Without a selection, copy the cursor's line.
                if self.visual.is_none() {
                    requests.push(self.mark(selection));
                    self.visual = Some(Visual::Line);
                }
                requests.extend(self.extend(selection));
                self.copying = requests.last().and_then(|last| last["revision"].as_u64());
                return Step::Send(requests);
            }
            KeyCode::Esc if self.visual.is_some() => {
                self.copying = None;
                return Step::Send(vec![self.drop_selection(selection)]);
            }
            KeyCode::Esc | KeyCode::Char('q') => return Step::Exit,
            _ => return ignored,
        }
        requests.extend(self.extend(selection));
        Step::Send(requests)
    }

    /// Move the view to the previous or next shell prompt, keeping the selection's anchor.
    pub fn jump(&mut self, older: bool, selection: &mut Selection) -> Vec<Value> {
        if self.copying.is_some() {
            return Vec::new();
        }
        let mut request = self.viewport("prompt_step");
        request["older"] = json!(older);
        let mut requests = vec![request];
        requests.extend(self.extend(selection));
        requests
    }

    /// Remove the selection from the pane when leaving.
    pub fn clear(&self, selection: &mut Selection) -> Value {
        self.request("clear", selection.next_revision())
    }

    fn viewport(&self, op: &str) -> Value {
        let mut request = self.target.clone();
        request["op"] = json!(op);
        request
    }

    fn scroll(&self, lines: i32) -> Value {
        let mut request = self.viewport("scroll");
        request["lines"] = json!(lines);
        request
    }

    fn mark(&mut self, selection: &mut Selection) -> Value {
        let revision = selection.next_revision();
        self.selected = Some(revision);
        self.request("mark", revision)
    }

    fn extend(&self, selection: &mut Selection) -> Option<Value> {
        let visual = self.visual?;
        let mut request = self.request("extend", selection.next_revision());
        request["lines"] = json!(visual == Visual::Line);
        Some(request)
    }

    fn drop_selection(&mut self, selection: &mut Selection) -> Value {
        self.visual = None;
        self.selected = None;
        self.clear(selection)
    }

    fn request(&self, phase: &str, revision: u64) -> Value {
        let mut request = self.target.clone();
        request["phase"] = json!(phase);
        request["clicks"] = json!(1);
        request["revision"] = json!(revision);
        request["generation"] = json!(self.grid.generation);
        request["x"] = json!(self.cursor.x);
        request["y"] = json!(self.cursor.y);
        request["px"] = json!(0);
        request["py"] = json!(0);
        request["columns"] = json!(self.grid.area.width);
        request["cell_width"] = json!(8);
        request["height"] = json!(u32::from(self.grid.area.height) * 16);
        request
    }
}

fn pane_of<'a>(state: &'a Value, grid: &Grid) -> Option<&'a Value> {
    items(&state["panes"]).iter().find(|pane| {
        pane["pane"] == grid.pane.as_str()
            && pane["terminal"]["connected"] == true
            && pane["terminal"]["generation"] == grid.generation
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    fn fixture() -> (Value, Vec<Grid>) {
        let state = json!({
            "host":"h","epoch":1,"session":"s","window":"w","pane":"p","connected":true,
            "panes":[{"pane":"p","terminal":{"connected":true,"generation":4},
                "frame":{"cols":20,"rows":6,"cursor":[3,5]}}]
        });
        let grids = vec![Grid::new(&state["panes"][0], Rect::new(30, 2, 20, 6)).unwrap()];
        (state, grids)
    }

    fn press(mode: &mut CopyMode, selection: &mut Selection, code: KeyCode) -> Vec<Value> {
        match mode.key(KeyEvent::new(code, KeyModifiers::NONE), selection) {
            Step::Send(requests) => requests,
            Step::Exit => panic!("left copy mode on {code:?}"),
        }
    }

    fn phases(requests: &[Value]) -> Vec<String> {
        requests
            .iter()
            .map(|request| {
                request["phase"]
                    .as_str()
                    .or_else(|| request["op"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn the_cursor_starts_on_the_shell_cursor_and_only_selects_after_v() {
        let (state, grids) = fixture();
        let mut selection = Selection::default();
        let mut mode = CopyMode::enter(&state, &grids).unwrap();
        assert_eq!(mode.cursor(&grids), Some(Position::new(33, 7)));
        assert!(press(&mut mode, &mut selection, KeyCode::Char('h')).is_empty());
        let mark = press(&mut mode, &mut selection, KeyCode::Char('v'));
        assert_eq!(phases(&mark), ["mark", "extend"]);
        assert_eq!((&mark[0]["x"], &mark[0]["y"]), (&json!(2), &json!(5)));
        assert_eq!(mark[0]["op"], "selection");
        assert_eq!(mark[1]["lines"], false);
        let moved = press(&mut mode, &mut selection, KeyCode::Char('k'));
        assert_eq!(phases(&moved), ["extend"]);
        assert_eq!(moved[0]["y"], 4);
        let lines = press(&mut mode, &mut selection, KeyCode::Char('V'));
        assert_eq!(phases(&lines), ["extend"]);
        assert_eq!(lines[0]["lines"], true);
        assert_eq!(
            phases(&press(&mut mode, &mut selection, KeyCode::Esc)),
            ["clear"]
        );
        assert!(matches!(
            mode.key(
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                &mut selection
            ),
            Step::Exit
        ));
    }

    #[test]
    fn moving_past_an_edge_scrolls_before_extending() {
        let (state, grids) = fixture();
        let mut selection = Selection::default();
        let mut mode = CopyMode::enter(&state, &grids).unwrap();
        press(&mut mode, &mut selection, KeyCode::Char('v'));
        let down = press(&mut mode, &mut selection, KeyCode::Char('j'));
        assert_eq!(phases(&down), ["scroll", "extend"]);
        assert_eq!(down[0]["lines"], 1);
        press(&mut mode, &mut selection, KeyCode::Char('g'));
        let up = press(&mut mode, &mut selection, KeyCode::Up);
        assert_eq!(phases(&up), ["scroll", "extend"]);
        assert_eq!(up[0]["lines"], -1);
        let page = press(&mut mode, &mut selection, KeyCode::PageUp);
        assert_eq!(page[0]["lines"], -3);
        let jump = mode.jump(true, &mut selection);
        assert_eq!(phases(&jump), ["prompt_step", "extend"]);
        assert_eq!(jump[0]["older"], true);
    }

    #[test]
    fn yank_waits_for_the_core_to_reach_its_revision() {
        let (mut state, grids) = fixture();
        let mut selection = Selection::default();
        let mut mode = CopyMode::enter(&state, &grids).unwrap();
        let yank = press(&mut mode, &mut selection, KeyCode::Char('y'));
        assert_eq!(phases(&yank), ["mark", "extend"]);
        assert_eq!(yank[1]["lines"], true, "no selection copies the line");
        let wanted = yank[1]["revision"].as_u64().unwrap();
        state["panes"][0]["frame"]["selection_revision"] = json!(wanted - 1);
        state["panes"][0]["frame"]["selection_text"] = json!("old");
        assert!(mode.copied(&state).is_none());
        state["panes"][0]["frame"]["selection_revision"] = json!(wanted);
        state["panes"][0]["frame"]["selection_text"] = json!("new line");
        assert_eq!(mode.copied(&state), Some(Ok("new line")));
        assert!(press(&mut mode, &mut selection, KeyCode::Char('h')).is_empty());
        state["panes"][0]["frame"]["selection_error"] = json!("copy too large");
        assert!(mode.copied(&state).unwrap().is_err());
    }

    #[test]
    fn a_changed_target_ends_the_mode() {
        let (state, mut grids) = fixture();
        let mode = CopyMode::enter(&state, &grids).unwrap();
        assert!(mode.active(&state, &grids));
        for (key, value) in [
            ("pane", json!("other")),
            ("epoch", json!(2)),
            ("window", json!("x")),
            ("connected", json!(false)),
        ] {
            let mut changed = state.clone();
            changed[key] = value;
            assert!(!mode.active(&changed, &grids), "{key}");
        }
        grids[0].area.width = 10;
        assert!(!mode.active(&state, &grids));
        assert!(CopyMode::enter(&state, &[]).is_err());
    }

    #[test]
    fn motion_shortcuts_visual_toggle_and_cancel_yank_work() {
        let (state, grids) = fixture();
        let mut selection = Selection::default();
        let mut mode = CopyMode::enter(&state, &grids).unwrap();

        // Home/End/0/$/g/G move the cursor within the grid bounds.
        press(&mut mode, &mut selection, KeyCode::Char('0'));
        assert_eq!(mode.cursor(&grids), Some(Position::new(30, 7)));
        press(&mut mode, &mut selection, KeyCode::Char('$'));
        assert_eq!(mode.cursor(&grids), Some(Position::new(49, 7)));
        press(&mut mode, &mut selection, KeyCode::Char('g'));
        assert_eq!(mode.cursor(&grids), Some(Position::new(49, 2)));
        press(&mut mode, &mut selection, KeyCode::Char('G'));
        assert_eq!(mode.cursor(&grids), Some(Position::new(49, 7)));

        // Ctrl+u / Ctrl+d scroll half a viewport.
        let Step::Send(up) = mode.key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut selection,
        ) else {
            panic!("Ctrl+u should send scroll");
        };
        assert_eq!(phases(&up), ["scroll"]);
        assert_eq!(up[0]["lines"], -3);
        let Step::Send(down) = mode.key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &mut selection,
        ) else {
            panic!("Ctrl+d should send scroll");
        };
        assert_eq!(phases(&down), ["scroll"]);
        assert_eq!(down[0]["lines"], 3);

        // Pressing v twice toggles selection off cleanly.
        assert_eq!(
            phases(&press(&mut mode, &mut selection, KeyCode::Char('v'))),
            ["mark", "extend"]
        );
        assert_eq!(
            phases(&press(&mut mode, &mut selection, KeyCode::Char('v'))),
            ["clear"]
        );

        // Esc while awaiting yank clears visual selection instead of exiting copy mode.
        press(&mut mode, &mut selection, KeyCode::Char('y'));
        let Step::Send(cleared) = mode.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &mut selection,
        ) else {
            panic!("Esc during yank should clear visual selection");
        };
        assert_eq!(phases(&cleared), ["clear"]);
        assert!(mode.copied(&state).is_none());
    }
}
