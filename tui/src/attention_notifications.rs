use crate::{
    attention::{Status, reported_tabs},
    items, text,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{self, Write},
};

#[derive(PartialEq, Eq)]
struct Seen {
    generation: u64,
    epoch: u64,
    activity_epoch: u64,
    status: Option<Status>,
}

#[derive(Default)]
pub(crate) struct Notifications {
    seen: HashMap<String, Seen>,
    generation: u64,
    key_buf: String,
}

fn encode_scope_key(buf: &mut String, host: &str, session: &str, window: &str) {
    buf.clear();
    let _ = write!(buf, "{}:{}:", host.len(), session.len());
    buf.push_str(host);
    buf.push_str(session);
    buf.push_str(window);
}

impl Notifications {
    pub(crate) fn clear(&mut self) {
        self.seen.clear();
    }

    pub(crate) fn observe(&mut self, state: &Value, output: &mut impl Write) -> io::Result<()> {
        if items(&state["activity"]["rows"]).is_empty() {
            self.seen.clear();
            return Ok(());
        }
        let selected = (
            text(state, "host"),
            text(state, "session"),
            text(state, "window"),
        );
        let prev_generation = self.generation;
        let generation = prev_generation.wrapping_add(1);
        self.generation = generation;
        let mut changed = 0;
        for report in reported_tabs(state) {
            let Some(activity_epoch) = report.activity_epoch else {
                continue;
            };
            let (host, session, window) = report.scope;
            encode_scope_key(&mut self.key_buf, host, session, window);
            let now = Seen {
                generation,
                epoch: report.epoch,
                activity_epoch,
                status: report.status,
            };
            if let Some(before) = self.seen.get_mut(&self.key_buf) {
                if report.observed
                    && !report.muted
                    && report.scope != selected
                    && report.status.is_some()
                    && before.generation == prev_generation
                    && before.epoch == now.epoch
                    && before.activity_epoch == now.activity_epoch
                    && before.status != now.status
                {
                    changed += 1;
                }
                *before = now;
            } else {
                self.seen.insert(self.key_buf.clone(), now);
            }
        }
        self.seen.retain(|_, seen| seen.generation == generation);
        if changed != 0 {
            let body = if changed == 1 {
                "A Rex tab needs attention."
            } else {
                "Rex tabs need attention."
            };
            write!(output, "\x1b]777;notify;rex-tui;{body}\x1b\\")?;
            output.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sends_only_new_background_attention_in_the_same_epoch() {
        let mut state = json!({
            "host":"host","session":"session","window":"active",
            "hosts":{"rows":[{"id":"host","epoch":1,"connected":true}]},
            "activity":{"rows":[
                {"host":"host","session":"session","window":"active","epoch":1,"activityEpoch":4,"state":"working","age":{"reported":false}},
                {"host":"host","session":"session","window":"background","epoch":1,"activityEpoch":4,"state":"idle",
                 "label":"Private title", "message":"Private message"},
                {"host":"host","session":"session","window":"muted","epoch":1,"activityEpoch":4,"state":"working","muted":true,"age":{"reported":false}}
            ]}
        });

        let mut notifications = Notifications::default();
        let mut output = Vec::new();
        notifications.observe(&state, &mut output).unwrap();
        assert!(output.is_empty(), "startup statuses are baseline");
        state["activity"]["rows"][1]["state"] = json!("blocked");
        state["activity"]["rows"][1]["age"] = json!({"reported":true});
        notifications.observe(&state, &mut output).unwrap();
        assert!(output.is_empty(), "the startup status sweep is historical");
        state["activity"]["rows"][0]["state"] = json!("blocked");
        state["activity"]["rows"][2]["state"] = json!("error");
        notifications.observe(&state, &mut output).unwrap();
        assert!(output.is_empty(), "current and muted tabs stay quiet");
        state["activity"]["rows"][1]["state"] = json!("error");
        state["activity"]["rows"][1]["age"] = json!({"reported":false});
        notifications.observe(&state, &mut output).unwrap();
        notifications.observe(&state, &mut output).unwrap();
        assert_eq!(
            output,
            b"\x1b]777;notify;rex-tui;A Rex tab needs attention.\x1b\\"
        );

        output.clear();
        state["activity"]["rows"][1]["state"] = json!("blocked");
        state["activity"]["rows"][1]["activityEpoch"] = json!(5);
        notifications.observe(&state, &mut output).unwrap();
        state["hosts"]["rows"][0]["connected"] = json!(false);
        notifications.observe(&state, &mut output).unwrap();
        state["hosts"]["rows"][0]["connected"] = json!(true);
        state["hosts"]["rows"][0]["epoch"] = json!(2);
        state["activity"]["rows"][1]["epoch"] = json!(2);
        notifications.observe(&state, &mut output).unwrap();
        assert!(
            output.is_empty(),
            "activity reset and reconnect are baselines"
        );
        notifications.clear();
        state["activity"]["rows"][1]["state"] = json!("error");
        notifications.observe(&state, &mut output).unwrap();
        assert!(
            output.is_empty(),
            "reenabling notifications does not replay old attention"
        );
    }

    #[test]
    fn plural_notifications_and_removed_tabs_reset_baselines() {
        let mut state = json!({
            "host":"h","session":"s","window":"active",
            "hosts":{"rows":[{"id":"h","epoch":1,"connected":true}]},
            "activity":{"rows":[
                {"host":"h","session":"s","window":"b1","epoch":1,"activityEpoch":1,"state":"working","age":{"reported":false}},
                {"host":"h","session":"s","window":"b2","epoch":1,"activityEpoch":1,"state":"working","age":{"reported":false}}
            ]}
        });
        let mut notifications = Notifications::default();
        let mut output = Vec::new();
        notifications.observe(&state, &mut output).unwrap();
        assert!(output.is_empty());

        state["activity"]["rows"][0]["state"] = json!("blocked");
        state["activity"]["rows"][1]["state"] = json!("error");
        notifications.observe(&state, &mut output).unwrap();
        assert_eq!(
            output,
            b"\x1b]777;notify;rex-tui;Rex tabs need attention.\x1b\\"
        );

        // Removing a tab from activity clears its baseline so reappearance does not notify.
        output.clear();
        state["activity"]["rows"] = json!([]);
        notifications.observe(&state, &mut output).unwrap();
        state["activity"]["rows"] = json!([
            {"host":"h","session":"s","window":"b1","epoch":1,"activityEpoch":1,"state":"error","age":{"reported":false}}
        ]);
        notifications.observe(&state, &mut output).unwrap();
        assert!(output.is_empty());
    }
}
