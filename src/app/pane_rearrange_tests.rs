use super::{
    click,
    floating_tests::{floating_workspace, layer, tiled},
    live_terminal, press, requests, runtime, secondary_click,
};
use crate::app::{
    panel::{Intent, PanelKind},
    workspace::Workspace,
};
use rex_rune::{
    connection::{HostCommand, HostModel},
    settings::{PaneDensity, PaneHeader, interface::ToolbarBehavior},
};
use rune::{ElementInfo, Key, Runtime, motion_gate::Run};
use serde_json::json;

fn two_panes() -> (Workspace, flume::Receiver<HostCommand>) {
    floating_workspace(10, vec![tiled(&["block:a", "block:b"])], "block:a")
}

fn element(rt: &Runtime<Workspace>, key: &str) -> Option<ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn rect(rt: &Runtime<Workspace>, key: &str) -> [f32; 4] {
    element(rt, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .rect
}

fn assert_rect_near(actual: [f32; 4], expected: [f32; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.5),
        "{actual:?} != {expected:?}"
    );
}

fn at([x, y, w, h]: [f32; 4], u: f32, v: f32) -> (f32, f32) {
    (x + w * u, y + h * v)
}

fn center(rt: &Runtime<Workspace>, key: &str) -> (f32, f32) {
    at(rect(rt, key), 0.5, 0.5)
}

fn tick(rt: &mut Runtime<Workspace>) {
    for _ in 0..35 {
        rt.frame(1. / 60.);
    }
}

fn drawn(ws: Workspace) -> Runtime<Workspace> {
    let mut rt = runtime(ws);
    tick(&mut rt);
    rt
}

fn begin(rt: &mut Runtime<Workspace>) {
    let (x, y) = at(rect(rt, "pane-header:block:a"), 0.18, 0.5);
    rt.pointer_down(x, y);
    rt.frame(1. / 60.);
}

fn move_to(rt: &mut Runtime<Workspace>, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    tick(rt);
}

fn release(rt: &mut Runtime<Workspace>, (x, y): (f32, f32)) {
    rt.pointer_up(x, y);
    rt.frame(1. / 60.);
}

fn drop_cue(rt: &Runtime<Workspace>) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|key| key.starts_with("pane-drop-cue:"))
    })
}

fn cue(rt: &Runtime<Workspace>, block: &str, label: &str) {
    let cue = drop_cue(rt).unwrap_or_else(|| {
        panic!(
            "expected {label} on {block}, capture={}, area={:?}",
            rt.state.pane_drag.is_some(),
            rt.state.area
        )
    });
    assert!(
        cue.inert && cue.path.contains(&format!("pane:{block}")),
        "{}",
        cue.path
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.path.starts_with(&cue.path) && e.text.as_deref() == Some(label)),
        "expected {label} under {}",
        cue.path,
    );
}

fn report(rt: &mut Runtime<Workspace>, edit: impl FnOnce(&mut HostModel)) {
    rt.update(|s, tx| {
        let mut model = s.hosts[0].model.clone();
        edit(&mut model);
        *s.hosts[0].connection.model.lock().unwrap() = model;
        s.sync(0, tx);
    });
    tick(rt);
}

