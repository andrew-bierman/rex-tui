//! Settings theme cards and the searchable library for a captured assignment.
use super::{
    panel::{Intent, PanelKind},
    popups, settings_kit, settings_view,
    theme::*,
    widgets::{Pill, glyph},
    workspace::{ThemeSlot, ThemeSlotState, Workspace},
};
use rex_rune::{
    settings::TerminalThemeChoice,
    terminal_theme::{ThemeInfo, ThemePreview, ThemeSource},
};
use rune::{Cursor, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::TextInput;

const SWATCH_W: f32 = 112.;
const SWATCH_H: f32 = 88.;
const CARD_W: f32 = SWATCH_W + 8.;
const ROW_H: f32 = SWATCH_H + 35.;
const GAP: f32 = 8.;
const SCROLL: &str = "theme-library-scroll";

impl ThemeSlot {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn control(self) -> &'static str {
        match self {
            Self::Default => "terminal-theme",
            Self::Light => "terminal-theme-light",
            Self::Dark => "terminal-theme-dark",
        }
    }
}

pub(super) fn settings(s: &Workspace) -> El {
    use settings_kit::{card, footnote, section, setting, value_popup};
    section(
        "Colours",
        [
            card(ThemeSlot::ALL.map(|slot| {
                let helper = match (slot, slot == s.active_theme_slot()) {
                    (ThemeSlot::Default, _) => "Used when an appearance has no available choice.",
                    (ThemeSlot::Light | ThemeSlot::Dark, true) => "Current desktop appearance.",
                    _ => "",
                };
                let label = format!("{} theme", slot.label());
                let value = assignment(s, slot);
                setting(
                    &label,
                    helper,
                    value_popup(slot.control(), &value, Intent::ThemeLibrary(slot))
                        .help_when_truncated(value),
                )
            })),
            footnote("Rex applies the effective theme to panes this client owns or nobody owns."),
        ],
    )
}

fn assignment(s: &Workspace, slot: ThemeSlot) -> String {
    let Some(choice) = slot.choice(&s.settings) else {
        return format!("Use default · {}", fallback(s));
    };
    let label = Workspace::theme_label(choice);
    match s.theme_slot_state(slot) {
        ThemeSlotState::Unavailable if slot == ThemeSlot::Default => {
            format!("Unavailable · Follow server · {label}")
        }
        ThemeSlotState::Unavailable => format!("Unavailable · {} · {label}", fallback(s)),
        _ => label.to_owned(),
    }
}

fn fallback(s: &Workspace) -> &str {
    if s.theme_slot_state(ThemeSlot::Default) == ThemeSlotState::Unavailable {
        "Follow server"
    } else {
        Workspace::theme_label(&s.settings.terminal_theme)
    }
}

enum GridRow {
    Heading(ThemeSource),
    Cards(Vec<usize>),
}

#[derive(Default)]
pub(super) struct ThemeLibrary {
    columns: usize,
    rows: Vec<GridRow>,
    focused: Option<TerminalThemeChoice>,
    version: u64,
}

