//! Local CLI inspection. Building the Settings search index must never run a program.
use super::{
    integrations::AgentStatus,
    panel::{Form, PanelKind},
    server_page::fact,
    settings_kit::{self as kit, button, card, setting},
    theme::kit,
    widgets::Pill,
    workspace::Workspace,
};
use rex_rune::platform::local;
use rune::El;
use rune_kit::Switch;
use sha2::{Digest, Sha256};
use std::{
    env,
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;

#[derive(Default)]
pub struct Report {
    checking: bool,
    failed: bool,
    path: Option<String>,
    version: Option<String>,
    api: Option<String>,
    commit: Option<String>,
    digest: Option<String>,
    size: Option<String>,
}

fn candidate(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|p| !p.chars().any(char::is_control))
        && super::platform::executable(path)
}

fn on_path(dirs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.map(|dir| dir.join(format!("rex{}", env::consts::EXE_SUFFIX)))
        .find(|p| candidate(p))
}

pub(super) fn resolve(path: Option<&str>) -> Option<PathBuf> {
    resolve_with(path, || {
        env::var_os("PATH")
            .and_then(|dirs| on_path(env::split_paths(&dirs)))
            .or_else(|| {
                rex_rune::platform::tools::off_path(&format!("rex{}", env::consts::EXE_SUFFIX))
                    .filter(|p| candidate(p))
            })
    })
}

fn resolve_with(path: Option<&str>, discover: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(path) = path {
        return Some(PathBuf::from(path)).filter(|p| candidate(p));
    }
    discover()
}

// Only parse a small JSON reply, never presenting stderr or arbitrary diagnostic text.
pub(super) async fn probe(path: &Path, args: &[&str], limit: u64) -> Option<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(4), read_probe(path, args, limit))
        .await
        .ok()?
}

async fn read_probe(path: &Path, args: &[&str], limit: u64) -> Option<Vec<u8>> {
    let mut child = tokio::process::Command::new(path)
        .args(args)
        .env_remove("REX_SERVER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > limit as usize || !child.wait().await.ok()?.success() {
        return None;
    }
    Some(bytes)
}

async fn inspect(path: Option<PathBuf>) -> Report {
    let Some(path) = path else {
        return Report::default();
    };
    let mut report = Report {
        path: path.to_str().map(str::to_owned),
        ..Default::default()
    };
    if let Ok(mut file) = std::fs::File::open(&path) {
        let mut hash = Sha256::new();
        if let Ok(bytes) = std::io::copy(&mut file, &mut hash) {
            report.size = Some(format!("{bytes} bytes"));
            report.digest = Some(format!("{:x}", hash.finalize()));
        }
    }
    if let Some(json) = probe(&path, &["--autostart=false", "version", "--json"], 16384)
        .await
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    {
        report.version = json["version"]
            .as_str()
            .or_else(|| json["rex_version"].as_str())
            .filter(|v| {
                v.len() <= 80
                    && v.trim_start_matches('v')
                        .starts_with(|c: char| c.is_ascii_digit())
                    && v.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".+-_".contains(&c))
            })
            .map(str::to_owned);
        report.api = json["api_revision"].as_u64().map(|n| n.to_string());
        report.commit = json["commit"]
            .as_str()
            .filter(|s| (7..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_owned);
    }
    report
}

#[cfg(test)]
pub(super) type ProbeUpdate = Box<dyn FnOnce(&mut Workspace, &mut rune::Tx) + Send>;

#[cfg(test)]
#[derive(Clone)]
pub(super) struct ProbeFixture {
    pub search_dir: PathBuf,
    pub updates: flume::Sender<ProbeUpdate>,
}

impl Workspace {
    pub(super) fn check_rex_cli(&mut self) {
        if self.developer.checking {
            return;
        }
        #[cfg(test)]
        let Some(fixture) = self.developer_probe_fixture.clone() else {
            return;
        };
        #[cfg(not(test))]
        let handle = self.handle.clone();
        let path = self.settings.rex_cli_path.clone();
        self.developer = Report {
            checking: true,
            ..Default::default()
        };
        if std::thread::Builder::new()
            .name("rex-version".into())
            .spawn(move || {
                #[cfg(not(test))]
                let executable = resolve(path.as_deref());
                #[cfg(test)]
                let executable = resolve_with(path.as_deref(), || {
                    on_path(std::iter::once(fixture.search_dir))
                });
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map(|rt| rt.block_on(inspect(executable)))
                    .unwrap_or_else(|_| Report {
                        failed: true,
                        ..Default::default()
                    });
                let update = move |s: &mut Workspace, _: &mut rune::Tx| s.developer = result;
                #[cfg(not(test))]
                handle.update(update);
                #[cfg(test)]
                let _ = fixture.updates.send(Box::new(update));
            })
            .is_err()
        {
            self.developer = Report {
                failed: true,
                ..Default::default()
            };
        }
    }

    pub(super) fn rex_path_error(&self, path: &str) -> Option<&'static str> {
        if self.developer.checking
            || self.integrations.busy
            || self.integrations.status == AgentStatus::Checking
        {
            return Some("Wait for the current Rex CLI operation to finish.");
        }
        (!path.is_empty() && (!Path::new(path).is_absolute() || path.chars().any(char::is_control)))
            .then_some("Enter an absolute path to the trusted executable or leave blank.")
    }

    pub(super) fn set_rex_path(&mut self, path: &str) {
        self.settings.rex_cli_path = (!path.is_empty()).then(|| path.to_owned());
        self.integrations.status = AgentStatus::Unknown;
        self.developer = Report::default();
        self.save();
        self.check_rex_cli();
    }
}

