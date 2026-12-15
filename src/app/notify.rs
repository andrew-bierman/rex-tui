//! Desktop notifications on a worker thread, so asking the desktop never blocks the UI.
//! Each platform's service lives in `platform::notify`; the decisions about replacing,
//! closing and clicking are the same everywhere. Clicking one raises the window (with the
//! activation token some desktops send just before the click, so Wayland lets it take
//! focus) and shows its tab.
use super::platform::notify::Desktop;
use super::workspace::{HostId, Workspace};
use rune::AppHandle;
use std::collections::HashMap;

#[cfg(test)]
#[path = "notify/tests.rs"]
mod decision_tests;
mod worker;
use worker::Ledger;
#[cfg(test)]
pub use worker::Outbox;
pub(crate) use worker::{Backend, Event, ProbeFuture, Session};
pub use worker::{Command, Health, ProbeStatus, Service, TestResult};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NoteTarget {
    pub host: HostId,
    pub session: String,
    pub window: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub summary: String,
    pub body: String,
    pub target: Option<NoteTarget>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Activity(rex_rune::connection::activity::ProgramState),
    Program,
    Test,
}

impl Note {
    fn test() -> Self {
        Self {
            summary: "Rex test notification".into(),
            body: "Desktop notifications can reach this desktop.".into(),
            target: None,
            kind: Kind::Test,
        }
    }
}

pub(super) enum Request {
    Deliver(Command),
    OnboardingProbe(u64),
}

pub struct Notifier {
    requests: flume::Sender<Request>,
}

impl Notifier {
    pub(super) fn channel() -> (Self, flume::Receiver<Request>) {
        let (requests, receiver) = flume::unbounded();
        (Self { requests }, receiver)
    }

    pub fn spawn(handle: AppHandle<Workspace>) -> Self {
        let (notifier, receiver) = Self::channel();
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return notifier;
        };
        let _ = std::thread::Builder::new()
            .name("rex-notifications".into())
            .spawn(move || {
                runtime.block_on(async { run(receiver, handle, &mut Desktop::new()).await });
            });
        notifier
    }

    #[cfg(test)]
    pub fn send(&self, command: Command) -> bool {
        self.requests.send(Request::Deliver(command)).is_ok()
    }
}

impl Workspace {
    pub fn notification_command(&mut self, command: Command) {
        #[cfg(test)]
        {
            if cfg!(test) {
                self.notification_health = self.notification_outbox.execute(command);
                return;
            }
        }
        {
            if matches!(command, Command::Test) {
                self.notification_health.test = TestResult::Sending;
            }
            if !self.submit_notification(Request::Deliver(command)) {
                self.notification_health.service =
                    Service::Unreachable("Notification worker stopped".into());
                if self.notification_health.test == TestResult::Sending {
                    self.notification_health.test =
                        TestResult::Failed("Notification worker stopped".into());
                }
            }
        }
    }

    pub(super) fn request_onboarding_notification_probe(&mut self, serial: u64) -> bool {
        // Headless tests never start a real notification worker. Tests of the probe can
        // install a channel and supply a reply or simulate a disconnected worker.
        if cfg!(test) && self.notifier.is_none() {
            return true;
        }
        self.submit_notification(Request::OnboardingProbe(serial))
    }

    fn submit_notification(&mut self, request: Request) -> bool {
        let handle = self.handle.clone();
        if self
            .notifier
            .get_or_insert_with(|| Notifier::spawn(handle))
            .requests
            .send(request)
            .is_ok()
        {
            return true;
        }
        self.notifier = None;
        false
    }

    /// The tab is on screen, or its notification was clicked. Asked once for the notes sent
    /// since it was last seen, never on every update: a daemon that does not answer costs
    /// one bounded attempt, and a close that failed is not tried again.
    pub fn close_tab_notification(&mut self, target: NoteTarget) {
        if self.notified_tabs.remove(&target) {
            self.close_notifications(target);
        }
    }

    /// Close what this client sent about `target`, whether or not it was a tab's.
    pub fn close_notifications(&mut self, target: NoteTarget) {
        self.notified_tabs.remove(&target);
        // Merely viewing tabs must not start a desktop worker or ask the desktop anything.
        if self.notifier.is_some() || cfg!(test) {
            self.notification_command(Command::Seen(target));
        }
    }

    /// The worker's news. A check or a note that finishes while a test is still on its way
    /// leaves "Sending test…" showing.
    pub(super) fn notification_health_posted(&mut self, health: Health, answers_test: bool) {
        let sending = !answers_test && self.notification_health.test == TestResult::Sending;
        self.notification_health = health;
        if sending {
            self.notification_health.test = TestResult::Sending;
        }
    }
}

/// The window and its notification worker are already gone after a failed re-exec.
/// Post one critical notification before exiting (also for desktop launches), through the
/// platform's service where it has one.
pub fn notify_restart_failure(message: &str) -> anyhow::Result<()> {
    super::platform::notify::restart_failure(message)
}

/// The worker: run commands, and follow what the desktop does with the notes it was given.
/// A lost service reports one health update and waits for a later command to reconnect.
async fn run(
    requests: flume::Receiver<Request>,
    handle: AppHandle<Workspace>,
    desktop: &mut impl Session,
) {
    let mut ledger = Ledger::default();
    // Activation tokens for live notifications, where the desktop sends them.
    let mut tokens = HashMap::new();
    // Seeing a tab sends a command on every activity update; wake the UI only for news.
    let mut shown = ledger.health.clone();
    let mut probe: Option<(u64, ProbeFuture)> = None;
    loop {
        tokio::select! {
            request = requests.recv_async() => {
                let command = match request {
                    Ok(Request::Deliver(command)) => command,
                    Ok(Request::OnboardingProbe(serial)) => {
                        probe = Some((serial, desktop.probe()));
                        continue;
                    }
                    Err(_) => return,
                };
                // A test always answers: the UI is showing "Sending test…".
                let test = matches!(command, Command::Test);
                let identity = desktop.identity();
                ledger.execute(command, desktop).await;
                if desktop.identity() != identity {
                    tokens.clear();
                }
                tokens.retain(|id, _| ledger.target(*id).is_some());
                if ledger.health != shown || test {
                    shown = ledger.health.clone();
                    let health = shown.clone();
                    handle.update(move |s, _| s.notification_health_posted(health, test));
                }
            }
            (serial, status) = async {
                match &mut probe {
                    Some((serial, check)) => (*serial, check.await),
                    None => std::future::pending().await,
                }
            } => {
                probe = None;
                handle.update_if(move |s, _| {
                    s.onboarding_notification_probe.complete(serial, status)
                });
            }
            event = desktop.event() => match event {
                Event::ActivationToken(id, token) => {
                    if ledger.target(id).is_some() {
                        tokens.insert(id, token);
                    }
                }
                Event::Click(id) => {
                    if let Some(target) = ledger.click(id) {
                        let token = tokens.remove(&id);
                        // Keep the id until Seen closes it (or the desktop reports a close).
                        handle.update(move |s, tx| s.open_note(target, token, tx));
                    }
                }
                Event::Closed(id) => {
                    ledger.closed(id);
                    tokens.remove(&id);
                }
                Event::Lost(reason) => {
                    tokens.clear();
                    ledger.health.service = Service::Unreachable(reason);
                    shown = ledger.health.clone();
                    let health = shown.clone();
                    handle.update(move |s, _| s.notification_health_posted(health, false));
                }
            }
        }
    }
}
