use super::pane_verb_tests::{Camera, framed_terminal, rect};
use super::remote_tests::{code, pending};
use super::*;
use crate::app::{actions, diagnostics::ACTION};
use rex_rune::{
    connection::Command,
    keymap::{self, Overrides},
};
use rune::{ElementInfo, PhysicalInput, PhysicalKeyCode as Code};
use serde_json::{Value, json};

const SECTIONS: [&str; 6] = [
    "Rex Binary",
    "Rex Server",
    "Rex API",
    "Hosts",
    "Network",
    "Rendering",
];

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..90 {
        rt.frame(1. / 60.);
    }
}

fn element(rt: &Runtime<Workspace>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn assert_section(rt: &Runtime<Workspace>, name: &str) {
    let selected = element(rt, &format!("diagnostics:{name}"));
    assert!(selected.item_selected);
    assert_eq!(selected.role, "tab");
    assert_eq!(
        element(rt, "diagnostics-section-title").text.as_deref(),
        Some(name)
    );
    assert!(
        element(rt, "diagnostics-selection")
            .path
            .starts_with(&selected.path)
    );
}

fn static_text(rt: &Runtime<Workspace>) -> (String, String) {
    let read = |key| {
        let e = element(rt, key);
        assert!(!e.focusable);
        e.text.unwrap()
    };
    (
        read("diagnostics-page-text"),
        read("diagnostics-inspector-text"),
    )
}

fn physical(
    rt: &mut Runtime<Workspace>,
    code: Code,
    event: KeyEvent,
    base: Option<char>,
    (pressed, repeat): (bool, bool),
) {
    rt.physical_key_input(
        PhysicalInput::Key {
            key: code,
            mods: event.mods,
            pressed,
            repeat,
        },
        event,
        base,
    );
    rt.frame(0.);
}

fn comma(rt: &mut Runtime<Workspace>, command: bool, shift: bool) {
    let mods = Mods {
        ctrl: !command,
        logo: command,
        shift,
        ..Mods::default()
    };
    for pressed in [true, false] {
        // Native shifted comma can arrive as '<' with ',' as its base.
        let key = Key::Text(if shift { "<" } else { "," }.into());
        physical(
            rt,
            Code::Comma,
            KeyEvent { key, mods },
            Some(','),
            (pressed, false),
        );
    }
}

fn commands(rt: &mut Runtime<Workspace>) -> String {
    ctrl_shift(rt, 'p');
    press(rt, Key::Text("diagnostics".into()));
    let entries = rt.state.entries();
    let selected = &entries[rt.state.panel.as_ref().unwrap().selected];
    assert_eq!(selected.label, "Diagnostics…");
    assert!(selected.enabled);
    selected.detail.clone()
}

#[test]
fn diagnostics_comma_defaults_open_from_a_disconnected_normal_workspace() {
    for command in [false, true] {
        let mut ws = workspace();
        let host = capture_host(&mut ws, 0);
        assert!(!ws.model().connected);
        assert!(!ws.settings.developer_mode);
        ws.local_keymap = keymap::resolve(
            &[keymap::defaults_on(command)],
            &Overrides::default(),
            &actions::declarations(),
        );
        let mut rt = runtime(ws);
        host.drain();
        comma(&mut rt, command, false);
        assert!(matches!(
            rt.state.panel.as_ref().unwrap().kind,
            PanelKind::Settings
        ));
        press(&mut rt, Key::Escape);
        comma(&mut rt, command, true);
        assert_section(&rt, "Rex Server");
        assert!(!has(&rt, "diagnostics-inspector"));
        press(&mut rt, Key::Escape);
        assert!(rt.state.panel.is_none());
        assert!(host.is_empty());
    }
}

#[test]
fn diagnostics_commands_and_shortcuts_show_effective_bindings() {
    use rex_rune::settings::shortcuts::Shortcuts;
    let mut rt = runtime(workspace());
    let path = rt.state.settings_path.clone();
    rt.state.settings.save(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    for (overrides, hint, caps) in [
        (json!([]), "Ctrl Shift ,", Some(vec!["Ctrl", "Shift", ","])),
        (
            json!([
                {"keys": "ctrl+shift+,", "action": null},
                {"keys": "ctrl+shift+y", "action": ACTION}
            ]),
            "Ctrl Shift Y",
            Some(vec!["Ctrl", "Shift", "Y"]),
        ),
        (json!([{"keys": "ctrl+shift+,", "action": null}]), "", None),
    ] {
        std::fs::write(
            Shortcuts::path(&path),
            serde_json::to_vec(&overrides).unwrap(),
        )
        .unwrap();
        rt.update(|ws, _| ws.reload_shortcuts());
        let row = rt
            .state
            .shortcut_rows()
            .into_iter()
            .find(|r| r.action == ACTION)
            .unwrap();
        assert_eq!(row.title, "Diagnostics");
        let expected = caps
            .into_iter()
            .map(|chord| vec![chord])
            .collect::<Vec<_>>();
        assert_eq!(row.keys, expected);
        assert_eq!(commands(&mut rt), hint);
        press(&mut rt, Key::Enter);
        assert_section(&rt, "Rex Server");
        press(&mut rt, Key::Escape);
        assert!(rt.state.panel.is_none());
        if hint != "Ctrl Shift ," {
            comma(&mut rt, false, true);
            assert!(rt.state.panel.is_none());
        }
        if hint == "Ctrl Shift Y" {
            ctrl_shift(&mut rt, 'y');
            assert_section(&rt, "Rex Server");
            press(&mut rt, Key::Escape);
        }
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(path.metadata().unwrap().modified().unwrap(), modified);
}

#[test]
fn diagnostics_navigation_and_inspector_are_keyboard_accessible() {
    for full_access in [false, true] {
        let mut rt = runtime(workspace());
        rt.set_full_keyboard_access(full_access);
        ctrl_shift(&mut rt, ',');
        settle(&mut rt);
        assert_section(&rt, "Rex Server");
        assert!(!has(&rt, "diagnostics-inspector"));
        let tabs: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| {
                e.role == "tab"
                    && e.key
                        .as_deref()
                        .is_some_and(|k| k.starts_with("diagnostics:"))
            })
            .map(|e| e.label.unwrap())
            .collect();
        assert_eq!(tabs, SECTIONS);
        assert_eq!(element(&rt, "diagnostics-header").fill.a, 1.);
        click(&mut rt, "diagnostics-toggle");

        let mut placeholders = std::collections::HashSet::new();
        for name in SECTIONS {
            click(&mut rt, &format!("diagnostics:{name}"));
            assert_section(&rt, name);
            let copy = static_text(&rt);
            assert!(!copy.0.is_empty() && !copy.1.is_empty());
            assert!(placeholders.insert(copy));
        }
        for name in SECTIONS[..5].iter().rev() {
            press(&mut rt, Key::Up);
            assert_section(&rt, name);
        }
        for name in &SECTIONS[1..] {
            press(&mut rt, Key::Down);
            assert_section(&rt, name);
        }

        press(&mut rt, Key::Tab);
        let toggle = element(&rt, "diagnostics-toggle");
        assert!(toggle.focused && toggle.focus_visible);
        assert_section(&rt, "Rendering");
        let tab = element(&rt, "diagnostics:Rendering");
        assert!(!tab.focused && !tab.focus_visible);
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        for state in [(true, false), (true, true), (false, false)] {
            physical(&mut rt, Code::Enter, enter.clone(), None, state);
            assert!(!has(&rt, "diagnostics-inspector"));
        }
        assert_eq!(element(&rt, "diagnostics-toggle").path, toggle.path);
        assert!(element(&rt, "diagnostics-toggle").focused);

        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.);
        let tab = element(&rt, "diagnostics:Rendering");
        assert!(tab.focused && tab.focus_visible);
    }
}

#[test]
fn diagnostics_inspector_uses_the_rendered_width_and_preserves_focus() {
    let mut rt = runtime(workspace());
    for zoom in [1., 1.25] {
        rt.update(|ws, _| ws.settings.ui_scale = zoom);
        for (viewport, usable) in [(923., 899.), (640., 616.), (1024., 960.)] {
            rt.set_viewport((viewport * zoom, 480. * zoom), 1.);
            ctrl_shift(&mut rt, ',');
            settle(&mut rt);
            assert_eq!(rect(&rt, "diagnostics-header")[2], usable * zoom);
            click(&mut rt, "diagnostics:Network");
            let page_closed = rect(&rt, "diagnostics-page");
            click(&mut rt, "diagnostics-toggle");
            settle(&mut rt);
            let page_open = rect(&rt, "diagnostics-page");
            if usable < 900. {
                assert_eq!(page_open, page_closed);
            }
            press(&mut rt, Key::Escape);
        }
        rt.set_viewport((924. * zoom, 480. * zoom), 1.);
        ctrl_shift(&mut rt, ',');
        settle(&mut rt);
        click(&mut rt, "diagnostics:Network");
        press(&mut rt, Key::Tab);
        press(&mut rt, Key::Enter);
        let toggle_path = element(&rt, "diagnostics-toggle").path;

        for usable in [900., 899., 900.] {
            rt.set_viewport(((usable + 24.) * zoom, 480. * zoom), 1.);
            settle(&mut rt);
            let header = rect(&rt, "diagnostics-header");
            let sidebar = rect(&rt, "diagnostics:Network");
            let page = rect(&rt, "diagnostics-page");
            let inspector = rect(&rt, "diagnostics-inspector");
            assert_eq!(header[2], usable * zoom);
            assert_eq!(inspector[2], 280. * zoom);
            assert_eq!(inspector[1], page[1]);
            assert!(inspector[1] >= header[1] + header[3]);
            assert!(inspector[0] >= sidebar[0] + sidebar[2]);
            if usable == 900. {
                assert_eq!(inspector[0], page[0] + page[2]);
            } else {
                assert_eq!(page[2], (899. - 152.) * zoom);
                assert!(inspector[0] < page[0] + page[2]);
                let copy = rect(&rt, "diagnostics-page-text");
                assert!(copy[0] + copy[2] <= inspector[0]);
            }
            let toggle = element(&rt, "diagnostics-toggle");
            assert_eq!(toggle.path, toggle_path);
            assert!(toggle.focused && toggle.focus_visible && !toggle.inert);
            assert_eq!(toggle.visible, toggle.rect);
            assert_section(&rt, "Network");
        }
        click(&mut rt, "close-diagnostics");
        assert!(rt.state.panel.is_none());
    }
}

#[test]
fn diagnostics_held_navigation_does_not_run_a_workspace_binding_after_dismissal() {
    let (mut ws, host) = tabbed_workspace("split");
    let (sender, terminal) = flume::unbounded();
    framed_terminal(&mut ws, "block:b", &sender, b"terminal");
    ws.local_keymap = actions::resolve(&Overrides::parse(
        &json!([{"keys": "down", "action": "client.settings"}]),
    ));
    let mut rt = runtime(ws);
    comma(&mut rt, false, true);
    settle(&mut rt);
    host.drain();
    terminal.drain();

    let down = KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    };
    physical(&mut rt, Code::ArrowDown, down.clone(), None, (true, false));
    assert_section(&rt, "Rex API");
    press(&mut rt, Key::Escape);
    assert!(rt.state.panel.is_none());
    for edge in [(true, true), (false, false)] {
        physical(&mut rt, Code::ArrowDown, down.clone(), None, edge);
        assert!(rt.state.panel.is_none());
        assert!(terminal.is_empty());
        assert!(host.is_empty());
    }

    physical(&mut rt, Code::ArrowDown, down, None, (true, false));
    assert!(matches!(
        rt.state.panel.as_ref().unwrap().kind,
        PanelKind::Settings
    ));
    assert!(terminal.is_empty());
}

