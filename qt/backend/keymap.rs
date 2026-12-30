use anyhow::{Result, bail, ensure};
use rex_rune::{
    connection::{HostModel, keymap::Declaration},
    keymap::{self, Chord, Key, Modifiers, Resolved},
    settings::Settings,
};
use rexrs::api::client::{InspectResponseAction, Keymap};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy)]
enum Arguments {
    None,
    Mode,
    Lines,
    Find,
    TabIndex,
    Session,
    Activity,
}
#[derive(Clone, Copy)]
pub enum Remote {
    Never,
    View { navigation: bool },
}

struct Spec {
    id: &'static str,
    title: &'static str,
    category: &'static str,
    offline: bool,
    repeats: bool,
    arguments: Arguments,
    remote: Remote,
}

const ACTIONS: &[Spec] = &[
    Spec {
        id: "pane.download",
        title: "Download file…",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.server.settings",
        title: "Server settings…",
        category: "Server",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.pair_device",
        title: "Pair device…",
        category: "Server",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.server.stop",
        title: "Stop server…",
        category: "Server",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.server.setup",
        title: "Start personal server…",
        category: "Server",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.insert_path",
        title: "Insert path…",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.go_to_directory",
        title: "Go to directory…",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.sidebar.toggle",
        title: "Toggle sidebar",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::View { navigation: false },
    },
    Spec {
        id: "client.host.switch",
        title: "Switch host",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.host.add",
        title: "Add host…",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.host.edit",
        title: "Edit host…",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.host.remove",
        title: "Remove saved host…",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.tab.switch",
        title: "Switch tab",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.tab.next_global",
        title: "Next tab across sessions",
        category: "Navigate",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.tab.previous_global",
        title: "Previous tab across sessions",
        category: "Navigate",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.tab.next",
        title: "Next tab",
        category: "Navigate",
        offline: false,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::View { navigation: true },
    },
    Spec {
        id: "client.tab.previous",
        title: "Previous tab",
        category: "Navigate",
        offline: false,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::View { navigation: true },
    },
    Spec {
        id: "client.tab.goto",
        title: "Go to tab",
        category: "Navigate",
        offline: false,
        repeats: false,
        arguments: Arguments::TabIndex,
        remote: Remote::View { navigation: true },
    },
    Spec {
        id: "client.history.back",
        title: "Back in history",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.history.forward",
        title: "Forward in history",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "session.next",
        title: "Next session",
        category: "Navigate",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "session.previous",
        title: "Previous session",
        category: "Navigate",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "session.select",
        title: "Show session",
        category: "Navigate",
        offline: false,
        repeats: false,
        arguments: Arguments::Session,
        remote: Remote::View { navigation: true },
    },
    Spec {
        id: "pane.actions",
        title: "Pane actions",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.copy_id",
        title: "Copy pane ID",
        category: "Terminal",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.clear",
        title: "Clear terminal",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.reset",
        title: "Reset terminal",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "session.refresh",
        title: "Refresh sessions",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "session.switch",
        title: "Switch session",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.palette.toggle",
        title: "Commands",
        category: "Application",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.activity",
        title: "Activity",
        category: "Navigate",
        offline: true,
        repeats: false,
        arguments: Arguments::Activity,
        remote: Remote::Never,
    },
    Spec {
        id: "client.settings",
        title: "Settings",
        category: "Application",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.full_screen.toggle",
        title: "Toggle fullscreen",
        category: "Application",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.font.increase",
        title: "Increase terminal font",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.font.decrease",
        title: "Decrease terminal font",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.font.reset",
        title: "Reset terminal font",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.zoom.in",
        title: "Increase interface zoom",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.zoom.out",
        title: "Decrease interface zoom",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.zoom.reset",
        title: "Reset interface zoom",
        category: "Application",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.copy",
        title: "Copy",
        category: "Terminal",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.paste",
        title: "Paste",
        category: "Terminal",
        offline: false,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.select_all",
        title: "Select all terminal text",
        category: "Terminal",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.search",
        title: "Find in terminal",
        category: "Terminal",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.find.next",
        title: "Find next",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::Find,
        remote: Remote::Never,
    },
    Spec {
        id: "client.find.previous",
        title: "Find previous",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::Find,
        remote: Remote::Never,
    },
    Spec {
        id: "client.prompt.previous",
        title: "Previous prompt",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.prompt.next",
        title: "Next prompt",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.scroll",
        title: "Scroll terminal",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::Lines,
        remote: Remote::Never,
    },
    Spec {
        id: "pane.scroll",
        title: "Scroll terminal",
        category: "Terminal",
        offline: true,
        repeats: true,
        arguments: Arguments::Lines,
        remote: Remote::View { navigation: false },
    },
    Spec {
        id: "pane.reconnect",
        title: "Retry terminal connection",
        category: "Terminal",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.mode.enter",
        title: "Enter key mode",
        category: "Shortcuts",
        offline: true,
        repeats: false,
        arguments: Arguments::Mode,
        remote: Remote::Never,
    },
    Spec {
        id: "client.mode.exit",
        title: "Leave key mode",
        category: "Shortcuts",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
    Spec {
        id: "client.mode.exit_all",
        title: "Leave all key modes",
        category: "Shortcuts",
        offline: true,
        repeats: false,
        arguments: Arguments::None,
        remote: Remote::Never,
    },
];

fn schema(arguments: Arguments) -> Option<Value> {
    static ACTIVITY: OnceLock<Value> = OnceLock::new();
    static TAB_INDEX: OnceLock<Value> = OnceLock::new();
    static SESSION: OnceLock<Value> = OnceLock::new();
    static FIND: OnceLock<Value> = OnceLock::new();
    static MODE: OnceLock<Value> = OnceLock::new();
    static LINES: OnceLock<Value> = OnceLock::new();
    match arguments {
        Arguments::Activity => Some(
            ACTIVITY
                .get_or_init(|| json!({"type":"object","properties":{"view":{"enum":["priority","session"]}},"additionalProperties":false}))
                .clone(),
        ),
        Arguments::TabIndex => Some(
            TAB_INDEX
                .get_or_init(|| json!({"type":"object","properties":{"index":{"type":"integer","minimum":-1}},"required":["index"],"additionalProperties":false}))
                .clone(),
        ),
        Arguments::Session => Some(
            SESSION
                .get_or_init(|| json!({"type":"object","properties":{"session_id":{"type":"string","minLength":1},"window_id":{"type":"string","minLength":1}},"required":["session_id"],"additionalProperties":false}))
                .clone(),
        ),
        Arguments::None => None,
        Arguments::Find => Some(
            FIND
                .get_or_init(|| json!({"type":"object","properties":{"when":{"enum":["searching"]}},"additionalProperties":false}))
                .clone(),
        ),
        Arguments::Mode => Some(
            MODE
                .get_or_init(|| json!({"type":"object","properties":{"name":{"type":"string"},"once":{"type":"boolean"}},"required":["name"],"additionalProperties":false}))
                .clone(),
        ),
        Arguments::Lines => Some(
            LINES
                .get_or_init(|| json!({"type":"object","properties":{"lines":{"type":"integer"}},"required":["lines"],"additionalProperties":false}))
                .clone(),
        ),
    }
}

pub fn requires_person(id: &str) -> bool {
    matches!(
        id,
        "pane.insert_path"
            | "pane.go_to_directory"
            | "pane.download"
            | "client.pair_device"
            | "client.server.stop"
            | "client.server.setup"
    )
}

pub fn remote(id: &str) -> Remote {
    match id {
        "pane.focus" => Remote::View { navigation: true },
        "pane.zoom" => Remote::View { navigation: false },
        _ => ACTIONS
            .iter()
            .find(|s| s.id == id)
            .map_or(Remote::Never, |s| s.remote),
    }
}

pub fn validate(id: &str, args: &Value) -> Result<()> {
    if crate::workspace::known(id) {
        return crate::workspace::validate(id, args);
    }
    let spec = ACTIONS
        .iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| anyhow::anyhow!("unknown client action: {id}"))?;
    match spec.arguments {
        Arguments::Activity => ensure!(
            args.is_null()
                || args.as_object().is_some_and(|o| o.is_empty()
                    || o.len() == 1
                        && o.get("view")
                            .is_some_and(|v| v == "priority" || v == "session")),
            "invalid activity view"
        ),
        Arguments::TabIndex => ensure!(
            args.as_object().is_some_and(|o| o.len() == 1)
                && args["index"].as_i64().is_some_and(|n| n == -1 || n > 0),
            "tab index must be positive or -1 for the last tab"
        ),
        Arguments::Session => ensure!(
            args.as_object()
                .is_some_and(|o| o.keys().all(|k| k == "session_id" || k == "window_id"))
                && args["session_id"].as_str().is_some_and(|s| !s.is_empty())
                && args
                    .as_object()
                    .and_then(|o| o.get("window_id"))
                    .is_none_or(|id| id.as_str().is_some_and(|s| !s.is_empty())),
            "invalid session target"
        ),
        Arguments::None => ensure!(
            args.is_null() || args.as_object().is_some_and(|o| o.is_empty()),
            "action takes no arguments"
        ),
        Arguments::Find => ensure!(
            args.is_null()
                || args.as_object().is_some_and(|o| o.is_empty()
                    || o.len() == 1 && o.get("when").is_some_and(|w| w == "searching")),
            "invalid find condition"
        ),
        Arguments::Mode => {
            ensure!(
                args["name"].as_str().is_some_and(|name| !name.is_empty()),
                "mode requires a name"
            );
            ensure!(
                args["once"].is_null() || args["once"].is_boolean(),
                "once must be a boolean"
            );
            ensure!(
                args.as_object()
                    .is_some_and(|o| o.keys().all(|k| k == "name" || k == "once")),
                "unknown mode argument"
            );
        }
        Arguments::Lines => {
            ensure!(
                args["lines"]
                    .as_i64()
                    .is_some_and(|n| id != "pane.scroll" || i32::try_from(n).is_ok()),
                "scroll requires a whole line count"
            );
            ensure!(
                args.as_object().is_some_and(|o| o.len() == 1),
                "unknown scroll argument"
            );
        }
    }
    Ok(())
}

