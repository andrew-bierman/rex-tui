//! Transport, terminal parsing and ownership stay in the existing host workers.
//! Every terminal request names its complete target; local selection is not a
//! license to deliver an old input event to a newly selected pane.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ghostty_vt::style::Underline;
use rex_rune::{
    connection::{Command, Connection, HostCommand, HostConnection, HostModel, activity::TERMINAL},
    terminal::{Cell, CursorShape, Frame},
};
use rexrs::api::session;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{borrow::Cow, collections::HashMap, path::PathBuf, sync::Arc};

pub const VERSION: u64 = 3;

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    session: String,
    window: String,
    pane: String,
}

struct CachedFrame {
    source: Arc<Frame>,
    value: Value,
}

/// Selection belongs to this frontend; the server still decides the active tab.
#[derive(Default)]
pub struct Adapter {
    pub settings: rex_rune::settings::Settings,
    pub settings_path: Option<PathBuf>,
    pub keymap_generation: u64,
    pub endpoint: String,
    workspace: crate::workspace::Workspace,
    files: crate::files::Files,
    pane: Option<String>,
    frames: HashMap<String, CachedFrame>,
    color_roles: bool,
}

fn visible_terminals(window: &session::Window) -> impl Iterator<Item = &session::LayerBlock> {
    window
        .layers
        .iter()
        .filter(|layer| layer.state.as_deref() != Some("minimized"))
        .flat_map(|layer| &layer.blocks)
        .filter(|block| block.creator_name.as_deref() == Some(TERMINAL))
        .filter(|block| {
            window
                .zoomed_block_id
                .as_ref()
                .is_none_or(|id| block.block_id.as_ref() == Some(id))
        })
}

fn pane_title(model: &HostModel, block: &session::LayerBlock, generated: bool) -> String {
    let label = block.label.as_deref().filter(|label| !label.is_empty());
    let default = block.creator_name.as_deref() == Some(TERMINAL)
        && label.is_none_or(|label| {
            block
                .flavor
                .as_deref()
                .and_then(|flavor| flavor.rsplit('.').next())
                == Some(label)
        });
    let title = default
        .then(|| {
            block
                .block_id
                .as_deref()
                .and_then(|id| model.shown_title(id, generated))
        })
        .flatten();
    title.as_deref().or(label).unwrap_or("Terminal").into()
}

impl Adapter {
    pub fn with_color_roles(color_roles: bool) -> Self {
        Self {
            color_roles,
            ..Self::default()
        }
    }

    pub fn clear_captures(&mut self) {
        self.workspace.clear();
        self.files.clear();
        self.frames.clear();
        self.pane = None;
    }
    pub fn reconcile_downloads(&mut self, model: &HostModel) -> Vec<HostCommand> {
        self.files.reconcile(model, &self.endpoint)
    }
    pub fn file_request(
        &mut self,
        host: &HostConnection,
        settings: &mut rex_rune::settings::Settings,
        request: &Value,
    ) -> Result<bool> {
        let model = host.model.lock().expect("host model").clone();
        let connection = if matches!(
            request["op"].as_str(),
            Some("directory.close" | "download.close" | "download.cancel")
        ) {
            None
        } else {
            Some(self.connection_scope(&model, request, true, false, false)?)
        };
        let outcome = self
            .files
            .handle(&model, settings, &self.endpoint, request)?;
        for command in outcome.commands {
            host.commands.send(command)?;
        }
        if let Some(text) = outcome.paste {
            connection
                .context("terminal unavailable")?
                .commands
                .try_send(Command::Paste(text))?;
        }
        Ok(outcome.settings_changed)
    }
    pub fn workspace_commands(
        &mut self,
        model: &HostModel,
        request: &Value,
    ) -> Result<Vec<HostCommand>> {
        let mut settings = self.settings.clone();
        let outcome = self
            .workspace
            .handle(model, &mut settings, &self.endpoint, request)?;
        if outcome.settings_changed {
            settings.save(
                self.settings_path
                    .as_ref()
                    .context("settings path unavailable")?,
            )?;
            self.settings = settings;
        }
        Ok(outcome.commands)
    }

    pub fn take_actions(&self, model: &mut HostModel) -> Vec<Value> {
        std::mem::take(&mut model.client_actions)
            .into_iter()
            .filter(|queued| {
                model.connected
                    && !crate::keymap::requires_person(&queued.action.action)
                    && queued.generation == self.keymap_generation
                    && crate::keymap::known(&queued.action.action)
                    && crate::keymap::validate(
                        &queued.action.action,
                        queued.action.args.as_ref().unwrap_or(&Value::Null),
                    )
                    .is_ok()
                    && queued.session == model.selected
                    && queued.block.as_deref() == model.focused()
            })
            .map(|queued| {
                json!({"type":"action","version":VERSION,"epoch":model.connection_epoch,
            "generation":queued.generation,"session":queued.session,"pane":queued.block,
            "action":queued.action.action,"args":queued.action.args})
            })
            .collect()
    }

    pub fn declare_keymap(&self, host: &HostConnection) -> Result<()> {
        host.commands
            .send(HostCommand::Keymap(Box::new(crate::keymap::declaration(
                &self.settings,
                self.keymap_generation,
            ))))?;
        Ok(())
    }

    fn target(&self, model: &HostModel) -> Option<Target> {
        self.target_in(model.selected.as_deref()?, model.window()?)
    }

