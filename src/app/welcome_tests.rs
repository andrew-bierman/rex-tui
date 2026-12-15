use super::{
    bindings_integration_tests::key as physical_key, click, ctrl_shift, focused, has,
    live_terminal, pane_verb_tests::rect, press, relaunch, remote_tests, runtime, tabbed_workspace,
    workspace,
};
use crate::app::{on_ime, on_key, onboarding::Page, workspace::Workspace};
use rex_rune::{
    connection::{Command, HostCommand},
    settings::Settings,
};
use rune::{Ime, Key, KeyEvent, Mods, PhysicalKeyCode as Code, Runtime};

fn welcome_runtime(ws: Workspace) -> Runtime<Workspace> {
    let mut rt = runtime(ws);
    rt.on_key = Some(on_key);
    rt
}

#[test]
fn welcome_first_run_dismissals_persist_and_start_hosts_once() {
    for (profile, dismissal) in [
        (None, "Skip"),
        (Some(""), "Escape"),
        (Some(r#"{"onboarded":false}"#), "Finish"),
    ] {
        let owner = workspace();
        if let Some(contents) = profile {
            std::fs::write(&owner.settings_path, contents).unwrap();
        }
        let launch = relaunch(&owner);
        assert_eq!(launch.welcome, Some(Page::Welcome));
        assert!(!launch.hosts_started());
        assert!(launch.hosts.is_empty());
        drop(launch);

        let mut rt = welcome_runtime(relaunch(&owner));
        if dismissal == "Finish" {
            for page in [
                Page::Appearance,
                Page::Integrations,
                Page::Migration(None),
                Page::Finish,
            ] {
                click(&mut rt, "welcome-next");
                assert_eq!(rt.state.welcome, Some(page));
                assert!(!rt.state.hosts_started());
                assert!(rt.state.hosts.is_empty());
            }
        }
        if dismissal == "Escape" {
            press(&mut rt, Key::Escape);
        } else {
            click(
                &mut rt,
                if dismissal == "Skip" {
                    "welcome-skip"
                } else {
                    "welcome-next"
                },
            );
        }
        assert!(rt.state.welcome.is_none(), "{dismissal}");
        assert!(rt.state.hosts_started());
        assert!(Settings::load(&owner.settings_path).unwrap().onboarded);
        assert!(relaunch(&owner).welcome.is_none());

        assert_eq!(rt.state.hosts.len(), rt.state.settings.hosts.len());
        let ids: Vec<_> = rt.state.hosts.iter().map(|host| host.id).collect();
        rt.state.start_hosts();
        assert!(rt.state.hosts.iter().map(|host| host.id).eq(ids));
    }
}

#[test]
fn welcome_appearance_save_and_early_exit_leave_it_pending() {
    let owner = workspace();
    let mut rt = welcome_runtime(relaunch(&owner));
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    click(&mut rt, "welcome-tabs");
    assert!(rt.state.settings.vertical_tabs);
    click(&mut rt, "welcome-back");
    assert_eq!(rt.state.welcome, Some(Page::Welcome));
    assert!(rt.state.hosts.is_empty());
    drop(rt);

    let again = relaunch(&owner);
    assert_eq!(again.welcome, Some(Page::Welcome));
    assert!(again.settings.vertical_tabs);
    assert!(!again.settings.onboarded);
}

#[test]
fn welcome_reads_legacy_and_completed_profiles_without_reopening() {
    for contents in [
        r#"{"ui_scale":1.1}"#,
        r#"{"onboarded":true,"ui_scale":1.1}"#,
    ] {
        let owner = workspace();
        std::fs::write(&owner.settings_path, contents).unwrap();
        let ws = relaunch(&owner);
        assert!(ws.welcome.is_none());
        assert!(ws.settings.onboarded);
        assert_eq!(ws.settings.ui_scale, 1.1);
        assert!(ws.hosts_started());
    }
}

fn open_commands(rt: &mut Runtime<Workspace>) {
    ctrl_shift(rt, 'p');
    assert!(matches!(
        rt.state.panel.as_ref().map(|panel| &panel.kind),
        Some(crate::app::panel::PanelKind::Picker(false))
    ));
    click(rt, "popup-search");
}

fn open_commands_guide(rt: &mut Runtime<Workspace>) {
    open_commands(rt);
    press(rt, Key::Text("welcome".into()));
    assert_eq!(rt.state.query(), "welcome");
    let selected = rt.state.panel.as_ref().unwrap().selected;
    assert_eq!(
        rt.state.entries()[selected].id.as_deref(),
        Some("app.welcome")
    );
    press(rt, Key::Enter);
    assert_eq!(rt.state.welcome, Some(Page::Welcome));
    assert!(rt.state.panel.is_none());
}

fn native_key(rt: &mut Runtime<Workspace>, code: Code, key: Key, pressed: bool, repeat: bool) {
    physical_key(
        rt,
        code,
        KeyEvent {
            key,
            mods: Mods::default(),
        },
        pressed,
        repeat,
    );
}

fn assert_pty_key(outbox: &flume::Receiver<HostCommand>, action: &str) {
    assert!(matches!(
        outbox.try_recv().unwrap(),
        HostCommand::Terminal { session, block, command: Command::Key(key) }
            if session == "s" && block == "block:b" && key["action"] == action
    ));
}

#[test]
fn welcome_reopen_is_local_and_isolates_the_active_workspace() {
    let (mut ws, host_outbox) = tabbed_workspace("split");
    let (terminal, pty_outbox) = flume::unbounded();
    live_terminal(&mut ws, "block:b", &terminal);
    live_terminal(&mut ws, "block:c", &terminal);
    ws.settings.save(&ws.settings_path).unwrap();
    ws.settings.hosts[0].remote_control = true;
    ws.remote_perform(
        0,
        remote_tests::pending("client.welcome", serde_json::Value::Null),
        &mut rune::Tx::default(),
    );
    remote_tests::code(remote_tests::reply(&host_outbox), "not_supported");
    assert!(ws.welcome.is_none());
    let host = ws.hosts[0].id;
    let mut rt = welcome_runtime(ws);
    let [x, y, w, h] = rect(&rt, "pane:block:c");
    let pane_point = (x + w - 20., y + h - 20.);
    host_outbox.drain().for_each(drop);
    pty_outbox.drain().for_each(drop);
    open_commands_guide(&mut rt);

    assert!(!has(&rt, "pane:block:c"));
    rt.pointer_down(pane_point.0, pane_point.1);
    rt.pointer_up(pane_point.0, pane_point.1);
    rt.frame(1. / 60.);
    rt.update(|s, tx| {
        assert!(on_ime(s, &Ime::Preedit("composition".into(), None), tx));
        assert!(on_ime(s, &Ime::Commit("composition".into()), tx));
    });
    press(&mut rt, Key::Text("ordinary text".into()));

    press(&mut rt, Key::Tab);
    assert!(focused(&rt).unwrap().ends_with("/welcome-skip"));
    press(&mut rt, Key::Tab);
    assert!(focused(&rt).unwrap().ends_with("/welcome-next"));
    press(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    for (button, page) in [
        ("welcome-back", Page::Welcome),
        ("welcome-next", Page::Appearance),
    ] {
        for _ in 0..30 {
            rt.frame(1. / 60.);
        }
        click(&mut rt, button);
        assert_eq!(rt.state.welcome, Some(page));
    }
    press(&mut rt, Key::Escape);

    assert!(rt.state.welcome.is_none());
    assert_eq!(rt.state.hosts.len(), 1);
    assert_eq!(rt.state.hosts[0].id, host);
    assert_eq!(rt.state.model().selected.as_deref(), Some("s"));
    assert_eq!(
        rt.state.model().view().unwrap().active_window_id.as_deref(),
        Some("split")
    );
    assert_eq!(rt.state.focused_block().as_deref(), Some("block:b"));
    assert!(Settings::load(&rt.state.settings_path).unwrap().onboarded);
    assert!(
        host_outbox.is_empty(),
        "no attach, session or split requests"
    );
    assert!(
        pty_outbox.is_empty(),
        "no keyboard, mouse or IME terminal input"
    );
}

#[test]
fn welcome_retires_workspace_holds_and_keeps_guide_holds_local() {
    let (mut ws, host_outbox) = tabbed_workspace("split");
    let (terminal, pty_outbox) = flume::unbounded();
    live_terminal(&mut ws, "block:b", &terminal);
    let mut rt = welcome_runtime(ws);
    let a = || Key::Text("a".into());
    native_key(&mut rt, Code::KeyA, a(), true, false);
    assert_pty_key(&pty_outbox, "press");

    open_commands_guide(&mut rt);
    native_key(&mut rt, Code::KeyA, Key::Text("A".into()), false, false);
    assert!(rt.state.forwarded.is_empty());
    assert!(pty_outbox.is_empty());

    native_key(&mut rt, Code::ArrowRight, Key::Right, true, false);
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    native_key(&mut rt, Code::ArrowRight, Key::Right, true, true);
    assert_eq!(rt.state.welcome, Some(Page::Appearance));
    click(&mut rt, "welcome-skip");
    native_key(&mut rt, Code::ArrowRight, Key::Right, true, true);
    assert!(pty_outbox.is_empty());

    open_commands_guide(&mut rt);
    native_key(&mut rt, Code::ArrowRight, Key::Right, true, true);
    assert_eq!(rt.state.welcome, Some(Page::Welcome));
    press(&mut rt, Key::Escape);
    native_key(&mut rt, Code::ArrowRight, Key::Right, false, false);
    assert!(pty_outbox.is_empty());

    for (code, key) in [(Code::KeyA, a()), (Code::ArrowRight, Key::Right)] {
        native_key(&mut rt, code, key.clone(), true, false);
        native_key(&mut rt, code, key, false, false);
        assert_pty_key(&pty_outbox, "press");
        assert_pty_key(&pty_outbox, "release");
    }
    assert!(rt.state.forwarded.is_empty());
    assert!(pty_outbox.is_empty());
    assert!(host_outbox.is_empty());
}

#[test]
fn welcome_held_text_cannot_repeat_into_a_focused_commands_field() {
    let (ws, _) = tabbed_workspace("single");
    let mut rt = welcome_runtime(ws);
    open_commands_guide(&mut rt);
    let key = Key::Text("b".into());
    native_key(&mut rt, Code::KeyB, key.clone(), true, false);
    click(&mut rt, "welcome-skip");

    open_commands(&mut rt);
    native_key(&mut rt, Code::KeyB, key.clone(), true, true);
    assert!(rt.state.panel.as_ref().unwrap().inputs[0].text.is_empty());
    native_key(&mut rt, Code::KeyB, key.clone(), false, false);
    native_key(&mut rt, Code::KeyB, key, true, false);
    assert_eq!(rt.state.panel.as_ref().unwrap().inputs[0].text, "b");
}

#[test]
fn welcome_migration_is_optional_and_copies_the_bundled_prompt_locally() {
    let (mut ws, host_outbox) = tabbed_workspace("split");
    let (terminal, pty_outbox) = flume::unbounded();
    live_terminal(&mut ws, "block:b", &terminal);
    ws.settings.save(&ws.settings_path).unwrap();
    let mut rt = welcome_runtime(ws);
    let clipboard = rune::clipboard::memory();
    clipboard.set_text("prior clipboard text");
    rt.use_clipboard(&clipboard);
    open_commands_guide(&mut rt);
    for _ in 0..3 {
        press(&mut rt, Key::Right);
    }
    assert_eq!(rt.state.welcome, Some(Page::Migration(None)));
    assert!(!has(&rt, "welcome-copy"));
    click(&mut rt, "welcome-next");
    assert_eq!(rt.state.welcome, Some(Page::Finish));
    click(&mut rt, "welcome-back");
    assert_eq!(rt.state.welcome, Some(Page::Migration(None)));
    rt.update(|s, _| {
        s.apply_agent_status(Ok(
            r#"{"harnesses":[{"id":"codex","detected":false}]}"#.into()
        ));
    });

    let profile = rt.state.settings_path.clone();
    let files = || {
        std::fs::read_dir(profile.parent().unwrap())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name(),
                    entry.metadata().unwrap().modified().unwrap(),
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before_files = files();
    let before_profile = std::fs::read(&profile).unwrap();
    let before_cli = rt.state.integrations.ran.clone();
    host_outbox.drain().for_each(drop);
    pty_outbox.drain().for_each(drop);

    click(&mut rt, "welcome-agent-1");
    assert_eq!(rt.state.welcome, Some(Page::Migration(Some(1))));
    assert!(rt.elements().iter().any(|el| {
        !el.exiting
            && el.text.as_deref()
                == Some("Not found on this machine. You can still copy the prompt.")
    }));
    assert_eq!(clipboard.text().unwrap().as_str(), "prior clipboard text");
    click(&mut rt, "welcome-copy");
    assert_eq!(
        clipboard.text().unwrap().as_bytes(),
        include_bytes!("migrate_prompt.md")
    );

    assert_eq!(rt.state.integrations.ran, before_cli);
    assert_eq!(files(), before_files);
    assert_eq!(std::fs::read(&profile).unwrap(), before_profile);
    assert!(host_outbox.is_empty());
    assert!(pty_outbox.is_empty());
}

#[test]
fn welcome_finish_shows_effective_shortcuts_and_can_return_to_migration() {
    use rex_rune::settings::shortcuts::Shortcuts;

    let owner = workspace();
    std::fs::write(
        Shortcuts::path(&owner.settings_path),
        r#"[
          {"keys":"ctrl+shift+p","action":null},
          {"keys":"ctrl+alt+g","action":"client.palette.toggle"},
          {"keys":"ctrl+k","action":null}
        ]"#,
    )
    .unwrap();
    let mut rt = welcome_runtime(relaunch(&owner));
    for _ in 0..4 {
        press(&mut rt, Key::Right);
    }
    assert_eq!(rt.state.welcome, Some(Page::Finish));
    let elements = rt.elements();
    let row_values = |label| {
        let title = elements
            .iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(label))
            .unwrap();
        let prefix = format!("{}/", elements[title.parent.unwrap()].path);
        elements
            .iter()
            .filter(|el| !el.exiting && el.path.starts_with(&prefix))
            .filter_map(|el| el.text.as_deref())
            .collect::<Vec<_>>()
    };
    assert_eq!(row_values("Commands"), ["Commands", "Ctrl", "Alt", "G"]);
    assert_eq!(
        row_values("Switch sessions"),
        ["Switch sessions", "Unbound"]
    );
    click(&mut rt, "welcome-back");
    assert_eq!(rt.state.welcome, Some(Page::Migration(None)));
    assert!(has(&rt, "welcome-agent-1"));
}