pub fn known(id: &str) -> bool {
    ACTIONS.iter().any(|spec| spec.id == id) || crate::workspace::known(id)
}

fn declarations() -> Vec<InspectResponseAction> {
    ACTIONS
        .iter()
        .map(|spec| {
            let mut action = InspectResponseAction::new(spec.id);
            action.title = Some(spec.title.into());
            action.category = Some(spec.category.into());
            action.kind = Some("client".into());
            action.args = schema(spec.arguments);
            action.repeats = Some(spec.repeats);
            if matches!(spec.remote, Remote::Never) { action.description = Some("Not available remotely. Only the person at this computer can run this action.".into()); }
            action
        })
        .chain(
            crate::workspace::ACTIONS
                .iter()
                .map(|(id, title, category)| {
                    let mut action = InspectResponseAction::new(*id);
                    action.title = Some((*title).into());
                    action.category = Some((*category).into());
                    action.kind = Some("client".into());
                    action.args = crate::workspace::schema(id);
                    if matches!(remote(id), Remote::Never) { action.description = Some("Not available remotely. Only the person at this computer can run this action.".into()); }
                    action.repeats = Some(matches!(
                        *id,
                        "pane.focus" | "pane.focus_next" | "pane.focus_previous" | "pane.resize"
                    ));
                    action
                }),
        )
        .collect()
}

