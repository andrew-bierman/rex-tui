//! The first window has no hosts yet. Reopening the tour uses the same local controls.
use super::{
    bindings::Identity,
    input::key_identity,
    integrations::{AGENTS, AgentStatus, Installed},
    keycaps,
    notify::{Command, Service},
    platform::keys,
    theme::*,
    themes_view::swatch,
    widgets::{self, Pill, app_logo, glyph},
    workspace::{ThemeSlot, Workspace},
};
use rex_rune::{
    settings::{ChromeTheme, TerminalThemeChoice},
    terminal_theme::ThemeInfo,
};
use rune::{Cursor, El, Key, KeyEvent, Tx, col, el, row, text};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Welcome,
    Appearance,
    Integrations,
    Migration(Option<usize>),
    Finish,
}

fn dismiss(s: &mut Workspace, tx: &mut Tx) {
    tx.blur();
    s.welcome = None;
    if !s.settings.onboarded {
        s.settings.onboarded = true;
        s.save();
    }
    s.start_hosts();
}

fn advance(s: &mut Workspace, tx: &mut Tx) {
    let next = match s.welcome {
        Some(Page::Welcome) => Page::Appearance,
        Some(Page::Appearance) => {
            s.refresh_integrations();
            s.notification_command(Command::Check);
            Page::Integrations
        }
        Some(Page::Integrations) => Page::Migration(None),
        Some(Page::Migration(_)) => Page::Finish,
        Some(Page::Finish) => return dismiss(s, tx),
        None => return,
    };
    tx.blur();
    s.welcome = Some(next);
}

fn previous(s: &mut Workspace, tx: &mut Tx) {
    tx.blur();
    s.welcome = Some(match s.welcome {
        Some(Page::Finish) => Page::Migration(None),
        Some(Page::Migration(_)) => Page::Integrations,
        Some(Page::Integrations) => Page::Appearance,
        _ => Page::Welcome,
    });
}

pub fn key(s: &mut Workspace, event: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.key_repeat() {
        return true;
    }
    s.welcome_keys.insert(key_identity(event, tx));
    match event.key {
        Key::Escape => dismiss(s, tx),
        Key::Left => previous(s, tx),
        Key::Right => advance(s, tx),
        Key::Enter if tx.focused().is_none() => advance(s, tx),
        Key::Enter | Key::Tab => return false,
        Key::Text(ref t) if t == " " => return false,
        _ => {}
    }
    true
}

fn pill(
    key: &str,
    label: &str,
    kind: Pill,
    height: f32,
    press: impl Fn(&mut Workspace, &mut Tx) + 'static,
) -> El {
    widgets::pill(key, label, kind, height, move |s, tx| {
        // A focused button handles Return before the tour's key handler.
        if let Some(code) = tx.physical_key() {
            s.welcome_keys.insert(Identity::Physical(code));
        }
        press(s, tx);
    })
}

fn note(label: impl Into<String>) -> El {
    text(label.into()).font(ui(14.)).color(rgb(muted())).wrap()
}

fn theme_card(s: &Workspace, theme: &ThemeInfo) -> El {
    let choice = theme.choice.clone();
    let selected = s.settings.terminal_theme == choice;
    let preview = s.theme_preview(theme);
    let key = format!("welcome-theme:{}", String::from(choice.clone()));
    let (fill, ring) = selection(false);
    let select = move |s: &mut Workspace, _: &mut Tx| {
        if let Err(error) = s.apply_theme_slot(ThemeSlot::Default, Some(choice.clone())) {
            s.notify(error.to_string());
        }
    };
    let mut card = col()
        .key(key)
        .role("button")
        .label(theme.name.clone())
        .checked(selected)
        .padding(4.)
        .gap(5.)
        .radius(9.)
        .border(1., if selected { ring } else { white(0.08) })
        .cursor(Cursor::Pointer)
        .hover(white(0.07))
        .focusable(true)
        .focus_ring(2., 2., rgb(accent()))
        .on_press_tx(select.clone())
        .child(swatch(preview).a11y_hidden())
        .child(
            text(theme.name.clone())
                .font(ui(11.5))
                .color(rgb(ink()))
                .a11y_hidden(),
        );
    if preview.representative {
        card = card.help("Sample colours");
    }
    if selected {
        card = card.fill(fill).child(
            el().key("welcome-theme-selected")
                .pin(None, Some(32.), Some(8.), None)
                .size(18., 18.)
                .center()
                .radius(9.)
                .fill(rgb(accent()))
                .a11y_hidden()
                .child(glyph(&CHECK, 13., rgb(on_accent()))),
        );
    }
    if keys::RETURN_PRESSES_FOCUSED {
        card = card.on_key(move |s: &mut Workspace, ev: &KeyEvent, tx: &mut Tx| {
            if !keys::return_presses_focused(ev) {
                return false;
            }
            if !tx.key_repeat() {
                s.welcome_keys.insert(key_identity(ev, tx));
                select(s, tx);
            }
            true
        });
    }
    card
}

