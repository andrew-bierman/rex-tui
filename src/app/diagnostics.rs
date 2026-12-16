//! Local Diagnostics. The dialog owns its selection and shows static placeholders.
use super::{
    dialogs::{modal_frame, title},
    panel::PanelKind,
    settings_kit::{button, footnote, on_return},
    theme::*,
    widgets::{Pill, glyph},
    workspace::Workspace,
};
use rune::{Cursor, El, Icon, ScrollSpec, col, el, row, text};
use rune_kit::IconButton;

pub const ACTION: &str = "app.diagnostics";
const HEADER: f32 = 56.;
const PAGE_PADDING: f32 = 20.;
const SCROLL: ScrollSpec = ScrollSpec {
    stick_bottom: false,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    Binary,
    Server,
    Api,
    Hosts,
    Network,
    Rendering,
}

impl Section {
    const ALL: [Self; 6] = [
        Self::Binary,
        Self::Server,
        Self::Api,
        Self::Hosts,
        Self::Network,
        Self::Rendering,
    ];

    fn heading(self) -> (&'static str, &'static str, &'static Icon) {
        match self {
            Self::Binary => ("Rex Binary", "Local installation", &TERMINAL),
            Self::Server => ("Rex Server", "Active connection", &SERVER),
            Self::Api => ("Rex API", "Control protocol", &COMMAND),
            Self::Hosts => ("Hosts", "Saved connections", &SIDEBAR),
            Self::Network => ("Network", "Traffic recording", &NETWORK),
            Self::Rendering => ("Rendering", "Display and GPU", &MONITOR),
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Binary => "See Settings → Developer for the local Rex CLI.",
            Self::Server => "See Settings → Server for the last report from the active host.",
            Self::Api => "The API console is unavailable in this version.",
            Self::Hosts => "See Settings → Remote Hosts for saved connections.",
            Self::Network => "This version does not record network traffic.",
            Self::Rendering => "Frame timing and GPU statistics are unavailable in this version.",
        }
    }

    fn details(self) -> &'static str {
        match self {
            Self::Binary => "Binary provenance and build details are planned for this section.",
            Self::Server => "Server reports and runtime details are planned for this section.",
            Self::Api => {
                "Protocol capabilities and request inspection are planned for this section."
            }
            Self::Hosts => "Connection configuration and status are planned for this section.",
            Self::Network => "Traffic recording and inspection are planned for this section.",
            Self::Rendering => "Frame timing and GPU diagnostics are planned for this section.",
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
            section: Section::Server,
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
        .scroll(SCROLL)
        .role("tablist")
        .label("Diagnostics")
        .focus_group();
    for section in Section::ALL {
        let (name, _, icon) = section.heading();
        let selected = current == section;
        let select = move |s: &mut Workspace, _: &mut rune::Tx| {
            if let Some(PanelKind::Diagnostics(d)) = s.panel.as_mut().map(|p| &mut p.kind) {
                d.section = section;
            }
        };
        let indicator = el().size(3., 16.).radius(1.5);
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
            .on_press_tx(select)
            .child(if selected {
                indicator.key("diagnostics-selection").fill(rgb(accent()))
            } else {
                indicator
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
            // Rune's restricted Tab order includes controls with a key handler.
            on_return(item.fill(white(0.09)).autofocus(), select)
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
    let overlay = width < 900.;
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
                        .key("diagnostics-section-title")
                        .font(strong(15.))
                        .color(rgb(ink()))
                        .truncate(),
                )
                .child(text(subtitle).font(ui(12.)).color(rgb(muted())).truncate()),
        )
        .child(button(
            "diagnostics-toggle",
            if d.inspector {
                "Hide inspector"
            } else {
                "Show inspector"
            },
            Pill::Neutral,
            |s, tx| {
                if !tx.key_repeat()
                    && let Some(PanelKind::Diagnostics(d)) = s.panel.as_mut().map(|p| &mut p.kind)
                {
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

    let mut page_text = footnote(d.section.summary()).key("diagnostics-page-text");
    if overlay && d.inspector {
        // Wrap in the exposed column while leaving the page surface in place.
        page_text = page_text.max_w((width - nav - inspector - 2. * PAGE_PADDING).max(0.));
    }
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
                .scroll(SCROLL)
                .child(page_text),
        );
    if d.inspector {
        let details = col()
            .key("diagnostics-inspector")
            .w(inspector)
            .h_full()
            .padding(16.)
            .gap(8.)
            .fill(rgb(card()))
            .scroll(SCROLL)
            .child(text("Inspector").font(medium(13.)).color(rgb(muted())))
            .child(
                text(d.section.details())
                    .key("diagnostics-inspector-text")
                    .font(ui(13.))
                    .color(rgb(ink()))
                    .wrap(),
            );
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
            .on_key(super::input::diagnostics_key)
            .on_key_up(super::input::on_key_up)
            .child(header)
            .child(body),
    )
}