pub fn declaration(settings: &Settings, generation: u64) -> Declaration {
    let mut defaults = keymap::defaults();
    defaults.bindings.retain(|binding| known(&binding.action));
    let mut request = Keymap::new();
    request.actions = declarations();
    request.defaults = vec![defaults];
    request.overrides = vec![
        settings.shortcut_file.overrides.layer.clone(),
        settings.recorded_shortcuts.layer(),
    ];
    Declaration {
        generation,
        request,
        overrides: settings.shortcut_file.overrides.clone(),
    }
}

fn local_map(settings: &Settings) -> Resolved {
    let declared = declaration(settings, 0);
    keymap::resolve_all(
        &declared.request.defaults,
        &[
            &settings.shortcut_file.overrides,
            &settings.recorded_shortcuts.overrides(),
        ],
        &declared.request.actions,
    )
}

fn chord_value(chord: &Chord) -> Value {
    let mut char_buf = [0u8; 4];
    let (kind, key): (&str, &str) = match chord.key {
        Key::Character(c) => ("character", c.encode_utf8(&mut char_buf)),
        Key::Named(name) => ("named", name),
        Key::Physical(name) => ("physical", name),
    };
    json!({"kind":kind,"key":key,"label":chord.label(),"ctrl":chord.modifiers.ctrl,"alt":chord.modifiers.alt,
        "shift":chord.modifiers.shift,"super":chord.modifiers.logo})
}

