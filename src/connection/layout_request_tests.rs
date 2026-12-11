use super::*;
use crate::layout::{self, Side};
use layout_requests::{Pane, Request, Scope};

fn view() -> Value {
    json!({"session_id": SESSION, "revision": 1, "active_window_id": "split", "windows": [
        {"window_id": "split", "layers": [{
            "kind": "tiled", "layer_id": "layer:split",
            "layout": {"split": {
                "direction": "horizontal", "ratio": 0.5, "split_id": "outer",
                "before": {"block_id": "block:b"},
                "after": {"split": {"direction": "horizontal", "ratio": 0.6,
                    "before": {"block_id": "block:c"}, "after": {"block_id": "block:d"}}}
            }},
            "blocks": [{"block_id": "block:b"}, {"block_id": "block:c"}, {"block_id": "block:d"}]
        }]},
        {"window_id": "destination", "layers": [{
            "kind": "tiled", "layer_id": "layer:destination",
            "layout": {"block_id": "block:a"}, "blocks": [{"block_id": "block:a"}]
        }]}
    ]})
}

async fn bootstrap(ws: &mut WebSocketStream<TcpStream>) -> Value {
    welcome(ws, 10).await;
    let request = next(ws).await;
    assert_eq!(request["method"], "session.bootstrap");
    request
}

async fn ready(ws: &mut WebSocketStream<TcpStream>, request: &Value) {
    let mut bootstrap = serde_json::to_value(boot()).unwrap();
    bootstrap["selected_session"]["view"] = view();
    reply(ws, request, 1, bootstrap).await;
}

fn scope(model: &HostModel) -> Scope {
    Scope {
        epoch: model.connection_epoch,
        session: SESSION.into(),
    }
}

fn move_edit(model: &HostModel) -> Request {
    let window = &model.views[SESSION].windows;
    let source = Pane::capture(&window[0], "block:b").unwrap();
    let anchor = Pane::capture(&window[1], "block:a").unwrap();
    Request::move_pane(scope(model), source, anchor, Side::Down)
}

fn swap_edit(model: &HostModel) -> Request {
    let window = model.window().unwrap();
    let source = Pane::capture(window, "block:b").unwrap();
    let destination = Pane::capture(window, "block:c").unwrap();
    Request::swap(scope(model), source, destination)
}

fn resize_edit(model: &HostModel) -> Request {
    let window = model.window().unwrap();
    let border = layout::resized_by(window, "block:c", Side::Right, 0.05).unwrap();
    Request::resize(scope(model), window, &border).unwrap()
}

fn queue(host: &HostConnection, edit: Request) {
    host.commands
        .send(HostCommand::Layout(Box::new(edit)))
        .unwrap();
}

async fn expect_view(ws: &mut WebSocketStream<TcpStream>) -> Value {
    let read = next(ws).await;
    assert_eq!(read["method"], "session.view");
    assert_eq!(read["payload"], json!({"session_id": SESSION}));
    read
}

async fn closed(ws: &mut WebSocketStream<TcpStream>) {
    let message = tokio::time::timeout(Duration::from_secs(4), ws.next())
        .await
        .unwrap();
    assert!(
        matches!(message, Some(Ok(Message::Close(_)))),
        "{message:?}"
    );
}

#[tokio::test]
async fn layout_wire_uses_exact_ids_and_refreshes_after_each_acknowledged_change() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener, "rex.control.v1").await;
        let request = bootstrap(&mut ws).await;
        ready(&mut ws, &request).await;
        for (seq, method, payload) in [
            (
                2,
                "session.swap_blocks",
                json!({"session_id":SESSION, "block_id":"block:b", "other_block_id":"block:c"}),
            ),
            (
                4,
                "session.move_block",
                json!({"session_id":SESSION, "block_id":"block:b",
                "anchor_block_id":"block:a", "direction":"vertical", "side":"after"}),
            ),
            (
                6,
                "session.resize_pane",
                json!({"session_id":SESSION, "before_block_id":"block:c",
                "after_block_id":"block:d", "direction":"horizontal", "ratio":0.65}),
            ),
        ] {
            let request = next(&mut ws).await;
            assert_eq!(request["method"], method);
            assert_eq!(request["payload"], payload);
            reply(&mut ws, &request, seq, json!({})).await;
            let request = expect_view(&mut ws).await;
            let mut view = view();
            view["revision"] = json!(seq);
            reply(&mut ws, &request, seq + 1, view).await;
        }
        closed(&mut ws).await;
    });

    let host = HostConnection::spawn(endpoint, None, None, None, false, None);
    connected(&host).await;
    let model = host.model.lock().unwrap().clone();
    for edit in [swap_edit(&model), move_edit(&model), resize_edit(&model)] {
        queue(&host, edit);
    }
    until(&host, |m| m.views[SESSION].revision == 6).await;
    drop(host);
    server.await.unwrap();
}