    fn target_in(&self, session: &str, window: &session::Window) -> Option<Target> {
        let window_id = window.window_id.as_ref()?;
        let pane = self
            .pane
            .as_deref()
            .or(window.zoomed_block_id.as_deref())
            .or(window.focused_block_id.as_deref())?;
        let visible =
            visible_terminals(window).any(|block| block.block_id.as_deref() == Some(pane));
        visible.then(|| Target {
            session: session.to_owned(),
            window: window_id.clone(),
            pane: pane.to_owned(),
        })
    }

    fn visible_target(&self, model: &HostModel, target: &Target) -> bool {
        self.target(model).is_some()
            && model.selected.as_ref() == Some(&target.session)
            && model.window().is_some_and(|window| {
                window.window_id.as_ref() == Some(&target.window)
                    && visible_terminals(window).any(|b| b.block_id.as_ref() == Some(&target.pane))
            })
    }

    fn connection(&self, model: &HostModel, request: &Value, resize: bool) -> Result<Connection> {
        self.connection_scope(model, request, resize, resize, false)
    }

    fn connection_scope(
        &self,
        model: &HostModel,
        request: &Value,
        visible: bool,
        owner: bool,
        local: bool,
    ) -> Result<Connection> {
        let target: Target =
            serde_json::from_value(request.clone()).context("missing terminal target")?;
        ensure!(
            if visible {
                self.visible_target(model, &target)
            } else {
                self.target(model).as_ref() == Some(&target)
            },
            "terminal target is no longer selected or visible"
        );
        ensure!(local || model.connected, "connection lost; input paused");
        ensure!(
            request["epoch"].as_u64() == Some(model.connection_epoch),
            "terminal connection changed; input paused"
        );
        let connection = model
            .terminals
            .get(&target.pane)
            .context("terminal not attached")?;
        {
            let terminal = connection.model.lock().expect("terminal model");
            ensure!(
                local || terminal.connected && terminal.control_connected,
                "terminal disconnected; input paused"
            );
            ensure!(
                !owner || terminal.owner,
                "another client owns terminal size"
            );
        }
        Ok(connection.clone())
    }

    /// Apply one local frontend request. Returns false only for clean shutdown.
    pub fn handle(&mut self, host: &HostConnection, request: &Value) -> Result<bool> {
        ensure!(
            request["version"].as_u64() == Some(VERSION),
            "unsupported adapter protocol version"
        );
        let model = host.model.lock().expect("host model").clone();
        let field = |name: &str| -> Result<String> {
            request[name]
                .as_str()
                .map(str::to_owned)
                .with_context(|| format!("missing {name}"))
        };
        let op = request["op"].as_str().context("missing op")?;
        if op != "shutdown" {
            ensure!(
                request["epoch"].as_u64() == Some(model.connection_epoch),
                "connection changed; request discarded"
            );
        }
        match op {
            "shutdown" => return Ok(false),
            "workspace" => {
                for command in self.workspace_commands(&model, request)? {
                    host.commands.send(command)?;
                }
            }
            "action" => {
                ensure!(
                    model.connected,
                    "server action unavailable while disconnected"
                );
                ensure!(
                    request["generation"].as_u64() == Some(self.keymap_generation),
                    "shortcut map changed; action discarded"
                );
                ensure!(
                    request["revision"].as_u64() == Some(model.keymap_revision),
                    "server shortcut map changed; action discarded"
                );
                let action = field("action")?;
                ensure!(
                    !crate::keymap::known(&action),
                    "local action has no frontend handler"
                );
                let map = model
                    .keymap
                    .as_ref()
                    .filter(|map| map.generation == self.keymap_generation)
                    .context("server actions not ready")?;
                ensure!(
                    map.reply
                        .actions
                        .iter()
                        .any(|a| a.name == action && a.kind.as_deref() != Some("client")),
                    "unknown server action"
                );
                let session = request["session"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned);
                let pane = request["pane"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned);
                let target = self.target(&model);
                ensure!(
                    session == model.selected
                        && request["window"].as_str()
                            == model
                                .window()
                                .and_then(|window| window.window_id.as_deref())
                        && pane.as_deref() == target.as_ref().map(|t| t.pane.as_str()),
                    "action target changed"
                );
                ensure!(
                    request["args"].is_null() || request["args"].is_object(),
                    "action arguments must be an object"
                );
                let mut command = rexrs::api::client::Action::new(action);
                command.session_id = session;
                command.block_id = pane;
                command.args = request["args"]
                    .as_object()
                    .filter(|v| !v.is_empty())
                    .map(|_| request["args"].clone());
                let origin = request["origin"].as_str().unwrap_or("api");
                ensure!(
                    matches!(origin, "key" | "palette" | "api"),
                    "invalid action origin"
                );
                command.origin = Some(origin.into());
                host.commands.send(HostCommand::Action {
                    generation: self.keymap_generation,
                    request: Box::new(command),
                })?;
            }
            "reconnect" => {
                let connection = self.connection_scope(&model, request, false, false, true)?;
                if model.connected {
                    connection.commands.try_send(Command::Reconnect)?;
                } else {
                    host.commands.send(HostCommand::Reconnect)?;
                }
            }
            "select_pane" => {
                let target: Target = serde_json::from_value(request.clone())?;
                let previous = self.pane.replace(target.pane.clone());
                if self.target(&model).as_ref() != Some(&target) {
                    self.pane = previous;
                    bail!("pane no longer exists in the selected tab");
                }
                let connection = model
                    .terminals
                    .get(&target.pane)
                    .context("terminal not attached")?;
                connection.commands.focus()?;
            }
            "claim" => {
                let target: Target = serde_json::from_value(request.clone())?;
                ensure!(
                    model.connected
                        && request["epoch"].as_u64() == Some(model.connection_epoch)
                        && self.visible_target(&model, &target),
                    "pane is no longer visible"
                );
                host.commands.send(HostCommand::Claim {
                    session: target.session,
                    blocks: vec![target.pane],
                })?;
            }
            "bottom" => {
                let connection = self.connection_scope(&model, request, false, false, true)?;
                connection
                    .commands
                    .try_send(crate::terminal::command(request)?)?;
            }
            "clear" | "reset" | "scroll" | "search" | "search_step" | "prompt_step"
            | "selection" | "mouse" | "wheel" => {
                let local = !matches!(op, "mouse" | "wheel" | "clear" | "reset");
                let connection = self.connection_scope(&model, request, local, false, local)?;
                connection
                    .commands
                    .try_send(crate::terminal::command(request)?)?;
            }
            "key" | "paste" | "resize" => {
                let connection = self.connection(&model, request, op == "resize")?;
                let command = match op {
                    "key" => {
                        ensure!(request["payload"].is_object(), "missing key payload");
                        Command::Key(request["payload"].clone())
                    }
                    "paste" => Command::Paste(field("text")?),
                    _ => {
                        let number = |name: &str| -> Result<u16> {
                            request[name]
                                .as_u64()
                                .filter(|n| (1..=65535).contains(n))
                                .map(|n| n as u16)
                                .with_context(|| format!("invalid {name}"))
                        };
                        Command::Resize(
                            number("cols")?,
                            number("rows")?,
                            number("cell_width")?,
                            number("cell_height")?,
                        )
                    }
                };
                connection.commands.try_send(command)?;
            }
            _ => bail!("unknown adapter operation"),
        }
        Ok(true)
    }

