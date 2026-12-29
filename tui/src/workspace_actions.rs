//! Requests for the workspace verbs that act on the focused pane, the active tab or the tab
//! history. Everything here only reads the last state, so a refusal never reaches Rex.

use crate::{items, settings::Action, targeted};
use serde_json::{Value, json};

/// The request for `action`, or why it cannot run now.
pub(crate) fn request(state: &Value, action: Action) -> Result<Value, &'static str> {
    if state["hosts"]["pending"] == true {
        return Err("Wait for the workspace to open");
    }
    // Rex keeps muted tabs and the tab history in the client, so neither needs the active
    // host. Going back is the way out of a host that has dropped.
    let local = matches!(
        action,
        Action::MuteTab | Action::HistoryBack | Action::HistoryForward
    );
    if !local && state["connected"] != true {
        return Err("Connect to a host first");
    }
    let has_pane = state["pane"].is_string();
    let zoomed = state["zoomed"] == true;
    match action {
        Action::ZoomPane if has_pane => Ok(workspace(state, "pane.zoom", json!({}))),
        Action::ZoomPane => Err("Focus the pane you want to zoom"),
        // A zoom hides the other panes and every divider.
        Action::BalancePanes if zoomed => Err("Restore the zoomed pane before balancing"),
        Action::BalancePanes if items(&state["dividers"]).is_empty() => {
            Err("There are no splits to balance")
        }
        Action::BalancePanes => Ok(workspace(state, "pane.balance", json!({}))),
        Action::SwapPaneLeft => swap(state, "left"),
        Action::SwapPaneRight => swap(state, "right"),
        Action::SwapPaneUp => swap(state, "up"),
        Action::SwapPaneDown => swap(state, "down"),
        Action::MuteTab if state["window"].is_string() => {
            Ok(workspace(state, "client.tab.mute", json!({})))
        }
        Action::MuteTab => Err("Open the tab you want to mute"),
        Action::HistoryBack if state["hosts"]["back"] == true => Ok(history(state, -1)),
        Action::HistoryBack => Err("There is no earlier tab to go back to"),
        Action::HistoryForward if state["hosts"]["forward"] == true => Ok(history(state, 1)),
        Action::HistoryForward => Err("There is no later tab to go forward to"),
        _ => Err("That command is not available here"),
    }
}

/// The focus action that looks the same way as a swap, to find the pane it would swap with.
/// Rex ignores a swap at the edge of the layout, so the caller has to say so.
pub(crate) fn swap_neighbor(action: Action) -> Option<Action> {
    match action {
        Action::SwapPaneLeft => Some(Action::FocusLeft),
        Action::SwapPaneRight => Some(Action::FocusRight),
        Action::SwapPaneUp => Some(Action::FocusUp),
        Action::SwapPaneDown => Some(Action::FocusDown),
        _ => None,
    }
}

/// What to tell the user once the request is sent, for the verbs whose way back or effect is
/// not on screen. `state` is the one from before the request.
pub(crate) fn notice(state: &Value, action: Action, shortcut: Option<&str>) -> String {
    match action {
        Action::ZoomPane if state["zoomed"] != true => match shortcut {
            Some(key) => format!("Press {key} again to restore the zoomed pane"),
            None => "Run the zoom command again to restore the zoomed pane".into(),
        },
        Action::MuteTab => {
            let muted = items(&state["windows"])
                .iter()
                .find(|tab| tab["id"] == state["window"])
                .and_then(|tab| tab["activity"]["muted"].as_bool());
            match muted {
                Some(true) => "Tab unmuted",
                Some(false) => "Tab muted",
                None => "Switched mute for this tab",
            }
            .into()
        }
        _ => String::new(),
    }
}

fn workspace(state: &Value, action: &str, args: Value) -> Value {
    let mut request = targeted(state, "workspace");
    request["action"] = json!(action);
    request["args"] = args;
    request
}

fn swap(state: &Value, direction: &str) -> Result<Value, &'static str> {
    if !state["pane"].is_string() {
        return Err("Focus the pane you want to swap");
    }
    if state["zoomed"] == true {
        return Err("Restore the zoomed pane before swapping it");
    }
    Ok(workspace(
        state,
        "pane.move",
        json!({"direction": direction}),
    ))
}

