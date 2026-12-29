//! Keyboard-driven copy mode and prompt-jump navigation helpers for terminal panes.
#![allow(dead_code)]

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Position;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisualKind {
    Char,
    Line,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyAction {
    Continue,
    Exit,
    Yank(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyMode {
    pub cols: u16,
    pub rows: u16,
    pub cursor: Position,
    pub anchor: Option<Position>,
    pub visual: Option<VisualKind>,
}

impl CopyMode {
    pub(crate) fn enter(cols: u16, rows: u16, cursor: Position) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cursor: Position::new(cursor.x.min(cols - 1), cursor.y.min(rows - 1)),
            anchor: None,
            visual: None,
        }
    }

    pub(crate) fn selection_range(&self) -> Option<(Position, Position)> {
        let anchor = self.anchor?;
        let kind = self.visual?;
        let (start, end) = if (anchor.y, anchor.x) <= (self.cursor.y, self.cursor.x) {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        match kind {
            VisualKind::Char => Some((start, end)),
            VisualKind::Line => Some((
                Position::new(0, start.y),
                Position::new(self.cols.saturating_sub(1), end.y),
            )),
        }
    }

    pub(crate) fn extract_text(&self, lines: &[&str]) -> String {
        let Some((start, end)) = self.selection_range() else {
            return lines
                .get(usize::from(self.cursor.y))
                .map(|line| (*line).trim_end().to_owned())
                .unwrap_or_default();
        };
        let mut out = Vec::new();
        for row in start.y..=end.y {
            let line = lines.get(usize::from(row)).copied().unwrap_or("");
            let chars: Vec<char> = line.chars().collect();
            let from = if row == start.y {
                usize::from(start.x).min(chars.len())
            } else {
                0
            };
            let to = if row == end.y {
                (usize::from(end.x) + 1).min(chars.len())
            } else {
                chars.len()
            };
            let slice: String = if from < to {
                chars[from..to].iter().collect()
            } else {
                String::new()
            };
            out.push(slice.trim_end().to_owned());
        }
        out.join("\n")
    }

    pub(crate) fn key(&mut self, event: KeyEvent, lines: &[&str]) -> CopyAction {
        if event.kind != KeyEventKind::Press {
            return CopyAction::Continue;
        }
        if !event.modifiers.is_empty() && event.modifiers != KeyModifiers::SHIFT {
            return CopyAction::Continue;
        }
        match event.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.visual.is_some() {
                    self.visual = None;
                    self.anchor = None;
                    CopyAction::Continue
                } else {
                    CopyAction::Exit
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.cursor.x = self.cursor.x.saturating_sub(1);
                CopyAction::Continue
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.cursor.x = (self.cursor.x + 1).min(self.cols - 1);
                CopyAction::Continue
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.cursor.y = self.cursor.y.saturating_sub(1);
                CopyAction::Continue
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.cursor.y = (self.cursor.y + 1).min(self.rows - 1);
                CopyAction::Continue
            }
            KeyCode::Home | KeyCode::Char('0') => {
                self.cursor.x = 0;
                CopyAction::Continue
            }
            KeyCode::End | KeyCode::Char('$') => {
                self.cursor.x = self.cols - 1;
                CopyAction::Continue
            }
            KeyCode::Char('g') => {
                self.cursor.y = 0;
                CopyAction::Continue
            }
            KeyCode::Char('G') => {
                self.cursor.y = self.rows - 1;
                CopyAction::Continue
            }
            KeyCode::Char('v') => {
                if self.visual == Some(VisualKind::Char) {
                    self.visual = None;
                    self.anchor = None;
                } else {
                    self.visual = Some(VisualKind::Char);
                    self.anchor = Some(self.cursor);
                }
                CopyAction::Continue
            }
            KeyCode::Char('V') => {
                if self.visual == Some(VisualKind::Line) {
                    self.visual = None;
                    self.anchor = None;
                } else {
                    self.visual = Some(VisualKind::Line);
                    self.anchor = Some(self.cursor);
                }
                CopyAction::Continue
            }
            KeyCode::Char('y') | KeyCode::Enter => CopyAction::Yank(self.extract_text(lines)),
            _ => CopyAction::Continue,
        }
    }
}

/// Finds the nearest prompt row above (`direction < 0`) or below (`direction > 0`) `current_row`.
pub(crate) fn prompt_jump_target(
    prompt_rows: &[usize],
    current_row: usize,
    direction: i8,
) -> Option<usize> {
    if direction < 0 {
        prompt_rows
            .iter()
            .copied()
            .filter(|&row| row < current_row)
            .max()
    } else if direction > 0 {
        prompt_rows
            .iter()
            .copied()
            .filter(|&row| row > current_row)
            .min()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn shift_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    #[test]
    fn copy_mode_char_and_line_visual_yank_extract_expected_text() {
        let lines = ["alpha beta", "gamma delta", "epsilon"];
        let mut mode = CopyMode::enter(20, 5, Position::new(6, 0));

        assert_eq!(mode.key(key(KeyCode::Char('v')), &lines), CopyAction::Continue);
        for _ in 0..3 {
            mode.key(key(KeyCode::Char('l')), &lines);
        }
        assert_eq!(
            mode.key(key(KeyCode::Char('y')), &lines),
            CopyAction::Yank("beta".to_owned())
        );

        let mut line_mode = CopyMode::enter(20, 5, Position::new(2, 1));
        line_mode.key(shift_key(KeyCode::Char('V')), &lines);
        line_mode.key(key(KeyCode::Char('k')), &lines);
        assert_eq!(
            line_mode.key(key(KeyCode::Enter), &lines),
            CopyAction::Yank("alpha beta\ngamma delta".to_owned())
        );
    }

    #[test]
    fn copy_mode_esc_clears_visual_before_exiting() {
        let lines = ["hello"];
        let mut mode = CopyMode::enter(10, 3, Position::new(0, 0));
        mode.key(key(KeyCode::Char('v')), &lines);
        assert!(mode.visual.is_some());

        assert_eq!(mode.key(key(KeyCode::Esc), &lines), CopyAction::Continue);
        assert!(mode.visual.is_none());
        assert_eq!(mode.key(key(KeyCode::Esc), &lines), CopyAction::Exit);
    }

    #[test]
    fn prompt_jump_target_finds_nearest_previous_and_next_rows() {
        let prompts = [2, 8, 15, 24];
        assert_eq!(prompt_jump_target(&prompts, 15, -1), Some(8));
        assert_eq!(prompt_jump_target(&prompts, 2, -1), None);
        assert_eq!(prompt_jump_target(&prompts, 15, 1), Some(24));
        assert_eq!(prompt_jump_target(&prompts, 24, 1), None);
        assert_eq!(prompt_jump_target(&prompts, 10, 0), None);
    }
}
