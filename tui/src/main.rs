mod attention;
mod attention_notifications;
mod cli;
mod close;
mod copy_mode;
mod input_prompt;
mod mouse;
mod pane_links;
mod platform;
mod selection;
mod settings;
mod style;
mod ui;

use anyhow::{Context, Result, bail};
use close::{CloseDialog, CloseTarget};
use copy_mode::{CopyMode, Step};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use input_prompt::{Edit, InputPrompt, RenameTarget};
use mouse::{
    Choice, DividerDrag, Focus, FocusStatus, MenuAction, Pointer, PointerAction, TabAction,
    TabChoice, TabMenu, TabStatus,
};
use serde_json::{Value, json};
use settings::{Action, PaneDefaultColors, Settings, StartupFocus};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Inbox {
    state: Option<Value>,
    problem: Option<String>,
    rejected_request: Option<(u64, String)>,
    closed: bool,
}

struct Backend {
    child: Child,
    input: Option<ChildStdin>,
    inbox: Arc<Mutex<Inbox>>,
}

impl Backend {
    fn start(executable: PathBuf, profile: PathBuf, ansi_palette: bool) -> Result<Self> {
        let mut child = Command::new(&executable)
            .env("REX_BACKEND_COLOR_ROLES", "1")
            .env(
                "REX_BACKEND_ANSI_ROLES",
                if ansi_palette { "1" } else { "0" },
            )
            .arg("--config")
            .arg(profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("start {}", executable.display()))?;
        let input = child.stdin.take().context("backend stdin")?;
        let output = child.stdout.take().context("backend stdout")?;
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let sender = Arc::clone(&inbox);
        std::thread::spawn(move || {
            // Read bytes, not `String`s: a line that is not UTF-8 is skipped like any other
            // line that is not a message, instead of ending the stream and the session.
            let mut reader = BufReader::new(output);
            let mut line = Vec::new();
            loop {
                line.clear();
                if !matches!(reader.read_until(b'\n', &mut line), Ok(read) if read > 0) {
                    break;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                if value["type"] == "state" {
                    let previous = sender.lock().unwrap().state.replace(value);
                    drop(previous);
                    continue;
                }
                let mut slot = sender.lock().unwrap();
                match value["type"].as_str() {
                    Some("hello") if value["version"] != 3 => {
                        slot.problem = Some("Unsupported Rex backend protocol".into());
                        break;
                    }
                    Some("error") => {
                        let message = text(&value, "message").to_owned();
                        if let Some(request_id) = value["request_id"].as_u64() {
                            slot.rejected_request = Some((request_id, message.clone()));
                        }
                        slot.problem = Some(message);
                    }
                    Some("notice") => slot.problem = Some(text(&value, "message").into()),
                    _ => {}
                }
            }
            sender.lock().unwrap().closed = true;
        });
        Ok(Self {
            child,
            input: Some(input),
            inbox,
        })
    }

    fn send(&mut self, mut message: Value) -> Result<()> {
        message["version"] = json!(3);
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        let written = match self.input.as_mut() {
            Some(input) => input.write_all(&bytes).and_then(|()| input.flush()),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        };
        written.map_err(|error| self.write_failed(error))
    }

    /// A write fails because the backend is gone. Say why it went, in its own words if it
    /// gave any, instead of the bare `Broken pipe` the write reports.
    fn write_failed(&self, error: std::io::Error) -> anyhow::Error {
        let problem = self.inbox.lock().map(|inbox| inbox.problem.clone());
        match problem {
            Ok(Some(problem)) if !problem.is_empty() => anyhow::anyhow!("{problem}"),
            _ => anyhow::Error::new(error).context("Rex backend input is closed"),
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        stop_child(
            &mut self.child,
            self.input.take(),
            b"{\"op\":\"shutdown\",\"version\":3}\n".to_vec(),
            Duration::from_secs(5),
        );
    }
}

/// Ask the backend to stop, as its protocol provides, so it saves its settings and ends its
/// host connections, SSH tunnels and downloads. A kill would skip all of it. Closing stdin
/// ends it too if the request cannot be written. The write happens off this thread: a
/// backend that has stopped reading with a full pipe would block it forever, and the grace
/// period below, then the kill, is what ends such a backend.
fn stop_child(child: &mut Child, input: Option<ChildStdin>, request: Vec<u8>, grace: Duration) {
    if let Some(mut input) = input {
        std::thread::spawn(move || {
            let _ = input.write_all(&request).and_then(|()| input.flush());
            drop(input);
        });
    }
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Ok(Some(_)) | Err(_) => return,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn targeted(state: &Value, op: &str) -> Value {
    json!({
        "op": op, "host": state["host"], "epoch": state["epoch"],
        "session": state["session"], "window": state["window"], "pane": state["pane"]
    })
}

fn create_workspace_item(state: &Value, action: Action) -> Result<Value, &'static str> {
    if state["hosts"]["pending"] == true {
        return Err("Wait for the workspace to open");
    }
    if state["connected"] != true {
        return Err("Connect to a host first");
    }
    let (action, args) = match action {
        Action::NewSession => ("session.new", json!({})),
        Action::NewTab if state["session"].is_string() => ("client.tab.new", json!({})),
        Action::NewTab => return Err("Open a session before creating a tab"),
        Action::SplitRight if state["pane"].is_string() => {
            ("pane.split", json!({"direction": "right"}))
        }
        Action::SplitDown if state["pane"].is_string() => {
            ("pane.split", json!({"direction": "down"}))
        }
        _ => return Err("Select a shell pane to split"),
    };
    let mut request = targeted(state, "workspace");
    request["action"] = json!(action);
    request["args"] = args;
    Ok(request)
}

fn move_active_tab(state: &Value, action: Action) -> Option<Value> {
    if state["connected"] != true
        || state["hosts"]["pending"] == true
        || !state["session"].is_string()
        || !state["window"].is_string()
    {
        return None;
    }
    let tabs = items(&state["windows"]);
    let active = tabs.iter().position(|tab| tab["id"] == state["window"])?;
    let direction = match action {
        Action::MoveTabLeft if active > 0 => "left",
        Action::MoveTabRight if active + 1 < tabs.len() => "right",
        _ => return None,
    };
    let mut request = targeted(state, "workspace");
    request["action"] = json!("client.tab.move");
    request["args"] = json!({"direction": direction});
    Some(request)
}

fn scroll_active_pane(state: &Value, action: Action) -> Option<Value> {
    if state["connected"] != true
        || state["hosts"]["pending"] == true
        || state["terminal"]["connected"] != true
        || !state["pane"].is_string()
    {
        return None;
    }
    match action {
        Action::JumpToLiveOutput => Some(targeted(state, "bottom")),
        Action::ScrollUp | Action::ScrollDown => {
            let mut request = targeted(state, "scroll");
            request["lines"] = json!(if action == Action::ScrollUp { -3 } else { 3 });
            Some(request)
        }
        _ => None,
    }
}

fn prompt_jump(state: &Value, action: Action) -> Option<Value> {
    let mut request = scroll_active_pane(state, Action::ScrollUp)?;
    request["op"] = json!("prompt_step");
    request["older"] = json!(action == Action::PreviousPrompt);
    request.as_object_mut()?.remove("lines");
    Some(request)
}

fn resize_split(state: &Value, action: Action, kind: KeyEventKind) -> Option<Value> {
    if kind == KeyEventKind::Release
        || state["connected"] != true
        || state["hosts"]["pending"] == true
        || !state["pane"].is_string()
        || items(&state["dividers"]).is_empty()
    {
        return None;
    }
    let direction = match action {
        Action::ResizeLeft => "left",
        Action::ResizeRight => "right",
        Action::ResizeUp => "up",
        Action::ResizeDown => "down",
        _ => return None,
    };
    let mut request = targeted(state, "workspace");
    request["action"] = json!("pane.resize");
    request["args"] = json!({"direction": direction, "amount": 5});
    Some(request)
}

/// Whether the key match in `run` handles `action` itself. Otherwise the key that asked for it
/// goes on to the sidebar or the shell, which the Enter that picks a command must never do.
fn runs_as_command(action: Action, sidebar: bool) -> bool {
    match action {
        Action::FilterSidebar | Action::MoveSidebarUp | Action::MoveSidebarDown => sidebar,
        Action::OpenLinks => platform::LINKS_SUPPORTED,
        _ => true,
    }
}

fn consume_modal_key(keys: &mut HashSet<KeyCode>, key: KeyEvent, modal: bool) -> bool {
    match key.kind {
        KeyEventKind::Press | KeyEventKind::Repeat if modal => {
            keys.insert(key.code);
            true
        }
        KeyEventKind::Press => {
            keys.remove(&key.code);
            false
        }
        KeyEventKind::Repeat => keys.contains(&key.code),
        KeyEventKind::Release => keys.remove(&key.code) || modal,
    }
}

fn terminal_key(event: KeyEvent) -> Option<Value> {
    use KeyCode::*;
    let name = match event.code {
        Char(' ') => "space".into(),
        Char(c) if c.is_ascii_alphabetic() => format!("key_{}", c.to_ascii_lowercase()),
        Char(c) if c.is_ascii_digit() => format!("digit_{c}"),
        Char('-' | '_') => "minus".into(),
        Char('=' | '+') => "equal".into(),
        Char('[' | '{') => "bracket_left".into(),
        Char(']' | '}') => "bracket_right".into(),
        Char('\\' | '|') => "backslash".into(),
        Char(';' | ':') => "semicolon".into(),
        Char('\'' | '"') => "quote".into(),
        Char(',' | '<') => "comma".into(),
        Char('.' | '>') => "period".into(),
        Char('/' | '?') => "slash".into(),
        Char('`' | '~') => "backquote".into(),
        Char(c) if "!@#$%^&*()".contains(c) => format!(
            "digit_{}",
            ("1234567890".as_bytes()["!@#$%^&*()".find(c)?]) as char
        ),
        Char(_) => "unidentified".into(),
        F(n) => format!("f{n}"),
        Enter => "enter".into(),
        Tab | BackTab => "tab".into(),
        Backspace => "backspace".into(),
        Delete => "delete".into(),
        Insert => "insert".into(),
        Esc => "escape".into(),
        Left => "arrow_left".into(),
        Right => "arrow_right".into(),
        Up => "arrow_up".into(),
        Down => "arrow_down".into(),
        Home => "home".into(),
        End => "end".into(),
        PageUp => "page_up".into(),
        PageDown => "page_down".into(),
        _ => return None,
    };
    let modifiers = event.modifiers;
    let typed = if modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER)
        || event.kind == KeyEventKind::Release
    {
        String::new()
    } else {
        match event.code {
            Char(c) => c.to_string(),
            Enter => "\n".into(),
            Tab | BackTab => "\t".into(),
            _ => String::new(),
        }
    };
    let mods = [
        (KeyModifiers::SHIFT, "shift"),
        (KeyModifiers::CONTROL, "ctrl"),
        (KeyModifiers::ALT, "alt"),
        (KeyModifiers::SUPER, "super"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| modifiers.contains(flag).then_some(name))
    .collect::<Vec<_>>()
    .join("+");
    Some(json!({
        "key": name, "mods": mods, "text": typed,
        "consumed_mods": if modifiers.contains(KeyModifiers::SHIFT) && matches!(event.code, Char(c) if c != ' ') { "shift" } else { "" },
        "unshifted_codepoint": match event.code { Char(c) => c.to_ascii_lowercase() as u32, _ => 0 },
        "action": match event.kind { KeyEventKind::Press => "press", KeyEventKind::Repeat => "repeat", KeyEventKind::Release => "release" },
        "composing": false,
    }))
}

fn edit_settings(terminal: &mut ratatui::DefaultTerminal, path: &Path) -> Result<Result<()>> {
    use crossterm::{
        cursor::Show,
        event::{DisableBracketedPaste, EnableBracketedPaste},
        execute,
        terminal::{EnterAlternateScreen, enable_raw_mode},
    };

    let mut editor = match settings::editor(path) {
        Ok(editor) => editor,
        Err(error) => return Ok(Err(error)),
    };
    execute!(std::io::stdout(), DisableBracketedPaste, Show)?;
    ratatui::try_restore()?;
    let result = editor
        .status()
        .context("Run the settings editor")
        .and_then(|status| {
            anyhow::ensure!(status.success(), "Settings editor exited with {status}");
            Ok(())
        });

    enable_raw_mode()?;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste
    )?;
    terminal.clear()?;
    Ok(result)
}

fn reload_settings(screen: &mut ui::Screen, path: &Path) -> String {
    match Settings::load(path) {
        Ok(settings) => {
            screen.settings = settings;
            String::new()
        }
        Err(error) => format!("{error:#}"),
    }
}

fn focus_pane(
    state: &Value,
    screen: &mut ui::Screen,
    backend: &mut Backend,
    request_id: &mut u64,
    target: mouse::Target,
) -> Result<Option<Focus>> {
    if target.selected(state) {
        screen.sidebar = false;
        return Ok(None);
    }
    *request_id = request_id.wrapping_add(1);
    let (focus, request) = Focus::start(target, *request_id);
    backend.send(request)?;
    Ok(Some(focus))
}

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    backend: &mut Backend,
    settings_path: &Path,
    settings: Settings,
) -> Result<()> {
    let mut focus_terminal_on_attach = matches!(settings.startup_focus, StartupFocus::Terminal);
    let mut screen = ui::Screen::default();
    screen.ansi_palette_started = settings.panes.ansi_palette == PaneDefaultColors::Terminal;
    screen.settings = settings;
    let mut state = Value::Null;
    let mut problem = String::new();
    let mut sizes = HashMap::new();
    let mut resize_scope: Option<(String, Option<u64>, String, String)> = None;
    let mut last_claim = None;
    let mut close_dialog: Option<CloseDialog> = None;
    let mut request_id = 0u64;
    let mut modal_keys = HashSet::new();
    let mut mouse_capture = selection::MouseCapture::default();
    let mut pointer = Pointer::default();
    let mut pending_focus: Option<Focus> = None;
    let mut link_picker: Option<pane_links::Picker> = None;
    let mut link_click = pane_links::LinkClick::default();
    let mut link_opener = platform::LinkOpener::default();
    let foot = std::env::var("TERM")
        .is_ok_and(|term| matches!(term.as_str(), "foot" | "foot-extra" | "foot-direct"));
    let mut notifications = attention_notifications::Notifications::default();
    let mut notifications_enabled = false;
    loop {
        mouse_capture.set(screen.settings.mouse_selection)?;
        let (update, message, rejection, closed) = {
            let mut inbox = backend.inbox.lock().unwrap();
            (
                inbox.state.take(),
                inbox.problem.take(),
                inbox.rejected_request.take(),
                inbox.closed,
            )
        };
        let updated = update.is_some();
        let changed = updated || message.is_some();
        if let Some(update) = update {
            state = update;
            if let Some(prompt) = &mut screen.prompt {
                prompt.observe(&state);
            }
            if focus_terminal_on_attach && state["terminal"]["connected"] == true {
                screen.sidebar = false;
                focus_terminal_on_attach = false;
            }
        }
        if let Some(message) = message {
            problem = message;
        }
        if let (Some((id, message)), Some(prompt)) = (&rejection, &mut screen.prompt) {
            prompt.reject(*id, message);
        }
        let rejected_request = rejection.map(|(id, _)| id);
        if closed {
            bail!(
                "{}",
                if problem.is_empty() {
                    "Rex backend exited"
                } else {
                    &problem
                }
            );
        }
        let enabled = foot && screen.settings.attention_notifications;
        let notification_setting_changed = enabled != notifications_enabled;
        if notification_setting_changed {
            notifications.clear();
            notifications_enabled = enabled;
        }
        if enabled && (updated || notification_setting_changed) {
            let _ = notifications.observe(&state, &mut std::io::stdout());
        }
        if let Some(focus) = &pending_focus {
            match focus.status(&state, rejected_request) {
                FocusStatus::Pending => {}
                FocusStatus::Selected => {
                    pending_focus = None;
                    screen.stop_filter();
                    screen.sidebar = false;
                    problem.clear();
                    screen.dirty = true;
                }
                FocusStatus::Rejected => {
                    pending_focus = None;
                    problem = "The pane could not be focused".into();
                    screen.dirty = true;
                }
            }
        }
        let pointer_enabled = screen.settings.mouse_actions
            && !screen.settings_open
            && screen.prompt.is_none()
            && link_picker.is_none()
            && close_dialog.is_none();
        if screen
            .divider_drag
            .as_ref()
            .is_some_and(|drag| !pointer_enabled || !drag.valid(&state))
        {
            screen.divider_drag = None;
            screen.dirty = true;
        }
        if screen
            .tab_menu
            .as_ref()
            .is_some_and(|menu| !pointer_enabled || matches!(menu.status(&state), TabStatus::Gone))
        {
            screen.tab_menu = None;
            screen.dirty = true;
        }
        if !pointer_enabled {
            pointer.cancel();
            screen.cancel_sidebar_mouse();
        }
        if close_dialog
            .as_ref()
            .is_some_and(|dialog| !dialog.active(&state, rejected_request))
        {
            close_dialog = None;
            screen.dirty = true;
        }
        if let Some(request) = close_dialog
            .as_mut()
            .and_then(|dialog| dialog.cancel(&state))
        {
            backend.send(request)?;
            screen.dirty = true;
        }
        if link_opener.reap() {
            problem = "The desktop link opener failed".into();
            screen.dirty = true;
        }
        if changed || screen.dirty {
            let no_color = crossterm::style::Colored::ansi_color_disabled_memoized();
            if no_color {
                // Without theme colors, selection falls back to reverse video.
                screen.settings.chrome = Default::default();
            }
            screen.modal = close_dialog.is_some() || link_picker.is_some();
            terminal.draw(|frame| {
                screen.draw(frame, &state, &problem, settings_path);
                if let Some(dialog) = &close_dialog {
                    dialog.draw(frame, &state, screen.settings.chrome);
                }
                if let Some(picker) = &link_picker {
                    picker.draw(frame, screen.settings.chrome);
                }
                if no_color {
                    style::strip_colors(frame.buffer_mut());
                }
            })?;
            screen.dirty = false;
        }
        if screen.pane_menu.as_ref().is_some_and(|menu| {
            !pointer_enabled || !menu.target.visible(&state, &screen.pane_grids)
        }) {
            screen.pane_menu = None;
            screen.dirty = true;
        }
        let selection_enabled = screen.settings.mouse_selection
            && !screen.settings_open
            && screen.prompt.is_none()
            && link_picker.is_none()
            && close_dialog.is_none();
        if !selection_enabled || pending_focus.is_some() || screen.filtering() {
            link_click.cancel();
        }
        if let Some(request) =
            screen
                .selection
                .reconcile(&state, &screen.pane_grids, selection_enabled)
        {
            backend.send(request)?;
            screen.dirty = true;
        }
        if screen
            .copy_mode
            .as_ref()
            .is_some_and(|mode| !mode.active(&state, &screen.pane_grids))
            && let Some(mode) = screen.copy_mode.take()
        {
            backend.send(mode.clear(&mut screen.selection))?;
            screen.dirty = true;
        }
        if let Some(result) = screen
            .copy_mode
            .as_ref()
            .and_then(|mode| mode.copied(&state))
            && let Some(mode) = screen.copy_mode.take()
        {
            problem = match result {
                Ok(text) => {
                    selection::write_clipboard(&mut std::io::stdout(), text)?;
                    String::new()
                }
                Err(message) => message.into(),
            };
            backend.send(mode.clear(&mut screen.selection))?;
            screen.dirty = true;
        }
        if let Some(result) = screen.selection.take_copy(&state) {
            problem = match result {
                Ok(text) => {
                    selection::write_clipboard(&mut std::io::stdout(), text)?;
                    String::new()
                }
                Err(message) => message.into(),
            };
            screen.dirty = true;
        }
        if state["hosts"]["pending"] != true {
            let scope = (
                text(&state, "host"),
                state["epoch"].as_u64(),
                text(&state, "session"),
                text(&state, "window"),
            );
            if resize_scope
                .as_ref()
                .is_none_or(|old| (old.0.as_str(), old.1, old.2.as_str(), old.3.as_str()) != scope)
            {
                sizes.clear();
                resize_scope = Some((
                    scope.0.to_owned(),
                    scope.1,
                    scope.2.to_owned(),
                    scope.3.to_owned(),
                ));
            }
            if !screen.sidebar
                && !screen.settings_open
                && screen.prompt.is_none()
                && state["terminal"]["connected"] == true
                && state["terminal"]["owner"] != true
            {
                let claim = (scope.0.to_owned(), scope.1, text(&state, "pane").to_owned());
                if last_claim.as_ref() != Some(&claim) {
                    backend.send(targeted(&state, "claim"))?;
                    last_claim = Some(claim);
                }
            } else {
                last_claim = None;
            }
            sizes.retain(|pane, _| screen.pane_sizes.iter().any(|(id, _, _)| id == pane));
            for (pane, cols, rows) in &screen.pane_sizes {
                if sizes.get(pane) != Some(&(*cols, *rows)) {
                    let mut request = targeted(&state, "resize");
                    request["pane"] = json!(pane);
                    request["cols"] = json!(cols);
                    request["rows"] = json!(rows);
                    request["cell_width"] = json!(8);
                    request["cell_height"] = json!(16);
                    backend.send(request)?;
                    sizes.insert(pane.clone(), (*cols, *rows));
                }
            }
        }
        if !event::poll(Duration::from_millis(25))? {
            continue;
        }
        let input = event::read()?;
        if let Some(picker) = &mut link_picker {
            if let Event::Key(key) = input {
                consume_modal_key(&mut modal_keys, key, true);
                let action = {
                    let inbox = backend.inbox.lock().unwrap();
                    let latest = inbox.state.as_ref().unwrap_or(&state);
                    picker.key(
                        latest,
                        &screen.pane_grids,
                        key,
                        InputPrompt::visible(terminal.size()?),
                    )
                };
                match action {
                    pane_links::Pick::Continue => {}
                    pane_links::Pick::Close => link_picker = None,
                    pane_links::Pick::Changed => {
                        problem = "The link is no longer visible in the active pane".into();
                        link_picker = None;
                    }
                    pane_links::Pick::Open(uri) => {
                        problem = link_opener.open(&uri).err().unwrap_or_default().into();
                        link_picker = None;
                    }
                }
            }
            screen.dirty = true;
            continue;
        }
        if let Some(prompt) = &mut screen.prompt {
            match input {
                Event::Key(key) => {
                    consume_modal_key(&mut modal_keys, key, true);
                    // A new target snapshot can arrive while waiting for input.
                    if let Some(update) = backend.inbox.lock().unwrap().state.as_ref() {
                        prompt.observe(update);
                    }
                    match prompt.key(&state, key, InputPrompt::visible(terminal.size()?)) {
                        Edit::Continue => {}
                        Edit::Cancel => {
                            let clear = {
                                let inbox = backend.inbox.lock().unwrap();
                                prompt.clear_find(inbox.state.as_ref().unwrap_or(&state))
                            };
                            if let Some(request) = clear {
                                backend.send(request)?;
                            }
                            screen.prompt = None;
                        }
                        // Keep the prompt open so repeated Enter presses stay out of the shell.
                        Edit::Send(request) => backend.send(request)?,
                    }
                }
                Event::Paste(paste) => prompt.insert(&paste),
                _ => {}
            }
            screen.dirty = true;
            continue;
        }
        if pending_focus.is_some() {
            if let Event::Key(key) = input {
                consume_modal_key(&mut modal_keys, key, true);
            }
            if matches!(input, Event::Resize(..)) {
                screen.dirty = true;
            }
            continue;
        }
        if let Some(menu) = screen.pane_menu.as_mut() {
            let focused = menu.target.selected(&state);
            let can_copy = screen.selection.can_copy(menu.target.id());
            let choice = match input {
                Event::Key(key) => {
                    consume_modal_key(&mut modal_keys, key, true);
                    menu.key(key, focused, can_copy)
                }
                Event::Mouse(mouse) => {
                    let size = terminal.size()?;
                    menu.mouse(
                        mouse,
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        focused,
                        can_copy,
                    )
                }
                _ => MenuAction::Keep,
            };
            match choice {
                MenuAction::Keep => {}
                MenuAction::Dismiss => screen.pane_menu = None,
                MenuAction::Choose(choice) => {
                    if let Some(menu) = screen.pane_menu.take() {
                        match choice {
                            Choice::Focus => {
                                pending_focus = focus_pane(
                                    &state,
                                    &mut screen,
                                    backend,
                                    &mut request_id,
                                    menu.target,
                                )?;
                            }
                            Choice::Copy => {
                                problem = screen
                                    .selection
                                    .request_copy()
                                    .err()
                                    .unwrap_or_default()
                                    .into();
                            }
                            Choice::SplitRight | Choice::SplitDown => {
                                let action = if choice == Choice::SplitRight {
                                    Action::SplitRight
                                } else {
                                    Action::SplitDown
                                };
                                if let Ok(request) = create_workspace_item(&state, action) {
                                    backend.send(request)?;
                                }
                            }
                        }
                    }
                }
            }
            screen.dirty = true;
            continue;
        }
        if let Some(menu) = screen.tab_menu.as_mut() {
            // Keys wait for the clicked tab to open, so none reach the shell it replaces.
            let open = matches!(menu.status(&state), TabStatus::Open);
            let choice = match input {
                Event::Key(key) => {
                    consume_modal_key(&mut modal_keys, key, true);
                    if open {
                        menu.key(key, &state)
                    } else {
                        TabAction::Keep
                    }
                }
                Event::Mouse(mouse) if open => {
                    let size = terminal.size()?;
                    menu.mouse(
                        mouse,
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        &state,
                    )
                }
                _ => TabAction::Keep,
            };
            match choice {
                TabAction::Keep => {}
                TabAction::Dismiss => screen.tab_menu = None,
                TabAction::Choose(choice) => {
                    screen.tab_menu = None;
                    request_id = request_id.wrapping_add(1);
                    let result = match choice {
                        TabChoice::Rename => {
                            InputPrompt::rename(&state, RenameTarget::Tab, request_id)
                                .map(|prompt| screen.prompt = Some(prompt))
                        }
                        TabChoice::Close | TabChoice::CloseOthers => {
                            let kind = if choice == TabChoice::Close {
                                CloseTarget::Tab
                            } else {
                                CloseTarget::OtherTabs
                            };
                            match CloseDialog::start(&state, kind, request_id) {
                                Ok((dialog, request)) => {
                                    backend.send(request)?;
                                    close_dialog = Some(dialog);
                                    Ok(())
                                }
                                Err(message) => Err(message),
                            }
                        }
                        TabChoice::MoveLeft | TabChoice::MoveRight => {
                            let action = if choice == TabChoice::MoveLeft {
                                Action::MoveTabLeft
                            } else {
                                Action::MoveTabRight
                            };
                            if let Some(request) = move_active_tab(&state, action) {
                                backend.send(request)?;
                            }
                            Ok(())
                        }
                        TabChoice::Mute => {
                            let mut request = targeted(&state, "workspace");
                            request["action"] = json!("client.tab.mute");
                            request["args"] = json!({});
                            backend.send(request)?;
                            Ok(())
                        }
                    };
                    problem = result.err().unwrap_or_default().into();
                }
            }
            screen.dirty = true;
            continue;
        }
        if screen.filtering() {
            match input {
                Event::Key(key) => {
                    consume_modal_key(&mut modal_keys, key, true);
                    if let Some(request) = screen.filter_key(&state, key) {
                        backend.send(request)?;
                    }
                }
                Event::Paste(paste) => screen.filter_paste(&state, &paste),
                Event::Resize(..) => screen.dirty = true,
                _ => {}
            }
            continue;
        }
        if let Event::Key(key) = &input {
            let swallowed = consume_modal_key(&mut modal_keys, *key, close_dialog.is_some());
            if let Some(dialog) = &mut close_dialog {
                let size = terminal.size()?;
                let popup_visible = size.width >= 38 && size.height >= 8;
                if let Some(request) = dialog.key(&state, *key, popup_visible) {
                    backend.send(request)?;
                }
                screen.dirty = true;
            }
            if swallowed {
                continue;
            }
        }
        if screen.copy_mode.is_some() {
            match &input {
                Event::Key(key) => {
                    let action = screen.settings.action(*key);
                    // Detaching still works; every other key belongs to copy mode.
                    if action != Some(Action::Quit) {
                        consume_modal_key(&mut modal_keys, *key, true);
                        let Some(mode) = screen.copy_mode.as_mut() else {
                            continue;
                        };
                        let step = match action {
                            Some(Action::CopyMode) if key.kind == KeyEventKind::Press => Step::Exit,
                            Some(jump @ (Action::PreviousPrompt | Action::NextPrompt))
                                if key.kind != KeyEventKind::Release =>
                            {
                                Step::Send(
                                    mode.jump(
                                        jump == Action::PreviousPrompt,
                                        &mut screen.selection,
                                    ),
                                )
                            }
                            _ => mode.key(*key, &mut screen.selection),
                        };
                        match step {
                            Step::Send(requests) => {
                                for request in requests {
                                    backend.send(request)?;
                                }
                            }
                            Step::Exit => {
                                if let Some(mode) = screen.copy_mode.take() {
                                    backend.send(mode.clear(&mut screen.selection))?;
                                }
                                problem.clear();
                            }
                        }
                        screen.dirty = true;
                        continue;
                    }
                }
                // A click leaves copy mode and then does what it always does.
                Event::Mouse(event) if matches!(event.kind, event::MouseEventKind::Down(_)) => {
                    if let Some(mode) = screen.copy_mode.take() {
                        backend.send(mode.clear(&mut screen.selection))?;
                    }
                    screen.dirty = true;
                }
                Event::Paste(_) => continue,
                _ => {}
            }
        }
        match input {
            Event::Resize(..) => screen.dirty = true,
            Event::Mouse(event) if selection_enabled => {
                let copy_on_select = screen.settings.copy_on_select;
                let link_event = if platform::LINKS_SUPPORTED {
                    let inbox = backend.inbox.lock().unwrap();
                    link_click.event(
                        inbox.state.as_ref().unwrap_or(&state),
                        &screen.pane_grids,
                        event,
                    )
                } else {
                    None
                };
                if let Some(uri) = link_event {
                    pointer.cancel();
                    if let Some(uri) = uri {
                        problem = link_opener.open(&uri).err().unwrap_or_default().into();
                        screen.dirty = true;
                    }
                    continue;
                }
                // A held divider owns the pointer wherever it goes, the sidebar included.
                if pointer_enabled {
                    let at = ratatui::layout::Position::new(event.column, event.row);
                    use event::{MouseButton::Left, MouseEventKind as Kind};
                    if let Some(drag) = screen.divider_drag.as_mut() {
                        match event.kind {
                            Kind::Drag(Left) => drag.drag(at),
                            Kind::Up(Left) => {
                                if let Some(request) = screen
                                    .divider_drag
                                    .take()
                                    .and_then(|drag| drag.release(&state, at))
                                {
                                    backend.send(request)?;
                                }
                            }
                            // Any other button or the wheel gives the divider up.
                            _ => screen.divider_drag = None,
                        }
                        screen.dirty = true;
                        continue;
                    }
                    if event.modifiers.is_empty() {
                        if event.kind == Kind::Down(Left)
                            && let Some(drag) = DividerDrag::start(
                                &state,
                                &screen.pane_grids,
                                screen.pane_area(),
                                at,
                            )
                        {
                            pointer.cancel();
                            screen.divider_drag = Some(drag);
                            continue;
                        }
                        if event.kind == Kind::Down(event::MouseButton::Right)
                            // Shorter screens cannot show the whole menu.
                            && terminal.size()?.height >= 9
                            && let Some(window) = screen.tab_at(at)
                            && let Some((menu, select)) = TabMenu::open(&state, window, at)
                        {
                            pointer.cancel();
                            if let Some(request) = select {
                                backend.send(request)?;
                            }
                            screen.tab_menu = Some(menu);
                            screen.dirty = true;
                            continue;
                        }
                    }
                }
                if pointer_enabled
                    && let ui::SidebarMouse::Handled(request) = screen.sidebar_mouse(&state, event)
                {
                    if matches!(
                        event.kind,
                        event::MouseEventKind::Down(event::MouseButton::Left)
                    ) {
                        pointer.cancel();
                        focus_terminal_on_attach = false;
                    }
                    if let Some(request) = request {
                        backend.send(request)?;
                    }
                    continue;
                }
                if let Some(request) = mouse::wheel(&state, &screen.pane_grids, event) {
                    backend.send(request)?;
                    continue;
                }
                if !pointer_enabled {
                    for request in
                        screen
                            .selection
                            .mouse(&state, &screen.pane_grids, event, copy_on_select)
                    {
                        backend.send(request)?;
                        screen.dirty = true;
                    }
                    continue;
                }
                match pointer.event(&state, &screen.pane_grids, event) {
                    PointerAction::None => {}
                    PointerAction::Selection(event) => {
                        for request in screen.selection.mouse(
                            &state,
                            &screen.pane_grids,
                            event,
                            copy_on_select,
                        ) {
                            backend.send(request)?;
                        }
                    }
                    PointerAction::BeginDrag(down, drag) => {
                        for event in [down, drag] {
                            for request in screen.selection.mouse(
                                &state,
                                &screen.pane_grids,
                                event,
                                copy_on_select,
                            ) {
                                backend.send(request)?;
                            }
                        }
                    }
                    PointerAction::Focus(target) => {
                        if let Some(request) =
                            screen
                                .selection
                                .reconcile(&state, &screen.pane_grids, false)
                        {
                            backend.send(request)?;
                        }
                        pending_focus =
                            focus_pane(&state, &mut screen, backend, &mut request_id, target)?;
                    }
                    PointerAction::Menu(menu) => screen.pane_menu = Some(menu),
                }
                screen.dirty = true;
            }
            Event::Paste(paste)
                if close_dialog.is_none()
                    && !screen.sidebar
                    && !screen.settings_open
                    && state["terminal"]["connected"] == true
                    && state["hosts"]["pending"] != true =>
            {
                let mut request = targeted(&state, "paste");
                request["text"] = json!(paste);
                backend.send(request)?;
            }
            Event::Paste(_) if close_dialog.is_none() && !screen.settings_open => {
                problem = if screen.sidebar {
                    match screen.settings.shortcut(Action::ToggleFocus) {
                        Some(key) => format!("Press {key} to focus the shell before pasting"),
                        None => "Enable the focus shortcut in Settings before pasting".into(),
                    }
                } else {
                    "Wait for the shell to connect before pasting".into()
                };
                screen.dirty = true;
            }
            Event::Paste(paste) if screen.command_query.is_some() => {
                let query = screen.command_query.as_mut().unwrap();
                query.extend(
                    paste
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128usize.saturating_sub(query.chars().count())),
                );
                screen.command_index = 0;
                screen.dirty = true;
            }
            Event::Key(key) => {
                let down = key.kind != KeyEventKind::Release;
                let mut action = screen.settings.action(key);
                if let Some(query) = &mut screen.command_query {
                    consume_modal_key(&mut modal_keys, key, true);
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    let commands = screen.settings.palette_actions(query, screen.sidebar);
                    let mut selected = None;
                    match (key.code, key.modifiers) {
                        (KeyCode::Esc, KeyModifiers::NONE) => screen.command_query = None,
                        (KeyCode::Up, KeyModifiers::NONE) => {
                            screen.command_index = screen.command_index.saturating_sub(1);
                        }
                        (KeyCode::Down, KeyModifiers::NONE) => {
                            screen.command_index =
                                (screen.command_index + 1).min(commands.len().saturating_sub(1));
                        }
                        (KeyCode::Enter, KeyModifiers::NONE) => {
                            selected = commands.get(screen.command_index).map(|command| command.0);
                        }
                        (KeyCode::Backspace, KeyModifiers::NONE) => {
                            query.pop();
                            screen.command_index = 0;
                        }
                        (KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT)
                            if query.chars().count() < 128 =>
                        {
                            query.push(c);
                            screen.command_index = 0;
                        }
                        _ => {}
                    }
                    screen.dirty = true;
                    let Some(selected) = selected else { continue };
                    screen.command_query = None;
                    screen.settings_open = false;
                    if !runs_as_command(selected, screen.sidebar) {
                        problem = "That command is not available here".into();
                        continue;
                    }
                    action = Some(selected);
                }
                if screen.settings_open {
                    consume_modal_key(&mut modal_keys, key, true);
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }
                    let help_page = terminal.size()?.height.saturating_sub(6).clamp(1, 24) as usize;
                    let last = screen
                        .settings
                        .shortcut_help()
                        .count()
                        .saturating_sub(help_page);
                    match (key.code, key.modifiers) {
                        (KeyCode::Esc, KeyModifiers::NONE) => screen.settings_open = false,
                        (KeyCode::Tab, KeyModifiers::NONE) => screen.help_tab = !screen.help_tab,
                        (KeyCode::Char('/'), KeyModifiers::NONE) if screen.help_tab => {
                            screen.command_query = Some(String::new());
                            screen.command_index = 0;
                        }
                        (KeyCode::Up, KeyModifiers::NONE) if screen.help_tab => {
                            screen.help_offset = screen.help_offset.min(last).saturating_sub(1);
                        }
                        (KeyCode::Down, KeyModifiers::NONE) if screen.help_tab => {
                            screen.help_offset = (screen.help_offset + 1).min(last);
                        }
                        (KeyCode::PageUp, KeyModifiers::NONE) if screen.help_tab => {
                            screen.help_offset =
                                screen.help_offset.min(last).saturating_sub(help_page);
                        }
                        (KeyCode::PageDown, KeyModifiers::NONE) if screen.help_tab => {
                            screen.help_offset = (screen.help_offset + help_page).min(last);
                        }
                        (KeyCode::Char('e' | 'E'), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                            screen.help_tab = false;
                            mouse_capture.set(false)?;
                            problem = match edit_settings(terminal, settings_path)? {
                                Ok(()) => reload_settings(&mut screen, settings_path),
                                Err(error) => format!("{error:#}"),
                            };
                        }
                        (KeyCode::Char('r' | 'R'), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                            screen.help_tab = false;
                            problem = reload_settings(&mut screen, settings_path);
                        }
                        _ if action == Some(Action::Settings) => screen.settings_open = false,
                        _ => {}
                    }
                    screen.dirty = true;
                    continue;
                }
                if down {
                    focus_terminal_on_attach = false;
                }
                match action {
                    Some(
                        action @ (Action::RenameSession | Action::RenameTab | Action::RenamePane),
                    ) => {
                        if key.kind == KeyEventKind::Press {
                            request_id = request_id.wrapping_add(1);
                            let kind = match action {
                                Action::RenameSession => RenameTarget::Session,
                                Action::RenameTab => RenameTarget::Tab,
                                _ => RenameTarget::Pane,
                            };
                            match InputPrompt::rename(&state, kind, request_id) {
                                Ok(prompt) => {
                                    screen.prompt = Some(prompt);
                                    modal_keys.insert(key.code);
                                    problem.clear();
                                }
                                Err(message) => problem = message.into(),
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(
                        action @ (Action::CloseSession | Action::CloseTab | Action::ClosePane),
                    ) => {
                        if key.kind == KeyEventKind::Press {
                            request_id = request_id.wrapping_add(1);
                            let kind = match action {
                                Action::CloseSession => CloseTarget::Session,
                                Action::CloseTab => CloseTarget::Tab,
                                _ => CloseTarget::FocusedPane,
                            };
                            match CloseDialog::start(&state, kind, request_id) {
                                Ok((dialog, request)) => {
                                    backend.send(request)?;
                                    close_dialog = Some(dialog);
                                    modal_keys.insert(key.code);
                                    problem.clear();
                                }
                                Err(message) => problem = message.into(),
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(
                        action @ (Action::ResizeLeft
                        | Action::ResizeRight
                        | Action::ResizeUp
                        | Action::ResizeDown),
                    ) => {
                        if let Some(request) = resize_split(&state, action, key.kind) {
                            backend.send(request)?;
                        }
                    }
                    Some(
                        action @ (Action::FocusLeft
                        | Action::FocusRight
                        | Action::FocusUp
                        | Action::FocusDown),
                    ) => {
                        if key.kind == KeyEventKind::Press
                            && let Some(target) = screen.directional_pane(&state, action)
                        {
                            pending_focus =
                                focus_pane(&state, &mut screen, backend, &mut request_id, target)?;
                            screen.dirty = true;
                        }
                    }
                    Some(action @ (Action::MoveTabLeft | Action::MoveTabRight)) => {
                        if key.kind == KeyEventKind::Press
                            && let Some(request) = move_active_tab(&state, action)
                        {
                            backend.send(request)?;
                        }
                    }
                    Some(Action::NextAttention) => {
                        if key.kind == KeyEventKind::Press && state["hosts"]["pending"] != true {
                            let attention = attention::Attention::from_state(&state);
                            if let Some(request) = attention.next(&state) {
                                backend.send(request)?;
                                problem.clear();
                            } else {
                                problem = if !attention.is_empty() {
                                    "You’re on the only tab needing attention"
                                } else if state["activity"]["reading"] == true {
                                    "Still checking Rex activity"
                                } else if state["activity"]["incomplete"] == true {
                                    "No reported attention. Some Rex activity is unavailable."
                                } else {
                                    "No tabs report needing attention"
                                }
                                .into();
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(action @ (Action::MoveSidebarUp | Action::MoveSidebarDown))
                        if screen.sidebar =>
                    {
                        let direction = if action == Action::MoveSidebarUp {
                            -1
                        } else {
                            1
                        };
                        if key.kind == KeyEventKind::Press
                            && let Some(request) = screen.reorder_sidebar(&state, direction)
                        {
                            backend.send(request)?;
                        }
                    }
                    Some(Action::OpenLinks) if platform::LINKS_SUPPORTED => {
                        if key.kind == KeyEventKind::Press {
                            link_picker = pane_links::Picker::new(&state, &screen.pane_grids);
                            if link_picker.is_some() {
                                modal_keys.insert(key.code);
                                problem.clear();
                            } else {
                                problem =
                                    "No visible HTTP or HTTPS links in the active pane".into();
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(
                        action @ (Action::ScrollUp | Action::ScrollDown | Action::JumpToLiveOutput),
                    ) => {
                        if down && let Some(request) = scroll_active_pane(&state, action) {
                            backend.send(request)?;
                        }
                    }
                    Some(Action::CopyMode) => {
                        if key.kind == KeyEventKind::Press {
                            match CopyMode::enter(&state, &screen.pane_grids) {
                                Ok(mode) => {
                                    // Its selection replaces any made with the mouse.
                                    if let Some(request) = screen.selection.reconcile(
                                        &state,
                                        &screen.pane_grids,
                                        false,
                                    ) {
                                        backend.send(request)?;
                                    }
                                    screen.copy_mode = Some(mode);
                                    screen.sidebar = false;
                                    modal_keys.insert(key.code);
                                    problem.clear();
                                }
                                Err(message) => problem = message.into(),
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(action @ (Action::PreviousPrompt | Action::NextPrompt)) => {
                        if down && let Some(request) = prompt_jump(&state, action) {
                            backend.send(request)?;
                        }
                    }
                    Some(Action::CopySelection) => {
                        if key.kind == KeyEventKind::Press {
                            problem = screen
                                .selection
                                .request_copy()
                                .err()
                                .unwrap_or_default()
                                .into();
                            screen.dirty = true;
                        }
                    }
                    Some(action @ (Action::ComposeInput | Action::Find)) => {
                        if key.kind == KeyEventKind::Press {
                            let prompt = if action == Action::Find {
                                InputPrompt::find(&state)
                            } else {
                                InputPrompt::compose(&state)
                            };
                            match prompt {
                                Ok(prompt) => {
                                    screen.prompt = Some(prompt);
                                    modal_keys.insert(key.code);
                                    problem.clear();
                                }
                                Err(message) => problem = message.into(),
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(Action::Settings) => {
                        if key.kind == KeyEventKind::Press {
                            screen.settings_open = true;
                            screen.help_tab = true;
                            screen.help_offset = 0;
                            screen.dirty = true;
                        }
                    }
                    Some(
                        action @ (Action::NewSession
                        | Action::NewTab
                        | Action::SplitRight
                        | Action::SplitDown),
                    ) => {
                        if key.kind == KeyEventKind::Press {
                            match create_workspace_item(&state, action) {
                                Ok(request) => {
                                    backend.send(request)?;
                                    problem.clear();
                                }
                                Err(message) => problem = message.into(),
                            }
                            screen.dirty = true;
                        }
                    }
                    Some(Action::Quit) => {
                        if down {
                            return Ok(());
                        }
                    }
                    Some(Action::FilterSidebar) if screen.sidebar => {
                        if key.kind == KeyEventKind::Press {
                            consume_modal_key(&mut modal_keys, key, true);
                            pointer.cancel();
                            screen.start_filter();
                        }
                    }
                    Some(Action::ToggleFocus) => {
                        if key.kind == KeyEventKind::Press
                            && (!screen.sidebar || state["pane"].is_string())
                        {
                            screen.sidebar = !screen.sidebar;
                            if screen.sidebar {
                                screen.follow_active_row();
                            }
                            problem.clear();
                            screen.dirty = true;
                            last_claim = None;
                        }
                    }
                    Some(action @ (Action::PreviousTab | Action::NextTab | Action::NextPane)) => {
                        if down && let Some(request) = screen.cycle(&state, action) {
                            backend.send(request)?;
                        }
                    }
                    _ if screen.sidebar => {
                        if down && let Some(request) = screen.navigate(&state, key.code) {
                            backend.send(request)?;
                        }
                    }
                    _ if state["terminal"]["connected"] == true
                        && state["hosts"]["pending"] != true =>
                    {
                        if let Some(payload) = terminal_key(key) {
                            let mut request = targeted(&state, "key");
                            request["payload"] = payload;
                            backend.send(request)?;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn main() -> Result<()> {
    use cli::{Cli, Mode};

    let args = Cli::parse(std::env::args_os().skip(1))?;
    match args.mode {
        Mode::Help => print!("{}", cli::USAGE),
        Mode::Version => println!("rex-tui {}", env!("CARGO_PKG_VERSION")),
        Mode::PrintSettings => print!("{}", settings::DEFAULT_FILE),
        Mode::CheckSettings | Mode::Launch => {
            let settings_path = match args.settings {
                Some(path) => {
                    if args.mode == Mode::CheckSettings {
                        anyhow::ensure!(
                            path.try_exists()?,
                            "Settings file does not exist: {}",
                            path.display()
                        );
                    }
                    path
                }
                None => settings::default_path()?,
            };
            let settings = Settings::load(&settings_path)?;
            if args.mode == Mode::CheckSettings {
                println!("Settings valid: {}", settings_path.display());
            } else {
                let executable = match args.backend {
                    Some(path) => path,
                    None => cli::bundled_backend()?,
                };
                let profile = match args.profile {
                    Some(path) => path,
                    None => settings::config_dir()?.join("workspace.json"),
                };
                let mut backend = Backend::start(
                    executable,
                    profile,
                    settings.panes.ansi_palette == PaneDefaultColors::Terminal,
                )?;
                let mut terminal = ratatui::try_init()?;
                let result =
                    crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste)
                        .map_err(Into::into)
                        .and_then(|()| run(&mut terminal, &mut backend, &settings_path, settings));
                let _ =
                    crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
                ratatui::restore();
                result?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes an executable script from a child process. Writing it here would let a test
    /// forking on another thread inherit the write handle, and running it then fails with
    /// "Text file busy".
    #[cfg(unix)]
    fn write_script(path: &std::path::Path, body: &str) {
        use std::io::Write;

        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = writer.stdin.take().unwrap();
        input.write_all(body.as_bytes()).unwrap();
        drop(input);
        assert!(writer.wait().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn dropping_the_backend_lets_it_shut_down_instead_of_killing_it() {
        let fixture = settings::tests::Fixture::new();
        let script = fixture.0.join("backend.sh");
        let marker = fixture.0.join("shut-down");
        let ready = fixture.0.join("ready");
        // A backend that saves its settings and stops its hosts only once it is asked to
        // shut down. `$2` is the profile path the TUI passes after `--config`.
        write_script(
            &script,
            &format!(
                "#!/bin/sh\nprintf '{{\"type\":\"hello\",\"version\":3}}\\n'\n: > {ready:?}\n\
                 IFS= read -r line\nsleep 0.2\nprintf '%s' \"$line\" > \"$2\"\n",
                ready = ready
            ),
        );
        let backend = Backend::start(script, marker.clone(), false).unwrap();
        while !ready.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(backend);
        let line = std::fs::read_to_string(&marker)
            .expect("the backend was killed before it could shut down");
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            json!({"op": "shutdown", "version": 3})
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_backend_stream() {
        let fixture = settings::tests::Fixture::new();
        let script = fixture.0.join("backend.sh");
        write_script(
            &script,
            "#!/bin/sh\nprintf '{\"type\":\"hello\",\"version\":3}\\n'\nprintf '\\377\\376\\n'\n\
             printf '{\"type\":\"state\",\"connected\":true}\\n'\nIFS= read -r line\n",
        );
        let backend = Backend::start(script, fixture.0.join("profile"), false).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let inbox = backend.inbox.lock().unwrap();
            if inbox.state.is_some() || inbox.closed || Instant::now() > deadline {
                assert!(
                    !inbox.closed && inbox.state.is_some(),
                    "one undecodable line ended the stream (closed: {}, state: {:?})",
                    inbox.closed,
                    inbox.state
                );
                break;
            }
            drop(inbox);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_backend_that_stopped_reading_does_not_hang() {
        // `sleep` never reads stdin, and the request is larger than a pipe holds, so
        // writing it would block for good on the calling thread.
        let mut child = Command::new("sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let started = Instant::now();
        stop_child(
            &mut child,
            input,
            vec![b'x'; 4 << 20],
            Duration::from_millis(200),
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(child.try_wait(), Ok(Some(_))), "killed and reaped");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_reports_why_the_backend_went_away() {
        let fixture = settings::tests::Fixture::new();
        let script = fixture.0.join("backend.sh");
        write_script(
            &script,
            "#!/bin/sh\nprintf '{\"type\":\"error\",\"message\":\"Rex server refused the profile\"}\\n'\n",
        );
        let mut backend = Backend::start(script, fixture.0.join("profile"), false).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !backend.inbox.lock().unwrap().closed {
            assert!(Instant::now() < deadline, "backend never closed");
            std::thread::sleep(Duration::from_millis(5));
        }
        let message = (0..50)
            .find_map(|_| {
                let error = backend.send(json!({"op": "claim"})).err();
                if error.is_none() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                error
            })
            .expect("writing to an exited backend fails")
            .to_string();
        assert_eq!(message, "Rex server refused the profile");
    }

    #[test]
    fn tab_reordering_targets_the_active_tab_and_stops_at_the_boundaries() {
        let mut state = json!({
            "connected":true,"host":"h","epoch":7,"session":"s","window":"b","pane":"p",
            "windows":[{"id":"a"},{"id":"b"},{"id":"c"}]
        });
        let request = move_active_tab(&state, Action::MoveTabLeft).unwrap();
        assert_eq!(
            request,
            json!({
                "op":"workspace","host":"h","epoch":7,"session":"s","window":"b","pane":"p",
                "action":"client.tab.move","args":{"direction":"left"}
            })
        );
        assert_eq!(
            move_active_tab(&state, Action::MoveTabRight).unwrap()["args"]["direction"],
            "right"
        );
        state["window"] = json!("a");
        assert!(move_active_tab(&state, Action::MoveTabLeft).is_none());
        state["window"] = json!("c");
        assert!(move_active_tab(&state, Action::MoveTabRight).is_none());
        state["window"] = json!("missing");
        assert!(move_active_tab(&state, Action::MoveTabLeft).is_none());
        state["window"] = json!("b");
        state["hosts"]["pending"] = json!(true);
        assert!(move_active_tab(&state, Action::MoveTabLeft).is_none());
    }

    #[test]
    fn keyboard_scrollback_uses_local_scroll_on_the_active_pane() {
        let mut state = json!({"host":"host","epoch":7,"session":"s","window":"w","pane":"p",
            "connected":true,"terminal":{"connected":true}});
        let request = scroll_active_pane(&state, Action::ScrollUp).unwrap();
        assert_eq!(
            request,
            json!({"op":"scroll","host":"host","epoch":7,"session":"s",
            "window":"w","pane":"p","lines":-3})
        );
        assert_eq!(
            scroll_active_pane(&state, Action::ScrollDown).unwrap()["lines"],
            3
        );
        assert_eq!(
            scroll_active_pane(&state, Action::JumpToLiveOutput).unwrap(),
            json!({"op":"bottom","host":"host","epoch":7,"session":"s","window":"w","pane":"p"})
        );
        state["hosts"]["pending"] = json!(true);
        assert!(scroll_active_pane(&state, Action::JumpToLiveOutput).is_none());
        state["hosts"]["pending"] = json!(false);
        state["terminal"]["connected"] = json!(false);
        assert!(scroll_active_pane(&state, Action::ScrollUp).is_none());
        assert!(scroll_active_pane(&state, Action::JumpToLiveOutput).is_none());
    }

    #[test]
    fn reload_applies_settings_together_and_preserves_last_good_on_error() {
        let fixture = settings::tests::Fixture::new();
        let path = fixture.0.join("settings.toml");
        let mut screen = ui::Screen::default();
        std::fs::write(&path, "[sidebar]\nwidth = 34\n[keys]\nquit = \"F12\"").unwrap();
        assert!(reload_settings(&mut screen, &path).is_empty());
        assert_eq!(screen.settings.sidebar.width, Some(34));
        assert_eq!(screen.settings.shortcut(Action::Quit), Some("F12"));

        std::fs::write(&path, "[sidebar]\nwidth = 40\n[keys]\nquit = \"F1\"").unwrap();
        assert!(reload_settings(&mut screen, &path).contains("Duplicate shortcut"));
        assert_eq!(screen.settings.sidebar.width, Some(34));
        assert_eq!(screen.settings.shortcut(Action::Quit), Some("F12"));
    }

    #[test]
    fn new_session_uses_the_connected_host_without_a_session() {
        let state = json!({"host": "local", "epoch": 7, "connected": true});
        let request = create_workspace_item(&state, Action::NewSession).unwrap();
        assert_eq!(
            request,
            json!({
                "op": "workspace", "action": "session.new", "args": {},
                "host": "local", "epoch": 7, "session": null, "window": null, "pane": null
            })
        );
        assert!(create_workspace_item(&state, Action::NewTab).is_err());
        assert!(create_workspace_item(&state, Action::SplitRight).is_err());
    }

    #[test]
    fn splits_target_the_selected_pane_and_wait_for_navigation() {
        let mut state = json!({
            "host": "local", "epoch": 7, "connected": true,
            "session": "session", "window": "window", "pane": "shell"
        });
        let request = create_workspace_item(&state, Action::SplitDown).unwrap();
        assert_eq!(request["action"], "pane.split");
        assert_eq!(request["pane"], "shell");
        assert_eq!(request["args"]["direction"], "down");
        state["hosts"] = json!({"pending": true});
        assert!(create_workspace_item(&state, Action::SplitDown).is_err());
    }

    #[test]
    fn resize_uses_five_point_steps_in_each_direction() {
        let mut state = json!({
            "host": "local", "epoch": 7, "connected": true, "session": "session",
            "window": "window", "pane": "shell", "dividers": [{"ratio": 0.5}]
        });
        for (action, direction) in [
            (Action::ResizeLeft, "left"),
            (Action::ResizeRight, "right"),
            (Action::ResizeUp, "up"),
            (Action::ResizeDown, "down"),
        ] {
            let request = resize_split(&state, action, KeyEventKind::Press).unwrap();
            assert_eq!(request["action"], "pane.resize");
            assert_eq!(request["pane"], "shell");
            assert_eq!(
                request["args"],
                json!({"direction": direction, "amount": 5})
            );
        }
        let down = Action::ResizeDown;
        assert!(resize_split(&state, down, KeyEventKind::Repeat).is_some());
        assert!(resize_split(&state, down, KeyEventKind::Release).is_none());
        state["dividers"] = json!([]);
        assert!(resize_split(&state, down, KeyEventKind::Press).is_none());
        state["dividers"] = json!([{"ratio": 0.5}]);
        state["hosts"]["pending"] = json!(true);
        assert!(resize_split(&state, down, KeyEventKind::Press).is_none());
    }

    #[test]
    fn a_chosen_command_never_leaves_its_enter_key_to_the_sidebar_or_shell() {
        for sidebar in [false, true] {
            assert_eq!(
                runs_as_command(Action::OpenLinks, sidebar),
                platform::LINKS_SUPPORTED
            );
            for action in [
                Action::FilterSidebar,
                Action::MoveSidebarUp,
                Action::MoveSidebarDown,
            ] {
                assert_eq!(runs_as_command(action, sidebar), sidebar, "{action:?}");
            }
            for action in [Action::NewTab, Action::ToggleFocus, Action::Quit] {
                assert!(runs_as_command(action, sidebar), "{action:?}");
            }
        }
    }

    #[test]
    fn modal_press_and_its_trailing_events_do_not_reach_the_shell() {
        let mut keys = HashSet::new();
        let event = |kind| KeyEvent::new_with_kind(KeyCode::Char('y'), KeyModifiers::NONE, kind);
        assert!(consume_modal_key(
            &mut keys,
            event(KeyEventKind::Press),
            true
        ));
        assert!(consume_modal_key(
            &mut keys,
            event(KeyEventKind::Repeat),
            false
        ));
        assert!(consume_modal_key(
            &mut keys,
            event(KeyEventKind::Release),
            false
        ));
        assert!(!consume_modal_key(
            &mut keys,
            event(KeyEventKind::Press),
            false
        ));
    }
}
