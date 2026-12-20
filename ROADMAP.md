# rex-tui Roadmap

This roadmap tracks upcoming releases, distribution channels, and keyboard-first workspace work for `rex-tui`.

- For shipped history, see [CHANGELOG.md](CHANGELOG.md).
- For release verification and tagging steps, see [docs/RELEASING.md](docs/RELEASING.md).
- For the shared Rex Rune desktop client roadmap (`0.11.0` slice), see [docs/ROADMAP.md](docs/ROADMAP.md).

## Release & Distribution Gate (`rex-tui-v0.1.4`, [#64](https://github.com/andrew-bierman/rex-tui/issues/64))

Shipped:

- **Stable releases:** clean `rex-tui-vX.Y.Z` tags publish as stable GitHub Releases marked latest, so `/releases/latest` resolves; hyphenated tags (for example `rex-tui-vX.Y.Z-rc.1`) stay prereleases.
- **One-line installers:** `rex-tui-installer.sh` and checksum-patched `rex-tui-installer.ps1` ship with the five portable archives, Arch package, and `SHA256SUMS`.
- **`rex-tui-v0.1.4`:** published as the stable release, with receipts in `tui/releases/` and the install guide in [README.md](README.md#install).
- **Homebrew:** `brew install andrew-bierman/tap/rex-tui`, kept current by the tap's release sync workflow. GitHub repository topics are populated.

Still open: AUR and `rawnly/awesome-rex` listings.

## Terminal Workspace Milestones

The feature roadmap takes its cues from the official [Rex for Mac actions](https://www.superlogical.com/rex/docs/reference/mac-actions) and [settings](https://www.superlogical.com/rex/docs/reference/mac-settings). Keyboard workflows come first.

| Area | Planned work |
| --- | --- |
| Navigation | Global session and tab switcher and recent-tab history |
| Workspace controls | Move, zoom, and balance panes, plus close-others and floating panes |
| Scrollback | Prompt jumps and keyboard copy mode |
| Activity | Work grouped by session or priority |
| Hosts and files | Host management, SSH setup guidance, device pairing, paths, and file insertion |
| Mouse | Divider resizing, tab context actions, and forwarding for terminal programs that request it |
| Lua prompts | Support `rex.ui.input` and `rex.ui.pick` once the client negotiates control API revision 17+ |
| Settings | Theme picking and import, key sequences and modes, and terminal display preferences |

## Later

- Richer input composer beyond the experimental single-line draft bar.
- Optional terminal preloading.
- Standalone pane attachment view (`rex-attach`).
