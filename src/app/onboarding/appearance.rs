//! Local previews of the workspace and the current terminal colour assignment.
use crate::app::{
    theme::*,
    themes_view::swatch,
    widgets::{Pill, pill},
    workspace::{ThemeSlot, ThemeSlotState, Workspace},
};
use rex_rune::{
    settings::{ChromeTheme, TerminalThemeChoice},
    terminal_theme::builtin,
};
use rune::{El, Tx, col, el, row, text};

pub(super) fn enter(s: &mut Workspace, tx: &mut Tx) {
    // First-run startup has yet to resolve the saved themes. The existing catalog
    // reads custom palette files on its worker, with no server connection.
    if !s.hosts_started()
        && ThemeSlot::ALL
            .into_iter()
            .filter_map(|slot| slot.choice(&s.settings))
            .any(|choice| matches!(choice, TerminalThemeChoice::Named(id) if builtin(id).is_none()))
    {
        s.scan_themes(false, tx);
    }
}

pub(super) fn view(s: &Workspace) -> El {
    let sidebar = s.settings.vertical_tabs;
    let scale = s.ui_scale();
    let saved = (s.settings.ui_scale * 100.).round() as u32;
    let effective = (scale * 100.).round() as u32;
    let zoom = if effective < saved {
        format!("Zoom {saved}% · {effective}% to fit")
    } else {
        format!("Zoom {saved}%")
    };
    let chrome = s.settings.chrome_theme;
    col()
        .gap(14.)
        .child(
            row()
                .center_y()
                .gap(10.)
                .child(pill(
                    "welcome-tabs",
                    if sidebar {
                        "Tabs · Sidebar"
                    } else {
                        "Tabs · Top"
                    },
                    Pill::Neutral,
                    32.,
                    |s, _| s.set_vertical_tabs(!s.settings.vertical_tabs),
                ))
                .child(
                    pill("welcome-smaller", "−", Pill::Neutral, 32., |s, tx| {
                        s.change_ui_scale(-1, tx)
                    })
                    .label("Decrease interface zoom"),
                )
                .child(
                    text(zoom)
                        .key("welcome-zoom")
                        .font(ui(14.))
                        .color(rgb(ink())),
                )
                .child(
                    pill("welcome-larger", "+", Pill::Neutral, 32., |s, tx| {
                        s.change_ui_scale(1, tx)
                    })
                    .label("Increase interface zoom"),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(18.)
                .child(
                    col()
                        .w(174.)
                        .gap(8.)
                        .child(row().h(32.).center_y().child(pill(
                            "welcome-chrome",
                            &format!("Interface · {}", chrome.name()),
                            Pill::Neutral,
                            27.,
                            |s, tx| {
                                let all = ChromeTheme::ALL;
                                let i = all
                                    .iter()
                                    .position(|c| *c == s.settings.chrome_theme)
                                    .unwrap_or_default();
                                s.set_chrome(all[(i + 1) % all.len()], tx);
                            },
                        )))
                        .child(workspace_sample(sidebar, scale, palette_of(chrome))),
                )
                .child(terminal(s)),
        )
}

fn workspace_sample(sidebar: bool, scale: f32, colors: &Palette) -> El {
    let tab = |active| {
        el().key(if active {
            "welcome-sample-active-tab"
        } else {
            "welcome-sample-inactive-tab"
        })
        .size(30. * scale, 9. * scale)
        .radius(3.)
        .fill(if active {
            rgb(colors.accent)
        } else {
            rgb(colors.muted).alpha(0.3)
        })
    };
    let tabs = if sidebar {
        col().h_full()
    } else {
        row().w_full()
    }
    .key("welcome-sample-tabs")
    .gap(4. * scale)
    .padding(5. * scale)
    .fill(rgb(colors.popover))
    .child(tab(true))
    .child(tab(false));
    let pane = col()
        .key("welcome-sample-pane")
        .grow(1.)
        .padding(8. * scale)
        .gap(4. * scale)
        .children([33., 52., 24.].map(|width| {
            el().size(width * scale, 2. * scale)
                .radius(1.)
                .fill(rgb(colors.muted).alpha(0.6))
        }));
    let frame = if sidebar { row() } else { col() };
    frame
        .w_full()
        .h(88.)
        .key("welcome-workspace-sample")
        .radius(7.)
        .clip_rounded(7.)
        .fill(rgb(colors.ground))
        .border(1., rgb(colors.muted).alpha(0.35))
        .child(tabs)
        .child(pane)
}

fn terminal(s: &Workspace) -> El {
    let slot = s.compact_theme_slot();
    let saved = slot.choice(&s.settings);
    let default = &s.settings.terminal_theme;
    let current = saved.unwrap_or(default);
    let (mut preview, unavailable) = if s.hosts_started() {
        let displayed = if saved.is_some() {
            slot
        } else {
            ThemeSlot::Default
        };
        (
            s.preview_theme_colors(s.term_theme.as_ref()),
            s.theme_slot_state(displayed) == ThemeSlotState::Unavailable,
        )
    } else {
        let catalog = &s.theme_scan.catalog;
        let row_for =
            |choice: &TerminalThemeChoice| catalog.entries().find(|row| &row.choice == choice);
        let current_row = row_for(current);
        let preview = current_row
            .or_else(|| row_for(default))
            .map_or_else(|| s.preview_theme_colors(None), |row| s.theme_preview(row));
        (preview, current_row.is_none() && !s.theme_scan.pending())
    };
    // A missing palette can only show the colours the assignment falls back to.
    preview.representative |= unavailable;
    let name = Workspace::theme_label(current);
    let status = match (saved.is_none(), unavailable) {
        (true, true) => Some("Inherits Default · unavailable"),
        (true, false) => Some("Inherits Default"),
        (false, true) if slot != ThemeSlot::Default => Some("Unavailable · uses Default"),
        (false, true) => Some("Unavailable"),
        (false, false) => None,
    };

    use TerminalThemeChoice::{FollowChrome, FollowServer, Named, RexDefault};
    let theme_pill = |key, choice: TerminalThemeChoice| {
        let label = Workspace::theme_label(&choice).to_owned();
        let kind = if saved == Some(&choice) {
            Pill::Primary
        } else {
            Pill::Neutral
        };
        pill(key, &label, kind, 27., move |s, _| {
            if let Err(error) = s.apply_theme_slot(s.compact_theme_slot(), Some(choice.clone())) {
                s.notify(error.to_string());
            }
        })
    };
    col()
        .grow(1.)
        .min_w(0.)
        .gap(8.)
        .child(
            row().h(32.).center_y().child(
                text(format!("Terminal colours · {}", slot.label()))
                    .font(medium(14.))
                    .color(rgb(ink())),
            ),
        )
        .child(
            row()
                .w_full()
                .gap(10.)
                .center_y()
                .child(swatch(preview).border(1., rgb(muted()).alpha(0.35)))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(4.)
                        .child(
                            text(name.to_owned())
                                .key("welcome-terminal-theme")
                                .font(medium(13.))
                                .color(rgb(ink()))
                                .w_full()
                                .truncate()
                                .help_when_truncated(name),
                        )
                        .children(
                            status.map(|status| {
                                text(status).font(ui(12.)).color(rgb(muted())).wrap()
                            }),
                        ),
                ),
        )
        .child(
            col()
                .gap(6.)
                .child(
                    row()
                        .gap(6.)
                        .child(theme_pill("welcome-follow-server", FollowServer))
                        .child(theme_pill("welcome-follow-chrome", FollowChrome))
                        .child(theme_pill("welcome-rex-colours", RexDefault)),
                )
                .child(
                    row()
                        .gap(6.)
                        .child(theme_pill(
                            "welcome-catppuccin-latte",
                            Named("rex/catppuccin-latte".into()),
                        ))
                        .child(theme_pill(
                            "welcome-catppuccin-mocha",
                            Named("rex/catppuccin-mocha".into()),
                        )),
                ),
        )
}