fn history(state: &Value, direction: i64) -> Value {
    json!({
        "op": "host", "action": "history", "args": {"direction": direction},
        "host": state["host"], "epoch": state["epoch"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERBS: [Action; 9] = [
        Action::ZoomPane,
        Action::BalancePanes,
        Action::SwapPaneLeft,
        Action::SwapPaneRight,
        Action::SwapPaneUp,
        Action::SwapPaneDown,
        Action::MuteTab,
        Action::HistoryBack,
        Action::HistoryForward,
    ];

    fn state() -> Value {
        json!({
            "host": "local", "epoch": 7, "connected": true, "zoomed": false,
            "session": "session", "window": "tab", "pane": "shell",
            "windows": [{"id": "tab"}, {"id": "logs"}],
            "dividers": [{"ratio": 0.5}],
            "hosts": {"pending": false, "back": true, "forward": true}
        })
    }

    #[test]
    fn pane_and_tab_verbs_target_what_is_focused() {
        let state = state();
        for (action, name, args) in [
            (Action::ZoomPane, "pane.zoom", json!({})),
            (Action::BalancePanes, "pane.balance", json!({})),
            (
                Action::SwapPaneLeft,
                "pane.move",
                json!({"direction": "left"}),
            ),
            (
                Action::SwapPaneRight,
                "pane.move",
                json!({"direction": "right"}),
            ),
            (Action::SwapPaneUp, "pane.move", json!({"direction": "up"})),
            (
                Action::SwapPaneDown,
                "pane.move",
                json!({"direction": "down"}),
            ),
            (Action::MuteTab, "client.tab.mute", json!({})),
        ] {
            assert_eq!(
                request(&state, action),
                Ok(json!({
                    "op": "workspace", "action": name, "args": args,
                    "host": "local", "epoch": 7,
                    "session": "session", "window": "tab", "pane": "shell"
                })),
                "{action:?}"
            );
        }
    }

    #[test]
    fn history_steps_through_the_host_operation_only_where_there_is_somewhere_to_go() {
        let mut state = state();
        for (action, direction) in [(Action::HistoryBack, -1), (Action::HistoryForward, 1)] {
            assert_eq!(
                request(&state, action),
                Ok(json!({
                    "op": "host", "action": "history", "args": {"direction": direction},
                    "host": "local", "epoch": 7
                }))
            );
        }
        state["hosts"]["back"] = json!(false);
        assert_eq!(
            request(&state, Action::HistoryBack),
            Err("There is no earlier tab to go back to")
        );
        assert!(request(&state, Action::HistoryForward).is_ok());
        // An older backend does not say, so there is nothing to promise.
        state["hosts"]["forward"] = Value::Null;
        assert_eq!(
            request(&state, Action::HistoryForward),
            Err("There is no later tab to go forward to")
        );
    }

    #[test]
    fn every_verb_waits_for_navigation_and_the_pane_verbs_need_the_host() {
        let mut state = state();
        state["connected"] = json!(false);
        for action in VERBS {
            let local = matches!(
                action,
                Action::MuteTab | Action::HistoryBack | Action::HistoryForward
            );
            assert_eq!(request(&state, action).is_ok(), local, "{action:?}");
            if !local {
                assert_eq!(
                    request(&state, action),
                    Err("Connect to a host first"),
                    "{action:?}"
                );
            }
        }
        // A dropped host still has to have somewhere to go back to.
        state["hosts"]["back"] = json!(false);
        assert_eq!(
            request(&state, Action::HistoryBack),
            Err("There is no earlier tab to go back to")
        );
        state["connected"] = json!(true);
        state["hosts"]["pending"] = json!(true);
        for action in VERBS {
            assert_eq!(
                request(&state, action),
                Err("Wait for the workspace to open"),
                "{action:?}"
            );
        }
    }

    #[test]
    fn verbs_without_a_target_are_refused() {
        let mut state = state();
        state["dividers"] = json!([]);
        assert_eq!(
            request(&state, Action::BalancePanes),
            Err("There are no splits to balance")
        );
        state["pane"] = Value::Null;
        for action in [
            Action::ZoomPane,
            Action::SwapPaneLeft,
            Action::SwapPaneRight,
            Action::SwapPaneUp,
            Action::SwapPaneDown,
        ] {
            assert!(request(&state, action).is_err(), "{action:?}");
        }
        assert!(request(&state, Action::MuteTab).is_ok());
        state["window"] = Value::Null;
        assert_eq!(
            request(&state, Action::MuteTab),
            Err("Open the tab you want to mute")
        );
        assert!(request(&state, Action::Quit).is_err());
    }

    #[test]
    fn a_zoomed_pane_can_be_restored_but_not_rearranged() {
        let mut state = state();
        state["zoomed"] = json!(true);
        state["dividers"] = json!([]);
        assert_eq!(
            request(&state, Action::ZoomPane).unwrap()["action"],
            "pane.zoom"
        );
        assert_eq!(
            request(&state, Action::BalancePanes),
            Err("Restore the zoomed pane before balancing")
        );
        assert_eq!(
            request(&state, Action::SwapPaneLeft),
            Err("Restore the zoomed pane before swapping it")
        );
    }

    #[test]
    fn swaps_look_for_a_neighbor_in_their_own_direction() {
        for (swap, focus) in [
            (Action::SwapPaneLeft, Action::FocusLeft),
            (Action::SwapPaneRight, Action::FocusRight),
            (Action::SwapPaneUp, Action::FocusUp),
            (Action::SwapPaneDown, Action::FocusDown),
        ] {
            assert_eq!(swap_neighbor(swap), Some(focus));
        }
        assert_eq!(swap_neighbor(Action::ZoomPane), None);
    }

    #[test]
    fn zooming_names_the_way_back_and_restoring_says_nothing() {
        let mut state = state();
        assert_eq!(
            notice(&state, Action::ZoomPane, Some("Alt+z")),
            "Press Alt+z again to restore the zoomed pane"
        );
        assert_eq!(
            notice(&state, Action::ZoomPane, None),
            "Run the zoom command again to restore the zoomed pane"
        );
        state["zoomed"] = json!(true);
        assert_eq!(notice(&state, Action::ZoomPane, Some("Alt+z")), "");
        assert_eq!(notice(&state, Action::BalancePanes, Some("Alt+=")), "");
    }

    #[test]
    fn muting_reports_the_new_setting_of_the_active_tab() {
        let mut state = state();
        assert_eq!(
            notice(&state, Action::MuteTab, None),
            "Switched mute for this tab"
        );
        state["windows"][0]["activity"] = json!({"muted": false});
        state["windows"][1]["activity"] = json!({"muted": true});
        assert_eq!(notice(&state, Action::MuteTab, None), "Tab muted");
        state["window"] = json!("logs");
        assert_eq!(notice(&state, Action::MuteTab, None), "Tab unmuted");
    }
}