fn terminal_themes(s: &Workspace) -> El {
    use TerminalThemeChoice::{FollowChrome, FollowServer, Named};
    let choices = [
        FollowServer,
        FollowChrome,
        Named("rex/catppuccin-latte".into()),
        Named("rex/catppuccin-mocha".into()),
    ];
    let label = if choices.contains(&s.settings.terminal_theme) {
        "Terminal theme".to_owned()
    } else {
        format!(
            "Current terminal theme · {}",
            Workspace::theme_label(&s.settings.terminal_theme)
        )
    };
    col()
        .gap(6.)
        .child(
            text(label.clone())
                .key("welcome-theme-label")
                .font(ui(14.))
                .color(rgb(muted()))
                .help(label)
                .w_full()
                .truncate(),
        )
        .child(
            row()
                .role("group")
                .label("Terminal theme")
                .gap(8.)
                .children(choices.iter().map(|choice| {
                    let theme = s
                        .theme_scan
                        .catalog
                        .entries()
                        .find(|theme| &theme.choice == choice)
                        .expect("featured themes are bundled");
                    theme_card(s, theme)
                })),
        )
}

fn appearance(s: &Workspace) -> El {
    let vertical = s.settings.vertical_tabs;
    let chrome = s.settings.chrome_theme;
    col()
        .gap(12.)
        .child(
            row()
                .gap(10.)
                .child(pill(
                    "welcome-tabs",
                    if vertical {
                        "Tabs · Sidebar"
                    } else {
                        "Tabs · Top"
                    },
                    Pill::Neutral,
                    32.,
                    move |s, _| s.set_vertical_tabs(!vertical),
                ))
                .child(pill(
                    "welcome-smaller",
                    "−",
                    Pill::Neutral,
                    32.,
                    |s, tx| s.change_ui_scale(-1, tx),
                ))
                .child(note(format!("Zoom {:.0}%", s.settings.ui_scale * 100.)))
                .child(pill("welcome-larger", "+", Pill::Neutral, 32., |s, tx| {
                    s.change_ui_scale(1, tx)
                })),
        )
        .child(row().child(pill(
            "welcome-chrome",
            &format!("Interface · {}", chrome.name()),
            Pill::Neutral,
            32.,
            move |s, tx| {
                let all = ChromeTheme::ALL;
                let i = all.iter().position(|c| *c == chrome).unwrap_or_default();
                s.set_chrome(all[(i + 1) % all.len()], tx);
            },
        )))
        .child(terminal_themes(s))
}

fn integrations(s: &Workspace) -> El {
    let skill = match &s.integrations.status {
        AgentStatus::Ready(items) => format!(
            "Installed for {} of {} agents",
            items
                .iter()
                .filter(|h| h.installed() == Installed::Yes)
                .count(),
            items.len()
        ),
        AgentStatus::Checking => "Checking…".into(),
        AgentStatus::Unknown => "Not checked".into(),
        AgentStatus::Unavailable(_) => "Unavailable".into(),
    };
    let service = match s.notification_health.service {
        Service::Available => "Available",
        Service::Unchecked => "Not checked yet",
        Service::NotFound => "Not found",
        Service::Unreachable(_) => "Unreachable",
        Service::Rejected => "Rejected",
        Service::Unavailable(_) => "Unavailable",
    };
    col()
        .gap(12.)
        .child(note(format!("Rex Agent Skill · {skill}")))
        .child(note(format!("Notification service · {service}")))
        .child(note(
            "Manage agent access and notifications later in Settings.",
        ))
}