impl Workspace {
    fn library_slot(&self) -> Option<ThemeSlot> {
        match self.panel.as_ref()?.kind {
            PanelKind::ThemeLibrary(slot) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn open_theme_library(&mut self, slot: ThemeSlot, tx: &mut Tx) {
        self.theme_scan.library = ThemeLibrary {
            columns: 1,
            focused: slot.choice(&self.settings).cloned(),
            ..ThemeLibrary::default()
        };
        let title = format!("{} terminal theme", slot.label());
        self.open_panel(
            PanelKind::ThemeLibrary(slot),
            &title,
            &[("", "Search themes", "")],
        );
        self.panel.as_mut().unwrap().anchor_to = Some(slot.control().into());
        self.scan_themes(false, tx);
        self.rebuild_theme_rows(false, tx);
    }

    pub(super) fn rebuild_theme_rows(&mut self, queried: bool, tx: &mut Tx) {
        if self.library_slot().is_none() {
            return;
        }
        let lower = self.query().to_lowercase();
        let scan = &mut self.theme_scan;
        let pending = scan.pending();
        let grid = &mut scan.library;
        let mut rows = Vec::new();
        let mut source = None;
        let mut first = None;
        let mut focused_row = None;
        for (index, theme) in scan
            .catalog
            .entries()
            .enumerate()
            .filter(|(_, t)| t.matches(&lower))
        {
            if source != Some(theme.source) {
                rows.push(GridRow::Heading(theme.source));
                source = Some(theme.source);
            }
            if !matches!(rows.last(), Some(GridRow::Cards(cards)) if cards.len() < grid.columns) {
                rows.push(GridRow::Cards(Vec::with_capacity(grid.columns)));
            }
            let row = rows.len() - 1;
            let Some(GridRow::Cards(cards)) = rows.last_mut() else {
                unreachable!()
            };
            cards.push(index);
            first.get_or_insert((row, &theme.choice));
            if grid.focused.as_ref() == Some(&theme.choice) {
                focused_row = Some(row);
            }
        }
        grid.rows = rows;
        grid.version += 1;
        if focused_row.is_none() && (queried || !pending || grid.focused.is_none()) {
            grid.focused = first.map(|(_, choice)| choice.clone());
            focused_row = first.map(|(row, _)| row);
        }
        if let Some(index) = focused_row {
            reveal(tx, grid.version, index);
        }
    }

    fn resize_theme_library(&mut self, width: f32, tx: &mut Tx) {
        let width = width / self.ui_scale();
        let columns = (((width + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        if self.theme_scan.library.columns != columns {
            self.theme_scan.library.columns = columns;
            self.rebuild_theme_rows(false, tx);
        } else {
            tx.live_only();
        }
    }

    fn move_theme_focus(&mut self, key: &Key, tx: &mut Tx) {
        let scan = &mut self.theme_scan;
        let grid = &mut scan.library;
        let mut rows = grid.rows.iter().enumerate().filter_map(|(i, row)| {
            let GridRow::Cards(cards) = row else {
                return None;
            };
            Some((i, cards.as_slice()))
        });
        let Some(first) = rows.next() else { return };
        let mut rows = std::iter::once(first).chain(rows).peekable();
        let mut previous = None;
        let next = match key {
            Key::Home => (first.0, first.1[0]),
            Key::End => rows
                .last()
                .map(|(i, cards)| (i, cards[cards.len() - 1]))
                .unwrap(),
            _ => loop {
                let Some((i, cards)) = rows.next() else {
                    break (first.0, first.1[0]);
                };
                let Some(column) = cards.iter().position(|&index| {
                    scan.catalog
                        .get(index)
                        .is_some_and(|theme| grid.focused.as_ref() == Some(&theme.choice))
                }) else {
                    previous = Some((i, cards));
                    continue;
                };
                let beside =
                    |(row, cards): (usize, &[usize])| (row, cards[column.min(cards.len() - 1)]);
                break match key {
                    Key::Left if column > 0 => (i, cards[column - 1]),
                    Key::Right if column + 1 < cards.len() => (i, cards[column + 1]),
                    Key::Up => previous.map_or((i, cards[column]), beside),
                    Key::Down => rows.peek().copied().map_or((i, cards[column]), beside),
                    _ => (i, cards[column]),
                };
            },
        };
        grid.focused = scan.catalog.get(next.1).map(|theme| theme.choice.clone());
        reveal(tx, grid.version, next.0);
    }

    fn apply_focused_theme(&mut self, tx: &mut Tx) {
        let Some(slot) = self.library_slot() else {
            return;
        };
        let row = self
            .theme_scan
            .catalog
            .entries()
            .find(|theme| self.theme_scan.library.focused.as_ref() == Some(&theme.choice));
        if let Some(theme) = row.cloned() {
            self.choose_theme(slot, theme, tx);
        }
    }
}

fn row_key(version: u64, row: usize) -> String {
    format!("theme-grid-row:{version}:{row}")
}

fn reveal(tx: &mut Tx, version: u64, row: usize) {
    tx.instant();
    tx.scroll_into_view_in(SCROLL, row_key(version, row));
}

fn search_key(s: &mut Workspace, event: &KeyEvent, tx: &mut Tx) -> bool {
    let key = &event.key;
    match key {
        Key::Escape => s.cancel_panel(tx),
        Key::Enter => s.apply_focused_theme(tx),
        Key::Up | Key::Down => s.move_theme_focus(key, tx),
        Key::Left | Key::Right if event.mods == rune::Mods::default() => {
            s.move_theme_focus(key, tx)
        }
        Key::Home | Key::End if s.query().is_empty() => s.move_theme_focus(key, tx),
        _ => return false,
    }
    true
}

pub(super) fn dots(colors: impl IntoIterator<Item = u32>, background: Option<u32>) -> El {
    row()
        .center_y()
        .gap(4.)
        .children(colors.into_iter().enumerate().map(|(i, color)| {
            let dot = el()
                .key(format!("theme-dot:{i}"))
                .size(6., 6.)
                .radius(3.)
                .fill(rgb(color));
            match background {
                Some(bg) if bg == color => dot.border(1., rgb(ink()).alpha(0.5)),
                None => dot.border(1., white(0.17)),
                _ => dot,
            }
        }))
}

pub(super) fn swatch(preview: ThemePreview) -> El {
    col()
        .key("theme-swatch")
        .size(SWATCH_W, SWATCH_H)
        .padding(9.)
        .gap(5.)
        .radius(7.)
        .fill(rgb(preview.background))
        .child(text("Aa").font(medium(20.)).color(rgb(preview.foreground)))
        .child(
            row()
                .h(17.)
                .gap(5.)
                .center_y()
                .child(
                    el().key("theme-selection-chip")
                        .px(4.)
                        .h(17.)
                        .center()
                        .radius(4.)
                        .fill(rgb(preview.selection_background))
                        .child(
                            text("~/")
                                .font(ui(11.))
                                .color(rgb(preview.selection_foreground)),
                        ),
                )
                .child(
                    el().key("theme-cursor")
                        .size(6., 14.)
                        .radius(3.)
                        .fill(rgb(preview.cursor)),
                ),
        )
        .child(dots(preview.ansi, Some(preview.background)).mt(3.))
        .children(preview.representative.then(|| {
            text("Sample")
                .pin(None, Some(9.), Some(8.), None)
                .font(ui(10.))
                .color(rgb(preview.foreground))
        }))
}

fn card_key(choice: &TerminalThemeChoice) -> String {
    format!("theme-card:{}", String::from(choice.clone()))
}

fn theme_card(s: &Workspace, slot: ThemeSlot, theme: &ThemeInfo) -> El {
    let chosen = slot.choice(&s.settings) == Some(&theme.choice);
    let focused = s.theme_scan.library.focused.as_ref() == Some(&theme.choice);
    let key = card_key(&theme.choice);
    let preview = s.theme_preview(theme);
    let mut help = theme.name.clone();
    if preview.representative {
        help.push_str(" · Representative colours");
    }
    let (fill, ring) = selection(false);
    let choice = theme.clone();
    let mut card = col()
        .key(key)
        .role("button")
        .label(if chosen {
            format!("{help}, selected theme")
        } else {
            help.clone()
        })
        .help(help)
        .w(CARD_W)
        .h(ROW_H - GAP)
        .padding(4.)
        .gap(4.)
        .radius(9.)
        .cursor(Cursor::Pointer)
        .hover(white(0.07))
        .preserve_focus_on_press(true)
        .tab_index(-1)
        .on_press_tx(move |s: &mut Workspace, tx: &mut Tx| s.choose_theme(slot, choice.clone(), tx))
        .child(swatch(preview))
        .child(
            text(theme.name.clone())
                .font(ui(11.5))
                .color(rgb(ink()))
                .w_full()
                .truncate(),
        );
    if focused {
        card = card.fill(fill).border(1., ring);
    }
    if chosen {
        card = card.child(
            el().key("theme-picked")
                .pin(None, Some(8.), Some(8.), None)
                .size(18., 18.)
                .center()
                .radius(9.)
                .fill(rgb(accent()))
                .child(glyph(&CHECK, 13., rgb(on_accent()))),
        );
    }
    card
}

fn grid_row(s: &Workspace, index: usize) -> El {
    match &s.theme_scan.library.rows[index] {
        GridRow::Heading(group) => row().h(27.).w_full().center_y().child(
            text(group.label())
                .role("heading")
                .font(medium(12.))
                .color(rgb(muted())),
        ),
        GridRow::Cards(cards) => {
            row()
                .w_full()
                .h(ROW_H)
                .gap(GAP)
                .children(cards.iter().filter_map(|&i| {
                    let theme = s.theme_scan.catalog.get(i)?;
                    Some(theme_card(s, s.library_slot()?, theme))
                }))
        }
    }
}

pub(super) fn library(s: &Workspace, viewport: [f32; 2]) -> El {
    let panel = s.panel.as_ref().expect("theme library is open");
    let slot = s.library_slot().expect("theme library captures its target");
    let [vw, vh] = viewport;
    let top = super::toolbar_reveal::row_height(s) + 12.;
    let width = 816_f32.min(vw * 0.92);
    let height = 660_f32.min((vh - top - 12.).max(0.));
    let grid = &s.theme_scan.library;
    let field = TextInput::new(&panel.inputs[0])
        .placeholder("Search themes")
        .leading_icon(&SEARCH)
        .active_descendant(grid.focused.as_ref().map(card_key))
        .text_style(ui(13.))
        .height(34.)
        .on_edit(|s: &mut Workspace| s.edit_input(0))
        .on_change(|s: &mut Workspace, tx| {
            s.panel.as_mut().unwrap().error = None;
            s.rebuild_theme_rows(true, tx);
        })
        .on_key(search_key)
        .width(None)
        .build(kit())
        .key("theme-library-search")
        .w_full();
    let close = settings_kit::button("theme-library-back", "Back", Pill::Neutral, |s, tx| {
        s.cancel_panel(tx)
    });
    let heading = row().w_full().gap(10.).center_y().child(close).child(
        text(panel.title.clone())
            .font(medium(15.))
            .color(rgb(ink()))
            .grow(1.),
    );
    let value = assignment(s, slot);
    let current = row()
        .w_full()
        .center_y()
        .gap(8.)
        .child(
            text(value.clone())
                .font(ui(12.))
                .color(rgb(muted()))
                .grow(1.)
                .shrink()
                .truncate()
                .help_when_truncated(value),
        )
        .children(
            (slot.choice(&s.settings).is_some() && slot != ThemeSlot::Default).then(|| {
                settings_kit::button(
                    "theme-use-default",
                    "Use default theme",
                    Pill::Neutral,
                    move |s, tx| {
                        if s.apply_theme_slot(slot, None).is_ok() {
                            s.cancel_panel(tx);
                        }
                    },
                )
            }),
        );
    let content = col()
        .key(SCROLL)
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.)
        .on_layout_tx(|s: &mut Workspace, rect, tx| s.resize_theme_library(rect[2], tx))
        .child(if grid.rows.is_empty() {
            text(if s.theme_scan.pending() {
                "Reading themes…"
            } else {
                "No matching themes."
            })
            .key("theme-library-empty")
            .font(ui(13.))
            .color(rgb(muted()))
            .mt(12.)
        } else {
            col()
                .key("theme-library-rows")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    grid.rows.len(),
                    ROW_H,
                    |s: &Workspace, i| row_key(s.theme_scan.library.version, i).into(),
                    grid_row,
                )
                .virtual_rows_version(grid.version)
        });
    let surface = glass(
        col()
            .key("theme-library")
            .label(panel.title.clone())
            .role("dialog")
            .size(width, height)
            .padding(14.)
            .gap(8.)
            .modal(true, |s: &mut Workspace| s.cancel_panel_quiet())
            .preserve_focus_on_press(true)
            .child(heading)
            .child(current)
            .child(field)
            .children(panel.error.as_ref().map(|error| {
                text(error.clone())
                    .key("theme-library-error")
                    .font(ui(12.))
                    .color(rgb(warning()))
                    .wrap()
            }))
            .child(content),
        12.,
        true,
    )
    .clip_rounded(12.)
    .absolute((vw - width) / 2., top);
    settings_view::settings_under(s, viewport)
        .child(popups::dismiss_layer())
        .child(
            el().key("theme-library-focus-return")
                .absolute(0., 0.)
                .size(0., 0.)
                .focus_return(slot.control()),
        )
        .child(surface)
}