#[test]
fn header_drag_releases_exactly_one_scoped_move_or_swap_at_scaled_positions() {
    let (mut ws, host) = two_panes();
    if !ws.sidebar.is_open() {
        ws.sidebar.toggle();
    }
    ws.settings.ui_scale = 1.5;
    let mut rt = drawn(ws);
    tick(&mut rt);
    let source = rect(&rt, "pane:block:a");
    let target @ [x, y, w, h] = rect(&rt, "pane:block:b");
    assert!(source[0] > 0. && source[1] > 0.);

    let swap = json!({"session_id":"s", "block_id":"block:a", "other_block_id":"block:b"});
    for (point, label, direction, side) in [
        ((x + 12., y + h / 2.), "Move left", "horizontal", "before"),
        (
            (x + w - 12., y + h / 2.),
            "Move right",
            "horizontal",
            "after",
        ),
        ((x + w / 2., y + 12.), "Move above", "vertical", "before"),
        ((x + w / 2., y + h - 12.), "Move below", "vertical", "after"),
        (at(target, 0.5, 0.5), "Swap panes", "", ""),
    ] {
        begin(&mut rt);
        move_to(&mut rt, point);
        cue(&rt, "block:b", label);
        assert!(requests(&host).is_empty());
        assert_rect_near(rect(&rt, "pane:block:a"), source);
        release(&mut rt, point);
        assert!(drop_cue(&rt).is_none());
        let (method, payload) = if direction.is_empty() {
            ("session.swap_blocks", swap.clone())
        } else {
            (
                "session.move_block",
                json!({"session_id":"s", "block_id":"block:a",
                "anchor_block_id":"block:b", "direction":direction, "side":side}),
            )
        };
        assert_eq!(requests(&host), vec![(method.into(), "s".into(), payload)]);
        assert_rect_near(rect(&rt, "pane:block:a"), source);
        assert_rect_near(rect(&rt, "pane:block:b"), target);
    }
    report(&mut rt, |model| {
        let view = model.views.get_mut("s").unwrap();
        view.revision += 1;
        view.windows[0].layers[0].layout =
            serde_json::from_value(tiled(&["block:b", "block:a"])["layout"].clone()).unwrap();
    });
    assert_rect_near(rect(&rt, "pane:block:b"), source);
    assert_rect_near(rect(&rt, "pane:block:a"), target);
    assert!(requests(&host).is_empty());
}

#[test]
fn header_click_menu_buttons_and_terminal_selection_keep_their_inputs() {
    let (mut ws, host) = two_panes();
    let (sender, terminal) = flume::unbounded();
    live_terminal(&mut ws, "block:b", &sender);
    let mut rt = drawn(ws);
    tick(&mut rt);
    click(&mut rt, "pane-header:block:b");
    let sent = requests(&terminal);
    assert_eq!(sent[0].0, "session.focus_block");
    assert_eq!(sent[0].2["block_id"], "block:b");
    assert!(requests(&host).is_empty());
    secondary_click(&mut rt, "pane-header:block:b");
    assert!(
        rt.state
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PanelKind::Pane))
    );
    press(&mut rt, Key::Escape);
    click(&mut rt, "pane-close:block:b");
    assert!(
        rt.state
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PanelKind::Confirm { .. }))
    );
    press(&mut rt, Key::Escape);

    let (x, y) = center(&rt, "grid:block:b");
    let target = center(&rt, "pane:block:a");
    rt.pointer_down(x, y);
    move_to(&mut rt, target);
    release(&mut rt, target);
    assert!(drop_cue(&rt).is_none());
    assert!(requests(&host).is_empty());
}

#[test]
fn commands_fades_above_the_workspace_on_open_and_close() {
    let (ws, _) = two_panes();
    let mut run = Run::new(drawn(ws), 60.);
    let rt = &mut run.rt;
    let idle = element(rt, "overlay").expect("mounted overlay");
    assert_eq!(idle.opacity, 1.);
    rt.update(|ws, tx| {
        assert!(crate::app::actions::run(
            ws,
            "client.palette.toggle",
            &serde_json::Value::Null,
            tx
        ));
    });
    rt.frame(1. / 60.);
    let open = element(rt, "overlay").expect("open overlay");
    assert_eq!(open.path, idle.path);
    assert_eq!(
        open.opacity, 1.,
        "the blur must see the workspace during the popup fade"
    );
    let surface = element(rt, "menu-surface").expect("open Commands surface");
    let pane = element(rt, "pane:block:a").expect("workspace pane");
    tick(rt);

    run.act("dismiss Commands", |rt| {
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        })
    });
    let exit = run
        .rt
        .elements()
        .into_iter()
        .find(|e| e.path == surface.path)
        .expect("Commands surface fading out");
    assert!(exit.exiting && exit.opacity > 0. && exit.opacity < 1.);
    let rank = |path: &str| {
        run.rec
            .tracks
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| t.paint_at(0))
            .expect("recorded paint")
            .rank
    };
    assert!(
        rank(&exit.path) > rank(&pane.path),
        "dismissal must stay above the pane"
    );
    let idle = element(&run.rt, "overlay").expect("overlay still mounted");
    assert_eq!(&idle.rect[2..], &[0., 0.]);
}