fn migration(s: &Workspace, selected: Option<usize>) -> El {
    let mut agents = row().gap(6.);
    for (i, (_, label)) in AGENTS.iter().enumerate() {
        agents = agents.child(pill(
            &format!("welcome-agent-{i}"),
            label,
            if selected == Some(i) {
                Pill::Primary
            } else {
                Pill::Neutral
            },
            30.,
            move |s, _| s.welcome = Some(Page::Migration(Some(i))),
        ));
    }
    // Reserve the selection details so the footer never slides across Copy Prompt.
    let body = col()
        .min_h(154.)
        .gap(14.)
        .child(note(
            "Choose an agent to copy a migration prompt, or continue to skip.",
        ))
        .child(agents);
    let Some(i) = selected else {
        return body;
    };
    let detail = match &s.integrations.status {
        AgentStatus::Ready(items) if items.iter().any(|h| h.id == AGENTS[i].0 && h.detected) => {
            "Paste the prompt into your agent conversation."
        }
        AgentStatus::Ready(_) => "Not found on this machine. You can still copy the prompt.",
        AgentStatus::Checking => "Checking for agents…",
        _ => "Agent detection unavailable. You can still copy the prompt.",
    };
    body.child(note(detail)).child(pill(
        "welcome-copy",
        "Copy Prompt",
        Pill::Neutral,
        32.,
        |_, tx| tx.copy(include_str!("migrate_prompt.md").to_owned()),
    ))
}

fn shortcuts(s: &Workspace) -> El {
    let mut list = col().gap(12.);
    for (label, action, args) in [
        ("Commands", "client.palette.toggle", serde_json::Value::Null),
        ("Switch sessions", "session.switch", serde_json::Value::Null),
        (
            "Split right",
            "pane.split",
            serde_json::json!({"direction":"right"}),
        ),
    ] {
        let keys = s.shortcut_chords(action, &args);
        list = list.child(row().gap(18.).child(note(label)).child(if keys.is_empty() {
            note("Unbound")
        } else {
            keycaps::keycaps(&keys, false)
        }));
    }
    list
}

pub fn view(s: &Workspace, page: Page) -> El {
    let (title, body) = match page {
        Page::Welcome => (
            "Welcome to Rex",
            note(
                "Set up this window, check integrations and learn your shortcuts. You can return here from Commands.",
            ),
        ),
        Page::Appearance => ("Appearance", appearance(s)),
        Page::Integrations => ("Integrations", integrations(s)),
        Page::Migration(i) => ("Bring your workflow", migration(s, i)),
        Page::Finish => ("Your shortcuts", shortcuts(s)),
    };
    let mut footer = row().gap(12.);
    if page != Page::Finish {
        footer = footer.child(pill("welcome-skip", "Skip", Pill::Neutral, 34., dismiss));
    }
    if page != Page::Welcome {
        footer = footer.child(pill(
            "welcome-back",
            "Previous",
            Pill::Neutral,
            34.,
            previous,
        ));
    }
    footer = footer.child(pill(
        "welcome-next",
        if page == Page::Finish {
            "Finish"
        } else {
            "Continue"
        },
        Pill::Primary,
        34.,
        advance,
    ));
    col()
        .key("welcome")
        .on_key(key)
        .role("dialog")
        .label(title)
        .w_full()
        .h_full()
        .center()
        .child(
            col()
                .w(540.)
                .gap(22.)
                .child(app_logo(s, 48.))
                .child(text(title).font(strong(26.)).color(rgb(ink())))
                .child(body)
                .child(footer),
        )
}
