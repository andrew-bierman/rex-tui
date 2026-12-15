use super::pane_verb_tests::{Camera, framed_terminal, rect};
use super::*;
use rex_rune::connection::Command;

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..90 {
        rt.frame(1. / 60.);
    }
}

#[test]
fn diagnostics_shortcut_and_commands_restore_terminal_input() {
    assert!(
        crate::app::actions::find("app.diagnostics")
            .unwrap()
            .requires_person()
    );
    let (mut ws, _rx) = tabbed_workspace("single");
    let (tx, rx) = flume::unbounded();
    let _terminal = framed_terminal(&mut ws, "block:a", &tx, b"ready");
    let mut rt = runtime(ws);
    for shortcut in [true, false] {
        if shortcut {
            // A shifted comma often arrives as '<' with ',' as its base.
            let mods = Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            };
            for pressed in [true, false] {
                rt.physical_key_input(
                    rune::PhysicalInput::Key {
                        key: rune::PhysicalKeyCode::Comma,
                        mods,
                        pressed,
                        repeat: false,
                    },
                    KeyEvent {
                        key: Key::Text("<".into()),
                        mods,
                    },
                    Some(','),
                );
            }
        } else {
            ctrl_shift(&mut rt, 'p');
            press(&mut rt, Key::Text("diagnostics".into()));
            press(&mut rt, Key::Enter);
        }
        settle(&mut rt);
        assert!(has(&rt, "diagnostics-header"));
        click(&mut rt, "diagnostics:Network");
        click(&mut rt, "diagnostics-toggle");
        assert!(has(&rt, "diagnostics-inspector"));
        press(&mut rt, Key::Escape);
        settle(&mut rt);
        assert!(rt.state.panel.is_none());
        let keys = || {
            rx.try_iter()
                .filter(|c| matches!(c, HostCommand::Terminal {command: Command::Key(_), block, ..} if block == "block:a"))
                .count()
        };
        assert_eq!(keys(), 0);
        press(&mut rt, Key::Text("x".into()));
        assert_eq!(keys(), 1);
    }
}

#[test]
fn diagnostics_inspector_docks_or_overlays_without_covering_navigation() {
    let mut rt = runtime(workspace());
    ctrl_shift(&mut rt, ',');
    for width in [1024., 900., 899., 640.] {
        rt.set_viewport((width, 480.), 1.);
        settle(&mut rt);
        let before = rect(&rt, "diagnostics-page");
        click(&mut rt, "diagnostics-toggle");
        settle(&mut rt);
        let page = rect(&rt, "diagnostics-page");
        let inspector = rect(&rt, "diagnostics-inspector");
        assert_eq!(inspector[2], 280.);
        assert!(inspector[0] >= page[0]);
        assert_eq!(inspector[1], page[1]);
        if width < 900. {
            assert_eq!(page, before);
        } else {
            assert_eq!(page[2] + inspector[2], before[2]);
        }
        for (name, fact) in [
            ("Rex Server", "Connection"),
            ("Rex API", "API revision"),
            ("Hosts", "Saved hosts"),
            ("Network", "Recording"),
            ("Rendering", "Interface zoom"),
            ("Rex Binary", "Rex Rune version"),
        ] {
            click(&mut rt, &format!("diagnostics:{name}"));
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.item_selected && e.label.as_deref() == Some(name))
            );
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| !e.exiting && e.text.as_deref() == Some(fact))
            );
        }
        click(&mut rt, "diagnostics-toggle");
        assert!(!has(&rt, "diagnostics-inspector"));
    }
    click(&mut rt, "close-diagnostics");
    assert!(rt.state.panel.is_none());
}

#[test]
fn diagnostics_draw() {
    let Some(mut camera) = Camera::new() else {
        return;
    };
    let fonts = crate::app::fonts::load("IBM Plex Mono", &[]);
    let _families = rune::text::with_families("Inter", "IBM Plex Mono");
    let mut rt = Runtime::with_text(
        workspace(),
        view,
        (1024., 700.),
        Env::new(true, 1.),
        rune::text::TextSystem::new(fonts.files, fonts.families),
    );
    rt.on_key = Some(crate::app::input::on_key);
    settle(&mut rt);
    ctrl_shift(&mut rt, ',');
    settle(&mut rt);
    click(&mut rt, "diagnostics-toggle");
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-wide");
    rt.set_viewport((640., 480.), 1.);
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-narrow");
}