#[test]
fn click_slop_invalid_drop_release_without_preview_and_escape_send_zero() {
    let (ws, host) = two_panes();
    let mut rt = drawn(ws);
    let source = center(&rt, "pane-header:block:a");
    let same_pane = center(&rt, "pane:block:a");
    let target = center(&rt, "pane:block:b");
    let divider = center(&rt, "divider:block:a:block:b");
    let short = (source.0 + 3., source.1 + 2.);

    for (hover, up) in [
        (short, short),
        (same_pane, same_pane),
        (divider, divider),
        (target, divider),
        (target, (target.0, rect(&rt, "pane:block:b")[1] + 12.)),
    ] {
        begin(&mut rt);
        move_to(&mut rt, hover);
        release(&mut rt, up);
        assert!(drop_cue(&rt).is_none());
        assert!(requests(&host).is_empty());
    }
    begin(&mut rt);
    release(&mut rt, target);
    assert!(requests(&host).is_empty(), "no prior cue");
    begin(&mut rt);
    move_to(&mut rt, target);
    cue(&rt, "block:b", "Swap panes");
    press(&mut rt, Key::Escape);
    release(&mut rt, target);
    assert!(drop_cue(&rt).is_none());
    assert!(requests(&host).is_empty());
}

#[test]
fn observed_geometry_connection_tab_focus_and_modal_changes_cancel_capture() {
    for change in ["geometry", "reconnect", "tab", "session", "focus", "modal"] {
        let (ws, host) = two_panes();
        let mut rt = drawn(ws);
        let target = center(&rt, "pane:block:b");
        begin(&mut rt);
        move_to(&mut rt, target);
        cue(&rt, "block:b", "Swap panes");
        match change {
            "geometry" => {
                for ratio in [0.7, 0.5] {
                    report(&mut rt, |m| {
                        m.views.get_mut("s").unwrap().windows[0].layers[0]
                            .layout
                            .as_mut()
                            .unwrap()
                            .split
                            .as_mut()
                            .unwrap()
                            .ratio = ratio;
                    });
                }
            }
            "reconnect" => report(&mut rt, |m| m.connection_epoch += 1),
            "tab" => {
                for id in ["other", "dev"] {
                    report(&mut rt, |m| {
                        m.views.get_mut("s").unwrap().active_window_id = Some(id.into())
                    });
                }
            }
            "session" => {
                report(&mut rt, |m| m.selected = None);
                report(&mut rt, |m| m.selected = Some("s".into()));
            }
            "focus" => {
                rt.window_focus(false);
                tick(&mut rt);
                rt.window_focus(true);
                tick(&mut rt);
            }
            "modal" => {
                rt.update(|s, tx| s.perform(Intent::Settings, tx));
                press(&mut rt, Key::Escape);
            }
            _ => unreachable!(),
        }
        assert!(drop_cue(&rt).is_none(), "{change}");
        release(&mut rt, target);
        assert!(requests(&host).is_empty(), "{change}");
    }
}

#[test]
fn a_disappearing_destination_or_saved_host_switch_refuses_the_captured_drag() {
    for change in ["destination", "host"] {
        let (mut ws, _) = two_panes();
        if change == "host" {
            let mut other = super::workspace_hosts(2);
            other.hosts[0].model = ws.hosts[0].model.clone();
            ws = other;
        }
        let outgoing = super::capture_host(&mut ws, 0);
        let incoming = (change == "host").then(|| super::capture_host(&mut ws, 1));
        let mut rt = drawn(ws);
        let target = center(&rt, "pane:block:b");
        begin(&mut rt);
        move_to(&mut rt, target);
        cue(&rt, "block:b", "Swap panes");
        if change == "host" {
            rt.update(|ws, tx| ws.activate_host(1, tx));
        } else {
            report(&mut rt, |model| {
                let layer = &mut model.views.get_mut("s").unwrap().windows[0].layers[0];
                layer
                    .blocks
                    .retain(|b| b.block_id.as_deref() == Some("block:a"));
                layer.layout =
                    serde_json::from_value(tiled(&["block:a"])["layout"].clone()).unwrap();
            });
        }
        tick(&mut rt);
        release(&mut rt, target);
        assert!(drop_cue(&rt).is_none());
        assert!(requests(&outgoing).is_empty());
        assert!(incoming.is_none_or(|rx| requests(&rx).is_empty()));
        assert!(rt.elements().iter().any(|el| {
            el.text
                .as_deref()
                .is_some_and(|text| text.contains("layout changed"))
        }));
    }
}