#[test]
fn diagnostics_held_text_and_return_cannot_start_shortcuts_after_close() {
    for (code, key, base, binding) in [
        (Code::KeyX, Key::Text("x".into()), Some('x'), "x"),
        (Code::Enter, Key::Enter, None, "enter"),
    ] {
        let mut ws = workspace();
        ws.local_keymap = actions::resolve(&Overrides::parse(
            &json!([{"keys":binding,"action":"client.settings"}]),
        ));
        let mut rt = runtime(ws);
        comma(&mut rt, false, true);
        settle(&mut rt);
        press(&mut rt, Key::Tab);
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        physical(&mut rt, code, event.clone(), base, (true, false));
        click(&mut rt, "close-diagnostics");
        for edge in [(true, true), (false, false)] {
            physical(&mut rt, code, event.clone(), base, edge);
            assert!(rt.state.panel.is_none());
        }
        physical(&mut rt, code, event, base, (true, false));
        assert!(matches!(
            rt.state.panel.as_ref().map(|p| &p.kind),
            Some(PanelKind::Settings)
        ));
    }
}

#[test]
fn diagnostics_releases_reach_the_pane_that_received_the_press() {
    let (mut ws, host) = tabbed_workspace("split");
    let (sender, terminal) = flume::unbounded();
    for block in ["block:b", "block:c"] {
        framed_terminal(&mut ws, block, &sender, block.as_bytes());
    }
    let mut rt = runtime(ws);
    settle(&mut rt);
    host.drain();
    terminal.drain();
    let letter = |letter: char| KeyEvent {
        key: Key::Text(letter.to_string()),
        mods: Mods::default(),
    };
    let expect_key = |key_name: &str, edge: &str| {
        let message = terminal.try_recv().expect("terminal key");
        assert!(matches!(
            message,
            HostCommand::Terminal { block, command: Command::Key(key), .. }
            if block == "block:b" && key["key"] == key_name && key["action"] == edge
        ));
        assert!(terminal.is_empty());
    };
    for (code, glyph, name) in [(Code::KeyX, 'x', "key_x"), (Code::KeyQ, 'q', "key_q")] {
        physical(&mut rt, code, letter(glyph), Some(glyph), (true, false));
        expect_key(name, "press");
    }
    comma(&mut rt, false, true);
    assert_section(&rt, "Rex Server");
    physical(&mut rt, Code::KeyX, letter('x'), Some('x'), (false, false));
    expect_key("key_x", "release");
    physical(&mut rt, Code::KeyZ, letter('z'), Some('z'), (true, false));
    assert!(terminal.is_empty());

    press(&mut rt, Key::Escape);
    rt.update(|ws, _| {
        ws.hosts[0].model.views.get_mut("s").unwrap().windows[1].focused_block_id =
            Some("block:c".into());
    });
    rt.frame(0.);
    assert_eq!(rt.state.focused_block().as_deref(), Some("block:c"));
    for code in [Code::KeyQ, Code::KeyZ] {
        let glyph = if code == Code::KeyQ { 'q' } else { 'z' };
        physical(&mut rt, code, letter(glyph), Some(glyph), (true, true));
    }
    physical(&mut rt, Code::KeyZ, letter('z'), Some('z'), (false, false));
    assert!(terminal.is_empty());
    physical(&mut rt, Code::KeyQ, letter('q'), Some('q'), (false, false));
    expect_key("key_q", "release");
    assert!(host.is_empty());
}