    /// Snapshot a bounded copy of host state, without serializing under its lock.
    pub fn state(&mut self, model: &HostModel) -> Value {
        let window = model.display_window();
        if !self.frames.is_empty() {
            match window {
                Some(window) => self.frames.retain(|pane, _| {
                    visible_terminals(window)
                        .any(|block| block.block_id.as_deref() == Some(pane.as_str()))
                }),
                None => self.frames.clear(),
            }
        }
        if self.pane.as_deref() == window.and_then(|w| w.focused_block_id.as_deref()) {
            self.pane = None;
        }
        let selected_target =
            |adapter: &Self| adapter.target_in(model.selected.as_deref()?, window?);
        if self.pane.is_some() && selected_target(self).is_none() {
            self.pane = None;
        }
        let target = selected_target(self);
        let (terminal_state, frame) = target.as_ref().map_or((Value::Null, Value::Null), |t| {
            self.terminal_value(model, &t.pane)
        });
        let windows = model.display_view().map_or_else(Vec::new, |v| {
            let mut out = Vec::with_capacity(v.windows.len());
            for w in &v.windows {
                if let Some(id) = w.window_id.as_ref() {
                    out.push(json!({
                        "id": id,
                        "label": crate::hosts::tab_title(model, w, self.settings.generated_titles),
                        "user_label": w.label.as_deref().unwrap_or("")
                    }));
                }
            }
            out
        });
        let (panes, dividers) = window.map_or_else(|| (Vec::new(), Vec::new()), |window| {
            let (placements, dividers) = rex_rune::layout::placements(window, None);
            let mut panes = Vec::with_capacity(placements.len());
            for placement in placements {
                let Some(block) =
                    visible_terminals(window).find(|b| b.block_id.as_ref() == Some(&placement.block))
                else {
                    continue;
                };
                let (terminal, pane_frame) =
                    if target.as_ref().is_some_and(|t| t.pane == placement.block) {
                        (terminal_state.clone(), frame.clone())
                    } else {
                        self.terminal_value(model, &placement.block)
                    };
                panes.push(json!({"id":placement.block,"label":pane_title(model,block,self.settings.generated_titles),"user_label":block.label,
                    "session":model.selected,"window":window.window_id,"pane":placement.block,
                    "rect":placement.rect,"terminal":terminal,"frame":pane_frame}));
            }
            let dividers = dividers.into_iter().map(|d| json!({"before":d.before,"after":d.after,
                "horizontal":d.horizontal,"rect":d.rect,"ratio":d.ratio})).collect();
            (panes, dividers)
        });
        json!({"type":"state","version":VERSION,"connected":model.connected,"status":model.status,"epoch":model.connection_epoch,
            "session":model.selected,"window":window.and_then(|w| w.window_id.as_ref()),
            "pane":target.as_ref().map(|t| &t.pane),
            "sessions":model.sessions.iter().map(|s| json!({"id":s.session_id,"label":s.label})).collect::<Vec<_>>(),
            "zoomed":window.is_some_and(|w|w.zoomed_block_id.is_some()),
            "windows":windows,"panes":panes,"dividers":dividers,"terminal":terminal_state,"frame":frame,
            "keymap":crate::keymap::state(model, &self.settings, self.keymap_generation),
            "files":self.files.state(model, &self.settings, &self.endpoint),
            "workspace":self.workspace.state(model)})
    }
}

