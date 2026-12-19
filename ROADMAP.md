# rex-tui Roadmap

This roadmap tracks upcoming releases, distribution channels, and keyboard-first workspace work for `rex-tui`.

- For shipped history, see [CHANGELOG.md](CHANGELOG.md).
- For release verification and tagging steps, see [docs/RELEASING.md](docs/RELEASING.md).
- For the shared Rex Rune desktop client roadmap (`0.11.0` slice), see [docs/ROADMAP.md](docs/ROADMAP.md).

## Current Release & Distribution Gate (`rex-tui-v0.1.4`, [#64](https://github.com/andrew-bierman/rex-tui/issues/64))

1. **Promote from prerelease-only to stable releases:** Publish clean `rex-tui-vX.Y.Z` tags as stable GitHub Releases marked latest so `/releases/latest` resolves, while preserving `--prerelease` for hyphenated prerelease tags (for example `rex-tui-vX.Y.Z-rc.1`).
2. **Restore verified one-line installers:** Generate `rex-tui-installer.sh` and checksum-patched `rex-tui-installer.ps1` during release assembly alongside the five portable archives, Arch package, and `SHA256SUMS`.
3. **Cut `rex-tui-v0.1.4`:** Tag and verify the release covering the commits since `rex-tui-v0.1.3`, capture release receipts in `tui/releases/`, and update the install guide in [README.md](README.md#install).
4. **Package managers & directory listings:** Publish `Formula/rex-tui.rb` with automated release sync in `andrew-bierman/homebrew-tap`, populate GitHub repository topics, and track AUR and `rawnly/awesome-rex` listings.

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
