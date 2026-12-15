use super::{
    a11y_find, a11y_has_state, click, press, relaunch, runtime_at, tabbed_workspace, workspace,
};
use crate::app::{
    onboarding::Page,
    platform::keys,
    theme::rgb,
    workspace::{ThemeSlot, Workspace},
};
use rex_rune::{
    connection::HostCommand,
    settings::{ChromeTheme, Settings, TerminalThemeChoice},
    terminal_theme::{TerminalTheme, builtin, paired},
};
use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};

const CARDS: [(&str, &str); 4] = [
    ("welcome-theme:follow_server", "Follow server"),
    ("welcome-theme:follow_chrome", "Follow chrome"),
    (
        "welcome-theme:named:rex/catppuccin-latte",
        "Catppuccin Latte",
    ),
    (
        "welcome-theme:named:rex/catppuccin-mocha",
        "Catppuccin Mocha",
    ),
];

fn element(rt: &Runtime<Workspace>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn swatch(rt: &Runtime<Workspace>, card: &str) -> ElementInfo {
    let path = format!("{}/theme-swatch", element(rt, card).path);
    rt.elements().into_iter().find(|e| e.path == path).unwrap()
}

fn assert_selected(rt: &Runtime<Workspace>, selected: Option<&str>) {
    let tree = rt.accessibility_json();
    for (key, name) in CARDS {
        let node = a11y_find(&tree, &|n| n["key"] == key).unwrap();
        assert_eq!(node["role"], "button");
        assert_eq!(node["name"], name);
        assert!(
            a11y_has_state(
                &node,
                if selected == Some(key) {
                    "checked"
                } else {
                    "unchecked"
                },
            ),
            "{node}"
        );
    }
}

fn welcome_runtime(ws: Workspace) -> Runtime<Workspace> {
    let mut rt = runtime_at(ws, (640., 480.));
    rt.on_key = Some(crate::app::on_key);
    rt.set_full_keyboard_access(true);
    click(&mut rt, "welcome-next");
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    rt
}

#[test]
fn welcome_theme_cards_preview_without_a_host_and_save_explicit_choices() {
    let owner = workspace();
    let mut rt = welcome_runtime(relaunch(&owner));
    let [server, chrome, latte, mocha] = CARDS.map(|(key, _)| key);
    assert!(rt.state.hosts.is_empty());
    assert!(!rt.state.settings_path.exists());
    assert_selected(&rt, Some(server));

    let server_path = swatch(&rt, server).path;
    let sample = rt
        .elements()
        .into_iter()
        .find(|e| e.path.starts_with(&server_path) && e.text.as_deref() == Some("Sample"))
        .expect("the Follow server swatch labels its sample");
    let [sx, sy, sw, sh] = sample.rect;
    let [x, y, w, h] = element(&rt, "welcome-theme-selected").rect;
    assert!(x + w <= sx || sx + sw <= x || y + h <= sy || sy + sh <= y);
    let backgrounds = [latte, mocha].map(|key| swatch(&rt, key).fill);
    assert_eq!(backgrounds, [rgb(0xeff1f5), rgb(0x1e1e2e)]);
    let chrome_before = swatch(&rt, chrome).fill;

    let footer = element(&rt, "welcome-next").rect;
    let mut right = 0.;
    for (key, _) in CARDS {
        let card = element(&rt, key);
        let [x, y, w, h] = card.rect;
        assert!(
            x >= right && y >= 0. && x + w <= 640. && y + h <= footer[1],
            "{card:?}"
        );
        assert_eq!(card.visible, card.rect);
        right = x + w;
    }
    for key in ["welcome-skip", "welcome-back", "welcome-next"] {
        let [x, y, w, h] = element(&rt, key).rect;
        assert!(x >= 0. && y >= 0. && x + w <= 640. && y + h <= 480.);
    }

    for expected in [
        "welcome-tabs",
        "welcome-smaller",
        "welcome-larger",
        "welcome-chrome",
        server,
        chrome,
        latte,
        mocha,
        "welcome-skip",
        "welcome-back",
        "welcome-next",
        "welcome-tabs",
    ] {
        press(&mut rt, Key::Tab);
        let focused = element(&rt, expected);
        assert!(focused.focused && focused.focus_visible, "{expected}");
    }
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.);
    assert!(element(&rt, "welcome-next").focused);
    assert!(
        !rt.state.settings_path.exists(),
        "focus and previews are read-only"
    );
    assert!(!rt.state.theme_scan.pending());

    click(&mut rt, "welcome-tabs");
    click(&mut rt, "welcome-larger");
    click(&mut rt, "welcome-chrome");
    assert_ne!(swatch(&rt, chrome).fill, chrome_before);
    assert_eq!([latte, mocha].map(|key| swatch(&rt, key).fill), backgrounds);
    assert_selected(&rt, Some(chrome));
    click(&mut rt, server);
    assert_selected(&rt, Some(server));
    click(&mut rt, latte);
    assert_selected(&rt, Some(latte));
    rt.update(|_, tx| tx.blur());
    for _ in 0..8 {
        press(&mut rt, Key::Tab);
    }
    assert!(element(&rt, mocha).focused);
    press(
        &mut rt,
        if keys::RETURN_PRESSES_FOCUSED {
            Key::Enter
        } else {
            Key::Text(" ".into())
        },
    );
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    assert_selected(&rt, Some(mocha));
    assert!(rt.state.hosts.is_empty());

    let saved = relaunch(&owner).settings;
    assert_eq!(
        saved.terminal_theme,
        TerminalThemeChoice::Named("rex/catppuccin-mocha".into())
    );
    assert!(saved.terminal_theme_chosen && saved.vertical_tabs);
    assert_eq!(saved.ui_scale, 1.1);
    assert_eq!(saved.chrome_theme, ChromeTheme::RosePine);
}

