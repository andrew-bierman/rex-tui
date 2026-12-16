use super::{
    click, pane_verb_tests::rect, press, relaunch, report_appearance, runtime_at, tabbed_workspace,
    view, workspace,
};
use crate::app::{
    onboarding::Page,
    theme::rgb,
    workspace::{ThemeSlot, Workspace},
};
use rex_rune::{
    connection::HostCommand,
    settings::{ChromeTheme, Settings, TerminalThemeChoice::*},
    terminal_theme::TerminalTheme,
};
use rune::{Key, Runtime};

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
}

fn click_and_settle(rt: &mut Runtime<Workspace>, key: &str) {
    click(rt, key);
    settle(rt);
}

fn text_shown(rt: &Runtime<Workspace>, value: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some(value))
}

fn swatch_fill(rt: &Runtime<Workspace>) -> rune::Color {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("theme-swatch"))
        .unwrap()
        .fill
}

#[test]
fn welcome_appearance_saves_choices_and_previews_effective_zoom() {
    let owner = workspace();
    let mut rt = runtime_at(relaunch(&owner), (640., 480.));
    click_and_settle(&mut rt, "welcome-next");
    assert!(text_shown(&rt, "Sample"));
    let tabs = rect(&rt, "welcome-sample-tabs");
    let pane = rect(&rt, "welcome-sample-pane");
    assert!(
        tabs[1] + tabs[3] <= pane[1] + 0.01,
        "{tabs:?} overlaps {pane:?}"
    );

    click_and_settle(&mut rt, "welcome-tabs");
    let tabs = rect(&rt, "welcome-sample-tabs");
    let pane = rect(&rt, "welcome-sample-pane");
    assert!(
        tabs[0] + tabs[2] <= pane[0] + 0.01,
        "{tabs:?} overlaps {pane:?}"
    );

    let tab_width = rect(&rt, "welcome-sample-active-tab")[2];
    click_and_settle(&mut rt, "welcome-larger");
    assert_eq!(rt.state.ui_scale(), 1.);
    assert!(text_shown(&rt, "Zoom 110% · 100% to fit"));
    assert_eq!(rect(&rt, "welcome-sample-active-tab")[2], tab_width);
    rt.set_viewport((1024., 700.), 1.);
    settle(&mut rt);
    assert_eq!(rt.state.ui_scale(), 1.1);
    assert!(text_shown(&rt, "Zoom 110%"));
    assert!(rect(&rt, "welcome-sample-active-tab")[2] > tab_width);

    click_and_settle(&mut rt, "welcome-chrome");
    let saved = Settings::load(&owner.settings_path).unwrap();
    assert_eq!(saved.chrome_theme, ChromeTheme::RosePine);
    assert_eq!(saved.terminal_theme, FollowChrome);
    assert_eq!(swatch_fill(&rt), rgb(0x191724));
    for (key, expected) in [
        ("welcome-follow-server", FollowServer),
        ("welcome-follow-chrome", FollowChrome),
        ("welcome-rex-colours", RexDefault),
        (
            "welcome-catppuccin-latte",
            Named("rex/catppuccin-latte".into()),
        ),
        (
            "welcome-catppuccin-mocha",
            Named("rex/catppuccin-mocha".into()),
        ),
    ] {
        click_and_settle(&mut rt, key);
        let saved = Settings::load(&owner.settings_path).unwrap();
        assert_eq!(saved.terminal_theme, expected);
        assert!(saved.terminal_theme_chosen && saved.vertical_tabs);
        assert!(!saved.onboarded);
        assert_eq!(saved.ui_scale, 1.1);
        assert_eq!(saved.chrome_theme, ChromeTheme::RosePine);
        assert!(rt.state.hosts.is_empty());
        assert_eq!(text_shown(&rt, "Sample"), expected == FollowServer);
    }
}

