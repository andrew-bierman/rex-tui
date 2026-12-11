//! Drag a pane header to swap panes or move a pane beside another. Only the cue is local.
use super::{
    pane_moves::LayoutPaneTarget,
    panes::{self, Surface},
    theme::*,
    toolbar_reveal,
    workspace::Workspace,
};
use rex_rune::{
    connection::layout_requests::{Pane, Request, Unavailable},
    layout::Side,
};
use rune::{Drag, El, Phase, Picked, Tx, el, text};

const THRESHOLD: f32 = 4.;
const EDGE_MAX: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Swap,
    Move(Side),
}

#[derive(Clone, PartialEq)]
pub(super) struct Drop {
    pub(super) pane: Pane,
    operation: Operation,
}

impl Drop {
    pub(super) fn cue(&self, w: f32, h: f32, generation: u32) -> El {
        let target = self.clone();
        let color = rgb(accent());
        let mut cue = el()
            .key(format!("pane-drop-cue:{generation}"))
            .on_drawn_layout_tx(move |s: &mut Workspace, _, tx| {
                if let Some(drag) = &mut s.pane_drag
                    && drag.generation == generation
                    && drag.preview.as_ref() == Some(&target)
                {
                    drag.shown = true;
                }
                tx.live_only();
            })
            .absolute(0., 0.)
            .size(w, h)
            .center()
            .motion(STILL)
            .transition(no_presence())
            .inert();
        let label = match self.operation {
            Operation::Swap => {
                cue = cue
                    .radius(CARD_RADIUS)
                    .border(2., color)
                    .fill(color.alpha(0.10));
                "Swap panes"
            }
            Operation::Move(side) => {
                let inset = 5_f32.min(w / 4.).min(h / 4.);
                let marker = el().fill(color).radius(2.);
                let (marker, label) = match side {
                    Side::Left => (
                        marker
                            .pin(Some(inset), Some(inset), None, Some(inset))
                            .w(4.),
                        "Move left",
                    ),
                    Side::Right => (
                        marker
                            .pin(None, Some(inset), Some(inset), Some(inset))
                            .w(4.),
                        "Move right",
                    ),
                    Side::Up => (
                        marker
                            .pin(Some(inset), Some(inset), Some(inset), None)
                            .h(4.),
                        "Move above",
                    ),
                    Side::Down => (
                        marker
                            .pin(Some(inset), None, Some(inset), Some(inset))
                            .h(4.),
                        "Move below",
                    ),
                };
                cue = cue.child(marker);
                label
            }
        };
        cue.child(
            el().center()
                .px(8.)
                .h(24.)
                .max_w((w - 12.).max(0.))
                .radius(8.)
                .fill(rgb(popover()))
                .border(1., color)
                .child(text(label).font(medium(11.)).color(rgb(ink())).truncate()),
        )
    }
}

pub(super) struct PaneDrag {
    source: LayoutPaneTarget,
    area: [f32; 4],
    scale: f32,
    surfaces: Vec<Surface>,
    moved: bool,
    preview: Option<Drop>,
    generation: u32,
    shown: bool,
}

