use crate::{
    items,
    settings::Chrome,
    style::{alert, centered, fit, popup},
    targeted, text,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect, Size},
    style::Style,
    text::Line,
    widgets::{Clear, Paragraph},
};
use serde_json::{Value, json};
use std::{borrow::Cow, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const TARGET_FIELDS: [&str; 5] = ["host", "epoch", "session", "window", "pane"];

pub(crate) struct InputPrompt {
    target: Value,
    purpose: Purpose,
    label: String,
    draft: String,
    cursor: usize,
    stale: bool,
    sent: bool,
    error: Option<String>,
}

enum Purpose {
    Compose {
        generation: Value,
    },
    Rename {
        kind: RenameTarget,
        request_id: u64,
    },
    Find {
        generation: Value,
        submitted: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameTarget {
    Session,
    Tab,
    Pane,
}

impl RenameTarget {
    fn title(self) -> &'static str {
        match self {
            Self::Session => " Rename session ",
            Self::Tab => " Rename tab ",
            Self::Pane => " Rename pane ",
        }
    }
}

pub(crate) enum Edit {
    Continue,
    Cancel,
    Send(Value),
}

impl InputPrompt {
    pub(crate) fn compose(state: &Value) -> Result<Self, &'static str> {
        Self::terminal(state, false)
    }

    pub(crate) fn find(state: &Value) -> Result<Self, &'static str> {
        Self::terminal(state, true)
    }

    fn terminal(state: &Value, find: bool) -> Result<Self, &'static str> {
        if !connected(state)
            || state["epoch"].as_u64().is_none()
            || ["host", "session", "window", "pane"]
                .iter()
                .any(|field| text(state, field).is_empty())
        {
            return Err(if find {
                "Select a connected shell pane to find text"
            } else {
                "Select a connected shell pane to compose input"
            });
        }
        let label = items(&state["panes"])
            .iter()
            .find(|pane| pane["pane"] == state["pane"])
            .map(|pane| text(pane, "label"))
            .filter(|label| !label.is_empty())
            .unwrap_or("Selected pane");
        let generation = state["terminal"]["generation"].clone();
        Ok(Self {
            target: targeted(state, if find { "search" } else { "paste" }),
            purpose: if find {
                Purpose::Find {
                    generation,
                    submitted: String::new(),
                }
            } else {
                Purpose::Compose { generation }
            },
            label: single_line(label),
            draft: String::new(),
            cursor: 0,
            stale: false,
            sent: false,
            error: None,
        })
    }

    pub(crate) fn rename(
        state: &Value,
        kind: RenameTarget,
        request_id: u64,
    ) -> Result<Self, &'static str> {
        if state["connected"] != true
            || state["hosts"]["pending"] == true
            || state["epoch"].as_u64().is_none()
            || text(state, "host").is_empty()
            || text(state, "session").is_empty()
        {
            return Err("Open a connected session before renaming");
        }
        let (action, rows, target_id, row_id, missing) = match kind {
            RenameTarget::Session => (
                "session.rename",
                "sessions",
                "session",
                "id",
                "No session is selected",
            ),
            RenameTarget::Tab => (
                "client.tab.rename",
                "windows",
                "window",
                "id",
                "No tab is selected",
            ),
            RenameTarget::Pane => ("pane.rename", "panes", "pane", "pane", "No pane is focused"),
        };
        let id = text(state, target_id);
        let row = items(&state[rows])
            .iter()
            .find(|row| !id.is_empty() && row[row_id] == id)
            .ok_or(missing)?;
        let label = single_line(text(row, "label"));
        let draft = if kind == RenameTarget::Session {
            label.clone()
        } else {
            single_line(text(row, "user_label"))
        };
        let mut target = targeted(state, "workspace");
        target["action"] = json!(action);
        target["request_id"] = json!(request_id);
        Ok(Self {
            target,
            purpose: Purpose::Rename { kind, request_id },
            label,
            cursor: draft.len(),
            draft,
            stale: false,
            sent: false,
            error: None,
        })
    }

    pub(crate) fn observe(&mut self, state: &Value) {
        let unavailable = match &self.purpose {
            Purpose::Compose { generation } | Purpose::Find { generation, .. } => {
                !connected(state) || *generation != state["terminal"]["generation"]
            }
            Purpose::Rename { .. } => {
                state["connected"] != true || state["hosts"]["pending"] == true
            }
        };
        self.stale |= unavailable
            || TARGET_FIELDS
                .iter()
                .any(|field| self.target[*field] != state[*field]);
    }

    pub(crate) fn reject(&mut self, id: u64, message: &str) {
        if matches!(self.purpose, Purpose::Rename { request_id, .. } if request_id == id) {
            self.error = Some(single_line(message));
        }
    }

    pub(crate) fn insert(&mut self, input: &str) {
        if self.stale || self.sent {
            return;
        }
        let input = single_line_cow(input);
        if input.is_empty() {
            return;
        }
        self.error = None;
        self.draft.insert_str(self.cursor, &input);
        // A combining character can join the grapheme on either side of the insertion.
        self.advance_to_boundary(self.cursor + input.len());
    }

    fn advance_to_boundary(&mut self, offset: usize) {
        self.cursor = self.boundary(offset);
    }

    /// The first grapheme boundary at or after `offset`.
    fn boundary(&self, offset: usize) -> usize {
        if offset >= self.draft.len() {
            return self.draft.len();
        }
        let bytes = self.draft.as_bytes();
        if is_ascii_printable_byte(bytes[offset])
            && (offset == 0 || is_ascii_printable_byte(bytes[offset - 1]))
        {
            return offset;
        }
        self.draft
            .grapheme_indices(true)
            .find_map(|(index, _)| (index >= offset).then_some(index))
            .unwrap_or(self.draft.len())
    }

    fn previous(&self) -> usize {
        if self.cursor == 0 {
            return 0;
        }
        let bytes = self.draft.as_bytes();
        if is_ascii_printable_byte(bytes[self.cursor - 1])
            && (self.cursor == 1 || is_ascii_printable_byte(bytes[self.cursor - 2]))
        {
            return self.cursor - 1;
        }
        self.draft[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next(&self) -> usize {
        if self.cursor >= self.draft.len() {
            return self.draft.len();
        }
        let bytes = self.draft.as_bytes();
        if is_ascii_printable_byte(bytes[self.cursor])
            && (self.cursor + 1 == bytes.len() || is_ascii_printable_byte(bytes[self.cursor + 1]))
        {
            return self.cursor + 1;
        }
        self.cursor
            + self.draft[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }

    /// The start of the grapheme holding `offset`, which must not be past the cursor.
    fn grapheme_start(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        let bytes = self.draft.as_bytes();
        if offset < self.cursor
            && is_ascii_printable_byte(bytes[offset])
            && is_ascii_printable_byte(bytes[offset - 1])
        {
            return offset;
        }
        self.draft[..self.cursor]
            .grapheme_indices(true)
            .take_while(|(index, _)| *index <= offset)
            .last()
            .map_or(0, |(index, _)| index)
    }

    /// The start of the word under or before the cursor. Punctuation and emoji are not words.
    fn previous_word(&self) -> usize {
        self.draft
            .unicode_word_indices()
            .take_while(|(index, _)| *index < self.cursor)
            .last()
            .map_or(0, |(index, _)| self.grapheme_start(index))
    }

    /// The end of the word under or after the cursor.
    fn next_word(&self) -> usize {
        self.draft
            .unicode_word_indices()
            .map(|(index, word)| index + word.len())
            .find(|end| *end > self.cursor)
            .map_or(self.draft.len(), |end| self.boundary(end))
    }

    /// The start of the whitespace-delimited word before the cursor.
    fn previous_blank_word(&self) -> usize {
        let start = self.draft[..self.cursor]
            .trim_end()
            .trim_end_matches(|character: char| !character.is_whitespace())
            .len();
        self.grapheme_start(start)
    }

    fn remove(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let start = range.start;
        self.draft.drain(range);
        // The text on either side of the gap can join into one grapheme.
        self.advance_to_boundary(start);
        self.error = None;
    }

    fn chord(&mut self, key: KeyEvent) {
        const CONTROL: KeyModifiers = KeyModifiers::CONTROL;
        const ALT: KeyModifiers = KeyModifiers::ALT;
        match (key.modifiers, key.code) {
            (CONTROL, KeyCode::Char('a')) => self.cursor = 0,
            (CONTROL, KeyCode::Char('e')) => self.cursor = self.draft.len(),
            (CONTROL, KeyCode::Char('b')) => self.cursor = self.previous(),
            (CONTROL, KeyCode::Char('f')) => self.cursor = self.next(),
            (ALT, KeyCode::Char('b')) | (CONTROL, KeyCode::Left) => {
                self.advance_to_boundary(self.previous_word());
            }
            (ALT, KeyCode::Char('f')) | (CONTROL, KeyCode::Right) => {
                self.advance_to_boundary(self.next_word());
            }
            // Some terminals send Ctrl+H for Backspace.
            (CONTROL, KeyCode::Char('h')) => self.remove(self.previous()..self.cursor),
            (CONTROL, KeyCode::Char('w')) => self.remove(self.previous_blank_word()..self.cursor),
            (ALT, KeyCode::Backspace) => self.remove(self.previous_word()..self.cursor),
            (ALT, KeyCode::Char('d')) => self.remove(self.cursor..self.next_word()),
            (CONTROL, KeyCode::Char('k')) => self.remove(self.cursor..self.draft.len()),
            (CONTROL, KeyCode::Char('u')) => {
                self.draft.clear();
                self.cursor = 0;
                self.error = None;
            }
            _ => {}
        }
    }

    pub(crate) fn key(&mut self, state: &Value, key: KeyEvent, visible: bool) -> Edit {
        self.observe(state);
        if key.kind == KeyEventKind::Release {
            return Edit::Continue;
        }
        if key.code == KeyCode::Esc && key.modifiers.is_empty() {
            return Edit::Cancel;
        }
        if self.stale || self.sent {
            return Edit::Continue;
        }
        if let Purpose::Find { submitted, .. } = &mut self.purpose
            && matches!(key.code, KeyCode::Enter | KeyCode::Up | KeyCode::Down)
        {
            if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() || !visible {
                return Edit::Continue;
            }
            let mut request = self.target.clone();
            if key.code == KeyCode::Enter && *submitted != self.draft {
                submitted.clone_from(&self.draft);
                request["text"] = json!(submitted);
            } else if !submitted.is_empty() && *submitted == self.draft {
                request["op"] = json!("search_step");
                request["older"] = json!(key.code == KeyCode::Up);
            } else {
                return Edit::Continue;
            }
            return Edit::Send(request);
        }
        match key.code {
            KeyCode::Enter
                if key.kind == KeyEventKind::Press && key.modifiers.is_empty() && visible =>
            {
                let mut request = self.target.clone();
                match self.purpose {
                    Purpose::Compose { .. } if self.draft.is_empty() => return Edit::Continue,
                    Purpose::Compose { .. } => {
                        request["text"] = json!(std::mem::take(&mut self.draft));
                        self.cursor = 0;
                    }
                    Purpose::Rename {
                        kind: RenameTarget::Session,
                        ..
                    } if self.draft.trim().is_empty() => {
                        self.error = Some("Enter a session name".into());
                        return Edit::Continue;
                    }
                    Purpose::Rename { .. } => {
                        request["args"] = json!({"label": self.draft.trim()});
                    }
                    Purpose::Find { .. } => unreachable!(),
                }
                self.error = None;
                self.sent = true;
                return Edit::Send(request);
            }
            KeyCode::Char(character)
                if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                    && !character.is_control() =>
            {
                self.insert(character.encode_utf8(&mut [0; 4]));
            }
            _ if !key.modifiers.is_empty() => self.chord(key),
            KeyCode::Left => self.cursor = self.previous(),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.draft.len(),
            KeyCode::Backspace => self.remove(self.previous()..self.cursor),
            KeyCode::Delete => self.remove(self.cursor..self.next()),
            _ => {}
        }
        Edit::Continue
    }

    pub(crate) fn visible(area: Size) -> bool {
        area.width >= 38 && area.height >= 8
    }

    pub(crate) fn is_find(&self) -> bool {
        matches!(self.purpose, Purpose::Find { .. })
    }

    pub(crate) fn showing_matches(&self) -> bool {
        !self.stale
            && matches!(&self.purpose, Purpose::Find { submitted, .. }
            if !submitted.is_empty() && *submitted == self.draft)
    }

    pub(crate) fn clear_find(&self, state: &Value) -> Option<Value> {
        let Purpose::Find {
            generation,
            submitted,
        } = &self.purpose
        else {
            return None;
        };
        if submitted.is_empty()
            || state["connected"] != true
            || state["hosts"]["pending"] == true
            || TARGET_FIELDS[..4]
                .iter()
                .any(|key| self.target[*key] != state[*key])
            || !items(&state["panes"]).iter().any(|pane| {
                pane["pane"] == self.target["pane"] && pane["terminal"]["generation"] == *generation
            })
        {
            return None;
        }
        let mut request = self.target.clone();
        request["text"] = json!("");
        Some(request)
    }

    pub(crate) fn draw_find(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        state: &Value,
        chrome: Chrome,
    ) {
        let search = &state["frame"]["search"];
        let hint = if self.stale {
            "Pane changed  Esc Close".into()
        } else if self.showing_matches() {
            match (search["index"].as_u64(), search["total"].as_u64()) {
                (_, Some(0)) => "No matches  Esc Close".into(),
                (Some(index), Some(total)) => format!("{}/{total}  ↑↓  Esc Close", index + 1),
                _ => "Searching…  Esc Close".into(),
            }
        } else {
            "Enter Find  Esc Close".into()
        };
        let [label, entry, status] = Layout::horizontal([
            Constraint::Length(6),
            Constraint::Min(1),
            Constraint::Length(hint.width() as u16),
        ])
        .areas(area);
        let (draft, column) = self.viewport(entry.width.into());
        frame.render_widget(
            Paragraph::new("Find: ").style(Style::new().fg(chrome.accent)),
            label,
        );
        frame.render_widget(Paragraph::new(draft), entry);
        frame.render_widget(Paragraph::new(hint), status);
        if !self.stale {
            frame.set_cursor_position(Position::new(entry.x + column as u16, entry.y));
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame<'_>, chrome: Chrome) {
        let area = frame.area();
        if !Self::visible(area.as_size()) {
            return;
        }
        let bounds = centered(area, 84, 7);
        let (title, sent, stale, help) = match self.purpose {
            Purpose::Compose { .. } => (
                " Input composer · Experimental ",
                "Paste requested. Esc returns.",
                "Pane changed. Esc discards draft.",
                "Enter Paste only    Esc Discard",
            ),
            Purpose::Rename { kind, .. } => (
                kind.title(),
                "Rename requested. Esc returns.",
                "Workspace changed. Esc discards draft.",
                "Enter Save  Ctrl+U Clear  Esc Cancel",
            ),
            Purpose::Find { .. } => unreachable!("Find is drawn in the footer"),
        };
        let block = popup(chrome, title, bounds.width);
        let inner = block.inner(bounds);
        let (draft, column) = self.viewport(usize::from(inner.width));
        frame.render_widget(Clear, bounds);
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(fit(&self.label, inner.width.into())),
                Line::raw(""),
                Line::raw(draft),
                Line::raw(""),
                if let Some(error) = &self.error {
                    alert(chrome, error)
                } else if self.sent {
                    Line::raw(sent)
                } else if self.stale {
                    alert(chrome, stale)
                } else {
                    Line::styled(help, Style::new().bold())
                },
            ])
            .block(block),
            bounds,
        );
        if !self.stale && !self.sent {
            frame.set_cursor_position(Position::new(inner.x + column as u16, inner.y + 2));
        }
    }

    fn viewport(&self, width: usize) -> (&str, usize) {
        if width == 0 {
            return (&self.draft[self.cursor..], 0);
        }
        let prefix = &self.draft[..self.cursor];
        let tail_start = prefix.len().saturating_sub(width - 1);
        if prefix.as_bytes()[tail_start..]
            .iter()
            .all(|&byte| is_ascii_printable_byte(byte))
            && (tail_start == 0 || is_ascii_printable_byte(prefix.as_bytes()[tail_start - 1]))
        {
            return (&self.draft[tail_start..], self.cursor - tail_start);
        }
        let mut left = self.cursor;
        let mut column = 0;
        for (index, grapheme) in prefix.grapheme_indices(true).rev() {
            let next = column + grapheme.width();
            if next >= width {
                break;
            }
            left = index;
            column = next;
        }
        (&self.draft[left..], column)
    }
}

