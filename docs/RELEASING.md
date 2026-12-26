# Releasing Rex TUI

Use `andrew-bierman/rex-tui`, its default branch `master`, and the
[`rex-tui release` workflow](../.github/workflows/tui-release.yml).
[Rex Rune’s signed Linux release instructions](releases.md) apply to the
desktop client.

## Before merging the version bump

Merging a new `tui/Cargo.toml` version to `master` publishes it, so finish these
steps on the version-bump PR first.

1. Merge the verified prerequisite PRs, including release assembly and the
   native Linux package smoke tests. Branch rehearsals and release runs use the
   same assembly job. Publishing requires a push to `master` with a version
   that has no tag yet, or a push of the exact manifest tag.
   For another tagged preview, choose a new TUI manifest version and align
   `tui/Cargo.toml`, the `rex-tui` entry in `tui/Cargo.lock`, `tui/dist.toml`,
   and `tui/PKGBUILD`. Use exactly `rex-tui-vX.Y.Z` for that version and start
   the Arch `pkgrel` at 1. Same-version `-<pkgrel>` tags require support in
   both the release workflow and the install check before use.
2. Run `cargo test --locked --manifest-path tui/Cargo.toml`. Check the fork CI
   and the [Arch package](../.github/workflows/tui-package.yml) and
   [portable artifact](../.github/workflows/tui-portable.yml) jobs. Exercise
   attach, input, resize, and exit with a private profile and disposable Rex.
   Keep the running `rex.service` and the host’s Tailscale and network settings
   untouched. Record the exact commit and results.
3. Run a manual branch rehearsal from the fork’s **Actions → rex-tui release**
   page by selecting **Run workflow** and selecting the version-bump branch.
   Record the run URL and check that its full head SHA matches the PR head.
   Require successful validation, packaging and assembly, with publishing
   skipped. Assembly builds the `cargo-dist` shell and PowerShell installers
   (`rex-tui-installer.sh` and checksum-patched `rex-tui-installer.ps1`), checks
   each producer’s inventory and portable checksum sidecars, and verifies the
   installer checksums before writing the shared bundle. Download
   `rex-tui-release-assets` into a clean directory and run
   `sha256sum --check --strict SHA256SUMS` there. Confirm that `SHA256SUMS`
   lists the five portable archives, the Arch package derived from
   `tui/PKGBUILD`, and both installers (`rex-tui-installer.sh` and
   `rex-tui-installer.ps1`). Retain the digests and original checksum file.
   The release should carry the matching TUI and backend from the
   same revision, and Linux portable archives must meet the glibc 2.35
   baseline.

## Publish, verify, and update the install guide

1. The authorized operator merges the rehearsed version-bump PR. The workflow
   runs CI and Client E2E on the merged commit, rebuilds the six packages,
   generates the shell and PowerShell installers, and publishes the
   `rex-tui-vX.Y.Z` tag and a GitHub release with `SHA256SUMS`. If the run
   fails, rerun it or merge a fix; pushes to `master` retry while the tag is
   missing. Pushing the tag by hand also publishes, without the CI and
   Client E2E jobs. Rex Rune’s `v*` tags stay manual.
   Stable `rex-tui-vX.Y.Z` tags publish a normal
   release marked latest (so `/releases/latest` resolves); prerelease tags
   containing a hyphen (for example `rex-tui-vX.Y.Z-rc.1`) publish as a
   prerelease. Check the workflow’s tag, commit, and conclusion before linking
   the release.
2. Check that the release has Linux x86-64 and ARM64 tarballs, macOS Intel and
   Apple Silicon tarballs, a Windows x64 ZIP, an Arch x86-64 package,
   `rex-tui-installer.sh`, `rex-tui-installer.ps1`, and `SHA256SUMS`. Download
   them into a clean scratch directory on disk and run `sha256sum -c SHA256SUMS`
   from that directory. Confirm the package and installer digests and the
   checksum file digest against the GitHub release metadata.
   If verification fails, keep the existing install instructions and
   resolve the failure before directing people to the candidate.
3. Follow the [receipt capture steps](../tui/README.md#releases-and-upstream-sync)
   for the published tag. Keep the original `SHA256SUMS` and the GitHub asset
   digest snapshot in `tui/releases/`. Under [Install](../README.md#install) in
   the root README, update the preview title, release-tag link, six install
   command blocks, and checksum link for the same published tag. Run
   `python3 scripts/check-tui-preview-install.py` after those updates and the
   new receipts are in place. Merge the install-docs PR after its checks pass.
   Keep older tags and receipts available.

## macOS distribution

The GitHub workflow verifies both macOS archives with the packaged CLI pair
and a disposable Rex server. GitHub is the distribution channel for this
preview. The macOS checks finish when both portable jobs pass and both
archives match the published checksums. A future TestFlight release would
require an App Store Connect app and a signed upload build. Document the owner
steps once the app, uploaded build number, and tester group are available.
