#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, bail};
use clap::Parser;
#[cfg(unix)]
use futures_util::StreamExt;
#[cfg(any(unix, test))]
use rex_rune::terminal::{ApcParser, Part};
#[cfg(unix)]
use rex_rune::{transport, wire};
#[cfg(unix)]
use rexrs::api::Layout;
#[cfg(any(unix, test))]
use serde_json::{Value, json};
#[cfg(unix)]
use std::{io::Write, os::fd::RawFd, time::Duration};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
#[cfg(unix)]
use tokio_tungstenite::tungstenite::Message;

#[derive(Parser, Debug, PartialEq)]
#[command(
    name = "rex-attach",
    about = "Attach a terminal directly to a Rex block"
)]
struct Cli {
    /// Rex server endpoint (unix://..., https://..., ssh://...). Defaults to the local server.
    #[arg(short = 'S', long = "server")]
    server: Option<String>,

    /// Target session ID or label (defaults to "fantasma" when --block is omitted).
    #[arg(short = 's', long = "session")]
    session: Option<String>,

    /// Attach directly to a specific block ID.
    #[arg(short = 'b', long = "block")]
    block: Option<String>,

    /// Create a new window in the target session instead of reusing its active block.
    #[arg(long = "new-window")]
    new_window: bool,

    /// Working directory when creating a new session or window.
    #[arg(long = "cwd")]
    cwd: Option<String>,
}

#[cfg(unix)]
struct RawModeGuard {
    fd: RawFd,
    original: Option<libc::termios>,
}

#[cfg(unix)]
impl RawModeGuard {
    fn enter(fd: RawFd) -> Result<Self> {
        let is_tty = unsafe { libc::isatty(fd) } == 1;
        if !is_tty {
            return Ok(Self { fd, original: None });
        }
        let mut original = unsafe { std::mem::zeroed::<libc::termios>() };
        if unsafe { libc::tcgetattr(fd, &mut original) } != 0 {
            return Err(std::io::Error::last_os_error()).context("tcgetattr failed");
        }
        let mut raw = original;
        unsafe { libc::cfmakeraw(&mut raw) };
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return Err(std::io::Error::last_os_error()).context("tcsetattr failed");
        }
        Ok(Self {
            fd,
            original: Some(original),
        })
    }
}

#[cfg(unix)]
impl Drop for RawModeGuard {
    fn drop(&mut self) {
        if let Some(original) = &self.original {
            unsafe {
                libc::tcsetattr(self.fd, libc::TCSANOW, original);
            }
        }
    }
}

#[cfg(any(unix, test))]
#[derive(Default)]
struct Utf8InputBuffer {
    pending: Vec<u8>,
}

#[cfg(any(unix, test))]
impl Utf8InputBuffer {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = std::str::from_utf8(&self.pending[..valid_up_to])
                            .expect("valid_up_to guarantees UTF-8");
                        out.push_str(valid);
                        self.pending.drain(..valid_up_to);
                    }
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..invalid_len);
                        }
                        None => break,
                    }
                }
            }
        }
        out
    }
}

#[cfg(unix)]
fn query_winsize() -> (u16, u16) {
    let mut ws = unsafe { std::mem::zeroed::<libc::winsize>() };
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_col, ws.ws_row)
    } else {
        (80, 24)
    }
}

#[cfg(unix)]
fn shell_layout(cwd: Option<&str>) -> Layout {
    let layout = Layout::shell();
    match cwd {
        Some(dir) => layout.cwd(dir),
        None => layout,
    }
}

#[cfg(any(unix, test))]
fn extract_focused_block(view: &Value) -> Option<String> {
    let active_window_id = view.get("active_window_id").and_then(Value::as_str);
    let windows = view.get("windows").and_then(Value::as_array)?;
    if let Some(active_id) = active_window_id
        && let Some(block_id) = windows
            .iter()
            .find(|w| w.get("window_id").and_then(Value::as_str) == Some(active_id))
            .and_then(|w| w.get("focused_block_id").and_then(Value::as_str))
    {
        return Some(block_id.to_owned());
    }
    windows
        .iter()
        .find_map(|w| w.get("focused_block_id").and_then(Value::as_str))
        .map(ToOwned::to_owned)
}

