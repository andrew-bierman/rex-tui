use super::{Screen, printable};
use crate::{
    attention::Attention,
    items,
    settings::{Action, PaneDefaultColors},
    style::{alert, centered, fit, popup, tail},
    text,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
};
use serde_json::Value;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

/// A shortcut and what it does.
type Hint<'a> = (&'a str, &'static str);

fn focus_label(sidebar: bool) -> &'static str {
    if sidebar { " Sidebar  " } else { " Terminal  " }
}

fn hint_width((key, label): &Hint<'_>) -> usize {
    key.width() + 1 + label.width()
}

/// Whole hints only. The ones before the last give way first, because the last
/// is the way out.
fn hint_spans(mut hints: Vec<Hint<'_>>, width: usize) -> Vec<Span<'static>> {
    let mut sum: usize = hints.iter().map(hint_width).sum();
    while !hints.is_empty() && sum + hints.len().saturating_sub(1) > width {
        let removed = if hints.len() > 2 {
            hints.remove(hints.len() - 2)
        } else {
            hints.pop().expect("non-empty hints")
        };
        sum -= hint_width(&removed);
    }
    let gap = if sum + 2 * hints.len().saturating_sub(1) <= width {
        "  "
    } else {
        " "
    };
    let mut spans = Vec::with_capacity(hints.len() * 3);
    for (key, label) in hints {
        if !spans.is_empty() {
            spans.push(Span::raw(gap));
        }
        spans.push(Span::styled(key.to_owned(), Style::new().bold()));
        spans.push(Span::raw(format!(" {label}")));
    }
    spans
}

impl Screen {
    fn hint(&self, action: Action, label: &'static str) -> Option<Hint<'_>> {
        self.settings.shortcut(action).map(|key| (key, label))
    }

    pub(super) fn draw_empty(&self, frame: &mut Frame<'_>, area: Rect, state: &Value) {
        let status = text(state, "status");
        let open = || {
            if self.sidebar {
                vec![("↑↓", "Move"), ("↵", "Open")]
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
            lines.push(Line::raw(printable(detail).into_owned()));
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

    pub(super) fn draw_help(&self, frame: &mut Frame<'_>) {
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

    pub(super) fn draw_settings(&self, frame: &mut Frame<'_>, path: &Path, problem: &str) {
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
    fn hints<'a>(
        &'a self,
        state: Option<&Value>,
        has_attention: bool,
        sidebar: bool,
    ) -> (Vec<Hint<'a>>, Vec<Hint<'a>>) {
        let several = |key: &str| state.is_none_or(|state| items(&state[key]).len() > 1);
        let pane = state.is_none_or(|state| state["pane"].is_string());
        let when = |shown: bool, action, label| shown.then(|| self.hint(action, label)).flatten();
        let mode = if sidebar {
            let mut hints = Vec::with_capacity(5);
            hints.extend([("↑↓", "Move"), ("←→", "Fold"), ("↵", "Open")]);
            hints.extend(self.hint(Action::FilterSidebar, "Filter"));
            hints.extend(when(pane, Action::ToggleFocus, "Type"));
            hints
        } else {
            let mut hints = Vec::with_capacity(4);
            hints.extend(self.hint(Action::ToggleFocus, "Browse"));
            hints.extend(when(several("windows"), Action::PreviousTab, "Prev"));
            hints.extend(when(several("windows"), Action::NextTab, "Next"));
            hints.extend(when(several("panes"), Action::NextPane, "Pane"));
            hints
        };
        let mut actions = Vec::with_capacity(10);
        for hint in [
            self.hint(Action::Settings, "Help"),
            when(has_attention, Action::NextAttention, "Attention"),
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
        {
            actions.push(hint);
        }
        (mode, actions)
    }

    /// Depends only on the width and bindings. If it followed the focus or the
    /// status, each change would resize every pane.
    fn footer_rows(&self, width: usize) -> usize {
        let fits = |sidebar| {
            let mut count = 0usize;
            let mut sum = 0usize;
            let mut add = |hint: Option<Hint<'_>>| {
                if let Some(hint) = hint {
                    count += 1;
                    sum += hint_width(&hint);
                }
            };
            if sidebar {
                add(Some(("↑↓", "Move")));
                add(Some(("←→", "Fold")));
                add(Some(("↵", "Open")));
                add(self.hint(Action::FilterSidebar, "Filter"));
                add(self.hint(Action::ToggleFocus, "Type"));
            } else {
                add(self.hint(Action::ToggleFocus, "Browse"));
                add(self.hint(Action::PreviousTab, "Prev"));
                add(self.hint(Action::NextTab, "Next"));
                add(self.hint(Action::NextPane, "Pane"));
            }
            add(self.hint(Action::Settings, "Help"));
            add(self.hint(Action::CopySelection, "Copy"));
            if !sidebar {
                add(self.hint(Action::Find, "Find"));
            }
            add(self.hint(Action::ComposeInput, "Compose"));
            add(self.hint(Action::NewSession, "Session"));
            add(self.hint(Action::NewTab, "Tab"));
            add(self.hint(Action::SplitRight, "Split →"));
            add(self.hint(Action::SplitDown, "Split ↓"));
            add(self.hint(Action::Quit, "Exit"));
            focus_label(sidebar).width() + sum + count.saturating_sub(1) <= width
        };
        if fits(true) && fits(false) { 1 } else { 2 }
    }

    #[cfg(test)]
    pub(super) fn footer(&self, state: &Value, problem: &str, width: u16) -> Vec<Line<'static>> {
        let attention = Attention::from_state(state);
        self.footer_with_attention(state, &attention, problem, width)
    }

    pub(super) fn footer_with_attention(
        &self,
        state: &Value,
        attention: &Attention<'_>,
        problem: &str,
        width: u16,
    ) -> Vec<Line<'static>> {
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
                    ("hjkl", "Move"),
                    ("v/V", "Select"),
                    ("y", "Copy"),
                    ("Esc", "Leave"),
                ],
                vec![],
            )
        } else if self.overlay() {
            (vec![], vec![])
        } else if self.filtering() {
            (
                vec![
                    ("↑↓", "Move"),
                    ("↵", "Open"),
                    ("Ctrl+U", "Clear"),
                    ("Esc", "End filter"),
                ],
                vec![],
            )
        } else {
            self.hints(Some(state), !attention.is_empty(), self.sidebar)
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
            line.extend([Span::raw(gap), Span::raw(status.into_owned())]);
        }
        lines.push(Line::from(line));
        lines
    }
}
