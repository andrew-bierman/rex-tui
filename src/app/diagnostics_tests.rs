use super::pane_verb_tests::{Camera, framed_terminal, rect};
use super::*;
use crate::app::{diagnostics::ACTION, panel::SettingsSection};
use rex_rune::{
    connection::Command,
    keymap::{Chord, defaults_on},
    settings::shortcuts::Shortcuts,
};
use rexrs::api::client::{KeyAction, KeyCode, KeyInput};
use rune::{PhysicalInput, PhysicalKeyCode as Code};
use serde_json::json;

const DESTINATIONS: [(&str, &str, &str); 6] = [
    (
        "Rex CLI",
        "See Settings → Developer for the local Rex CLI.",
        "Rex Rune version",
    ),
    (
        "Rex Server",
        "See Settings → Server for the last report from the active host.",
        "Connection",
    ),
    (
        "Rex API",
        "The API console is unavailable in this version.",
        "API revision",
    ),
    (
        "Hosts",
        "See Settings → Remote Hosts for saved connections.",
        "Saved hosts",
    ),
    (
        "Network",
        "This version does not record network traffic.",
        "Recording",
    ),
    (
        "Rendering",
        "Frame timing and GPU statistics are unavailable in this version.",
        "Interface zoom",
    ),
];

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..90 {
        rt.frame(1. / 60.);
    }
}

fn physical(rt: &mut Runtime<Workspace>, code: Code, key: Key, mods: Mods, base: Option<char>) {
    for pressed in [true, false] {
        rt.physical_key_input(
            PhysicalInput::Key {
                key: code,
                mods,
                pressed,
                repeat: false,
            },
            KeyEvent {
                key: key.clone(),
                mods,
            },
            base,
        );
        rt.frame(1. / 60.);
    }
}

fn tap(rt: &mut Runtime<Workspace>, code: Code, key: Key) {
    physical(rt, code, key, Mods::default(), None);
}

fn comma(rt: &mut Runtime<Workspace>, shift: bool) {
    // The logical character is '<' under Shift, but the shortcut uses the comma key.
    physical(
        rt,
        Code::Comma,
        Key::Text(if shift { "<" } else { "," }.into()),
        Mods {
            ctrl: true,
            shift,
            ..Mods::default()
        },
        Some(','),
    );
}

fn rebind_key(rt: &mut Runtime<Workspace>) {
    physical(
        rt,
        Code::KeyJ,
        Key::Text("J".into()),
        Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        Some('j'),
    );
}

fn open_commands(rt: &mut Runtime<Workspace>) {
    ctrl_shift(rt, 'p');
    press(rt, Key::Text("diagnostics".into()));
}

fn assert_diagnostics(rt: &Runtime<Workspace>) {
    assert!(matches!(
        rt.state.panel.as_ref().map(|panel| &panel.kind),
        Some(PanelKind::Diagnostics(_))
    ));
    assert!(has(rt, "diagnostics-header"));
}

fn assert_destination(rt: &Runtime<Workspace>, (name, summary, fact): (&str, &str, &str)) {
    let mut elements = rt.elements();
    elements.retain(|e| !e.exiting);
    let selected: Vec<_> = elements
        .iter()
        .filter(|e| {
            e.role == "tab"
                && e.item_selected
                && e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("diagnostics:"))
        })
        .map(|e| e.label.as_deref().unwrap())
        .collect();
    assert_eq!(selected, [name]);
    for (key, expected) in [
        ("diagnostics-heading", name),
        ("diagnostics-summary", summary),
    ] {
        assert!(
            elements
                .iter()
                .any(|e| e.key.as_deref() == Some(key) && e.text.as_deref() == Some(expected)),
            "expected {key} to show {expected:?}",
        );
    }
    if has(rt, "diagnostics-inspector") {
        assert!(
            elements.iter().any(
                |e| e.path.contains("diagnostics-inspector") && e.text.as_deref() == Some(fact)
            ),
            "expected cached field {fact:?}"
        );
    }
}

