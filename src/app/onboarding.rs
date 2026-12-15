//! The first window has no hosts yet. Reopening the tour uses the same local controls.
use super::{
    bindings::Input,
    integrations::{AGENTS, AgentStatus, Installed},
    keycaps,
    notify::{Command, Service},
    theme::*,
    widgets::{Pill, app_logo, pill},
    workspace::Workspace,
};
use rex_rune::settings::{ChromeTheme, TerminalThemeChoice};
use rune::{El, Key, KeyEvent, Tx, col, row, text};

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

pub fn preview_key(s: &mut Workspace, event: &KeyEvent, pressed: bool, tx: &mut Tx) -> bool {
    let open = s.welcome.is_some();
    if !open && s.welcome_keys.is_empty() {
        return false;
    }
    let identity = Input {
        event,
        code: tx.physical_key(),
        base: tx.key_base(),
        repeat: tx.key_repeat(),
    }
    .identity();
    if !pressed {
        let held_in_guide = s.welcome_keys.remove(&identity);
        if open || held_in_guide {
            // A workspace hold can end during the guide. Retire its bookkeeping
            // without sending a release to the terminal beneath the overlay.
            s.forwarded.remove(&identity);
            s.bindings.consumed.remove(&identity);
        }
        return open || held_in_guide;
    }
    if tx.key_repeat() {
        return open || s.welcome_keys.contains(&identity);
    }
    if open {
        s.welcome_keys.insert(identity);
    } else {
        // A fresh press also retires a hold whose release happened out of focus.
        s.welcome_keys.remove(&identity);
    }
    false
}

pub fn key(s: &mut Workspace, event: &KeyEvent, tx: &mut Tx) -> bool {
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

fn note(label: impl Into<String>) -> El {
    text(label.into()).font(ui(14.)).color(rgb(muted())).wrap()
}

fn appearance(s: &Workspace) -> El {
    let vertical = s.settings.vertical_tabs;
    let chrome = s.settings.chrome_theme;
    let paired = s.settings.terminal_theme == TerminalThemeChoice::FollowChrome;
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
        .child(
            row()
                .gap(10.)
                .child(pill(
                    "welcome-chrome",
                    &format!("Interface · {}", chrome.name()),
                    Pill::Neutral,
                    32.,
                    move |s, tx| {
                        let all = ChromeTheme::ALL;
                        let i = all.iter().position(|c| *c == chrome).unwrap_or_default();
                        s.set_chrome(all[(i + 1) % all.len()], tx);
                    },
                ))
                .child(pill(
                    "welcome-terminal",
                    &format!(
                        "Terminal · {}",
                        Workspace::theme_label(&s.settings.terminal_theme)
                    ),
                    Pill::Neutral,
                    32.,
                    move |s, _| {
                        let choice = if paired {
                            TerminalThemeChoice::FollowServer
                        } else {
                            TerminalThemeChoice::FollowChrome
                        };
                        if let Err(error) =
                            s.apply_theme_slot(super::workspace::ThemeSlot::Default, Some(choice))
                        {
                            s.notify(error.to_string());
                        }
                    },
                )),
        )
        .child(note(
            "Choose a control to change it. Zoom applies to the workspace.",
        ))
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
            "Split pane",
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