fn assert_theme_sent(host: &flume::Receiver<HostCommand>, theme: TerminalTheme) {
    match host.try_recv().unwrap() {
        HostCommand::Theme(args) => assert_eq!(args, Some(theme.args())),
        _ => panic!("expected a theme declaration"),
    }
    assert!(host.is_empty());
}

#[test]
fn welcome_theme_cards_declare_only_effective_changes_in_an_attached_workspace() {
    use TerminalThemeChoice::{FollowChrome, Named, RexDefault};
    let (mut ws, host) = tabbed_workspace("single");
    ws.apply_theme_slot(ThemeSlot::Default, Some(RexDefault))
        .unwrap();
    ws.welcome = Some(Page::Welcome);
    host.drain();
    let mut rt = welcome_runtime(ws);
    assert!(host.is_empty());

    assert_eq!(
        element(&rt, "welcome-theme-label").text.as_deref(),
        Some("Current terminal theme · Rex default colours")
    );
    assert_selected(&rt, None);
    let before = std::fs::read(&rt.state.settings_path).unwrap();
    for _ in 0..11 {
        press(&mut rt, Key::Tab);
    }
    assert!(element(&rt, "welcome-next").focused);
    assert!(host.is_empty());
    assert_eq!(std::fs::read(&rt.state.settings_path).unwrap(), before);

    click(&mut rt, CARDS[1].0);
    assert_eq!(rt.state.settings.terminal_theme, FollowChrome);
    assert_theme_sent(&host, (paired(rt.state.settings.chrome_theme).theme)());
    click(&mut rt, CARDS[1].0);
    assert!(
        host.is_empty(),
        "selecting the effective theme again sends nothing"
    );
    click(&mut rt, "welcome-chrome");
    assert_theme_sent(&host, (paired(rt.state.settings.chrome_theme).theme)());

    let light = Named("rex/catppuccin-latte".into());
    let dark = Named("rex/catppuccin-mocha".into());
    let mocha = builtin("rex/catppuccin-mocha").unwrap().theme;
    rt.update(|s, _| {
        s.apply_theme_slot(ThemeSlot::Light, Some(light.clone()))
            .unwrap();
        s.apply_theme_slot(ThemeSlot::Dark, Some(dark.clone()))
            .unwrap();
    });
    rt.frame(0.);
    assert_theme_sent(&host, mocha());
    assert_selected(&rt, Some(CARDS[1].0));
    click(&mut rt, CARDS[2].0);
    assert!(
        host.is_empty(),
        "the dark override masks the new Default assignment"
    );
    assert_eq!(rt.state.declared_theme(), Some(mocha().args()));
    assert_selected(&rt, Some(CARDS[2].0));
    let saved = Settings::load(&rt.state.settings_path).unwrap();
    assert_eq!(saved.terminal_theme, light.clone());
    assert_eq!(saved.light_theme, Some(light));
    assert_eq!(saved.dark_theme, Some(dark));
    assert!(saved.terminal_theme_chosen);
}