#[cfg(unix)]
async fn resolve_or_create_target(
    control: &mut transport::Client,
    cli: &Cli,
) -> Result<(String, String)> {
    let sessions = control
        .call_raw("session.list", json!({}))
        .await?
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if let Some(target_block) = cli.block.as_deref() {
        for session in &sessions {
            let Some(session_id) = session.get("session_id").and_then(Value::as_str) else {
                continue;
            };
            let blocks = control
                .call_raw("session.list_blocks", json!({"session_id": session_id}))
                .await?
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if blocks
                .iter()
                .any(|b| b.get("block_id").and_then(Value::as_str) == Some(target_block))
            {
                control
                    .call_raw("session.attach", json!({"session_id": session_id}))
                    .await?;
                return Ok((session_id.to_owned(), target_block.to_owned()));
            }
        }
        bail!("block not found: {target_block}");
    }

    let target_session = cli.session.as_deref().unwrap_or("fantasma");
    let existing = sessions.iter().find(|s| {
        s.get("session_id").and_then(Value::as_str) == Some(target_session)
            || s.get("label").and_then(Value::as_str) == Some(target_session)
    });

    if let Some(session) = existing {
        let session_id = session
            .get("session_id")
            .and_then(Value::as_str)
            .context("session missing session_id")?
            .to_owned();
        let attached = control
            .call_raw("session.attach", json!({"session_id": session_id}))
            .await?;
        let block_id = if cli.new_window {
            let created = control
                .call_raw(
                    "session.new_window",
                    json!({
                        "session_id": session_id,
                        "layout": shell_layout(cli.cwd.as_deref()),
                        "focus": true,
                    }),
                )
                .await?;
            created
                .get("focused_block_id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| created.get("view").and_then(extract_focused_block))
        } else {
            attached.get("view").and_then(extract_focused_block)
        };
        let block_id = match block_id {
            Some(id) => id,
            None => {
                control
                    .call_raw(
                        "session.new_window",
                        json!({
                            "session_id": session_id,
                            "layout": shell_layout(cli.cwd.as_deref()),
                            "focus": true,
                        }),
                    )
                    .await?;
                let view = control
                    .call_raw("session.view", json!({"session_id": session_id}))
                    .await?;
                extract_focused_block(&view).context("new window did not yield a focused block")?
            }
        };
        return Ok((session_id, block_id));
    }

    let created = control
        .call_raw(
            "session.create",
            json!({
                "label": target_session,
                "initial_windows": [{"layout": shell_layout(cli.cwd.as_deref())}],
            }),
        )
        .await?;
    let session_id = created
        .get("session_id")
        .and_then(Value::as_str)
        .context("session.create missing session_id")?
        .to_owned();
    let attached = control
        .call_raw("session.attach", json!({"session_id": session_id}))
        .await?;
    let block_id = attached
        .get("view")
        .and_then(extract_focused_block)
        .context("created session has no focused block")?;
    Ok((session_id, block_id))
}

#[cfg(unix)]
async fn send_resize(
    control: &mut transport::Client,
    session_id: &str,
    block_id: &str,
    cols: u16,
    rows: u16,
) -> Result<()> {
    control
        .call_raw(
            "block.method",
            json!({
                "session_id": session_id,
                "block_id": block_id,
                "method": "resize",
                "args": {
                    "columns": cols,
                    "rows": rows,
                },
            }),
        )
        .await?;
    Ok(())
}

#[cfg(unix)]
fn spawn_stdin_reader() -> tokio::sync::mpsc::UnboundedReceiver<Vec<u8>> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            let n = unsafe {
                libc::read(
                    libc::STDIN_FILENO,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                )
            };
            if n > 0 {
                if tx.send(buf[..n as usize].to_vec()).is_err() {
                    break;
                }
            } else if n == 0 {
                break;
            } else {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
        }
    });
    rx
}

#[cfg(unix)]
fn write_output(stdout: &mut std::io::Stdout, bytes: &[u8]) -> Result<()> {
    stdout.write_all(bytes)?;
    stdout.flush()?;
    Ok(())
}

#[cfg(any(unix, test))]
fn child_exit_code(meta: &Value) -> Option<i32> {
    if meta.get("type").and_then(Value::as_str) == Some("child_exited") {
        return meta
            .get("exit_code")
            .and_then(Value::as_i64)
            .map(|c| c as i32)
            .or(Some(0));
    }
    None
}

