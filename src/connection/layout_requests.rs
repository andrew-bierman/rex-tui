//! Captured membership for layout edits whose wire methods only take block IDs.
use super::HostModel;
use crate::layout::{self, Divider, Side, SplitChild};
use rexrs::api::session::{Layer, Window};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Scope {
    pub epoch: u64,
    pub session: String,
}

impl Scope {
    fn validate(&self, model: &HostModel) -> Result<(), Unavailable> {
        if !model.connected {
            Err(Unavailable::Disconnected)
        } else if model.connection_epoch != self.epoch {
            Err(Unavailable::Reconnected)
        } else {
            Ok(())
        }
    }

    pub fn window<'a>(&self, model: &'a HostModel, id: &str) -> Option<&'a Window> {
        model
            .views
            .get(&self.session)?
            .windows
            .iter()
            .find(|window| window.window_id.as_deref() == Some(id))
    }

    pub fn validate_pane(&self, model: &HostModel, pane: &Pane) -> Result<(), Unavailable> {
        self.validate(model)?;
        pane.layer(self, model).ok_or(Unavailable::Stale)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Disconnected,
    Reconnected,
    Stale,
}

impl Unavailable {
    pub fn message(self) -> &'static str {
        match self {
            Self::Disconnected => "Layout change skipped because the host is disconnected.",
            Self::Reconnected => "Layout change skipped because the connection changed.",
            Self::Stale => "Layout change skipped because the pane or its layout changed.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LayerId {
    Id(String),
    // Older views can omit the ID. In that case a unique layer of this kind in the
    // window identifies it. Two unnamed layers of the same kind are ambiguous.
    Kind(String),
}

impl LayerId {
    fn capture(window: &Window, layer: &Layer) -> Option<Self> {
        if let Some(id) = &layer.layer_id {
            Some(Self::Id(id.clone()))
        } else if window
            .layers
            .iter()
            .filter(|l| l.kind == layer.kind)
            .count()
            == 1
        {
            Some(Self::Kind(layer.kind.clone()))
        } else {
            None
        }
    }
}

/// A block and the exact window and layer it belonged to when the user chose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    pub window: String,
    pub block: String,
    layer: LayerId,
}

impl Pane {
    pub fn capture(window: &Window, block: &str) -> Option<Self> {
        let layer = window.layers.iter().find(|layer| {
            layer
                .blocks
                .iter()
                .any(|b| b.block_id.as_deref() == Some(block))
        })?;
        Some(Self {
            window: window.window_id.clone()?,
            block: block.into(),
            layer: LayerId::capture(window, layer)?,
        })
    }

    fn layer<'a>(&self, scope: &Scope, model: &'a HostModel) -> Option<&'a Layer> {
        self.layer_in(scope.window(model, &self.window)?)
    }

    fn layer_in<'a>(&self, window: &'a Window) -> Option<&'a Layer> {
        window.layers.iter().find(|layer| {
            layer
                .blocks
                .iter()
                .any(|b| b.block_id.as_deref() == Some(&self.block))
                && LayerId::capture(window, layer).as_ref() == Some(&self.layer)
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SplitId {
    Id(String),
    Path(Vec<SplitChild>),
}

#[derive(Debug)]
enum Edit {
    Swap,
    Move(Side),
    Resize {
        split: SplitId,
        horizontal: bool,
        ratio: f64,
    },
}

/// One attempt against the server layout cached on the captured host and epoch.
/// Each host's dedicated queue selects its worker, so the scope cannot migrate to
/// another worker after the UI resolves the saved host ID.
#[derive(Debug)]
pub struct Request {
    scope: Scope,
    first: Pane,
    second: Pane,
    edit: Edit,
}

impl Request {
    pub fn swap(scope: Scope, source: Pane, destination: Pane) -> Self {
        Self {
            scope,
            first: source,
            second: destination,
            edit: Edit::Swap,
        }
    }

    pub fn move_pane(scope: Scope, source: Pane, anchor: Pane, side: Side) -> Self {
        Self {
            scope,
            first: source,
            second: anchor,
            edit: Edit::Move(side),
        }
    }

    pub fn resize(scope: Scope, window: &Window, divider: &Divider) -> Option<Self> {
        let first = Pane::capture(window, &divider.before)?;
        let second = Pane::capture(window, &divider.after)?;
        let split = if let Some(id) = &divider.split_id {
            SplitId::Id(id.clone())
        } else {
            let node = first.layer_in(window)?.layout.as_ref()?;
            let (_, path) = layout::split_between(node, &first.block, &second.block)?;
            SplitId::Path(path)
        };
        Some(Self {
            scope,
            first,
            second,
            edit: Edit::Resize {
                split,
                horizontal: divider.horizontal,
                ratio: divider.ratio,
            },
        })
    }

    pub fn balance(scope: Scope, window: &Window) -> Option<Vec<Self>> {
        layout::balanced(window)
            .iter()
            .map(|divider| Self::resize(scope.clone(), window, divider))
            .collect()
    }

    pub(super) fn session(&self) -> &str {
        &self.scope.session
    }

    pub fn validate(&self, model: &HostModel) -> Result<(), Unavailable> {
        self.scope.validate(model)?;
        if self.first.block == self.second.block {
            return Err(Unavailable::Stale);
        }
        let first = self
            .first
            .layer(&self.scope, model)
            .ok_or(Unavailable::Stale)?;
        let second = self
            .second
            .layer(&self.scope, model)
            .ok_or(Unavailable::Stale)?;
        match &self.edit {
            Edit::Swap if self.first.window != self.second.window => Err(Unavailable::Stale),
            Edit::Resize {
                split, horizontal, ..
            } => {
                let same_boundary = std::ptr::eq(first, second)
                    && first
                        .layout
                        .as_ref()
                        .and_then(|node| {
                            layout::split_between(node, &self.first.block, &self.second.block)
                        })
                        .is_some_and(|(boundary, path)| {
                            let same_split = match split {
                                SplitId::Id(id) => boundary.split_id.as_ref() == Some(id),
                                SplitId::Path(expected) => {
                                    boundary.split_id.is_none() && *expected == path
                                }
                            };
                            same_split
                                && (boundary.direction != rexrs::api::Direction::Vertical)
                                    == *horizontal
                        });
                if same_boundary {
                    Ok(())
                } else {
                    Err(Unavailable::Stale)
                }
            }
            _ => Ok(()),
        }
    }

    pub fn wire(&self) -> (&'static str, Value) {
        let session = &self.scope.session;
        let first = &self.first.block;
        let second = &self.second.block;
        match self.edit {
            Edit::Swap => (
                "session.swap_blocks",
                json!({"session_id": session, "block_id": first, "other_block_id": second}),
            ),
            Edit::Move(side) => {
                let (direction, side) = match side {
                    Side::Left => ("horizontal", "before"),
                    Side::Right => ("horizontal", "after"),
                    Side::Up => ("vertical", "before"),
                    Side::Down => ("vertical", "after"),
                };
                (
                    "session.move_block",
                    json!({"session_id": session, "block_id": first, "anchor_block_id": second,
                        "direction": direction, "side": side}),
                )
            }
            Edit::Resize {
                horizontal, ratio, ..
            } => (
                "session.resize_pane",
                json!({"session_id": session, "before_block_id": first, "after_block_id": second,
                    "direction": if horizontal { "horizontal" } else { "vertical" }, "ratio": ratio}),
            ),
        }
    }
}