#[tokio::test]
async fn queued_layout_edits_refuse_changed_source_layer_and_moved_anchor() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (release, held) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener, "rex.control.v1").await;
        let request = bootstrap(&mut ws).await;
        ready(&mut ws, &request).await;
        let hold = next(&mut ws).await;
        assert_eq!(hold["method"], "test.hold");
        held.await.unwrap();
        send(&mut ws, json!({"type":"event","seq":2,"payload":{"type":"session_event","payload":{
            "session_id":SESSION,"event":{"type":"session_view_changed","payload":{"revision":2}}}}})).await;
        reply(&mut ws, &hold, 3, json!({})).await;
        let read = expect_view(&mut ws).await;
        let mut changed = view();
        changed["revision"] = json!(2);
        let windows = changed["windows"].as_array_mut().unwrap();
        // Keep all IDs alive. Only the swap source changes layers. The move
        // source stays put and its anchor moves out of the captured window.
        let layer = &mut windows[0]["layers"][0];
        let source = layer["blocks"].as_array_mut().unwrap().remove(1);
        layer["layout"]["split"]["after"] = json!({"block_id":"block:d"});
        windows[0]["layers"].as_array_mut().unwrap().push(json!({
            "kind":"floating","layer_id":"layer:floating",
            "layout":{"block_id":"block:c"},"blocks":[source]
        }));
        let moved = windows[1]["layers"].as_array_mut().unwrap().pop().unwrap();
        windows.push(json!({"window_id":"anchor-moved","layers":[moved]}));
        reply(&mut ws, &read, 4, changed).await;
        closed(&mut ws).await;
    });

    let host = HostConnection::spawn(endpoint, None, None, None, false, None);
    connected(&host).await;
    let model = host.model.lock().unwrap().clone();
    host.commands
        .send(HostCommand::Request {
            method: "test.hold".into(),
            payload: json!({}),
        })
        .unwrap();
    let window = model.window().unwrap();
    let source = Pane::capture(window, "block:c").unwrap();
    let destination = Pane::capture(window, "block:b").unwrap();
    queue(&host, Request::swap(scope(&model), source, destination));
    queue(&host, move_edit(&model));
    release.send(()).unwrap();
    until(&host, |m| {
        m.notice
            .as_deref()
            .is_some_and(|n| n.contains("layout changed"))
    })
    .await;
    drop(host);
    server.await.unwrap();
}

#[tokio::test]
async fn layout_edit_queued_during_reconnect_refuses_the_old_epoch() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (started, reconnecting) = tokio::sync::oneshot::channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener, "rex.control.v1").await;
        let request = bootstrap(&mut ws).await;
        ready(&mut ws, &request).await;
        let mut ws = accept(&listener, "rex.control.v1").await;
        let request = bootstrap(&mut ws).await;
        started.send(()).unwrap();
        held.await.unwrap();
        ready(&mut ws, &request).await;
        closed(&mut ws).await;
    });

    let host = HostConnection::spawn(endpoint, None, None, None, false, None);
    connected(&host).await;
    let edit = move_edit(&host.model.lock().unwrap());
    host.commands.send(HostCommand::Reconnect).unwrap();
    reconnecting.await.unwrap();
    queue(&host, edit);
    release.send(()).unwrap();
    until(&host, |m| {
        m.connected
            && m.notice
                .as_deref()
                .is_some_and(|n| n.contains("connection changed"))
    })
    .await;
    drop(host);
    server.await.unwrap();
}

