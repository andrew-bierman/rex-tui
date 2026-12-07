# Rex Rune Roadmap

This document tracks the active go-live slice for Rex Rune (`rex-tui`).
For landed release history, see [CHANGELOG.md](../CHANGELOG.md); for the full November 2026 parity matrix and milestone definitions, see [docs/parity-2026-11/GAP-REPORT.md](parity-2026-11/GAP-REPORT.md).
Nothing listed under **Next Go-Live Slice** is shipped until it lands in `CHANGELOG.md` and passes release verification.

## Baseline

- **Shipped (`0.10.1`):** Current released version in `Cargo.toml` (`rex-rune 0.10.1`), including macOS notifications (`M11`), per-pane header program icons, terminal font discovery (`M7`), and the Linux session-bus loss fix (`#79`, `#134`).
- **Landed on `master` (`Unreleased` in `CHANGELOG.md`):**
  - `#148`: Review Rex installation and SSH host keys.
  - `#136` (slice 1, partial): Floating panes server actions and lifecycle (Commands/pane-menu verbs, API 13 gate; see [M4-floating-layers.md](parity-2026-11/M4-floating-layers.md)).
  - `#129`: Active key-mode toolbar chip (`mode <name>`; see [key-mode-chip.md](parity-2026-11/key-mode-chip.md)).
  - `#147`: SSH setup explains when a personal server stops.
  - Completed and partial parity follow-ups indexed in [docs/parity-2026-11/README.md](parity-2026-11/README.md) (`M2.1`, `M2.3`, `M2.5`, `M2.6`, `M2.7` partial, `M2.8`, `M2.10`, `M3.1`–`M3.4` partial, `M3.7`, `M4.4`, `M7`, `M11`, single-pane header, pane-header icon, key-mode chip).
- **Unbuilt:** All items below remain unimplemented and are not claimed in `README.md` or `DESIGN.md`.

## Next Go-Live Slice (`0.11.0`)

Target release: **`0.11.0`** (`0.10.2` remains available if an emergency patch cut of `Unreleased` is needed before `0.11.0` lands).

1. **Floating panes slice 2 (`#136` completion):** Pointer drag and edge resize for floating layers in `src/app/panes.rs` and `src/app/floating.rs`, finishing `#136` on top of slice 1.
2. **Workspace layout verbs (`M4.2`):** Pane move/swap (`session.move_block`, `session.swap_blocks`), explicit Balance splits (`session.resize_pane` at `0.5` ratios), and 5% keyboard resize.
3. **Theme library & light/dark pairing (`M2.9` + `M3.6`):** `themes_view.rs` thumbnail grid (`theme_swatch`) with Default, Built-in, Custom, and Ghostty groups plus persisted `light_theme`/`dark_theme` selection.
4. **Release `0.11.0` readiness & packaging verification:** Version bump across `Cargo.toml`, `Cargo.lock`, and `nix/package.nix`, `CHANGELOG.md` finalization, and `.github/workflows/release.yml` `workflow_dispatch` dry-run verification per [docs/releases.md](releases.md).

## Beyond `0.11.0`

Remaining parity milestones (`M1`, `M2.7` remainder, `M3.1`–`M3.4` remainders, `M4.5` onboarding, `M5`, and decision-gated `M6` items) stay tracked in [docs/parity-2026-11/GAP-REPORT.md](parity-2026-11/GAP-REPORT.md).