impl Adapter {
    fn terminal_value(&mut self, model: &HostModel, pane: &str) -> (Value, Value) {
        let Some(connection) = model.terminals.get(pane) else {
            return (Value::Null, Value::Null);
        };
        let (state, frame) = {
            let m = connection.model.lock().expect("terminal model");
            (
                json!({"connected":model.connected && m.connected && m.control_connected,
            "owner":m.owner,"status":m.status,"revision":m.revision,"generation":m.restore_generation}),
                m.frame.clone(),
            )
        };
        let Some(frame) = frame else {
            self.frames.remove(pane);
            return (state, Value::Null);
        };
        let cached = self
            .frames
            .entry(pane.into())
            .or_insert_with(|| CachedFrame {
                source: frame.clone(),
                value: frame_value(&frame, self.color_roles),
            });
        if !Arc::ptr_eq(&cached.source, &frame) {
            cached.value = frame_value(&frame, self.color_roles);
            cached.source = frame;
        }
        (state, cached.value.clone())
    }
}

fn underline_name(underline: Underline) -> Cow<'static, str> {
    match underline {
        Underline::None => Cow::Borrowed("none"),
        Underline::Single => Cow::Borrowed("single"),
        Underline::Double => Cow::Borrowed("double"),
        Underline::Curly => Cow::Borrowed("curly"),
        Underline::Dotted => Cow::Borrowed("dotted"),
        Underline::Dashed => Cow::Borrowed("dashed"),
        other => Cow::Owned(format!("{other:?}").to_lowercase()),
    }
}

fn cell_value(c: &Cell) -> Value {
    let mut map = Map::new();
    map.insert("text".into(), Value::String(c.text.clone()));
    map.insert("spacer_tail".into(), Value::Bool(c.spacer_tail));
    map.insert("fg".into(), Value::from(c.fg));
    map.insert("bg".into(), Value::from(c.bg));
    map.insert("bold".into(), Value::Bool(c.style.bold));
    map.insert("italic".into(), Value::Bool(c.style.italic));
    map.insert("faint".into(), Value::Bool(c.style.faint));
    map.insert("invisible".into(), Value::Bool(c.style.invisible));
    map.insert(
        "underline".into(),
        Value::String(underline_name(c.style.underline).into_owned()),
    );
    map.insert("strikethrough".into(), Value::Bool(c.style.strikethrough));
    map.insert("overline".into(), Value::Bool(c.style.overline));
    map.insert(
        "underline_color".into(),
        c.underline_color.map_or(Value::Null, Value::from),
    );
    Value::Object(map)
}