#[test]
fn diagnostics_dismissal_keeps_modal_keys_local_and_uses_the_current_pane() {
    for (shortcut, inspector) in [(true, true), (true, false), (false, true), (false, false)] {
        for (replacement, expected) in [
            ("unchanged", Some("block:b")),
            ("missing terminal", None),
            ("replacement pane", Some("block:c")),
            ("changed view", Some("block:a")),
            ("no selected session", None),
        ] {
            let (mut ws, host) = tabbed_workspace("split");
            let (sender, terminal) = flume::unbounded();
            for block in ["block:a", "block:b", "block:c"] {
                framed_terminal(&mut ws, block, &sender, block.as_bytes());
            }
            let mut rt = runtime(ws);
            settle(&mut rt);
            host.drain();
            terminal.drain();
            let letter = KeyEvent {
                key: Key::Text("x".into()),
                mods: Mods::default(),
            };
            if shortcut {
                comma(&mut rt, false, true);
            } else {
                commands(&mut rt);
                press(&mut rt, Key::Enter);
            }
            settle(&mut rt);
            click(&mut rt, "diagnostics:Network");
            if inspector {
                click(&mut rt, "diagnostics-toggle");
            }
            assert_eq!(has(&rt, "diagnostics-inspector"), inspector);
            physical(
                &mut rt,
                Code::KeyX,
                letter.clone(),
                Some('x'),
                (true, false),
            );

            rt.update(|ws, _| {
                let model = &mut ws.hosts[0].model;
                match replacement {
                    "unchanged" => {}
                    "missing terminal" => {
                        let key = ws.term_key("block:b");
                        ws.terminals.remove(&key);
                    }
                    "replacement pane" => {
                        let window = &mut model.views.get_mut("s").unwrap().windows[1];
                        let tiled = &mut window.layers[0];
                        tiled
                            .blocks
                            .retain(|block| block.block_id.as_deref() == Some("block:c"));
                        tiled.layout = Some(rexrs::api::session::ViewLayoutNode {
                            block_id: Some("block:c".into()),
                            ..Default::default()
                        });
                        window.focused_block_id = Some("block:c".into());
                    }
                    "changed view" => {
                        model.views.get_mut("s").unwrap().active_window_id = Some("single".into());
                    }
                    "no selected session" => model.selected = None,
                    _ => unreachable!(),
                }
            });
            rt.frame(0.);
            let escape = KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            };
            for state in [(true, false), (true, true), (false, false)] {
                physical(&mut rt, Code::Escape, escape.clone(), None, state);
            }
            for state in [(true, true), (false, false)] {
                physical(&mut rt, Code::KeyX, letter.clone(), Some('x'), state);
            }
            assert!(
                rt.state.panel.is_none(),
                "{shortcut}/{inspector}/{replacement}"
            );
            assert!(!rt.has_focus());
            assert!(host.is_empty(), "{shortcut}/{inspector}/{replacement}");
            assert!(terminal.is_empty(), "{shortcut}/{inspector}/{replacement}");

            for pressed in [true, false] {
                physical(
                    &mut rt,
                    Code::KeyX,
                    letter.clone(),
                    Some('x'),
                    (pressed, false),
                );
            }
            let keys: Vec<_> = terminal.try_iter().collect();
            if let Some(block) = expected {
                assert_eq!(keys.len(), 2, "{replacement}");
                for (message, edge) in keys.into_iter().zip(["press", "release"]) {
                    assert!(matches!(
                        message,
                        HostCommand::Terminal { block: target, command: Command::Key(key), .. }
                        if target == block && key["key"] == "key_x" && key["action"] == edge
                    ));
                }
            } else {
                assert!(keys.is_empty(), "{replacement}");
            }
            assert!(host.is_empty());
        }
    }
}