#[test]
fn welcome_appearance_previews_inherited_palette_and_edits_only_the_active_slot() {
    let (ws, host) = tabbed_workspace("split");
    let mut rt = runtime_at(ws, (640., 480.));
    rt.on_key = Some(crate::app::on_key);
    report_appearance(&mut rt, true);
    let default = Named("rex/rose-pine".into());
    let light = Named("rex/rose-pine-moon".into());
    rt.update(|s, _| {
        s.apply_theme_slot(ThemeSlot::Default, Some(default.clone()))
            .unwrap();
        s.apply_theme_slot(ThemeSlot::Light, Some(light.clone()))
            .unwrap();
        s.welcome = Some(Page::Welcome);
    });
    assert!(matches!(host.try_recv().unwrap(), HostCommand::Theme(_)));
    let stored = std::fs::read(&rt.state.settings_path).unwrap();
    settle(&mut rt);
    click_and_settle(&mut rt, "welcome-next");
    press(&mut rt, Key::Tab);
    click_and_settle(&mut rt, "welcome-back");
    click_and_settle(&mut rt, "welcome-next");
    assert!(text_shown(&rt, "Terminal colours · Dark"));
    assert!(text_shown(&rt, "Inherits Default"));
    assert!(text_shown(&rt, "Rosé Pine"));
    assert_eq!(swatch_fill(&rt), rgb(0x191724));
    assert!(host.is_empty());
    assert_eq!(std::fs::read(&rt.state.settings_path).unwrap(), stored);
    assert_eq!(rt.state.settings.terminal_theme, default);
    assert_eq!(rt.state.settings.light_theme, Some(light.clone()));
    assert_eq!(rt.state.settings.dark_theme, None);

    click_and_settle(&mut rt, "welcome-follow-chrome");
    assert!(
        matches!(host.try_recv().unwrap(), HostCommand::Theme(Some(args))
        if args == TerminalTheme::midnight().args())
    );
    assert!(host.is_empty());
    assert!(text_shown(&rt, "Follow chrome"));
    assert!(!text_shown(&rt, "Inherits Default"));
    let saved = Settings::load(&rt.state.settings_path).unwrap();
    assert_eq!(saved.terminal_theme, default);
    assert_eq!(saved.light_theme, Some(light));
    assert_eq!(saved.dark_theme, Some(FollowChrome));
}

#[test]
fn welcome_appearance_keeps_unavailable_names_and_controls_inside_minimum_window() {
    use super::pane_verb_tests::Camera;
    use rex_rune::terminal_theme::ThemeDirs;

    let mut owner = workspace();
    let name = ["Very long unavailable theme name"; 6].join(" ");
    owner.settings.onboarded = false;
    owner.settings.vertical_tabs = true;
    owner.settings.ui_scale = 1.4;
    owner.settings.chrome_theme = ChromeTheme::RosePineMoon;
    owner.settings.terminal_theme = Named(name.clone());
    owner.settings.save(&owner.settings_path).unwrap();
    let mut fresh = relaunch(&owner);
    let dir = owner.settings_path.with_file_name("themes");
    std::fs::create_dir(&dir).unwrap();
    fresh.theme_dirs = ThemeDirs {
        user: Some(dir.clone()),
        system: vec![],
    };
    let mut camera = Camera::new();
    let _families = camera
        .as_ref()
        .map(|_| rune::text::with_families("Inter", "IBM Plex Mono"));
    let mut rt = if camera.is_some() {
        let fonts = crate::app::fonts::load("IBM Plex Mono", &[]);
        Runtime::with_text(
            fresh,
            view,
            (640., 480.),
            rune::Env::new(true, 1.),
            rune::text::TextSystem::new(fonts.files, fonts.families),
        )
    } else {
        runtime_at(fresh, (640., 480.))
    };
    settle(&mut rt);
    click_and_settle(&mut rt, "welcome-next");
    assert!(text_shown(&rt, &name));
    assert!(text_shown(&rt, "Unavailable"));
    assert!(text_shown(&rt, "Sample"));
    if let Some(camera) = &mut camera {
        camera.snap(&mut rt, "welcome-appearance-unavailable");
    }
    let [_, footer_y, _, _] = rect(&rt, "welcome-next");
    for key in [
        "welcome-workspace-sample",
        "theme-swatch",
        "welcome-terminal-theme",
        "welcome-tabs",
        "welcome-chrome",
        "welcome-smaller",
        "welcome-larger",
        "welcome-follow-server",
        "welcome-follow-chrome",
        "welcome-rex-colours",
        "welcome-catppuccin-latte",
        "welcome-catppuccin-mocha",
    ] {
        let [x, y, w, h] = rect(&rt, key);
        assert!(
            x >= 0. && x + w <= 640. && y >= 0. && y + h <= footer_y,
            "{key} at {:?} does not fit above footer at {footer_y}",
            [x, y, w, h]
        );
    }
    assert_eq!(
        Settings::load(&owner.settings_path).unwrap().terminal_theme,
        Named(name.clone())
    );
    std::fs::write(dir.join(name), "background = #1e1e2e\nforeground = #cdd6f4").unwrap();
    click_and_settle(&mut rt, "welcome-back");
    click_and_settle(&mut rt, "welcome-next");
    assert_eq!(swatch_fill(&rt), rgb(0x1e1e2e));
    assert!(!text_shown(&rt, "Unavailable"));
    assert!(rt.state.hosts.is_empty());
}