#[inline]
fn is_ascii_printable_byte(byte: u8) -> bool {
    (0x20..=0x7e).contains(&byte)
}

fn connected(state: &Value) -> bool {
    state["connected"] == true
        && state["terminal"]["connected"] == true
        && state["hosts"]["pending"] != true
}

fn single_line_cow(input: &str) -> Cow<'_, str> {
    if input.bytes().all(is_ascii_printable_byte) {
        return Cow::Borrowed(input);
    }
    Cow::Owned(single_line(input))
}

fn single_line(input: &str) -> String {
    if input.bytes().all(is_ascii_printable_byte) {
        return input.to_owned();
    }
    input
        .chars()
        .filter_map(|character| match character {
            '\r' | '\n' | '\t' | '\u{2028}' | '\u{2029}' => Some(' '),
            _ if character.is_control() => None,
            _ => Some(character),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Value {
        json!({
            "host": "h", "epoch": 9, "session": "s", "window": "w", "pane": "p",
            "connected": true, "terminal": {"connected": true, "generation": 1},
            "sessions": [{"id": "s", "label": "Original session"}],
            "windows": [{"id": "w", "label": "Current tab", "user_label": "Current tab"}],
            "panes": [{"pane": "p", "label": "Build shell", "user_label": null,
                       "terminal": {"connected": true, "generation": 1}}]
        })
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    fn alt(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::ALT)
    }

    fn chords() -> [KeyEvent; 14] {
        [
            ctrl(KeyCode::Char('a')),
            ctrl(KeyCode::Char('e')),
            ctrl(KeyCode::Char('b')),
            ctrl(KeyCode::Char('f')),
            ctrl(KeyCode::Char('h')),
            ctrl(KeyCode::Char('k')),
            ctrl(KeyCode::Char('u')),
            ctrl(KeyCode::Char('w')),
            ctrl(KeyCode::Left),
            ctrl(KeyCode::Right),
            alt(KeyCode::Char('b')),
            alt(KeyCode::Char('d')),
            alt(KeyCode::Char('f')),
            alt(KeyCode::Backspace),
        ]
    }

    /// One prompt of each purpose.
    fn prompts(state: &Value) -> [InputPrompt; 3] {
        [
            InputPrompt::rename(state, RenameTarget::Session, 17).unwrap(),
            InputPrompt::find(state).unwrap(),
            InputPrompt::compose(state).unwrap(),
        ]
    }

    /// Replace the draft, with `|` marking the cursor.
    fn place(prompt: &mut InputPrompt, marked: &str) {
        let (before, after) = marked.split_once('|').unwrap();
        prompt.draft = format!("{before}{after}");
        prompt.cursor = before.len();
    }

    fn marked(prompt: &InputPrompt) -> String {
        let (before, after) = prompt.draft.split_at(prompt.cursor);
        format!("{before}|{after}")
    }

    #[track_caller]
    fn check_edits(cases: &[(KeyEvent, &str, &str)]) {
        let state = state();
        for (key, before, after) in cases {
            for mut prompt in prompts(&state) {
                place(&mut prompt, before);
                assert!(matches!(prompt.key(&state, *key, true), Edit::Continue));
                assert_eq!(marked(&prompt), *after, "{key:?} on {before:?}");
            }
        }
    }

    #[test]
    fn find_submits_literal_queries_steps_and_clears_the_captured_pane() {
        let original = state();
        let mut prompt = InputPrompt::find(&original).unwrap();
        prompt.insert("status + ready");
        assert!(matches!(
            prompt.key(&original, press(KeyCode::Up), true),
            Edit::Continue
        ));
        let Edit::Send(find) = prompt.key(&original, press(KeyCode::Enter), true) else {
            panic!("Find should submit the query");
        };
        assert_eq!(
            find,
            json!({"op":"search","text":"status + ready","host":"h","epoch":9,
                   "session":"s","window":"w","pane":"p"})
        );
        for (key, older) in [
            (KeyCode::Up, true),
            (KeyCode::Down, false),
            (KeyCode::Enter, false),
        ] {
            let Edit::Send(step) = prompt.key(&original, press(key), true) else {
                panic!("Find should move through matches");
            };
            assert_eq!(step["op"], "search_step");
            assert_eq!(step["pane"], "p");
            assert_eq!(step["older"], older);
        }
        assert!(matches!(
            prompt.key(&original, press(KeyCode::Esc), true),
            Edit::Cancel
        ));
        let clear = prompt
            .clear_find(&original)
            .expect("clear the original search");
        assert_eq!(clear["op"], "search");
        assert_eq!(clear["text"], "");
        assert_eq!(clear["pane"], "p");

        let mut switched = original.clone();
        switched["pane"] = json!("other");
        prompt.observe(&switched);
        assert!(!prompt.showing_matches());
        assert!(matches!(
            prompt.key(&switched, press(KeyCode::Up), true),
            Edit::Continue
        ));
        assert_eq!(prompt.clear_find(&switched).unwrap()["pane"], "p");
        switched["window"] = json!("other-window");
        assert!(prompt.clear_find(&switched).is_none());
        switched["window"] = original["window"].clone();
        switched["panes"][0]["terminal"]["generation"] = json!(2);
        assert!(prompt.clear_find(&switched).is_none());
    }

    #[test]
    fn edits_extended_graphemes_and_scrolls_in_display_columns() {
        let state = state();
        let mut composer = InputPrompt::compose(&state).unwrap();
        composer.insert("e\u{301}🧑‍🚀界");
        assert_eq!(composer.viewport(4), ("界", 2));
        composer.key(&state, press(KeyCode::Left), true);
        composer.key(&state, press(KeyCode::Backspace), true);
        assert_eq!(composer.draft, "e\u{301}界");
        composer.key(&state, press(KeyCode::Home), true);
        composer.key(&state, press(KeyCode::Delete), true);
        assert_eq!(composer.draft, "界");
        composer.key(&state, press(KeyCode::Char('λ')), true);
        assert_eq!(composer.draft, "λ界");
    }

    #[test]
    fn accept_emits_one_scoped_paste_without_submission_characters() {
        let state = state();
        let mut composer = InputPrompt::compose(&state).unwrap();
        assert!(matches!(
            composer.key(&state, press(KeyCode::Enter), true),
            Edit::Continue
        ));
        composer.insert("printf\tλ\nnow\r\u{1b}\0");
        assert!(matches!(
            composer.key(&state, press(KeyCode::Enter), false),
            Edit::Continue
        ));
        let repeat =
            KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
        assert!(matches!(composer.key(&state, repeat, true), Edit::Continue));
        let Edit::Send(request) = composer.key(&state, press(KeyCode::Enter), true) else {
            panic!("Expected one paste request");
        };
        assert_eq!(
            request,
            json!({
                "op":"paste","host":"h","epoch":9,"session":"s","window":"w","pane":"p",
                "text":"printf λ now "
            })
        );
        assert!(matches!(
            composer.key(&state, press(KeyCode::Enter), true),
            Edit::Continue
        ));
        assert!(matches!(
            composer.key(&state, press(KeyCode::Esc), true),
            Edit::Cancel
        ));
    }

    #[test]
    fn scope_change_or_disconnect_invalidates_the_draft_even_if_the_target_returns() {
        let original = state();
        for path in [
            "/host",
            "/epoch",
            "/session",
            "/window",
            "/pane",
            "/terminal/generation",
            "/terminal/connected",
            "/connected",
        ] {
            let mut composer = InputPrompt::compose(&original).unwrap();
            composer.insert("draft");
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = Value::Null;
            composer.observe(&changed);
            assert!(
                matches!(
                    composer.key(&original, press(KeyCode::Enter), true),
                    Edit::Continue
                ),
                "{path}"
            );
            assert!(
                matches!(
                    composer.key(&original, press(KeyCode::Esc), true),
                    Edit::Cancel
                ),
                "{path}"
            );
        }
        let mut pending = original.clone();
        pending["hosts"]["pending"] = json!(true);
        assert!(InputPrompt::compose(&pending).is_err());
    }

    #[test]
    fn draws_the_captured_label_draft_and_stale_notice() {
        let state = state();
        let mut composer = InputPrompt::compose(&state).unwrap();
        composer.insert("echo café");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(65, 12)).unwrap();
        let display = |buffer: &ratatui::buffer::Buffer| {
            buffer
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let frame = terminal
            .draw(|frame| composer.draw(frame, Chrome::default()))
            .unwrap();
        let rendered = display(frame.buffer);
        assert!(rendered.contains("Build shell") && rendered.contains("echo café"));
        composer.observe(&Value::Null);
        let frame = terminal
            .draw(|frame| composer.draw(frame, Chrome::default()))
            .unwrap();
        assert!(display(frame.buffer).contains("Esc discards draft"));
    }

    #[test]
    fn rename_submits_each_captured_target_once() {
        let state = state();
        for (kind, action) in [
            (RenameTarget::Session, "session.rename"),
            (RenameTarget::Tab, "client.tab.rename"),
            (RenameTarget::Pane, "pane.rename"),
        ] {
            let mut prompt = InputPrompt::rename(&state, kind, 17).unwrap();
            prompt.key(
                &state,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
                true,
            );
            prompt.insert("München\nBuild");
            let Edit::Send(request) = prompt.key(&state, press(KeyCode::Enter), true) else {
                panic!("Expected a rename request");
            };
            assert_eq!(
                request,
                json!({
                    "op":"workspace","action":action,"request_id":17,
                    "host":"h","epoch":9,"session":"s","window":"w","pane":"p",
                    "args":{"label":"München Build"}
                })
            );
            assert!(matches!(
                prompt.key(&state, press(KeyCode::Enter), true),
                Edit::Continue
            ));
            assert!(matches!(
                prompt.key(&state, press(KeyCode::Esc), true),
                Edit::Cancel
            ));
        }
    }

    #[test]
    fn empty_labels_restore_automatic_titles_only_for_tabs_and_panes() {
        let state = state();
        for kind in [RenameTarget::Session, RenameTarget::Tab, RenameTarget::Pane] {
            let mut prompt = InputPrompt::rename(&state, kind, 17).unwrap();
            prompt.key(
                &state,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
                true,
            );
            let edit = prompt.key(&state, press(KeyCode::Enter), true);
            if kind == RenameTarget::Session {
                assert!(matches!(edit, Edit::Continue));
                assert_eq!(prompt.error.as_deref(), Some("Enter a session name"));
            } else {
                let Edit::Send(request) = edit else {
                    panic!("Expected title reset")
                };
                assert_eq!(request["args"]["label"], "");
            }
        }
    }

    #[test]
    fn rename_never_retargets_a_draft_and_reports_correlated_errors() {
        let state = state();
        let mut prompt = InputPrompt::rename(&state, RenameTarget::Tab, 25).unwrap();
        let mut changed = state.clone();
        changed["window"] = json!("other");
        prompt.observe(&changed);
        assert!(matches!(
            prompt.key(&state, press(KeyCode::Enter), true),
            Edit::Continue
        ));
        assert!(matches!(
            prompt.key(&state, press(KeyCode::Esc), true),
            Edit::Cancel
        ));

        let mut prompt = InputPrompt::rename(&state, RenameTarget::Pane, 26).unwrap();
        prompt.insert("Fixture pane");
        assert!(matches!(
            prompt.key(&state, press(KeyCode::Enter), true),
            Edit::Send(_)
        ));
        prompt.reject(25, "Other request failed");
        assert!(prompt.error.is_none());
        prompt.reject(26, "Pane no longer exists");
        assert_eq!(prompt.error.as_deref(), Some("Pane no longer exists"));
    }

    #[test]
    fn control_chords_move_by_line_and_grapheme() {
        check_edits(&[
            (ctrl(KeyCode::Char('a')), "one two|", "|one two"),
            (ctrl(KeyCode::Char('e')), "|one two", "one two|"),
            (ctrl(KeyCode::Char('b')), "a🧑‍🚀|b", "a|🧑‍🚀b"),
            (ctrl(KeyCode::Char('f')), "a|e\u{301}b", "ae\u{301}|b"),
            (ctrl(KeyCode::Char('b')), "|a", "|a"),
            (ctrl(KeyCode::Char('f')), "a|", "a|"),
        ]);
    }

    #[test]
    fn word_movement_stops_at_words_and_keeps_graphemes_whole() {
        let state = state();
        let text = "one  two-three e\u{301}te\u{301} 🧑‍🚀 界面";
        for (left, right) in [
            (ctrl(KeyCode::Left), ctrl(KeyCode::Right)),
            (alt(KeyCode::Char('b')), alt(KeyCode::Char('f'))),
        ] {
            let mut prompt = InputPrompt::compose(&state).unwrap();
            prompt.insert(text);
            for expected in [
                "one  two-three e\u{301}te\u{301} 🧑‍🚀 界|面",
                "one  two-three e\u{301}te\u{301} 🧑‍🚀 |界面",
                "one  two-three |e\u{301}te\u{301} 🧑‍🚀 界面",
                "one  two-|three e\u{301}te\u{301} 🧑‍🚀 界面",
                "one  |two-three e\u{301}te\u{301} 🧑‍🚀 界面",
                "|one  two-three e\u{301}te\u{301} 🧑‍🚀 界面",
                "|one  two-three e\u{301}te\u{301} 🧑‍🚀 界面",
            ] {
                prompt.key(&state, left, true);
                assert_eq!(marked(&prompt), expected);
            }
            for expected in [
                "one|  two-three e\u{301}te\u{301} 🧑‍🚀 界面",
                "one  two|-three e\u{301}te\u{301} 🧑‍🚀 界面",
                "one  two-three| e\u{301}te\u{301} 🧑‍🚀 界面",
                "one  two-three e\u{301}te\u{301}| 🧑‍🚀 界面",
                "one  two-three e\u{301}te\u{301} 🧑‍🚀 界|面",
                "one  two-three e\u{301}te\u{301} 🧑‍🚀 界面|",
                "one  two-three e\u{301}te\u{301} 🧑‍🚀 界面|",
            ] {
                prompt.key(&state, right, true);
                assert_eq!(marked(&prompt), expected);
            }
        }
    }

    #[test]
    fn word_deletion_respects_whitespace_words_and_graphemes() {
        let blank_word = ctrl(KeyCode::Char('w'));
        let previous_word = alt(KeyCode::Backspace);
        let next_word = alt(KeyCode::Char('d'));
        check_edits(&[
            (blank_word, "git  push   |", "git  |"),
            (blank_word, "cat src/main.rs|x", "cat |x"),
            (blank_word, "  |x", "|x"),
            (blank_word, "|x", "|x"),
            (blank_word, "hi 🧑‍🚀🧑‍🚀|", "hi |"),
            (blank_word, "界 cafe\u{301}|", "界 |"),
            (blank_word, "one 界面|", "one |"),
            (previous_word, "cat src/main|", "cat src/|"),
            (previous_word, "one  two   |", "one  |"),
            (previous_word, "one tw|o", "one |o"),
            (previous_word, "one cafe\u{301}|", "one |"),
            (previous_word, "界面|", "界|"),
            // Emoji are not words, so the word before them goes too.
            (previous_word, "one two 🧑‍🚀|", "one |"),
            (next_word, "|one  two", "|  two"),
            (next_word, "one|  two three", "one| three"),
            (next_word, "o|ne two", "o| two"),
            (next_word, "|e\u{301}te\u{301} x", "| x"),
            (next_word, "one |🧑‍🚀 two!", "one |!"),
            (next_word, "|界面", "|面"),
            (next_word, "one| !", "one|"),
        ]);
    }

    #[test]
    fn word_edits_never_split_or_enter_a_cluster() {
        check_edits(&[
            // The Arabic number sign joins the next character into one grapheme, not one word.
            (ctrl(KeyCode::Left), "\u{600}界|", "|\u{600}界"),
            (alt(KeyCode::Backspace), "\u{600}界|", "|"),
            // A mark on a space belongs to that space.
            (ctrl(KeyCode::Char('w')), "a \u{301}b|", "a|"),
            // Removing the word between two regional indicators leaves one flag.
            (
                alt(KeyCode::Backspace),
                "\u{1f1fa}x|\u{1f1f8}",
                "\u{1f1fa}\u{1f1f8}|",
            ),
        ]);
    }

    #[test]
    fn line_deletion_works_in_every_prompt() {
        check_edits(&[
            (ctrl(KeyCode::Char('k')), "echo |one two", "echo |"),
            (ctrl(KeyCode::Char('k')), "echo|", "echo|"),
            (ctrl(KeyCode::Char('u')), "echo |one two", "|"),
            (ctrl(KeyCode::Char('u')), "|", "|"),
            (ctrl(KeyCode::Char('h')), "hi🧑‍🚀|!", "hi|!"),
            (ctrl(KeyCode::Char('h')), "|hi", "|hi"),
        ]);
    }

    #[test]
    fn edits_clear_the_error_and_movement_keeps_it() {
        let state = state();
        for (key, clears) in [
            (ctrl(KeyCode::Char('a')), false),
            (ctrl(KeyCode::Left), false),
            (alt(KeyCode::Char('f')), false),
            (ctrl(KeyCode::Char('h')), true),
            (ctrl(KeyCode::Char('k')), true),
            (ctrl(KeyCode::Char('u')), true),
            (ctrl(KeyCode::Char('w')), true),
            (alt(KeyCode::Backspace), true),
            (alt(KeyCode::Char('d')), true),
            (press(KeyCode::Backspace), true),
            (press(KeyCode::Delete), true),
            (press(KeyCode::Char('x')), true),
        ] {
            let mut prompt = InputPrompt::rename(&state, RenameTarget::Session, 17).unwrap();
            place(&mut prompt, "one |two");
            prompt.error = Some("Enter a session name".into());
            prompt.key(&state, key, true);
            assert_eq!(prompt.error.is_none(), clears, "{key:?}");
        }
        let mut prompt = InputPrompt::rename(&state, RenameTarget::Session, 17).unwrap();
        place(&mut prompt, "one |two");
        prompt.error = Some("Enter a session name".into());
        // A paste with nothing printable changes nothing.
        prompt.insert("\u{1b}\0");
        assert_eq!(marked(&prompt), "one |two");
        assert!(prompt.error.is_some());
        prompt.insert("more ");
        assert_eq!(marked(&prompt), "one more |two");
        assert!(prompt.error.is_none());
    }

    #[test]
    fn chords_do_nothing_once_a_prompt_is_stale_or_sent() {
        let state = state();
        for key in chords() {
            for mut prompt in prompts(&state) {
                place(&mut prompt, "one |two");
                prompt.observe(&Value::Null);
                assert!(matches!(prompt.key(&state, key, true), Edit::Continue));
                assert_eq!(marked(&prompt), "one |two", "{key:?}");
            }
            let mut prompt = InputPrompt::rename(&state, RenameTarget::Session, 17).unwrap();
            place(&mut prompt, "one |two");
            assert!(matches!(
                prompt.key(&state, press(KeyCode::Enter), true),
                Edit::Send(_)
            ));
            assert!(matches!(prompt.key(&state, key, true), Edit::Continue));
            assert_eq!(marked(&prompt), "one |two", "{key:?}");
        }
    }

    #[test]
    fn chords_repeat_but_ignore_release() {
        let state = state();
        for mut key in chords() {
            key.kind = KeyEventKind::Release;
            for mut prompt in prompts(&state) {
                place(&mut prompt, "one |two");
                assert!(matches!(prompt.key(&state, key, true), Edit::Continue));
                assert_eq!(marked(&prompt), "one |two", "{key:?}");
            }
        }
        let mut repeat = ctrl(KeyCode::Char('w'));
        repeat.kind = KeyEventKind::Repeat;
        check_edits(&[(repeat, "one two|", "one |")]);
    }

    #[test]
    fn unknown_modified_keys_are_swallowed() {
        let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let control_shift = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        let alt_shift = KeyModifiers::ALT | KeyModifiers::SHIFT;
        for key in [
            ctrl(KeyCode::Char('q')),
            alt(KeyCode::Char('q')),
            KeyEvent::new(KeyCode::Char('b'), both),
            KeyEvent::new(KeyCode::Char('w'), both),
            // A chord is an exact match, and Shift never turns one into typed text.
            KeyEvent::new(KeyCode::Char('A'), control_shift),
            KeyEvent::new(KeyCode::Char('w'), control_shift),
            KeyEvent::new(KeyCode::Char('B'), alt_shift),
            ctrl(KeyCode::Enter),
            alt(KeyCode::Enter),
            ctrl(KeyCode::Up),
            ctrl(KeyCode::Esc),
        ] {
            check_edits(&[(key, "one |two", "one |two")]);
        }
    }

    #[test]
    fn chords_edit_a_submitted_find_without_stepping_or_submitting() {
        let state = state();
        let mut prompt = InputPrompt::find(&state).unwrap();
        prompt.insert("status ready");
        assert!(matches!(
            prompt.key(&state, press(KeyCode::Enter), true),
            Edit::Send(_)
        ));
        for key in [ctrl(KeyCode::Char('a')), alt(KeyCode::Char('f'))] {
            assert!(matches!(prompt.key(&state, key, true), Edit::Continue));
            assert!(prompt.showing_matches());
        }
        assert!(matches!(
            prompt.key(&state, ctrl(KeyCode::Char('k')), true),
            Edit::Continue
        ));
        assert_eq!(marked(&prompt), "status|");
        assert!(!prompt.showing_matches());
        let Edit::Send(request) = prompt.key(&state, press(KeyCode::Enter), true) else {
            panic!("Find should submit the edited query");
        };
        assert_eq!(request["op"], "search");
        assert_eq!(request["text"], "status");
    }
}
