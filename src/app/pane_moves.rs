//! Captured requests for workspace layout edits, and closing every other pane of a tab.
//!
//! The server owns the layout. Move pane names two panes for `session.swap_blocks`: the
//! focused one and the one lying against the named side, so they trade places and every
//! split keeps its size. Resize pane names one border of the focused pane and its next ratio
//! for `session.resize_pane`, as a divider drag does. Which pane is beside which is read
//! from the server's layout (`layout::neighbour`, `layout::resized`); nothing is placed here.
use super::{
    panel::{PaneTarget, PanelKind},
    workspace::{HostId, Workspace},
};
use rex_rune::{
    connection::{
        HostCommand, HostModel,
        layout_requests::{Pane, Request, Scope, Unavailable},
    },
    layout::{self, Side},
};
use rune::Tx;
use serde_json::{Value, json};

/// The side a `direction` argument names.
pub fn side(args: &Value) -> Option<Side> {
    args["direction"].as_str().and_then(Side::parse)
}

/// The source belongs to a saved host, not a position in the workspace's host list.
#[derive(Clone, Debug)]
pub struct LayoutPaneTarget {
    pub host: HostId,
    pub scope: Scope,
    pub pane: Pane,
}

impl Workspace {
    fn layout_scope(&self) -> Option<Scope> {
        let model = self.model();
        Some(Scope {
            epoch: model.connection_epoch,
            session: model.selected.clone()?,
        })
    }

    pub(super) fn capture_layout_pane(&self, block: &str) -> Option<LayoutPaneTarget> {
        Some(LayoutPaneTarget {
            host: self.hosts[self.active].id,
            scope: self.layout_scope()?,
            pane: Pane::capture(self.model().window()?, block)?,
        })
    }

    fn focused_layout_pane(&mut self) -> Option<LayoutPaneTarget> {
        if !self.model().connected {
            self.notify(Unavailable::Disconnected.message());
            return None;
        }
        let source = self.capture_layout_pane(self.model().focused()?);
        if source.is_none() {
            self.notify(Unavailable::Stale.message());
        }
        source
    }

    pub(super) fn send_layout(&mut self, host: HostId, request: Request) {
        let Some(index) = self.host_index(host) else {
            self.notify(Unavailable::Stale.message());
            return;
        };
        match request.validate(&self.hosts[index].model) {
            Ok(()) => self.send(index, HostCommand::Layout(Box::new(request))),
            Err(reason) => self.notify(reason.message()),
        }
    }

    /// Trade the focused pane's place with its neighbour. At the edge of a tab or
    /// with a pane zoomed, there is no such pane.
    pub(super) fn move_pane(&mut self, side: Side) {
        let Some(source) = self.focused_layout_pane() else {
            return;
        };
        let Some(window) = self.model().window() else {
            return;
        };
        let Some(other) = layout::neighbour(window, &source.pane.block, side) else {
            return;
        };
        if let Some(destination) = Pane::capture(window, &other) {
            self.send_layout(
                source.host,
                Request::swap(source.scope, source.pane, destination),
            );
        } else {
            self.notify(Unavailable::Stale.message());
        }
    }

    /// Step a border from the last reported ratio. A held key cannot run ahead of
    /// the server view.
    pub(super) fn resize_pane(&mut self, side: Side, amount: f64) {
        if !self.model().connected {
            self.notify(Unavailable::Disconnected.message());
            return;
        }
        let model = self.model();
        let (Some(window), Some(block), Some(scope)) =
            (model.window(), model.focused(), self.layout_scope())
        else {
            return;
        };
        let Some(border) = layout::resized_by(window, block, side, amount / 100.) else {
            return;
        };
        if let Some(request) = Request::resize(scope, window, &border) {
            self.send_layout(self.hosts[self.active].id, request);
        } else {
            self.notify(Unavailable::Stale.message());
        }
    }

    pub(super) fn balance_splits(&mut self) {
        let model = self.model();
        let (Some(window), Some(scope)) = (model.window(), self.layout_scope()) else {
            return;
        };
        let Some(edits) = Request::balance(scope, window) else {
            self.notify(Unavailable::Stale.message());
            return;
        };
        if edits.is_empty() {
            return;
        }
        if let Some(reason) = edits.iter().find_map(|edit| edit.validate(model).err()) {
            self.notify(reason.message());
        } else {
            self.send(self.active, HostCommand::Balance(edits));
        }
    }