#[test]
fn diagnostics_defaults_are_unique_on_both_platform_keymaps() {
    for (command, modifier) in [(false, "ctrl"), (true, "cmd")] {
        let defaults = defaults_on(command);
        for (action, keys) in [
            ("client.settings", format!("{modifier}+,")),
            (ACTION, format!("{modifier}+shift+,")),
        ] {
            let chord = Chord::parse(&keys).unwrap().spelling();
            let bound: Vec<_> = defaults
                .bindings
                .iter()
                .filter(|binding| binding.keys == [chord.as_str()])
                .map(|binding| binding.action.as_str())
                .collect();
            assert_eq!(bound, [action], "default for {keys}");
        }
    }
}

#[test]
fn diagnostics_opens_offline_from_shifted_comma_or_commands() {
    let mut rt = runtime(workspace());
    assert!(!rt.state.model().connected);
    assert!(!rt.state.settings.developer_mode);
    comma(&mut rt, false);
    assert!(matches!(
        rt.state.panel.as_ref().map(|panel| &panel.kind),
        Some(PanelKind::Settings)
    ));
    tap(&mut rt, Code::Escape, Key::Escape);

    comma(&mut rt, true);
    settle(&mut rt);
    assert_diagnostics(&rt);
    assert_destination(&rt, DESTINATIONS[0]);
    click(&mut rt, "diagnostics:Network");
    click(&mut rt, "diagnostics-toggle");
    tap(&mut rt, Code::Escape, Key::Escape);

    open_commands(&mut rt);
    press(&mut rt, Key::Enter);
    settle(&mut rt);
    assert_diagnostics(&rt);
    assert_destination(&rt, DESTINATIONS[0]);
    assert!(!has(&rt, "diagnostics-inspector"));
}

#[test]
fn diagnostics_rebind_and_removal_update_commands_and_settings() {
    let mut rt = runtime(workspace());
    let path = Shortcuts::path(&rt.state.settings_path);
    let clear_default = json!({"keys": "ctrl+shift+,", "action": null});

    for rebound in [true, false] {
        let mut overrides = vec![clear_default.clone()];
        if rebound {
            overrides.push(json!({"keys": "ctrl+shift+j", "action": ACTION}));
        }
        std::fs::write(&path, serde_json::to_vec(&overrides).unwrap()).unwrap();
        rt.update(|s, _| s.reload_shortcuts());

        comma(&mut rt, true);
        assert!(rt.state.panel.is_none(), "the old chord was removed");
        rebind_key(&mut rt);
        if rebound {
            assert_diagnostics(&rt);
            tap(&mut rt, Code::Escape, Key::Escape);
        } else {
            assert!(rt.state.panel.is_none(), "the new chord was removed");
        }

        open_commands(&mut rt);
        let command = rt
            .state
            .entries()
            .into_iter()
            .find(|entry| entry.id.as_deref() == Some(ACTION))
            .expect("Diagnostics in the filtered Commands list");
        assert!(command.enabled);
        if rebound {
            assert_eq!(command.keys, [vec!["Ctrl", "Shift", "J"]]);
        } else {
            assert!(command.keys.is_empty());
        }
        press(&mut rt, Key::Enter);
        settle(&mut rt);
        assert_diagnostics(&rt);
        tap(&mut rt, Code::Escape, Key::Escape);

        comma(&mut rt, false);
        rt.update(|s, _| s.open_section(SettingsSection::Shortcuts));
        settle(&mut rt);
        click(&mut rt, "shortcut-filter");
        press(&mut rt, Key::Text("Diagnostics".into()));
        settle(&mut rt);
        assert!(rt.elements().iter().any(|e| !e.exiting
            && e.key.as_deref() == Some("shortcut-keys:app.diagnostics")
            && e.label.as_deref() == Some(if rebound { "Ctrl Shift J" } else { "Not set" })));
        // The focused filter takes the first Escape to clear its text.
        tap(&mut rt, Code::Escape, Key::Escape);
        tap(&mut rt, Code::Escape, Key::Escape);
        assert!(rt.state.panel.is_none());
    }
}