pub fn state(model: &HostModel, settings: &Settings, generation: u64) -> Value {
    let fallback;
    let snapshot = model
        .keymap
        .as_ref()
        .filter(|s| model.connected && s.generation == generation);
    let map = match snapshot {
        Some(snapshot) => &snapshot.resolved,
        None => {
            fallback = local_map(settings);
            &fallback
        }
    };
    let terminal = model.focused().and_then(|id| model.terminals.get(id));
    let (has_frame, active_search) = terminal.map_or((false, false), |connection| {
        let guard = connection.model.lock().expect("terminal model");
        let has_frame = guard.frame.is_some();
        let active_search = guard
            .frame
            .as_ref()
            .and_then(|frame| frame.search.as_ref())
            .is_some_and(|search| search.total > 0);
        (has_frame, active_search)
    });
    let mut binding_hints = Vec::with_capacity(map.bindings.len());
    let mut first_hint: HashMap<&str, usize> = HashMap::with_capacity(map.bindings.len());
    for (index, b) in map.bindings.iter().enumerate() {
        let display = b
            .chords
            .as_deref()
            .map_or_else(|| keymap::display(&b.binding.keys), keymap::display_chords);
        if b.binding.mode.is_none() {
            first_hint.entry(b.binding.action.as_str()).or_insert(index);
        }
        binding_hints.push(display);
    }
    let hint = |id: &str| {
        first_hint
            .get(id)
            .map_or("", |&index| binding_hints[index].as_str())
    };
    let server_action_count = snapshot.map_or(0, |s| s.reply.actions.len());
    let mut actions =
        Vec::with_capacity(ACTIONS.len() + crate::workspace::ACTIONS.len() + server_action_count);
    for spec in ACTIONS {
        actions.push(json!({"id":spec.id,"title":spec.title,"category":spec.category,"kind":"client",
            "hint":hint(spec.id),"global":matches!(spec.id,"client.palette.toggle"|"client.settings") || matches!(spec.arguments, Arguments::Find),
            "context":if matches!(spec.arguments, Arguments::Find) { "search" } else { "" },"args":schema(spec.arguments),"repeats":spec.repeats,
            "enabled":if matches!(spec.id, "client.find.next" | "client.find.previous") { active_search }
                else if spec.id == "pane.reconnect" { terminal.is_some() }
                else if spec.category == "Terminal" { has_frame && (spec.offline || model.connected) }
                else { spec.offline || model.connected },
            "remote":match spec.remote { Remote::Never => "never", Remote::View { .. } => "view" }}));
    }
    for &(id, title, category) in crate::workspace::ACTIONS {
        let available = match id {
            "session.new" => true,
            "session.rename" | "session.close" | "client.tab.new" => model.selected.is_some(),
            "pane.move_to_new_tab" => false,
            id if id.starts_with("pane.") => terminal.is_some(),
            _ => model.window().is_some(),
        };
        actions.push(json!({"id":id,"title":title,"category":category,"kind":"client","handler":"workspace","hint":hint(id),
            "args":crate::workspace::schema(id),"enabled":(model.connected || id == "client.tab.mute") && available,"remote": match remote(id) { Remote::Never => "never", Remote::View { .. } => "view" },
            "repeats":matches!(id,"pane.focus"|"pane.focus_next"|"pane.focus_previous"|"pane.resize")}));
    }
    if let Some(snapshot) = snapshot {
        for a in snapshot
            .reply
            .actions
            .iter()
            .filter(|a| a.kind.as_deref() != Some("client"))
        {
            actions.push(json!({"id":a.name,"title":a.title.as_deref().unwrap_or(&a.name),"category":a.category.as_deref().unwrap_or("Server"),
                "kind":"server","hint":hint(&a.name),"args":a.args,"repeats":a.repeats.unwrap_or(false),"enabled":model.connected,"remote":"never"}));
        }
    }
    let mut bindings = Vec::with_capacity(map.bindings.len());
    for (b, display) in map.bindings.iter().zip(binding_hints) {
        let mut binding = serde_json::to_value(&b.binding).expect("binding JSON");
        binding["hint"] = Value::String(display);
        binding["chords"] = b.chords.as_ref().map_or(Value::Null, |chords| {
            Value::Array(chords.iter().map(chord_value).collect())
        });
        bindings.push(binding);
    }
    if let Some(snapshot) = snapshot {
        const ESCAPE: Chord = Chord {
            modifiers: Modifiers {
                ctrl: false,
                alt: false,
                shift: false,
                logo: false,
            },
            key: Key::Named("escape"),
        };
        let escape_value = (!snapshot.reply.modes.is_empty()).then(|| chord_value(&ESCAPE));
        for mode in &snapshot.reply.modes {
            for keys in mode.blocked.iter().flatten() {
                if let Ok(chords) = keymap::parse_keys(keys) {
                    bindings.push(
                        json!({"action":"client.mode.block","mode":mode.name,"keys":keys,
                        "chords":chords.iter().map(chord_value).collect::<Vec<_>>() }),
                    );
                }
            }
            bindings.push(json!({"action":"client.mode.exit","mode":mode.name,"keys":["escape"],"chords":[escape_value.clone().expect("non-empty modes")]}));
        }
    }
    json!({"generation":generation,"revision":model.keymap_revision,"actions":actions,"bindings":bindings,
        "modes":snapshot.map(|s| &s.reply.modes),"diagnostics":map.diagnostics,"problem":model.keymap_error,
        "path":settings.shortcut_file.path,"recorded":settings.recorded_shortcuts.changes().iter().map(|change| {
            let mut row = serde_json::to_value(change).expect("shortcut JSON");
            row["hint"] = json!(keymap::display(&change.keys)); row
        }).collect::<Vec<_>>()})
}