fn contains([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

fn operation([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> Operation {
    let distances = [px - x, x + w - px, py - y, y + h - py];
    let x_band = EDGE_MAX.min(w / 4.);
    let y_band = EDGE_MAX.min(h / 4.);
    // Smaller fractions are nearer their edge. Iteration order breaks exact corner ties.
    let mut best = 1.;
    let mut operation = Operation::Swap;
    for ((side, distance), band) in Side::ALL
        .into_iter()
        .zip(distances)
        .zip([x_band, x_band, y_band, y_band])
    {
        let fraction = distance / band;
        if fraction < best {
            best = fraction;
            operation = Operation::Move(side);
        }
    }
    operation
}

impl PaneDrag {
    fn start(s: &Workspace, block: &str) -> Option<Self> {
        let source = s.capture_layout_pane(block)?;
        let model = s.move_source_model(&source).ok()?;
        let window = model.window()?;
        if !s.window_focused || s.panel.is_some() || window.zoomed_block_id.is_some() {
            return None;
        }
        let surfaces = panes::surfaces(s, window);
        let mut cards = surfaces.iter().filter_map(|surface| match surface {
            Surface::Card(pane, _) => Some(pane.block.as_str()),
            _ => None,
        });
        if cards.clone().count() < 2 || !cards.any(|id| id == block) {
            return None;
        }
        Some(Self {
            source,
            area: s.area,
            scale: s.ui_scale(),
            surfaces,
            moved: false,
            preview: None,
            generation: 0,
            shown: false,
        })
    }

    fn scope_valid(&self, s: &Workspace) -> bool {
        s.window_focused
            && s.panel.is_none()
            && self.area == s.area
            && self.scale == s.ui_scale()
            && s.move_source_model(&self.source).is_ok()
    }

    fn valid(&self, s: &Workspace) -> bool {
        self.scope_valid(s)
            && s.model().window().is_some_and(|window| {
                window.zoomed_block_id.is_none() && self.surfaces == panes::surfaces(s, window)
            })
    }

    fn pick(&self, s: &Workspace, point: [f32; 2], picked: Option<Picked>) -> Option<Drop> {
        let root = point.map(|coordinate| coordinate / self.scale);
        if !contains(self.area, root) || root[1] < toolbar_reveal::shown_height(s) {
            return None;
        }
        let local = [root[0] - self.area[0], root[1] - self.area[1]];
        let surface = self
            .surfaces
            .iter()
            .rev()
            .find(|r| contains(r.rect(), local))?;
        let Surface::Card(card, rect) = surface else {
            return None;
        };
        if card.block == self.source.pane.block {
            return None;
        }
        // Account for Rune's actual paint order, clipping, and surfaces above the pane
        // area, including floating status, notices and the window's resize edges.
        let key = format!("pane:{}", card.block);
        if !picked?.path().split('/').any(|part| part == key) {
            return None;
        }
        Some(Drop {
            pane: Pane::capture(s.model().window()?, &card.block)?,
            operation: operation(*rect, local),
        })
    }

    fn commit(self, s: &mut Workspace, drop: Drop) {
        let LayoutPaneTarget { host, scope, pane } = self.source;
        let request = match drop.operation {
            Operation::Swap => Request::swap(scope, pane, drop.pane),
            Operation::Move(side) => Request::move_pane(scope, pane, drop.pane, side),
        };
        s.send_layout(host, request);
    }
}

impl Workspace {
    pub(super) fn validate_pane_drag(&mut self) -> bool {
        if self
            .pane_drag
            .as_ref()
            .is_some_and(|drag| !drag.valid(self))
        {
            self.cancel_pane_drag(true);
            return true;
        }
        false
    }

    pub(super) fn cancel_pane_drag(&mut self, stale: bool) {
        if let Some(drag) = self.pane_drag.take()
            && stale
            && drag.shown
        {
            self.notify(Unavailable::Stale.message());
        }
    }

    pub(super) fn holds_pane_header(&self, block: &str) -> bool {
        self.pane_drag
            .as_ref()
            .is_some_and(|drag| drag.source.pane.block == block)
    }

    pub(super) fn pane_drop_cue(&self, surfaces: &[Surface]) -> Option<(&Drop, u32)> {
        let drag = self.pane_drag.as_ref()?;
        if !drag.scope_valid(self) || drag.surfaces != surfaces {
            return None;
        }
        Some((drag.preview.as_ref()?, drag.generation))
    }
}

pub(super) fn handle_drag(s: &mut Workspace, block: &str, g: &Drag, tx: &mut Tx) {
    if g.phase == Phase::Down {
        s.pane_drag = PaneDrag::start(s, block);
        return;
    }
    let Some(drag) = s.pane_drag.take() else {
        return;
    };
    if g.cancelled() {
        return;
    }
    if !drag.valid(s) {
        if drag.shown {
            s.notify(Unavailable::Stale.message());
        }
        return;
    }
    let phase = g.phase;
    let travel = g.dx.hypot(g.dy);
    let point @ [x, y] = g.window_point();
    tx.element_at(x, y, move |s: &mut Workspace, picked, _| {
        drag.update(s, phase, travel, point, picked);
    });
}

impl PaneDrag {
    fn update(
        mut self,
        s: &mut Workspace,
        phase: Phase,
        travel: f32,
        point: [f32; 2],
        picked: Option<Picked>,
    ) {
        let drop = self.pick(s, point, picked);
        if phase == Phase::Up {
            // Rune may deliver a Move for the release coordinates immediately before Up.
            // Authorize only the target and operation for which it drew the cue.
            if let Some(drop) =
                drop.filter(|drop| self.shown && Some(drop) == self.preview.as_ref())
            {
                self.commit(s, drop);
            }
        } else {
            self.moved |= travel > THRESHOLD * self.scale;
            let preview = if self.moved { drop } else { None };
            if preview != self.preview {
                self.preview = preview;
                self.generation += 1;
                self.shown = false;
            }
            s.pane_drag = Some(self);
        }
    }
}