#[cfg(unix)]
fn normalize_endpoint(raw: String) -> String {
    if raw.starts_with("unix://")
        && let Ok(parsed) = url::Url::parse(&raw)
        && let Ok(path) = parsed.to_file_path()
    {
        return format!("unix://{}", path.display());
    }
    raw
}

#[cfg(unix)]
async fn run(cli: Cli) -> Result<i32> {
    let endpoint = normalize_endpoint(cli.server.clone().unwrap_or_else(transport::local_endpoint));
    let _tunnel = rex_rune::ssh::Tunnel::for_endpoint(&endpoint).await?;
    let endpoint = _tunnel
        .as_ref()
        .map_or(endpoint, |t| t.endpoint().to_owned());

    let mut control = transport::control(&endpoint, None).await?;
    let (session_id, block_id) = resolve_or_create_target(&mut control, &cli).await?;

    control
        .call_raw(
            "session.own_block",
            json!({
                "session_id": session_id,
                "block_ids": [block_id],
                "mode": "take",
            }),
        )
        .await?;

    let (cols, rows) = query_winsize();
    send_resize(&mut control, &session_id, &block_id, cols, rows).await?;

    let ticket = control
        .call_raw(
            "data.connect",
            json!({
                "session_id": session_id,
                "block_id": block_id,
                "data_ref_id": "terminal",
                "subprotocol": wire::PROTOCOL,
            }),
        )
        .await?;
    let ticket_str = ticket
        .get("ticket")
        .and_then(Value::as_str)
        .context("data.connect missing ticket")?;

    let mut data_socket = transport::socket(&endpoint, "/api/data", wire::PROTOCOL).await?;
    let welcome = wire::handshake(&mut data_socket, ticket_str).await?;

    let mut snapshot = wire::SnapshotBuffer::default();
    let tail = loop {
        let frame =
            tokio::time::timeout(Duration::from_secs(10), wire::next_binary(&mut data_socket))
                .await
                .context("timed out waiting for Rex terminal snapshot")??;
        if let Some((_terminal, tail)) = snapshot.push(&frame)? {
            break tail;
        }
    };

    let formatted = control
        .call_raw(
            "block.method",
            json!({
                "session_id": session_id,
                "block_id": block_id,
                "method": "format",
                "args": {
                    "format": "vt",
                    "extra_cursor": true,
                    "extra_style": true,
                    "extra_modes": true,
                    "extra_scrolling_region": true,
                },
            }),
        )
        .await?;

    let mut sigwinch = signal(SignalKind::window_change())?;
    let mut sighup = signal(SignalKind::hangup())?;
    let mut sigterm = signal(SignalKind::terminate())?;

    let _raw_guard = RawModeGuard::enter(libc::STDIN_FILENO)?;
    let mut stdout = std::io::stdout();
    if let Some(content) = formatted.get("content").and_then(Value::as_str)
        && !content.is_empty()
    {
        write_output(&mut stdout, content.as_bytes())?;
    }

    let mut apc = ApcParser::new(welcome.nonce);
    if !tail.is_empty() {
        for part in apc.feed(&tail)? {
            match part {
                Part::Output(bytes) => write_output(&mut stdout, &bytes)?,
                Part::Metadata(meta) => {
                    if let Some(code) = child_exit_code(&meta) {
                        return Ok(code);
                    }
                }
            }
        }
    }

    let mut stdin_rx = spawn_stdin_reader();
    let mut utf8_buf = Utf8InputBuffer::default();

    let exit_code = 'event_loop: loop {
        tokio::select! {
            frame = data_socket.next() => {
                match frame {
                    Some(Ok(Message::Binary(bytes))) => {
                        for part in apc.feed(&bytes)? {
                            match part {
                                Part::Output(out) => write_output(&mut stdout, &out)?,
                                Part::Metadata(meta) => {
                                    if let Some(code) = child_exit_code(&meta) {
                                        break 'event_loop code;
                                    }
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break 'event_loop 0,
                    Some(Ok(_)) => {}
                    Some(Err(err)) => return Err(err.into()),
                }
            }
            maybe_bytes = stdin_rx.recv() => {
                let Some(bytes) = maybe_bytes else {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(500),
                        control.call_raw(
                            "session.disown_block",
                            json!({"session_id": session_id, "block_ids": [block_id]}),
                        ),
                    ).await;
                    break 0;
                };
                let text = utf8_buf.push(&bytes);
                if !text.is_empty() {
                    control
                        .call_raw(
                            "block.method",
                            json!({
                                "session_id": session_id,
                                "block_id": block_id,
                                "method": "write",
                                "args": {"data": text},
                            }),
                        )
                        .await?;
                }
            }
            _ = sigwinch.recv() => {
                let (cols, rows) = query_winsize();
                send_resize(&mut control, &session_id, &block_id, cols, rows).await?;
            }
            _ = sighup.recv() => {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    control.call_raw(
                        "session.disown_block",
                        json!({"session_id": session_id, "block_ids": [block_id]}),
                    ),
                ).await;
                break 0;
            }
            _ = sigterm.recv() => {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    control.call_raw(
                        "session.disown_block",
                        json!({"session_id": session_id, "block_ids": [block_id]}),
                    ),
                ).await;
                break 0;
            }
        }
    };

    Ok(exit_code)
}