pub fn record(
    settings: &mut Settings,
    action: &str,
    keys: Vec<String>,
    args: Option<Value>,
    mode: Option<String>,
    operation: &str,
    server_actions: &[InspectResponseAction],
) -> Result<()> {
    if known(action) {
        validate(action, args.as_ref().unwrap_or(&Value::Null))?;
    } else {
        ensure!(
            server_actions
                .iter()
                .any(|a| a.name == action && a.kind.as_deref() != Some("client")),
            "unknown server action"
        );
        ensure!(
            args.as_ref().is_none_or(|a| a.is_null() || a.is_object()),
            "action arguments must be an object"
        );
    }
    let keys = keymap::parse_keys(&keys)?
        .iter()
        .map(Chord::spelling)
        .collect::<Vec<_>>();
    ensure!(!keys.is_empty(), "record at least one chord");
    if operation == "bind" && !known(action) {
        let mut candidate = rex_rune::settings::recorded::Recorded::default();
        candidate.bind(keys.clone(), action, args.clone(), mode.clone());
        let layer = candidate.overrides();
        let resolved = keymap::resolve_all(&[], &[&layer], server_actions);
        ensure!(
            resolved.bindings.iter().any(|b| b.binding.action == action),
            "server action arguments are not valid for this binding"
        );
    }
    match operation {
        "bind" => settings.recorded_shortcuts.bind(keys, action, args, mode),
        "remove" => settings.recorded_shortcuts.remove(keys, action, args, mode),
        "restore" => {
            settings
                .recorded_shortcuts
                .restore(&keys, action, mode.as_deref());
            settings
                .recorded_shortcuts
                .unbind(&keys, action, args.as_ref(), mode.as_deref());
        }
        _ => bail!("unknown shortcut operation"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rex_rune::connection::keymap::Snapshot;
    use rexrs::api::client::{Binding, KeymapResponse};
    use std::sync::Arc;

    #[test]
    fn state_indexes_first_non_mode_hint_and_preserves_unknown_wire_spellings() {
        let reply = KeymapResponse {
            bindings: vec![
                Binding::new(["left"], "client.settings").mode("resize"),
                Binding::new(["ctrl+k"], "client.settings"),
                Binding::new(["ctrl+,"], "client.settings"),
                Binding::new(["ctrl+FutureKey"], "client.palette.toggle"),
            ],
            ..Default::default()
        };
        let model = HostModel {
            connected: true,
            keymap: Some(Arc::new(Snapshot {
                generation: 3,
                resolved: Resolved::from_server(&reply, &Default::default()),
                reply,
            })),
            ..Default::default()
        };
        let value = state(&model, &Settings::default(), 3);
        let action_hint = |id: &str| {
            value["actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap()["hint"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(action_hint("client.settings"), "Ctrl K");
        assert_eq!(action_hint("client.palette.toggle"), "ctrl+FutureKey");
        let bindings = value["bindings"].as_array().unwrap();
        assert_eq!(bindings[0]["hint"], "Left");
        assert_eq!(bindings[1]["hint"], "Ctrl K");
        assert_eq!(bindings[1]["chords"][0]["label"], "Ctrl K");
        assert_eq!(bindings[3]["hint"], "ctrl+FutureKey");
        assert!(bindings[3]["chords"].is_null());
    }
}
