use super::pane_verb_tests::Camera;
use super::*;
use crate::app::{panel::SettingsSection, workspace::ThemeSlot};

fn open_settings(ws: &mut Workspace, tx: &mut rune::Tx) {
    ws.perform(Intent::Settings, tx);
    ws.open_section(SettingsSection::Terminal);
}

#[test]
fn compact_theme_selection_follows_a_delayed_saved_row_unless_the_user_moves() {
    for navigate in [false, true] {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("Saved"), "foreground = #ffffff").unwrap();
        let mut ws = workspace();
        ws.theme_dirs = ThemeDirs {
            user: Some(fixture.path().to_owned()),
            system: vec![],
        };
        let saved = TerminalThemeChoice::Named("Saved".into());
        ws.settings.terminal_theme = saved.clone();
        let mut tx = rune::Tx::default();
        let generation = ws.theme_scan.begin(false).unwrap();
        ws.perform(Intent::ChooseTheme, &mut tx);
        assert!(matches!(
            ws.panel.as_ref().unwrap().kind,
            PanelKind::Themes(ThemeSlot::Default)
        ));
        if navigate {
            ws.navigate_panel(1);
        } else {
            ws.submit(&mut tx);
            assert!(ws.panel.is_some(), "Enter waits for the saved row");
            assert_eq!(ws.settings.terminal_theme, saved);
        }
        assert!(ws.themes_scanned(generation, ws.theme_dirs.list(), &mut tx));
        let chosen = &ws.entries()[ws.panel.as_ref().unwrap().selected];
        assert_eq!(
            chosen.label,
            if navigate {
                "Rex default colours"
            } else {
                "Saved"
            }
        );
        ws.submit(&mut tx);
        assert_eq!(
            ws.settings.terminal_theme,
            if navigate {
                TerminalThemeChoice::RexDefault
            } else {
                saved
            }
        );
    }
}

#[test]
fn theme_library_keeps_the_captured_slot_and_virtualizes_six_hundred_themes() {
    let fixture = tempfile::tempdir().unwrap();
    let custom = fixture.path().join("custom");
    let ghostty = fixture.path().join("ghostty");
    std::fs::create_dir(&custom).unwrap();
    std::fs::create_dir(&ghostty).unwrap();
    for index in 0..600 {
        let dir = if index < 300 { &custom } else { &ghostty };
        std::fs::write(
            dir.join(format!("Fixture {index:03}")),
            "background = #202020",
        )
        .unwrap();
    }
    let mut ws = workspace();
    ws.theme_dirs = ThemeDirs {
        user: Some(custom),
        system: vec![ghostty.clone()],
    };
    ws.settings.terminal_theme = TerminalThemeChoice::RexDefault;
    let mut rt = runtime_at(ws, (640., 480.));
    rt.update(|s, tx| {
        open_settings(s, tx);
        s.perform(Intent::ThemeLibrary(ThemeSlot::Light), tx);
    });
    for _ in 0..6 {
        rt.frame(0.);
    }
    report_appearance(&mut rt, false);
    let search = |rt: &mut Runtime<Workspace>, name: &str| {
        rt.update(|s, tx| {
            s.panel.as_mut().unwrap().inputs[0].text = name.into();
            s.rebuild_theme_rows(true, tx);
        });
        for _ in 0..6 {
            rt.frame(0.);
        }
    };
    search(&mut rt, "fixture 00");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Custom"))
    );
    search(&mut rt, "FIXTURE 59");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Ghostty"))
    );
    let last = "theme-card:named:Fixture 599";
    search(&mut rt, "");
    report_appearance(&mut rt, true);
    press(&mut rt, Key::End);
    for _ in 0..12 {
        rt.frame(1. / 60.);
    }
    let elements = rt.elements();
    let visible_cards = elements
        .iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("theme-card:"))
        })
        .count();
    assert!(
        visible_cards > 0 && visible_cards < 60,
        "mounted {visible_cards} of 600"
    );
    assert!(elements.iter().any(|e| e.key.as_deref() == Some(last)));
    press(&mut rt, Key::Enter);
    let choice = TerminalThemeChoice::Named("Fixture 599".into());
    assert_eq!(rt.state.settings.light_theme.as_ref(), Some(&choice));
    assert_eq!(rt.state.settings.dark_theme, None);
    assert!(
        rt.state
            .term_theme
            .as_ref()
            .is_some_and(|t| t.background.is_none())
    );

    rt.update(|s, tx| s.perform(Intent::ThemeLibrary(ThemeSlot::Dark), tx));
    for _ in 0..6 {
        rt.frame(0.);
    }
    // A newly added file stays out of the snapshot until the next open.
    std::fs::write(ghostty.join("Fixture 999"), "background = #313131").unwrap();
    search(&mut rt, "Fixture 999");
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("theme-library-empty"))
    );
    search(&mut rt, "");
    press(&mut rt, Key::End);
    for _ in 0..12 {
        rt.frame(1. / 60.);
    }
    click(&mut rt, last);
    assert_eq!(rt.state.settings.dark_theme.as_ref(), Some(&choice));
    assert_eq!(
        rt.state.term_theme.as_ref().unwrap().background,
        Some(0x202020)
    );

    rt.update(|s, tx| s.perform(Intent::ThemeLibrary(ThemeSlot::Dark), tx));
    for _ in 0..6 {
        rt.frame(0.);
    }
    click(&mut rt, "theme-use-default");
    assert_eq!(rt.state.settings.dark_theme, None);

    rt.update(|s, tx| s.perform(Intent::ChooseTheme, tx));
    assert!(matches!(
        rt.state.panel.as_ref().unwrap().kind,
        PanelKind::Themes(ThemeSlot::Dark)
    ));
    report_appearance(&mut rt, false);
    press(&mut rt, Key::Text("Mocha".into()));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("theme-dot:3"))
    );
    press(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.settings.dark_theme,
        Some(TerminalThemeChoice::Named("rex/catppuccin-mocha".into()))
    );
    assert_eq!(rt.state.settings.light_theme.as_ref(), Some(&choice));
    assert_eq!(
        rt.state.term_theme.as_ref().unwrap().background,
        Some(0x202020)
    );
}

/// Run individually with REX_TEST_SNAP_DIR to render native fonts at 640×480.
#[test]
fn terminal_theme_library_draw() {
    let Some(mut camera) = Camera::new() else {
        return;
    };
    let fonts = crate::app::fonts::load("IBM Plex Mono", &[]);
    let _families = rune::text::with_families("Inter", "IBM Plex Mono");
    let mut rt = Runtime::with_text(
        workspace(),
        view,
        (640., 480.),
        Env::new(true, 1.),
        rune::text::TextSystem::new(fonts.files, fonts.families),
    );
    rt.on_key = Some(crate::app::input::on_key);
    rt.update(|s, tx| {
        s.apply_theme(TerminalThemeChoice::Named("rex/catppuccin-latte".into()))
            .unwrap();
        open_settings(s, tx);
        s.perform(Intent::ThemeLibrary(ThemeSlot::Default), tx);
    });
    for _ in 0..12 {
        rt.frame(1. / 60.);
    }
    press(&mut rt, Key::Text("Catppuccin".into()));
    press(&mut rt, Key::Right);
    for _ in 0..12 {
        rt.frame(1. / 60.);
    }
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("theme-picked"))
    );
    camera.snap(&mut rt, "terminal-theme-library-minimum");
}