#[derive(Clone, Copy)]
enum Failure {
    Refusal,
    ReplyLost,
    RefreshRefused,
}

async fn layout_failure(failure: Failure, notice: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener, "rex.control.v1").await;
        let request = bootstrap(&mut ws).await;
        ready(&mut ws, &request).await;
        let mut request = next(&mut ws).await;
        assert_eq!(request["method"], "session.swap_blocks");
        match failure {
            Failure::ReplyLost => {
                drop(ws);
                ws = accept(&listener, "rex.control.v1").await;
                let request = bootstrap(&mut ws).await;
                ready(&mut ws, &request).await;
            }
            Failure::Refusal | Failure::RefreshRefused => {
                if matches!(failure, Failure::RefreshRefused) {
                    reply(&mut ws, &request, 2, json!({})).await;
                    request = expect_view(&mut ws).await;
                }
                send(
                    &mut ws,
                    json!({"type":"response","id":request["id"],
                    "error":{"code":"conflict","status":409,"message":"private refusal"}}),
                )
                .await;
            }
        }
        closed(&mut ws).await;
    });

    let host = HostConnection::spawn(endpoint, None, None, None, false, None);
    connected(&host).await;
    {
        let model = host.model.lock().unwrap();
        queue(&host, swap_edit(&model));
        if matches!(failure, Failure::ReplyLost) {
            queue(&host, move_edit(&model));
        }
    }
    let epoch = if matches!(failure, Failure::ReplyLost) {
        2
    } else {
        1
    };
    until(&host, |m| {
        m.connected
            && m.connection_epoch == epoch
            && m.notice.as_deref().is_some_and(|n| n.contains(notice))
    })
    .await;
    assert_eq!(host.model.lock().unwrap().views[SESSION].revision, 1);
    drop(host);
    server.await.unwrap();
}

#[tokio::test]
async fn layout_reports_refusal_lost_reply_and_failed_refresh_without_replay() {
    layout_failure(Failure::Refusal, "refused the layout change").await;
    layout_failure(Failure::ReplyLost, "outcome is unknown").await;
    layout_failure(Failure::RefreshRefused, "server accepted the layout change").await;
}

#[derive(Clone, Copy)]
enum BalanceEnd {
    Complete,
    Stale,
    Refused,
    Unknown,
    RefreshFailed,
}