    pub(super) fn move_focused_pane_to_tab(&mut self, id: Option<&str>, tx: &mut Tx) {
        let Some(source) = self.focused_layout_pane() else {
            return;
        };
        if let Some(id) = id {
            self.move_layout_pane_to_tab(source, id, tx);
        } else {
            self.open_panel(
                PanelKind::MovePane(source),
                "Move pane to tab",
                &[("", "Filter tabs…", "")],
            );
            self.select_row(0);
        }
    }

    pub(super) fn choose_pane_destination(&mut self, id: &str, tx: &mut Tx) {
        let Some(PanelKind::MovePane(source)) = self.panel.as_ref().map(|p| &p.kind) else {
            return;
        };
        self.move_layout_pane_to_tab(source.clone(), id, tx);
    }

    pub(super) fn move_source_model(
        &self,
        source: &LayoutPaneTarget,
    ) -> Result<&HostModel, Unavailable> {
        let host = &self.hosts[self.active];
        let model = &host.model;
        if host.id != source.host {
            return Err(Unavailable::Stale);
        }
        source.scope.validate_pane(model, &source.pane)?;
        if model.selected.as_ref() != Some(&source.scope.session)
            || model.window().and_then(|w| w.window_id.as_ref()) != Some(&source.pane.window)
        {
            return Err(Unavailable::Stale);
        }
        Ok(model)
    }

    fn move_layout_pane_to_tab(&mut self, source: LayoutPaneTarget, id: &str, tx: &mut Tx) {
        let model = match self.move_source_model(&source) {
            Ok(model) => model,
            Err(reason) => {
                self.notify(reason.message());
                return;
            }
        };
        let anchor = source
            .scope
            .window(model, id)
            .filter(|_| id != source.pane.window)
            .and_then(|window| {
                window
                    .focused_block_id
                    .iter()
                    .map(String::as_str)
                    .chain(
                        window
                            .layers
                            .iter()
                            .flat_map(|l| &l.blocks)
                            .filter_map(|b| b.block_id.as_deref()),
                    )
                    .find_map(|id| Pane::capture(window, id))
            });
        let Some(anchor) = anchor else {
            self.notify("Choose another tab with a pane in the same session.");
            return;
        };
        self.close_panel(tx);
        self.send_layout(
            source.host,
            Request::move_pane(source.scope, source.pane, anchor, Side::Right),
        );
    }

    /// The other panes of `target`'s tab, in every layer of it.
    pub(super) fn other_panes(&self, target: &PaneTarget) -> Vec<String> {
        self.pane_window(target)
            .into_iter()
            .flat_map(|window| &window.layers)
            .flat_map(|layer| &layer.blocks)
            .filter_map(|block| block.block_id.clone())
            .filter(|id| *id != target.block)
            .collect()
    }

    /// Ask before closing every pane of `target`'s tab but `target`.
    pub(super) fn close_other_panes(&mut self, target: PaneTarget) {
        let others = self.other_panes(&target);
        if others.is_empty() {
            return;
        }
        let (title, which) = match others.len() {
            1 => (
                format!("Close the other pane in {}?", target.tab),
                "the other pane".to_owned(),
            ),
            n => (
                format!("Close {n} other panes in {}?", target.tab),
                format!("each of the {n} other panes"),
            ),
        };
        let description = format!(
            "Ends the program in {which} on {}; {} stays open. Closing the app itself keeps programs running.",
            self.settings.hosts[target.host].label, target.name
        );
        // The panes named now are the ones that close, not ones opened meanwhile.
        self.confirm(
            &title,
            "block.close",
            json!({"session_id": target.session, "block_ids": others}),
            &description,
        );
        self.panel.as_mut().unwrap().target = Some(target);
    }

    /// A confirmed Close other panes: one `block.close` a pane, once. A pane that closed
    /// since the question was asked is skipped, and nothing closes when the pane that was
    /// to stay is gone.
    pub(super) fn confirmed_pane_close(&mut self, target: &PaneTarget, payload: &Value) {
        if !self.target_exists(target) {
            self.inform("That pane is no longer available.");
            return;
        }
        let open = self.other_panes(target);
        let named = payload["block_ids"].as_array().into_iter().flatten();
        for id in named.filter_map(Value::as_str) {
            if open.iter().any(|block| block == id) {
                self.send(
                    target.host,
                    HostCommand::Request {
                        method: "block.close".into(),
                        payload: json!({"session_id": target.session, "block_id": id}),
                    },
                );
            }
        }
    }
}