#[test]
fn diagnostics_content_ignores_cached_facts_and_remote_activation_is_denied() {
    let (mut ws, host) = tabbed_workspace("split");
    let spec = actions::find(ACTION).unwrap();
    assert!(spec.requires_person());
    assert!(matches!(spec.remote(), actions::Remote::Never(_)));
    ws.settings.hosts[0].remote_control = true;
    let mut rt = runtime(ws);
    host.drain();
    let view = rt.state.focused_block();
    rt.update(|ws, tx| ws.remote_perform(0, pending(ACTION, Value::Null), tx));
    let sent: Vec<_> = host.try_iter().collect();
    assert_eq!(sent.len(), 1);
    let HostCommand::PerformReply { outcome, .. } = sent.into_iter().next().unwrap() else {
        panic!("expected a remote refusal");
    };
    code(outcome, "not_supported");
    assert!(rt.state.panel.is_none());
    assert_eq!(rt.state.focused_block(), view);
    assert!(rt.state.notices.is_empty());

    ctrl_shift(&mut rt, ',');
    settle(&mut rt);
    click(&mut rt, "diagnostics-toggle");
    let mut before = Vec::new();
    for name in SECTIONS {
        click(&mut rt, &format!("diagnostics:{name}"));
        before.push(static_text(&rt));
    }
    rt.update(|ws, _| {
        ws.hosts[0].model.connected = false;
        ws.hosts[0].model.protocol.api_revision = 42;
        ws.settings.hosts[0].label = "Synthetic host".into();
        ws.settings.ui_scale = 1.25;
    });
    settle(&mut rt);
    for (name, copy) in SECTIONS.into_iter().zip(before) {
        click(&mut rt, &format!("diagnostics:{name}"));
        assert_eq!(static_text(&rt), copy);
    }
    press(&mut rt, Key::Escape);
    assert!(host.is_empty());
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
    press(&mut rt, Key::Tab);
    press(&mut rt, Key::Enter);
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-wide");
    rt.set_viewport((640., 480.), 1.);
    settle(&mut rt);
    camera.snap(&mut rt, "diagnostics-narrow");
}
