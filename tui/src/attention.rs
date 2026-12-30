use crate::{items, text};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Status {
    Blocked,
    Error,
}

impl Status {
    pub(crate) fn badge(self) -> &'static str {
        match self {
            Self::Blocked => "! ",
            Self::Error => "× ",
        }
    }
}

type Scope<'a> = (&'a str, &'a str, &'a str);

pub(crate) struct TabReport<'a> {
    pub scope: Scope<'a>,
    pub epoch: u64,
    pub activity_epoch: Option<u64>,
    pub status: Option<Status>,
    pub muted: bool,
    pub observed: bool,
}

enum ConnectedHosts<'a> {
    Small(&'a [Value]),
    Map(HashMap<&'a str, u64>),
}

impl<'a> ConnectedHosts<'a> {
    fn from_hosts(hosts: &'a [Value]) -> Self {
        if hosts.len() <= 8 {
            Self::Small(hosts)
        } else {
            Self::Map(
                hosts
                    .iter()
                    .filter(|host| host["connected"] == true)
                    .filter_map(|host| Some((text(host, "id"), host["epoch"].as_u64()?)))
                    .collect(),
            )
        }
    }

    fn has_epoch(&self, host_id: &str, epoch: u64) -> bool {
        match self {
            Self::Small(hosts) => hosts
                .iter()
                .rev()
                .find(|host| host["connected"] == true && text(host, "id") == host_id)
                .and_then(|host| host["epoch"].as_u64())
                .is_some_and(|current| current == epoch),
            Self::Map(map) => map.get(host_id) == Some(&epoch),
        }
    }
}

pub(crate) fn reported_tabs(state: &Value) -> impl Iterator<Item = TabReport<'_>> {
    let activity_rows = items(&state["activity"]["rows"]);
    let connected = if activity_rows.is_empty() {
        ConnectedHosts::Small(&[])
    } else {
        ConnectedHosts::from_hosts(items(&state["hosts"]["rows"]))
    };
    activity_rows.iter().filter_map(move |row| {
        let scope = (text(row, "host"), text(row, "session"), text(row, "window"));
        let epoch = row["epoch"].as_u64()?;
        if scope.0.is_empty()
            || scope.1.is_empty()
            || scope.2.is_empty()
            || !connected.has_epoch(scope.0, epoch)
        {
            return None;
        }
        Some(TabReport {
            scope,
            epoch,
            activity_epoch: row["activityEpoch"].as_u64(),
            status: match text(row, "state") {
                "blocked" => Some(Status::Blocked),
                "error" => Some(Status::Error),
                _ => None,
            },
            muted: row["muted"] == true,
            observed: row["age"]["reported"] == false,
        })
    })
}

#[derive(Default)]
pub(crate) struct Attention<'a> {
    tabs: HashMap<Scope<'a>, (Status, u64)>,
    hosts: HashMap<&'a str, usize>,
    sessions: HashMap<(&'a str, &'a str), usize>,
}

impl<'a> Attention<'a> {
    pub(crate) fn from_state(state: &'a Value) -> Self {
        let mut attention = Self::default();
        for report in reported_tabs(state).filter(|report| !report.muted) {
            let Some(status) = report.status else {
                continue;
            };
            let (host, session, _) = report.scope;
            if attention
                .tabs
                .insert(report.scope, (status, report.epoch))
                .is_none()
            {
                *attention.hosts.entry(host).or_default() += 1;
                *attention.sessions.entry((host, session)).or_default() += 1;
            }
        }
        attention
    }

    pub(crate) fn tab(&self, host: &str, session: &str, window: &str) -> Option<Status> {
        self.tabs
            .get(&(host, session, window))
            .map(|(status, _)| *status)
    }

