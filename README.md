# rex-tui

A keyboard-first terminal workspace for [Rex](https://www.superlogical.com/rex). Browse local and remote sessions, work in split panes, and pick up where you left off from another client. Your shells keep running when you detach.

[Install](#install) · [Quick start](#quick-start) · [User guide](tui/README.md) · [Roadmap](#roadmap) · [Contributing](CONTRIBUTING.md)

![rex-tui in Foot with a host and session sidebar, three tabs, and a split workspace showing a build shell, service log, and change notes](docs/images/rex-tui-demo.png)

A fictional workspace rendered by rex-tui in Foot. [Reproduce the screenshots](tui/README.md#capture-the-demo).

## Install

[rex-tui v0.1.4](https://github.com/andrew-bierman/rex-tui/releases/tag/rex-tui-v0.1.4) is the current stable
release. Every install method keeps the `rex-tui` client beside its matching
`rex-qt-backend`.

**Homebrew** (macOS and Linux):

```sh
brew install andrew-bierman/tap/rex-tui
```

**One-line installer** (Linux and macOS; installs both binaries into `~/.cargo/bin`, or `$CARGO_HOME/bin`):

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-installer.sh | sh
```

**One-line installer** (Windows PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-installer.ps1 | iex"
```

To unpack a portable archive or install the Arch package instead, use the
command for your platform below from a directory where you want to keep the
files.

To verify a download first, run only the download portion of the command.
Before extracting or installing the package, compare its digest with [SHA256SUMS](https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/SHA256SUMS).
Use `sha256sum FILE` on Linux, `shasum -a 256 FILE` on macOS, or
`Get-FileHash FILE -Algorithm SHA256` in PowerShell.

### Linux x86-64

The portable Linux archives require glibc 2.35 or newer.

```sh
curl -fLO https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-x86_64-unknown-linux-gnu.tar.xz && tar -xf rex-tui-x86_64-unknown-linux-gnu.tar.xz
```

### Linux ARM64

```sh
curl -fLO https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-aarch64-unknown-linux-gnu.tar.xz && tar -xf rex-tui-aarch64-unknown-linux-gnu.tar.xz
```

### macOS Intel

```sh
curl -fLO https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-x86_64-apple-darwin.tar.xz && tar -xf rex-tui-x86_64-apple-darwin.tar.xz
```

### macOS Apple Silicon

```sh
curl -fLO https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-aarch64-apple-darwin.tar.xz && tar -xf rex-tui-aarch64-apple-darwin.tar.xz
```

### Windows x64

Run in PowerShell. Keep `rex-tui.exe` beside `rex-qt-backend.exe` in the
extracted directory. Windows connects to a remote HTTPS Rex host. Set up the
endpoint in [hosts and profiles](tui/README.md#hosts-and-profiles).

```powershell
Invoke-WebRequest -UseBasicParsing -Uri https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-x86_64-pc-windows-msvc.zip -OutFile rex-tui-x86_64-pc-windows-msvc.zip -ErrorAction Stop; Expand-Archive -LiteralPath rex-tui-x86_64-pc-windows-msvc.zip -DestinationPath . -ErrorAction Stop
```

### Arch Linux and Omarchy x86-64

The native package installs the `rex-tui` command on your PATH.

```sh
curl -fLO https://github.com/andrew-bierman/rex-tui/releases/download/rex-tui-v0.1.4/rex-tui-0.1.4-1-x86_64.pkg.tar.zst && sudo pacman -U rex-tui-0.1.4-1-x86_64.pkg.tar.zst
```

## Quick start

1. Start your local Rex server or have the remote endpoint ready. [Rex server setup on Linux](https://www.superlogical.com/rex/docs/linux/installation).
2. Run `./rex-tui` from the extracted directory in your terminal (`rex-tui` for the Arch package or `.\rex-tui.exe` in PowerShell). To run `rex-tui` from anywhere, move it together with `rex-qt-backend` into `~/.local/bin` or another directory on your `PATH`; it does not start without the backend beside it. On Unix it connects to your local Rex server by default. See the [remote hosts and profiles guide](tui/README.md#hosts-and-profiles) for other servers.
3. Press **F2** to create a session on the active host. Use the sidebar arrows and **Enter** to open an existing session or tab.

![rex-tui first-run screen with a connected Local Rex host and F2 shown as the shortcut to create the first session](docs/images/rex-tui-first-run.png)

| Key | Action |
| --- | --- |
| **F6** | Switch between the sidebar and shell input |
| **F3 / F4** | Switch tabs |
| **F5** | Open a shell in a new tab |
| **F8 / F9** | Split the focused pane right or down |
| **Ctrl+Alt+Arrow** | Focus a neighboring pane |
| **F10** | Detach and leave sessions running |

[See all shortcuts](tui/README.md#controls).

## What works now

- **Workspaces.** Browse and fold the host tree, create and rename sessions, open and reorder shell tabs, and confirm before closing a tab or session.
- **Panes.** Split and resize panes with the keyboard, move focus by direction, rename a pane, and scroll its history with **Alt+PageUp / Alt+PageDown**. The client also resizes visible panes it owns when the terminal window changes size.
- **Input and clipboard.** Type and paste into a focused shell. Foot can copy text from its native selection. Opt in to pane selection, click-to-focus, a pane context menu, or the local input composer.
- **Appearance and keys.** Open **F1** for keyboard help, then **/** to search and run commands or **Tab** for settings. Remap shortcuts, position the sidebar, change pane borders and headers, and select a named theme. Chrome and default pane colors follow the terminal palette. [ANSI palette inheritance](tui/README.md#ansi-palette) is opt-in.

A [personal Rex server started over SSH](docs/hosts.md#ssh-setup) runs until stopped or the host restarts. On systemd hosts, logging out ends the server and its sessions unless lingering is enabled.

In the preview, **/** filters the sidebar, **Alt+/** searches
pane scrollback, and **Alt+A** jumps between tabs reporting attention.
**Alt+Shift+Up/Down** reorders the highlighted sidebar row. Foot notifications
are opt-in. See the [keyboard and settings guide](tui/README.md#controls).

## Roadmap

See [ROADMAP.md](ROADMAP.md) for current release, distribution, and workspace milestones. The roadmap takes its cues from the official [Rex for Mac actions](https://www.superlogical.com/rex/docs/reference/mac-actions) and [settings](https://www.superlogical.com/rex/docs/reference/mac-settings). Keyboard workflows come first. Changes to the published preview are verified in private Foot against disposable Rex sessions.

| Area | What’s planned |
| --- | --- |
| Navigation | Global session and tab switcher and recent-tab history |
| Workspace controls | Move, zoom, and balance panes, plus close-others and floating panes |
| Scrollback | Prompt jumps and keyboard copy mode |
| Activity | Work grouped by session or priority |
| Hosts and files | Host management, SSH setup guidance, device pairing, paths, and file insertion |
| Mouse | Divider resizing, tab context actions, and forwarding for terminal programs that request it |
| Lua prompts | Support `rex.ui.input` and `rex.ui.pick` after the client can negotiate control API revision 17 or later |
| Settings | Theme picking and import, key sequences and modes, and terminal display preferences |

After the keyboard workflows, the roadmap includes a richer input composer, optional terminal preloading, and a standalone view of an existing pane.

## Contribute

See the [contribution guide](CONTRIBUTING.md) for reporting bugs, proposing changes, and sharing tested patches. The [Arch package workflow](.github/workflows/tui-package.yml) builds and installs the package in clean CI.

## License and acknowledgments

Built with [Ratatui](https://ratatui.rs/) and forked from [Rex Rune](https://github.com/shuv1337/rex-rune). The [upstream sync guide](tui/README.md#releases-and-upstream-sync) covers shared core updates. The repository also hosts an [alpha Qt Quick client](qt/README.md).

Project code is released under the [MIT License](LICENSE). See the [vendored dependency notes](docs/building.md#vendored-dependencies) and [icon notices](resources/icons/README.md) for licenses and attribution.

## End-to-end tests on Linux

Run `scripts/e2e` with the Rust and Zig versions in `mise.toml`, a C++17 toolchain,
make, Qt 6.7+ (qmake6, Quick Controls, DBus and QtTest), Python 3.11+ and uv.
The first build fetches dependencies including pyte for terminal screen decoding.
The suite builds both clients and their Rust backend. It changes and cancels
preferences in offscreen Qt, reopens the saved workspace, then exercises host filtering,
command search, shortcut reload and detach in a private pseudo-terminal.
It uses a disconnected host in a temporary profile. No Rex installation,
running session, desktop or credentials are needed.