#[test]
fn diagnostics_minimum_size_supports_pointer_and_keyboard_navigation() {
    let mut rt = runtime_at(workspace(), (640., 480.));
    comma(&mut rt, true);
    settle(&mut rt);
    assert_destination(&rt, DESTINATIONS[0]);

    for destination in DESTINATIONS {
        assert_destination(&rt, destination);
        assert!(
            focused(&rt)
                .is_some_and(|path| path.ends_with(&format!("diagnostics:{}", destination.0)))
        );
        tap(&mut rt, Code::ArrowDown, Key::Down);
    }

    tap(&mut rt, Code::Tab, Key::Tab);
    assert!(focused(&rt).is_some_and(|path| path.ends_with("diagnostics-toggle")));
    assert_toggle_label(&rt, "Show Inspector");
    tap(&mut rt, Code::Space, Key::Text(" ".into()));
    assert!(has(&rt, "diagnostics-inspector"));
    assert_toggle_label(&rt, "Hide Inspector");

    for destination in DESTINATIONS.into_iter().rev() {
        click(&mut rt, &format!("diagnostics:{}", destination.0));
        assert_destination(&rt, destination);
    }
    click(&mut rt, "diagnostics-toggle");
    assert!(!has(&rt, "diagnostics-inspector"));
    assert_toggle_label(&rt, "Show Inspector");
    click(&mut rt, "close-diagnostics");
    assert!(rt.state.panel.is_none());
}

fn assert_toggle_label(rt: &Runtime<Workspace>, label: &str) {
    assert!(rt.elements().iter().any(|e| !e.exiting
        && e.key.as_deref() == Some("diagnostics-toggle")
        && e.label.as_deref() == Some(label)));
}

#[test]
fn diagnostics_inspector_tracks_the_logical_breakpoint_and_keeps_the_page() {
    for (zoom, cases) in [
        (
            1.,
            &[
                (1024., 700., true),
                (900., 700., true),
                (899., 700., false),
                (640., 480., false),
            ][..],
        ),
        (1.25, &[(1125., 700., true), (1124., 700., false)][..]),
    ] {
        let mut ws = workspace();
        ws.settings.ui_scale = zoom;
        let mut rt = runtime(ws);
        comma(&mut rt, true);
        settle(&mut rt);
        click(&mut rt, "diagnostics:Network");

        let mut closed = Vec::new();
        for &(width, height, docked) in cases {
            rt.set_viewport((width, height), 1.);
            settle(&mut rt);
            let page = rect(&rt, "diagnostics-page");
            closed.push((page, rect(&rt, "diagnostics-summary")));

            assert_toggle_label(&rt, "Show Inspector");
            click(&mut rt, "diagnostics-toggle");
            assert!(has(&rt, "diagnostics-inspector"));
            assert_eq!(rect(&rt, "diagnostics-page")[2] < page[2], docked);
            assert_toggle_label(&rt, "Hide Inspector");
            click(&mut rt, "diagnostics-toggle");
            assert!(!has(&rt, "diagnostics-inspector"));
        }
        click(&mut rt, "diagnostics-toggle");
        for (&(width, height, docked), (before, summary)) in cases.iter().zip(closed) {
            rt.set_viewport((width, height), 1.);
            settle(&mut rt);
            assert_destination(&rt, DESTINATIONS[4]);
            assert_toggle_label(&rt, "Hide Inspector");
            let page = rect(&rt, "diagnostics-page");
            let inspector = rect(&rt, "diagnostics-inspector");
            assert!((inspector[2] - 280. * zoom).abs() < 0.1);
            assert_eq!(inspector[1], page[1], "inspector starts below the header");
            assert!((inspector[0] + inspector[2] - before[0] - before[2]).abs() < 0.1);
            if docked {
                assert!((page[2] + inspector[2] - before[2]).abs() < 0.1);
                assert!((page[0] + page[2] - inspector[0]).abs() < 0.1);
            } else {
                assert_eq!(page, before);
                let exposed_summary = rect(&rt, "diagnostics-summary");
                assert_eq!(
                    exposed_summary[..2],
                    summary[..2],
                    "overlay keeps the summary origin"
                );
                assert!(
                    exposed_summary[2] > 0.
                        && exposed_summary[0] + exposed_summary[2] <= inspector[0],
                    "the summary fits before the inspector"
                );
                assert!(
                    inspector[0] > page[0],
                    "inspector covers only the trailing page"
                );
            }
        }
    }
}

