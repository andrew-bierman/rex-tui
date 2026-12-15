//! Local Diagnostics. The dialog owns its selection and reads only cached facts.
use super::{
    dialogs::{modal_frame, title},
    panel::PanelKind,
    settings_kit::{button, footnote},
    theme::*,
    widgets::{Pill, glyph},
    workspace::Workspace,
};
use rune::{Cursor, El, Icon, ScrollSpec, col, row, text};
use rune_kit::IconButton;

pub const ACTION: &str = "app.diagnostics";
const HEADER: f32 = 56.;
const PAGE_PADDING: f32 = 20.;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    Cli,
    Server,
    Api,
    Hosts,
    Network,
    Rendering,
}

impl Section {
    const ALL: [Self; 6] = [
        Self::Cli,
        Self::Server,
        Self::Api,
        Self::Hosts,
        Self::Network,
        Self::Rendering,
    ];

    fn heading(self) -> (&'static str, &'static str, &'static Icon) {
        match self {
            Self::Cli => ("Rex CLI", "Local installation", &TERMINAL),
            Self::Server => ("Rex Server", "Active connection", &SERVER),
            Self::Api => ("Rex API", "Control protocol", &COMMAND),
            Self::Hosts => ("Hosts", "Saved connections", &SIDEBAR),
            Self::Network => ("Network", "Traffic recording", &NETWORK),
            Self::Rendering => ("Rendering", "Display and GPU", &MONITOR),
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Cli => "See Settings → Developer for the local Rex CLI.",
            Self::Server => "See Settings → Server for the last report from the active host.",
            Self::Api => "The API console is unavailable in this version.",
            Self::Hosts => "See Settings → Remote Hosts for saved connections.",
            Self::Network => "This version does not record network traffic.",
            Self::Rendering => "Frame timing and GPU statistics are unavailable in this version.",
        }
    }

    fn fact(self, s: &Workspace) -> (&'static str, String) {
        let connected = s
            .hosts
            .get(s.active)
            .map(|h| &h.model)
            .filter(|m| m.connected);
        match self {
            Self::Cli => (
                "Rex Rune version",
                rex_rune::format_version(env!("CARGO_PKG_VERSION")),
            ),
            Self::Server => (
                "Connection",
                if connected.is_some() {
                    "Connected"
                } else {
                    "Disconnected"
                }
                .into(),
            ),
            Self::Api => (
                "API revision",
                connected
                    .filter(|m| m.protocol.api_revision > 0)
                    .map_or_else(
                        || "Not reported".into(),
                        |m| m.protocol.api_revision.to_string(),
                    ),
            ),
            Self::Hosts => ("Saved hosts", s.settings.hosts.len().to_string()),
            Self::Network => ("Recording", "Off".into()),
            Self::Rendering => (
                "Interface zoom",
                format!("{:.0}%", s.settings.ui_scale * 100.),
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Dialog {
    section: Section,
    inspector: bool,
}

pub fn open(s: &mut Workspace) {
    s.open_panel(
        PanelKind::Diagnostics(Dialog {
            section: Section::Cli,
            inspector: false,
        }),
        "Diagnostics",
        &[],
    );
}

fn sidebar(current: Section, width: f32) -> El {
    let mut list = col()
        .w(width)
        .h_full()
        .padding(8.)
        .gap(2.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .role("tablist")
        .label("Diagnostics")
        .focus_group();
    for section in Section::ALL {
        let (name, _, icon) = section.heading();
        let selected = current == section;
        let item = row()
            .key(format!("diagnostics:{name}"))
            .role("tab")
            .label(name)
            .w_full()
            .h(32.)
            .px(6.)
            .gap(8.)
            .center_y()
            .radius(8.)
            .cursor(Cursor::Pointer)
            .focusable(true)
            .focus_selected(selected)
            .focus_ring(2., 0., rgb(accent()))
            .on_press(move |s: &mut Workspace| {
                if let Some(PanelKind::Diagnostics(d)) = s.panel.as_mut().map(|p| &mut p.kind) {
                    d.section = section;
                }
            })
            .child(glyph(
                icon,
                16.,
                rgb(if selected { accent() } else { muted() }),
            ))
            .child(
                text(name)
                    .font(medium(13.))
                    .color(rgb(if selected { ink() } else { muted() }))
                    .truncate()
                    .shrink(),
            );
        list = list.child(if selected {
            item.fill(white(0.09)).autofocus()
        } else {
            item.hover(white(0.05))
        });
    }
    list
}

pub fn dialog(s: &Workspace, d: &Dialog, viewport: [f32; 2]) -> El {
    let width = (viewport[0] - 24.).clamp(0., 960.);
    let height = (viewport[1] - 24.).clamp(HEADER, 600.);
    let nav = 152f32.min(width * 0.36);
    let overlay = viewport[0] < 900.;
    let inspector = 280f32.min(width - nav);
    let (name, subtitle, _) = d.section.heading();
    let header = row()
        .key("diagnostics-header")
        .w_full()
        .h(HEADER)
        .px(12.)
        .gap(8.)
        .center_y()
        .fill(rgb(popover()))
        .children((width >= 500.).then(|| title("Diagnostics").w(nav - 8.)))
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .child(
                    text(name)
                        .key("diagnostics-heading")
                        .font(strong(15.))
                        .color(rgb(ink()))
                        .truncate(),
                )
                .child(text(subtitle).font(ui(12.)).color(rgb(muted())).truncate()),
        )
        .child(button(
            "diagnostics-toggle",
            if d.inspector {
                "Hide Inspector"
            } else {
                "Show Inspector"
            },
            Pill::Neutral,
            |s, _| {
                if let Some(PanelKind::Diagnostics(d)) = s.panel.as_mut().map(|p| &mut p.kind) {
                    d.inspector = !d.inspector;
                }
            },
        ))
        .child(
            IconButton::new(&CLOSE)
                .label("Close Diagnostics")
                .on_press_tx(Workspace::close_panel)
                .build(kit())
                .key("close-diagnostics"),
        );

    let summary = footnote(d.section.summary()).key("diagnostics-summary");
    let summary = if d.inspector && overlay {
        summary.max_w((width - nav - inspector - 2. * PAGE_PADDING).max(0.))
    } else {
        summary
    };

    let mut body = row()
        .w_full()
        .h(height - HEADER)
        .child(sidebar(d.section, nav))
        .child(
            col()
                .key("diagnostics-page")
                .grow(1.)
                .min_w(0.)
                .h_full()
                .padding(PAGE_PADDING)
                .fill(rgb(ground()))
                .child(summary),
        );
    if d.inspector {
        let (label, value) = d.section.fact(s);
        let details = col()
            .key("diagnostics-inspector")
            .w(inspector)
            .h_full()
            .padding(16.)
            .gap(8.)
            .fill(rgb(card()))
            .child(text(label).font(medium(13.)).color(rgb(muted())))
            .child(text(value).font(strong(15.)).color(rgb(ink())).wrap());
        body = body.child(if overlay {
            details.absolute(width - inspector, 0.)
        } else {
            details
        });
    }
    modal_frame(
        s,
        col()
            .size(width, height)
            .clip_rounded(16.)
            .child(header)
            .child(body),
    )
}