#[cfg(unix)]
fn main() -> Result<()> {
    let cli = Cli::parse();
    let code = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run(cli))?;
    std::process::exit(code);
}

#[cfg(not(unix))]
fn main() -> Result<()> {
    bail!("rex-attach is only supported on Unix systems");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_defaults_and_overrides() {
        let defaults = Cli::parse_from(["rex-attach"]);
        assert_eq!(
            defaults,
            Cli {
                server: None,
                session: None,
                block: None,
                new_window: false,
                cwd: None,
            }
        );

        let custom = Cli::parse_from([
            "rex-attach",
            "-S",
            "macmini",
            "--session",
            "dev",
            "--new-window",
            "--cwd",
            "/Users/andrewbierman",
        ]);
        assert_eq!(custom.server.as_deref(), Some("macmini"));
        assert_eq!(custom.session.as_deref(), Some("dev"));
        assert!(custom.new_window);
        assert_eq!(custom.cwd.as_deref(), Some("/Users/andrewbierman"));
    }

    #[test]
    fn utf8_input_buffer_reassembles_split_multibyte_sequences() {
        let mut buf = Utf8InputBuffer::default();
        // '界' is E7 95 8C
        assert_eq!(buf.push(b"hi \xE7\x95"), "hi ");
        assert_eq!(buf.push(b"\x8C!"), "界!");
    }

    #[test]
    fn apc_parser_strips_rex_metadata_and_keeps_terminal_output() -> Result<()> {
        let mut parser = ApcParser::new(42);
        let input = b"before\x1b_rex1;42;{\"type\":\"child_exited\",\"exit_code\":7}\x1b\\after";
        let parts = parser.feed(input)?;
        assert_eq!(
            parts,
            vec![
                Part::Output(b"before".to_vec()),
                Part::Metadata(json!({"type": "child_exited", "exit_code": 7})),
                Part::Output(b"after".to_vec()),
            ]
        );
        assert_eq!(
            child_exit_code(&json!({"type": "child_exited", "exit_code": 7})),
            Some(7)
        );
        Ok(())
    }

    #[test]
    fn extract_focused_block_prefers_active_window() {
        let view = json!({
            "active_window_id": "w2",
            "windows": [
                {"window_id": "w1", "focused_block_id": "b1"},
                {"window_id": "w2", "focused_block_id": "b2"}
            ]
        });
        assert_eq!(extract_focused_block(&view).as_deref(), Some("b2"));
    }

    #[cfg(unix)]
    #[test]
    fn normalize_endpoint_decodes_percent_encoded_unix_socket_paths() {
        assert_eq!(
            normalize_endpoint(
                "unix:///Users/andrewbierman/Library/Application%20Support/rex/server.sock".into()
            ),
            "unix:///Users/andrewbierman/Library/Application Support/rex/server.sock"
        );
        assert_eq!(
            normalize_endpoint("https://andrews-mac-mini-rex.tailb2708f.ts.net".into()),
            "https://andrews-mac-mini-rex.tailb2708f.ts.net"
        );
    }
}