#[test]
fn a_move_below_repositions_the_source_only_after_the_server_reports_it() {
    let (ws, host) = two_panes();
    let mut rt = drawn(ws);
    let source = rect(&rt, "pane:block:a");
    let target = rect(&rt, "pane:block:b");
    let point = (target[0] + target[2] / 2., target[1] + target[3] - 12.);
    begin(&mut rt);
    move_to(&mut rt, point);
    cue(&rt, "block:b", "Move below");
    release(&mut rt, point);
    assert_eq!(requests(&host)[0].0, "session.move_block");
    assert_rect_near(rect(&rt, "pane:block:a"), source);
    assert_rect_near(rect(&rt, "pane:block:b"), target);

    report(&mut rt, |model| {
        let view = model.views.get_mut("s").unwrap();
        view.revision += 1;
        view.windows[0].layers[0].layout = serde_json::from_value(json!({
            "split": {"direction":"vertical", "ratio":0.5,
                "before":{"block_id":"block:b"}, "after":{"block_id":"block:a"}}
        }))
        .unwrap();
    });
    let source = rect(&rt, "pane:block:a");
    let target = rect(&rt, "pane:block:b");
    assert!((source[0] - target[0]).abs() < 0.5);
    assert!(source[1] >= target[1] + target[3] - 0.5);
    assert!(requests(&host).is_empty());
}

#[test]
fn focus_and_status_reports_keep_the_same_drop_target() {
    let (ws, host) = two_panes();
    let mut rt = drawn(ws);
    let target = center(&rt, "pane:block:b");
    begin(&mut rt);
    move_to(&mut rt, target);
    report(&mut rt, |m| {
        let view = m.views.get_mut("s").unwrap();
        view.revision += 1;
        view.windows[0].focused_block_id = Some("block:b".into());
        view.windows[0].layers[0].blocks[1].label = Some("new name".into());
    });
    cue(&rt, "block:b", "Swap panes");
    assert!(requests(&host).is_empty());
    release(&mut rt, target);
    assert_eq!(requests(&host).len(), 1);
}

#[test]
fn overlapping_cards_and_dividers_follow_render_order_and_occlude_lower_targets() {
    let (ws, host) = floating_workspace(
        13,
        vec![
            tiled(&["block:a", "block:b"]),
            layer("floating", None, &["block:f"]),
        ],
        "block:a",
    );
    let mut rt = drawn(ws);
    let d = rect(&rt, "divider:block:a:block:b");
    let covered = (d[0] + d[2] / 2., d[1] + d[3] / 2.);
    let exposed = (covered.0, d[1] + d[3] - 12.);
    // The left edge of A's header is outside the floating layer.
    let start = at(rect(&rt, "pane-header:block:a"), 0.15, 0.5);
    rt.pointer_down(start.0, start.1);
    move_to(&mut rt, exposed);
    assert!(
        drop_cue(&rt).is_none(),
        "at {exposed:?}, divider={d:?}, cue={:?}, area={:?}",
        drop_cue(&rt).map(|e| e.path),
        rt.state.area
    );
    move_to(&mut rt, covered);
    cue(&rt, "block:f", "Swap panes");
    release(&mut rt, covered);
    assert_eq!(requests(&host)[0].2["other_block_id"], "block:f");

    let (x, y) = center(&rt, "pane-name:block:f");
    rt.pointer_down(x, y);
    move_to(&mut rt, covered);
    assert!(drop_cue(&rt).is_none(), "source covers the tiled panes");
    release(&mut rt, covered);
    assert!(requests(&host).is_empty());

    // The floating title rearranges its pane. Its empty header space moves the layer.
    rt.pointer_down(x, y);
    move_to(&mut rt, start);
    cue(&rt, "block:a", "Move above");
    release(&mut rt, start);
    let sent = requests(&host);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2["block_id"], "block:f");
    assert_eq!(sent[0].2["anchor_block_id"], "block:a");
}