fn frame_value(frame: &Frame, color_roles: bool) -> Value {
    let row_count = usize::from(frame.rows).min(frame.cells.len());
    let mut cells = Vec::with_capacity(row_count);
    for row in frame.cells.iter().take(row_count) {
        let mut out_row = Vec::with_capacity(row.len());
        for cell in row {
            out_row.push(cell_value(cell));
        }
        cells.push(Value::Array(out_row));
    }
    let links: Vec<Value> = frame
        .links()
        .into_iter()
        .map(|link| json!({"uri": link.uri, "start": link.start, "end": link.end}))
        .collect();
    let images = frame
        .images
        .iter()
        .map(|image| {
            let placement = image.placement;
            let pixels = &image.pixels;
            json!({"key":format!("{}/{}/{}", pixels.screen, pixels.id, pixels.generation),
            "layer":placement.layer,"z":placement.z,"cell":placement.cell,
            "offset":placement.offset,"size":placement.size,"source":placement.source,
            "width":pixels.width,"height":pixels.height,"rgba":STANDARD.encode(&pixels.rgba)})
        })
        .collect::<Vec<_>>();
    let mut value = json!({"images":images,"cell_pixels":frame.cell_pixels,"links":links,"cols":frame.cols,"rows":frame.rows,"fg":frame.fg,"bg":frame.bg,
        "cursor":frame.cursor,"cursor_color":frame.cursor_color,
        "cursor_shape":match frame.cursor_shape {
            CursorShape::Block => "block", CursorShape::Bar => "bar",
            CursorShape::Underline => "underline", CursorShape::Hollow => "hollow",
        },"cells":cells,"wrapped":frame.wrapped,
        "mouse_tracking":frame.mouse_tracking,"selection_rows":frame.selection_rows,
        "selection_text":frame.selection_text.as_deref(),"selection_error":frame.selection_error,
        "selection_revision":frame.selection_revision,
        "search":frame.search.as_ref().map(|s| json!({"total":s.total,"index":s.index,"selected":s.selected.map(|m| json!({"start":m.start,"end":m.end})),
            "matches":s.matches.iter().map(|m| json!({"start":m.start,"end":m.end})).collect::<Vec<_>>()}))});
    if color_roles {
        // One ASCII digit per cell. Bits describe the logical foreground and
        // background defaults, then inverse video in the highest bit.
        let mut rows = Vec::with_capacity(row_count);
        for row in frame.cells.iter().take(row_count) {
            let mut out = String::with_capacity(row.len());
            for cell in row {
                let [fg, bg] = cell.default_colors;
                out.push(char::from(
                    b'0' + u8::from(fg) + 2 * u8::from(bg) + 4 * u8::from(cell.style.inverse),
                ));
            }
            rows.push(out);
        }
        value["color_roles"] = json!({"inherit": frame.inherit_colors, "rows": rows});
        if let Some(ansi_rows) = &frame.ansi_rows {
            value["color_roles"]["ansi_rows"] = json!(ansi_rows);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexrs::api::session;

    #[test]
    fn color_roles_are_opt_in_and_do_not_change_legacy_frame_fields() {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 6,
            rows: 2,
            ..Default::default()
        })
        .unwrap();
        terminal.vt_write(b"A\x1b[38;2;1;2;3mB\x1b[7mC\x1b[0;7mD");
        let frame = rex_rune::terminal::Renderer::new()
            .unwrap()
            .frame(&terminal)
            .unwrap();
        let legacy = frame_value(&frame, false);
        let mut opted_in = frame_value(&frame, true);
        let roles = opted_in
            .as_object_mut()
            .unwrap()
            .remove("color_roles")
            .unwrap();
        assert_eq!(opted_in, legacy);
        assert!(roles.get("ansi_rows").is_none());
        assert_eq!(roles["inherit"], json!([true, true]));
        assert_eq!(roles["rows"][0].as_str().unwrap().get(..4), Some("3267"));
        let mut ansi_frame = frame;
        ansi_frame.ansi_rows = Some(vec!["............".into(); 2]);
        assert_eq!(frame_value(&ansi_frame, false), legacy);
        let ansi_value = frame_value(&ansi_frame, true);
        assert_eq!(ansi_value["color_roles"]["rows"], roles["rows"]);
        assert_eq!(
            ansi_value["color_roles"]["ansi_rows"],
            json!(ansi_frame.ansi_rows)
        );
    }

    fn fixture() -> HostModel {
        let mut model = HostModel {
            connected: true,
            selected: Some("session-a".into()),
            ..Default::default()
        };
        model.views.insert(
            "session-a".into(),
            session::ViewResponse {
                active_window_id: Some("window-a".into()),
                windows: vec![session::Window {
                    window_id: Some("window-a".into()),
                    focused_block_id: Some("pane-a".into()),
                    layers: vec![session::Layer {
                        blocks: vec![session::LayerBlock {
                            block_id: Some("pane-a".into()),
                            creator_name: Some("com.superlogical.terminal".into()),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        model
    }

    #[test]
    fn static_image_pixels_and_placement_reach_the_qt_frame() {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 20,
            rows: 10,
            ..Default::default()
        })
        .unwrap();
        terminal.resize(20, 10, 8, 16).unwrap();
        rex_rune::terminal::graphics::configure(&mut terminal).unwrap();
        terminal.vt_write(b"\x1b_Ga=T,f=32,s=1,v=1,c=2,r=1,i=42,q=2;/wAA/w==\x1b\\");
        let frame = rex_rune::terminal::Renderer::new()
            .unwrap()
            .frame(&terminal)
            .unwrap();
        assert_eq!(frame.images.len(), 1);
        let value = frame_value(&frame, false);
        assert_eq!(value["images"][0]["rgba"], "/wAA/w==");
        assert_eq!(value["images"][0]["source"], json!([0, 0, 1, 1]));
        assert_eq!(value["images"][0]["size"], json!([16, 16]));
        assert_eq!(value["cell_pixels"], json!([8, 16]));
    }

    #[test]
    fn metadata_wakes_and_replaced_frames_keep_current_terminal_content() {
        use std::sync::Arc;
        let mut model = attached_fixture();
        model.views.get_mut("session-a").unwrap().windows[0].layers[0] =
            serde_json::from_value(json!({
                "kind":"tiled","bounds":[0,0,1,1],"layout":{"block_id":"pane-a"},
                "blocks":[{"block_id":"pane-a","creator_name":"com.superlogical.terminal"}]
            }))
            .unwrap();
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 8,
            rows: 2,
            ..Default::default()
        })
        .unwrap();
        let mut renderer = rex_rune::terminal::Renderer::new().unwrap();
        terminal.vt_write(b"A");
        model.terminals["pane-a"].model.lock().unwrap().frame =
            Some(Arc::new(renderer.frame(&terminal).unwrap()));
        let mut adapter = Adapter::default();
        let first = adapter.state(&model);
        assert_eq!(first["frame"]["cells"][0][0]["text"], "A");
        {
            let mut pane = model.terminals["pane-a"].model.lock().unwrap();
            pane.revision += 1;
            pane.status = "Paused".into();
            pane.control_connected = false;
        }
        let metadata = adapter.state(&model);
        assert_eq!(metadata["frame"], first["frame"]);
        assert_eq!(metadata["terminal"]["status"], "Paused");
        assert_eq!(metadata["terminal"]["connected"], false);
        terminal.vt_write(b"\rB");
        {
            let mut pane = model.terminals["pane-a"].model.lock().unwrap();
            pane.revision = 0;
            pane.restore_generation = 0;
            pane.frame = Some(Arc::new(renderer.frame(&terminal).unwrap()));
        }
        let replaced = adapter.state(&model);
        assert_eq!(replaced["frame"]["cells"][0][0]["text"], "B");
        assert_eq!(replaced["panes"][0]["frame"], replaced["frame"]);
    }

    #[test]
    fn current_visible_pane_is_targeted() {
        let adapter = Adapter::default();
        assert_eq!(adapter.target(&fixture()).unwrap().pane, "pane-a");
    }

    #[test]
    fn chosen_pane_labels_survive_generated_title_projection() {
        let mut model = split_fixture();
        model.views.get_mut("session-a").unwrap().windows[0].layers[0].blocks[0].label =
            Some("Named pane".into());
        assert_eq!(
            Adapter::default().state(&model)["panes"][0]["label"],
            "Named pane"
        );
    }

    #[test]
    fn removed_pane_does_not_retarget_old_input() {
        let adapter = Adapter {
            pane: Some("removed-pane".into()),
            ..Default::default()
        };
        assert!(adapter.target(&fixture()).is_none());
    }

    fn host_fixture(mut model: HostModel) -> (HostConnection, flume::Receiver<HostCommand>) {
        use std::sync::{Arc, Mutex};
        let view = model.views.get_mut("session-a").unwrap();
        for id in ["window-b", "window-c"] {
            view.windows.push(session::Window {
                window_id: Some(id.into()),
                ..Default::default()
            });
        }
        let (commands, receive) = flume::unbounded();
        let (_, wake) = flume::bounded(1);
        (
            HostConnection {
                model: Arc::new(Mutex::new(model)),
                commands,
                wake,
            },
            receive,
        )
    }

    #[test]
    fn zoomed_pane_is_the_only_selectable_terminal_even_with_an_old_local_selection() {
        let mut model = fixture();
        let window = &mut model.views.get_mut("session-a").unwrap().windows[0];
        window.layers[0].blocks.push(session::LayerBlock {
            block_id: Some("pane-b".into()),
            creator_name: Some("com.superlogical.terminal".into()),
            ..Default::default()
        });
        window.zoomed_block_id = Some("pane-b".into());
        let mut adapter = Adapter {
            pane: Some("pane-a".into()),
            ..Default::default()
        };
        let state = adapter.state(&model);
        assert_eq!(state["panes"].as_array().unwrap().len(), 1);
        assert_eq!(state["panes"][0]["id"], "pane-b");
        assert_eq!(state["pane"], "pane-b");
    }

    fn attached_fixture() -> HostModel {
        use rex_rune::connection::{Model, TerminalSender};
        use std::sync::{Arc, Mutex};
        let mut model = fixture();
        let (commands, _) = flume::unbounded();
        let (_, wake) = flume::bounded(1);
        model.terminals.insert(
            "pane-a".into(),
            Connection {
                model: Arc::new(Mutex::new(Model {
                    connected: true,
                    control_connected: true,
                    ..Default::default()
                })),
                commands: TerminalSender::new(commands, "session-a".into(), "pane-a".into()),
                wake,
            },
        );
        model
    }

    #[test]
    fn input_refuses_disconnected_and_stale_targets() {
        let adapter = Adapter::default();
        let mut model = attached_fixture();
        let request = json!({"epoch":0,"session":"session-a","window":"window-a","pane":"pane-a"});
        assert!(adapter.connection(&model, &request, false).is_ok());
        assert!(
            adapter
                .connection(
                    &model,
                    &json!({"epoch":0,"session":"session-a","window":"window-a","pane":"removed"}),
                    false
                )
                .is_err()
        );
        model.connected = false;
        assert!(adapter.connection(&model, &request, false).is_err());
        model.connected = true;
        model.terminals["pane-a"]
            .model
            .lock()
            .unwrap()
            .control_connected = false;
        assert!(adapter.connection(&model, &request, false).is_err());
    }

    #[test]
    fn only_the_selected_owned_pane_can_be_resized() {
        let adapter = Adapter::default();
        let model = attached_fixture();
        let request = json!({"epoch":0,"session":"session-a","window":"window-a","pane":"pane-a"});
        assert!(adapter.connection(&model, &request, true).is_err());
        model.terminals["pane-a"].model.lock().unwrap().owner = true;
        assert!(adapter.connection(&model, &request, true).is_ok());
        assert!(
            adapter
                .connection(
                    &model,
                    &json!({"epoch":0,"session":"session-a","window":"hidden","pane":"pane-a"}),
                    true
                )
                .is_err()
        );
    }

    #[test]
    fn serialization_preserves_ghostty_cells_styles_and_wide_tails() {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 12,
            rows: 3,
            max_scrollback: 1024,
        })
        .unwrap();
        terminal.vt_write("\x1b[38;2;1;2;3;48;2;4;5;6;1m界e\u{301}".as_bytes());
        let frame = rex_rune::terminal::Renderer::new()
            .unwrap()
            .frame(&terminal)
            .unwrap();
        let value = frame_value(&frame, false);
        assert_eq!(value["cells"][0][0]["text"], "界");
        assert_eq!(value["cells"][0][0]["fg"], 0x010203);
        assert_eq!(value["cells"][0][0]["bg"], 0x040506);
        assert_eq!(value["cells"][0][0]["bold"], true);
        assert_eq!(value["cells"][0][1]["spacer_tail"], true);
        assert_eq!(value["cells"][0][2]["text"], "e\u{301}");
        assert_eq!(value["cells"].as_array().unwrap().len(), 3);
    }
    #[test]
    fn frame_links_use_the_core_safe_scheme_policy() {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 40,
            rows: 3,
            max_scrollback: 1024,
        })
        .unwrap();
        terminal.vt_write(b"\x1b]8;;https://example.com\x1b\\Safe\x1b]8;;\x1b\\ \x1b]8;;file:///tmp/private\x1b\\Unsafe\x1b]8;;\x1b\\");
        let frame = rex_rune::terminal::Renderer::new()
            .unwrap()
            .frame(&terminal)
            .unwrap();
        let value = frame_value(&frame, false);
        let links = value["links"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["uri"], "https://example.com/");
        assert_eq!(links[0]["start"], 0);
        assert_eq!(links[0]["end"], 3);
    }

    #[test]
    fn frame_value_serializes_all_underline_variants_and_wrapped_links() {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: 12,
            rows: 5,
            max_scrollback: 1024,
        })
        .unwrap();
        terminal.vt_write(
            b"\x1b[4:0m0\x1b[4:1m1\x1b[4:2m2\x1b[4:3m3\x1b[4:4m4\x1b[4:5m5\x1b[0m\r\n\
              go https://a.example/long",
        );
        let frame = rex_rune::terminal::Renderer::new()
            .unwrap()
            .frame(&terminal)
            .unwrap();
        let value = frame_value(&frame, false);
        let expected = ["none", "single", "double", "curly", "dotted", "dashed"];
        for (col, want) in expected.into_iter().enumerate() {
            assert_eq!(value["cells"][0][col]["text"], col.to_string());
            assert_eq!(value["cells"][0][col]["underline"], want);
        }
        let links = value["links"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["uri"], "https://a.example/long");
        assert_eq!(links[0]["start"], 15);
        assert_eq!(links[0]["end"], 36);
    }

    #[test]
    fn local_history_navigation_can_cancel_a_visible_unfocused_pane() {
        let model = split_fixture();
        let adapter = Adapter::default();
        let request = json!({"epoch":0,"session":"session-a","window":"window-a","pane":"pane-b"});
        assert!(
            adapter
                .connection_scope(&model, &request, true, false, true)
                .is_ok()
        );
        assert!(
            adapter
                .connection_scope(&model, &request, false, false, false)
                .is_err()
        );
    }

    fn split_fixture() -> HostModel {
        let mut model = attached_fixture();
        let window = &mut model.views.get_mut("session-a").unwrap().windows[0];
        window.layers[0].layout = Some(
            serde_json::from_value(json!({"split":{
                "direction":"horizontal","ratio":0.4,
                "before":{"block_id":"pane-a"},"after":{"block_id":"pane-b"}
            }}))
            .unwrap(),
        );
        window.layers[0].blocks.push(session::LayerBlock {
            block_id: Some("pane-b".into()),
            creator_name: Some("com.superlogical.terminal".into()),
            ..Default::default()
        });
        let second = model.terminals["pane-a"].clone();
        model.terminals.insert("pane-b".into(), second);
        model
    }

    #[test]
    fn scene_publishes_authoritative_rectangles_and_all_visible_terminal_states() {
        let model = split_fixture();
        let state = Adapter::default().state(&model);
        assert_eq!(state["panes"][0]["rect"], json!([0., 0., 0.4, 1.]));
        assert_eq!(state["panes"][1]["rect"], json!([0.4, 0., 0.6, 1.]));
        assert_eq!(state["panes"][1]["terminal"]["connected"], true);
        assert_eq!(state["panes"][1]["pane"], "pane-b");
        assert_eq!(state["dividers"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn reconnect_projection_keeps_local_selection_until_the_fresh_view_removes_it() {
        let mut model = split_fixture();
        let mut adapter = Adapter {
            pane: Some("pane-b".into()),
            ..Default::default()
        };
        assert_eq!(adapter.state(&model)["pane"], "pane-b");

        let old_view = model.views.remove("session-a").unwrap();
        model.reconnect_view = Some(("session-a".into(), Arc::new(old_view.clone())));
        model.connected = false;
        model.connection_epoch = 1;
        let paused = adapter.state(&model);
        assert_eq!(paused["session"], "session-a");
        assert_eq!(paused["window"], "window-a");
        assert_eq!(paused["pane"], "pane-b");
        assert_eq!(paused["terminal"]["connected"], false);
        let mut request =
            json!({"epoch":1,"session":"session-a","window":"window-a","pane":"pane-b"});
        assert!(adapter.connection(&model, &request, false).is_err());

        model.views.insert("session-a".into(), old_view);
        model.connected = true;
        let fresh = adapter.state(&model);
        assert_eq!(fresh["pane"], "pane-b");
        assert_eq!(fresh["terminal"]["connected"], true);
        assert!(adapter.connection(&model, &request, false).is_ok());
        request["epoch"] = json!(0);
        assert!(adapter.connection(&model, &request, false).is_err());

        // The fresh view wins even if the removed pane's data is still available.
        model.connected = false;
        model.views = fixture().views;
        assert_eq!(adapter.state(&model)["pane"], "pane-a");
        assert!(adapter.pane.is_none());
    }

    #[test]
    fn visible_owned_unselected_pane_can_resize_but_cannot_receive_typing() {
        let model = split_fixture();
        model.terminals["pane-b"].model.lock().unwrap().owner = true;
        let adapter = Adapter::default();
        let request = json!({"epoch":0,"session":"session-a","window":"window-a","pane":"pane-b"});
        assert!(adapter.connection(&model, &request, true).is_ok());
        assert!(adapter.connection(&model, &request, false).is_err());
    }

    #[test]
    fn focus_acknowledgment_restores_server_focus_authority() {
        let mut model = split_fixture();
        let mut adapter = Adapter {
            pane: Some("pane-a".into()),
            ..Default::default()
        };
        assert_eq!(adapter.state(&model)["pane"], "pane-a");
        model.views.get_mut("session-a").unwrap().windows[0].focused_block_id =
            Some("pane-b".into());
        assert_eq!(adapter.state(&model)["pane"], "pane-b");
    }
    #[test]
    fn old_connection_epoch_cannot_send_to_the_same_reconnected_pane() {
        let mut model = attached_fixture();
        model.connection_epoch = 7;
        let adapter = Adapter::default();
        assert!(
            adapter
                .connection(
                    &model,
                    &json!({"epoch":6,"session":"session-a","window":"window-a","pane":"pane-a"}),
                    false
                )
                .is_err()
        );
        assert!(
            adapter
                .connection(
                    &model,
                    &json!({"epoch":7,"session":"session-a","window":"window-a","pane":"pane-a"}),
                    false
                )
                .is_ok()
        );
    }

    #[test]
    fn scene_preserves_nested_and_floating_layer_order_and_omits_minimized_layers() {
        let mut model = fixture();
        let block = |id: &str| json!({"block_id":id,"creator_name":"com.superlogical.terminal"});
        model.views.get_mut("session-a").unwrap().windows[0] = serde_json::from_value(json!({
            "window_id":"window-a","focused_block_id":"pane-a","layers":[
                {"kind":"tiled","bounds":[0,0,1,1],"blocks":[block("pane-a"),block("pane-b"),block("pane-c")],
                 "layout":{"split":{"direction":"horizontal","ratio":0.4,"before":{"block_id":"pane-a"},
                  "after":{"split":{"direction":"vertical","ratio":0.5,"before":{"block_id":"pane-b"},"after":{"block_id":"pane-c"}}}}}},
                {"kind":"floating","bounds":[0.2,0.3,0.4,0.5],"blocks":[block("pane-d")],"layout":{"block_id":"pane-d"}},
                {"kind":"floating","state":"minimized","bounds":[0,0,1,1],"blocks":[block("pane-e")],"layout":{"block_id":"pane-e"}}
            ]})).unwrap();
        let state = Adapter::default().state(&model);
        assert_eq!(state["panes"].as_array().unwrap().len(), 4);
        assert_eq!(state["panes"][2]["rect"], json!([0.4, 0.5, 0.6, 0.5]));
        assert_eq!(state["panes"][3]["id"], "pane-d");
        assert_eq!(state["panes"][3]["rect"], json!([0.2, 0.3, 0.4, 0.5]));
    }
    #[test]
    fn local_history_remains_usable_while_terminal_input_is_paused() {
        let mut model = attached_fixture();
        model.connected = false;
        model.terminals["pane-a"]
            .model
            .lock()
            .unwrap()
            .control_connected = false;
        let request = json!({"epoch":0,"session":"session-a","window":"window-a","pane":"pane-a"});
        let adapter = Adapter::default();
        assert!(
            adapter
                .connection_scope(&model, &request, true, false, true)
                .is_ok()
        );
        assert!(adapter.connection(&model, &request, false).is_err());
    }
    #[test]
    fn a_returned_action_cannot_open_a_person_only_path_browser() {
        let mut model = fixture();
        let adapter = Adapter {
            keymap_generation: 7,
            ..Default::default()
        };
        assert!(crate::keymap::known("pane.insert_path"));
        model
            .client_actions
            .push(rex_rune::connection::actions::Queued {
                generation: 7,
                session: Some("session-a".into()),
                block: Some("pane-a".into()),
                action: rexrs::api::client::ClientAction {
                    action: "pane.insert_path".into(),
                    args: None,
                },
            });
        assert!(adapter.take_actions(&mut model).is_empty());
    }

    #[test]
    fn queued_client_actions_are_taken_once_and_reject_old_maps_targets_and_arguments() {
        let mut model = fixture();
        let adapter = Adapter {
            keymap_generation: 7,
            ..Default::default()
        };
        let queued = |generation, block: &str, args| rex_rune::connection::actions::Queued {
            generation,
            session: Some("session-a".into()),
            block: Some(block.into()),
            action: rexrs::api::client::ClientAction {
                action: "pane.copy".into(),
                args,
            },
        };
        model.client_actions = vec![
            queued(6, "pane-a", None),
            queued(7, "pane-b", None),
            queued(7, "pane-a", Some(json!({"unknown":true}))),
            queued(7, "pane-a", None),
        ];
        let actions = adapter.take_actions(&mut model);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["action"], "pane.copy");
        assert!(adapter.take_actions(&mut model).is_empty());
    }

    #[test]
    fn superseded_server_action_generation_never_reaches_the_host_worker() {
        let (host, requests) = host_fixture(fixture());
        let mut adapter = Adapter::default();
        assert!(
            adapter
                .handle(
                    &host,
                    &json!({"version":3,"epoch":0,"op":"action","generation":17,"action":"fixture"})
                )
                .is_err()
        );
        assert!(requests.is_empty());
    }

    #[test]
    fn server_action_cannot_follow_a_pane_into_a_different_window() {
        let mut model = fixture();
        let reply: rexrs::api::client::KeymapResponse = serde_json::from_value(json!({
            "config":{"path":"/private/config","exists":false,"generation":1,"hash":"test","instance_id":"test"},
            "actions":[{"name":"fixture","kind":"server","title":"Fixture"}],
            "bindings":[]
        })).unwrap();
        model.keymap = Some(std::sync::Arc::new(
            rex_rune::connection::keymap::Snapshot {
                generation: 0,
                resolved: rex_rune::keymap::Resolved::from_server(&reply, &Default::default()),
                reply,
            },
        ));
        let (host, requests) = host_fixture(model);
        let mut adapter = Adapter::default();
        let request = json!({"version":3,"epoch":0,"op":"action","generation":0,"revision":0,
            "action":"fixture","session":"session-a","window":"old-window","pane":"pane-a"});
        assert!(adapter.handle(&host, &request).is_err());
        assert!(requests.is_empty());
        let mut current = request;
        current["window"] = json!("window-a");
        adapter.handle(&host, &current).unwrap();
        assert!(matches!(
            requests.recv().unwrap(),
            HostCommand::Action { .. }
        ));
        assert!(requests.is_empty());
    }
}