    pub(crate) fn count(&self, host: &str, session: &str) -> usize {
        if session.is_empty() {
            self.hosts.get(host)
        } else {
            self.sessions.get(&(host, session))
        }
        .copied()
        .unwrap_or_default()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub(crate) fn next(&self, state: &Value) -> Option<Value> {
        if state["hosts"]["pending"] == true || self.tabs.is_empty() {
            return None;
        }
        let current = (
            text(state, "host"),
            text(state, "session"),
            text(state, "window"),
        );
        let current_key = self
            .tabs
            .get(&current)
            .map(|&(status, _)| (status, current));
        let mut first: Option<((Status, Scope<'_>), u64)> = None;
        let mut after: Option<((Status, Scope<'_>), u64)> = None;
        for (&scope, &(status, epoch)) in &self.tabs {
            let key = (status, scope);
            if first.as_ref().is_none_or(|(best, _)| key < *best) {
                first = Some((key, epoch));
            }
            if let Some(current_key) = current_key
                && key > current_key
                && after.as_ref().is_none_or(|(best, _)| key < *best)
            {
                after = Some((key, epoch));
            }
        }
        let ((_, (host, session, window)), epoch) = after.or(first)?;
        if (host, session, window) == current {
            return None;
        }
        Some(
            json!({"op":"host","action":"navigate","host":host,"epoch":epoch,
                    "args":{"session":session,"window":window}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_attention_counts_and_jumps_across_hosts_ignore_muted_stale_and_unreported_tabs() {
        let mut state = json!({
            "host":"local","session":"work","window":"quiet",
            "hosts":{"rows":[{"id":"local","connected":true,"epoch":1},
                              {"id":"remote","connected":true,"epoch":2},
                              {"id":"offline","connected":false,"epoch":3}]},
            "activity":{"rows":[
                {"host":"local","session":"work","window":"broken","epoch":1,"state":"error"},
                {"host":"remote","session":"pending","window":"question","epoch":2,"state":"blocked","seen":true},
                {"host":"local","session":"work","window":"muted","epoch":1,"state":"blocked","muted":true},
                {"host":"remote","session":"pending","window":"old","epoch":1,"state":"blocked"},
                {"host":"offline","session":"work","window":"offline","epoch":3,"state":"blocked"},
                {"host":"local","session":"work","window":"quiet","epoch":1,"label":"Needs approval","state":"working"}
            ]}
        });
        let attention = Attention::from_state(&state);
        assert_eq!(attention.count("local", ""), 1);
        assert_eq!(attention.count("remote", "pending"), 1);
        assert_eq!(
            attention
                .tab("remote", "pending", "question")
                .map(Status::badge),
            Some("! ")
        );
        assert_eq!(
            attention.tab("local", "work", "quiet").map(Status::badge),
            None
        );
        let jump = attention.next(&state).unwrap();
        assert_eq!(
            jump,
            json!({"op":"host","action":"navigate","host":"remote","epoch":2,
                               "args":{"session":"pending","window":"question"}})
        );
        let mut active = state.clone();
        active["host"] = jump["host"].clone();
        active["session"] = jump["args"]["session"].clone();
        active["window"] = jump["args"]["window"].clone();
        assert_eq!(attention.next(&active).unwrap()["args"]["window"], "broken");
        state["hosts"]["pending"] = json!(true);
        assert!(Attention::from_state(&state).next(&state).is_none());
    }

    #[test]
    fn large_host_roster_and_wrap_around_navigation_match_sorted_order() {
        let hosts: Vec<_> = (0..12)
            .map(|i| json!({"id": format!("h{i:02}"), "connected": true, "epoch": i + 1}))
            .collect();
        let state = json!({
            "host": "h09", "session": "s", "window": "err",
            "hosts": {"rows": hosts},
            "activity": {"rows": [
                {"host": "h09", "session": "s", "window": "err", "epoch": 10, "state": "error"},
                {"host": "h02", "session": "s", "window": "blk", "epoch": 3, "state": "blocked"},
                {"host": "h05", "session": "s", "window": "err2", "epoch": 6, "state": "error"},
                {"host": "h02", "session": "s", "window": "stale", "epoch": 99, "state": "blocked"}
            ]}
        });
        let attention = Attention::from_state(&state);
        assert_eq!(attention.count("h02", ""), 1);
        // Wraps from the last error tab back to the first blocked tab.
        assert_eq!(attention.next(&state).unwrap()["host"], "h02");
        // Single active attention tab returns None rather than navigating to itself.
        let single = json!({
            "host": "h02", "session": "s", "window": "blk",
            "hosts": {"rows": [{"id": "h02", "connected": true, "epoch": 3}]},
            "activity": {"rows": [
                {"host": "h02", "session": "s", "window": "blk", "epoch": 3, "state": "blocked"}
            ]}
        });
        assert!(Attention::from_state(&single).next(&single).is_none());
    }
}