fn field(key: &str, label: &str, value: Option<&str>) -> El {
    let copy = value.map(|value| {
        let value = value.to_owned();
        button(key, "Copy", Pill::Neutral, move |s, tx| {
            tx.copy(value.clone());
            s.inform("Copied to clipboard.");
        })
        .help(format!("Copy {label}"))
    });
    fact(label, value.unwrap_or("Not available"), copy)
}

fn local_socket_uri(endpoint: &str) -> Option<String> {
    let path = endpoint.strip_prefix("unix://")?;
    if !local::supports_unix_sockets()
        || !path.starts_with('/')
        || matches!(path.rsplit('/').next(), Some("" | "." | ".."))
        || path.contains(['?', '#'])
        || path.chars().any(char::is_control)
    {
        return None;
    }
    // Rune attaches using the literal suffix. URI consumers decode the path once.
    let mut uri = String::from("unix://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to String succeeds");
        }
    }
    Some(uri)
}

pub fn section(s: &Workspace) -> El {
    let mode = kit::section(
        "",
        [card([setting(
            "Developer Mode",
            "Show extra details about the executable.",
            Switch::new(s.settings.developer_mode)
                .label("Developer Mode")
                .hide_label()
                .on_toggle(|s: &mut Workspace| {
                    s.settings.developer_mode = !s.settings.developer_mode;
                    s.save();
                })
                .build(kit())
                .key("developer-mode"),
        )])],
    );
    let r = &s.developer;
    let status = if r.checking {
        "Checking…"
    } else if r.failed {
        "Check unavailable"
    } else if r.path.is_none() {
        "Rex CLI not found"
    } else if r.version.is_none() {
        "Version unavailable"
    } else {
        "Rex CLI ready"
    };
    let mut rows = vec![
        setting(
            "Status",
            status,
            button("developer-refresh", "Refresh", Pill::Neutral, |s, _| {
                s.check_rex_cli()
            }),
        ),
        setting(
            "Executable",
            if s.settings.rex_cli_path.is_some() {
                "Custom path"
            } else {
                "Automatic detection"
            },
            button("developer-choose", "Change…", Pill::Neutral, |s, _| {
                let path = s.settings.rex_cli_path.clone().unwrap_or_default();
                s.open_panel(
                    PanelKind::Form(Form::RexPath),
                    "Rex CLI path",
                    &[("Executable", "Automatic", &path)],
                );
            }),
        ),
        field("developer-path", "Path", r.path.as_deref()),
        field("developer-version", "Version", r.version.as_deref()),
    ];
    if r.path.is_some() {
        rows.extend([
            field("developer-revision", "API revision", r.api.as_deref()),
            field("developer-commit", "Commit", r.commit.as_deref()),
        ]);
    }
    rows.push(field("developer-hash", "SHA-256", r.digest.as_deref()));
    if s.settings.developer_mode {
        rows.push(field(
            "developer-size",
            "Executable size",
            r.size.as_deref(),
        ));
    }
    let endpoint = s
        .settings
        .hosts
        .get(s.active)
        .and_then(|h| local_socket_uri(&h.endpoint));
    kit::page([
        mode,
        kit::section("Rex CLI", [card(rows)]),
        kit::section(
            "Local API",
            [
                card([field(
                    "developer-endpoint",
                    "Active host socket",
                    endpoint.as_deref(),
                )]),
                kit::footnote("Only a local Unix socket can be copied here."),
            ],
        ),
    ])
}

#[cfg(test)]
impl Report {
    pub(super) fn fixture() -> Self {
        Self {
            path: Some("/opt/test rex".into()),
            version: Some("v1.2.3".into()),
            digest: Some("a".repeat(64)),
            commit: Some("abcd123".into()),
            api: Some("13".into()),
            size: Some("123 bytes".into()),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{platform::fake_rex, scratch::Folder};

    #[tokio::test]
    async fn developer_checks_only_a_private_cli_and_ignores_unrelated_fields() {
        let dir = Folder::new("developer-cli");
        let path = dir.join("rex");
        assert!(on_path(env::split_paths(dir.path())).is_none());
        assert!(resolve(path.to_str()).is_none());
        assert!(inspect(None).await.path.is_none());
        if !fake_rex(
            &path,
            r#"{"rex_version":"v1.2.3-preview.12","api_revision":13,"commit":"abcdef123456","token":"secret"}"#,
        ) {
            return;
        }
        let found = on_path(env::split_paths(dir.path()));
        assert_eq!(found, resolve(path.to_str()));
        let report = inspect(found).await;
        assert_eq!(report.path.as_deref(), path.to_str());
        assert_eq!(report.version.as_deref(), Some("v1.2.3-preview.12"));
        assert_eq!(report.api.as_deref(), Some("13"));
        assert_eq!(report.commit.as_deref(), Some("abcdef123456"));
        assert_eq!(
            report.digest,
            Some(format!(
                "{:x}",
                Sha256::digest(std::fs::read(&path).unwrap())
            ))
        );
        fake_rex(
            &path,
            r#"{"version":"token=secret","commit":"private diagnostic"}"#,
        );
        let report = inspect(Some(path.clone())).await;
        assert!(report.version.is_none() && report.commit.is_none());
        fake_rex(&path, "malformed reply");
        assert!(inspect(Some(path)).await.version.is_none());
    }
}