#[test]
fn revealed_header_stays_captured_and_hover_toolbar_masks_compact_cards() {
    let (mut ws, host) = two_panes();
    ws.settings.pane_density = PaneDensity::Compact;
    ws.settings.pane_header = PaneHeader::OnHover;
    ws.settings.interface.toolbar = ToolbarBehavior::OnHover;
    let mut rt = drawn(ws);
    let source = rect(&rt, "pane:block:a");
    let target @ [x, y, w, _] = rect(&rt, "pane:block:b");
    move_to(&mut rt, (source[0] + 40., source[1] + 20.));
    assert!(element(&rt, "pane-header:block:a").is_some());
    begin(&mut rt);
    move_to(&mut rt, at(target, 0.5, 0.5));
    cue(&rt, "block:b", "Swap panes");
    assert!(element(&rt, "pane-header:block:a").is_some());

    rt.update(|s, _| s.toolbar_reveal.hover = true);
    move_to(&mut rt, (x + w / 2., y + 20.));
    assert!(element(&rt, "toolbar-float").is_some());
    assert!(drop_cue(&rt).is_none());
    release(&mut rt, (x + w / 2., y + 20.));
    assert!(requests(&host).is_empty());
}

#[test]
fn a_notice_over_the_destination_blocks_a_release() {
    let (ws, host) = two_panes();
    let mut rt = drawn(ws);
    let [x, y, w, h] = rect(&rt, "pane:block:b");
    begin(&mut rt);
    let target = (x + w * 0.75, y + h * 0.5);
    move_to(&mut rt, target);
    cue(&rt, "block:b", "Swap panes");
    rt.update(|s, _| s.notify("Connection status changed"));
    tick(&mut rt);
    let notice = center(&rt, "toasts");
    assert!(notice.0 > x && notice.0 < x + w && notice.1 > y && notice.1 < y + h);
    move_to(&mut rt, notice);
    assert!(drop_cue(&rt).is_none());
    release(&mut rt, notice);
    assert!(requests(&host).is_empty());
}

#[test]
fn narrow_nested_card_keeps_a_swap_center_and_zoom_and_minimize_remove_drop_targets() {
    let (ws, host) = floating_workspace(
        13,
        vec![
            tiled(&["block:a", "block:b"]),
            layer("hidden", Some("minimized"), &["block:f"]),
        ],
        "block:a",
    );
    let mut rt = drawn(ws);
    report(&mut rt, |m| {
        let tiled = &mut m.views.get_mut("s").unwrap().windows[0].layers[0];
        tiled.layout = serde_json::from_value(json!({"split": {
            "ratio":0.945, "direction":"horizontal", "before":{"block_id":"block:a"},
            "after":{"split":{"ratio":0.5, "direction":"vertical",
                "before":{"block_id":"block:b"}, "after":{"block_id":"block:c"}}}
        }}))
        .unwrap();
        tiled
            .blocks
            .push(serde_json::from_value(json!({"block_id":"block:c"})).unwrap());
    });
    assert!(element(&rt, "pane:block:f").is_none());
    let r = rect(&rt, "pane:block:b");
    assert!(r[2] < 96.);
    let target = at(r, 0.5, 0.5);
    begin(&mut rt);
    move_to(&mut rt, target);
    cue(&rt, "block:b", "Swap panes");
    release(&mut rt, target);
    assert_eq!(requests(&host).len(), 1);
    report(&mut rt, |m| {
        m.views.get_mut("s").unwrap().windows[0].zoomed_block_id = Some("block:a".into());
    });
    assert!(element(&rt, "pane:block:b").is_none());
    begin(&mut rt);
    move_to(&mut rt, target);
    assert!(drop_cue(&rt).is_none());
    release(&mut rt, target);
    assert!(requests(&host).is_empty());
}