fn assert_terminal_input(
    rt: &mut Runtime<Workspace>,
    rx: &flume::Receiver<HostCommand>,
    block: &str,
) {
    assert!(rt.state.panel.is_none());
    assert_eq!(rt.state.focused_block().as_deref(), Some(block));
    physical(
        rt,
        Code::KeyX,
        Key::Text("x".into()),
        Mods::default(),
        Some('x'),
    );
    for action in [KeyAction::Press, KeyAction::Release] {
        let HostCommand::Terminal {
            block: routed,
            command: Command::Key(key),
            ..
        } = rx.try_recv().expect("ordinary key reaches the terminal")
        else {
            panic!("expected a terminal key");
        };
        let key: KeyInput = serde_json::from_value(key).unwrap();
        assert_eq!(routed, block);
        assert_eq!(key.key, KeyCode::KeyX);
        assert_eq!(key.action, action);
    }
    assert!(rx.is_empty());
}

#[test]
fn diagnostics_dismissals_keep_dialog_keys_and_writes_local() {
    let (mut ws, host) = tabbed_workspace("split");
    ws.hosts[0].model.views.get_mut("s").unwrap().windows[1].focused_block_id =
        Some("block:c".into());
    let (tx, terminal) = flume::unbounded();
    let _term = framed_terminal(&mut ws, "block:c", &tx, b"ready");
    ws.settings.save(&ws.settings_path).unwrap();
    let path = ws.settings_path.clone();
    let original = std::fs::read(&path).unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    let mut rt = runtime(ws);
    settle(&mut rt);
    host.drain().for_each(drop);
    terminal.drain().for_each(drop);

    for escape in [true, false] {
        comma(&mut rt, true);
        settle(&mut rt);
        assert_diagnostics(&rt);
        tap(&mut rt, Code::ArrowDown, Key::Down);
        assert_destination(&rt, DESTINATIONS[1]);
        tap(&mut rt, Code::Tab, Key::Tab);
        tap(&mut rt, Code::Space, Key::Text(" ".into()));
        assert!(has(&rt, "diagnostics-inspector"));
        if escape {
            // The helper frames the Escape release after the press has dismissed the dialog.
            tap(&mut rt, Code::Escape, Key::Escape);
        } else {
            click(&mut rt, "close-diagnostics");
        }
        settle(&mut rt);
        assert!(host.is_empty(), "Diagnostics sent a host command");
        assert!(terminal.is_empty(), "Diagnostics sent a terminal command");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(path.metadata().unwrap().modified().unwrap(), modified);
        assert_terminal_input(&mut rt, &terminal, "block:c");
    }
}

#[test]
fn diagnostics_dismissal_follows_a_server_focus_change_or_pane_removal() {
    for removed in [false, true] {
        let (mut ws, host) = tabbed_workspace("split");
        let (tx, terminal) = flume::unbounded();
        let _origin = framed_terminal(&mut ws, "block:b", &tx, b"origin");
        let _selected = framed_terminal(&mut ws, "block:c", &tx, b"selected");
        let mut rt = runtime(ws);
        settle(&mut rt);
        assert_eq!(rt.state.focused_block().as_deref(), Some("block:b"));
        host.drain().for_each(drop);
        terminal.drain().for_each(drop);

        comma(&mut rt, true);
        settle(&mut rt);
        rt.update(move |s, _| {
            let view = s.hosts[0].model.views.get_mut("s").unwrap();
            let split = &mut view.windows[1];
            split.focused_block_id = Some("block:c".into());
            if removed {
                split.layers[0].layout =
                    serde_json::from_value(json!({"block_id": "block:c"})).unwrap();
                split.layers[0].blocks.remove(0);
                s.terminals.remove(&s.term_key("block:b"));
            }
        });
        settle(&mut rt);
        assert_diagnostics(&rt);
        assert_eq!(has(&rt, "pane:block:b"), !removed);
        tap(&mut rt, Code::Escape, Key::Escape);
        settle(&mut rt);
        assert!(host.is_empty(), "Diagnostics sent a host command");
        assert!(terminal.is_empty(), "the dialog's keys stay local");
        assert_terminal_input(&mut rt, &terminal, "block:c");
    }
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
        Env::new(true, 2.),
        rune::text::TextSystem::new(fonts.files, fonts.families),
    );
    rt.on_key = Some(crate::app::input::on_key);
    settle(&mut rt);
    ctrl_shift(&mut rt, ',');
    settle(&mut rt);
    click(&mut rt, "diagnostics-toggle");
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-wide");
    rt.set_viewport((640., 480.), 2.);
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-narrow");
}