#[tokio::test]
async fn balance_refreshes_between_boundaries_and_reports_partial_results_without_replay() {
    for (end, count, reason) in [
        (BalanceEnd::Complete, 2, ""),
        (BalanceEnd::Stale, 1, "layout changed"),
        (BalanceEnd::Refused, 1, "refused the layout change"),
        (BalanceEnd::Unknown, 1, "outcome is unknown"),
        (
            BalanceEnd::RefreshFailed,
            2,
            "updated layout could not be read",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut ws = accept(&listener, "rex.control.v1").await;
            let boot_request = bootstrap(&mut ws).await;
            ready(&mut ws, &boot_request).await;
            let mut first = view();
            first["revision"] = json!(2);
            let outer = &mut first["windows"][0]["layers"][0]["layout"]["split"];
            if matches!(end, BalanceEnd::Stale) {
                outer["after"] = json!({"block_id": "block:d"});
            }
            for (index, (before, after)) in [("block:b", "block:c"), ("block:c", "block:d")]
                .into_iter()
                .enumerate()
            {
                let mut edit = next(&mut ws).await;
                assert_eq!(edit["method"], "session.resize_pane");
                assert_eq!(
                    edit["payload"],
                    json!({
                        "session_id":SESSION, "before_block_id":before, "after_block_id":after,
                        "direction":"horizontal", "ratio":0.5
                    })
                );
                if index == 1 && matches!(end, BalanceEnd::Unknown) {
                    drop(ws);
                    ws = accept(&listener, "rex.control.v1").await;
                    let boot_request = bootstrap(&mut ws).await;
                    ready(&mut ws, &boot_request).await;
                    break;
                }
                if index == 0 || !matches!(end, BalanceEnd::Refused) {
                    reply(&mut ws, &edit, 2 + 2 * index as u64, json!({})).await;
                    edit = expect_view(&mut ws).await;
                }
                if index == 0 {
                    reply(&mut ws, &edit, 3, first.clone()).await;
                    if matches!(end, BalanceEnd::Stale) {
                        break;
                    }
                } else if matches!(end, BalanceEnd::Complete) {
                    let mut last = first.clone();
                    last["revision"] = json!(3);
                    last["windows"][0]["layers"][0]["layout"]["split"]["after"]["split"]["ratio"] =
                        json!(0.5);
                    reply(&mut ws, &edit, 5, last).await;
                } else {
                    send(
                        &mut ws,
                        json!({"type":"response","id":edit["id"],
                        "error":{"code":"conflict","status":409,"message":"private refusal"}}),
                    )
                    .await;
                }
            }
            closed(&mut ws).await;
        });

        let host = HostConnection::spawn(endpoint, None, None, None, false, None);
        connected(&host).await;
        {
            let model = host.model.lock().unwrap();
            let edits = Request::balance(scope(&model), model.window().unwrap()).unwrap();
            assert_eq!(edits.len(), 2);
            host.commands.send(HostCommand::Balance(edits)).unwrap();
        }
        let progress = format!("acknowledged {count} of 2");
        until(&host, |m| {
            if matches!(end, BalanceEnd::Complete) {
                m.views[SESSION].revision == 3
            } else {
                m.connected
                    && (!matches!(end, BalanceEnd::Unknown) || m.connection_epoch == 2)
                    && m.notice
                        .as_deref()
                        .is_some_and(|n| n.contains(&progress) && n.contains(reason))
            }
        })
        .await;
        drop(host);
        server.await.unwrap();
    }
}

#[test]
fn resize_rechecks_axis_order_and_split_identity_even_in_nested_legacy_layouts() {
    let split = |id: Option<&str>| {
        let mut value = view();
        if let Some(id) = id {
            value["windows"][0]["layers"][0]["layout"]["split"]["after"]["split"]["split_id"] =
                json!(id);
        }
        let mut model = HostModel {
            connected: true,
            selected: Some(SESSION.into()),
            ..Default::default()
        };
        model
            .views
            .insert(SESSION.into(), serde_json::from_value(value).unwrap());
        model
    };
    for id in [None, Some("inner")] {
        let initial = split(id);
        let edit = resize_edit(&initial);
        assert!(edit.validate(&initial).is_ok());

        let mut changed = initial.clone();
        let layer = &mut changed.views.get_mut(SESSION).unwrap().windows[0].layers[0];
        let outer = layer.layout.as_mut().unwrap().split.as_mut().unwrap();
        let inner = outer.after.as_mut().unwrap().split.as_mut().unwrap();
        inner.ratio = 0.7;
        assert!(
            edit.validate(&changed).is_ok(),
            "ratio-only changes preserve the boundary"
        );

        let mut reparented = initial.clone();
        let layer = &mut reparented.views.get_mut(SESSION).unwrap().windows[0].layers[0];
        let outer = layer.layout.as_mut().unwrap().split.as_mut().unwrap();
        std::mem::swap(&mut outer.before, &mut outer.after);
        assert_eq!(
            edit.validate(&reparented).is_ok(),
            id.is_some(),
            "a moved boundary needs its server ID to stay identifiable"
        );

        for field in ["direction", "children", "split_id"] {
            let mut changed = initial.clone();
            let layer = &mut changed.views.get_mut(SESSION).unwrap().windows[0].layers[0];
            let outer = layer.layout.as_mut().unwrap().split.as_mut().unwrap();
            let inner = outer.after.as_mut().unwrap().split.as_mut().unwrap();
            match field {
                "direction" => inner.direction = rexrs::api::Direction::Vertical,
                "children" => std::mem::swap(&mut inner.before, &mut inner.after),
                _ => inner.split_id = Some("new".into()),
            }
            assert_eq!(
                edit.validate(&changed),
                Err(layout_requests::Unavailable::Stale),
                "{field}"
            );
        }
    }
}
