#!/usr/bin/env python3
"""Check the README install commands against a published GitHub preview snapshot.

Also check that the source-build guide installs the package tui/PKGBUILD produces.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
RELEASES = "https://github.com/andrew-bierman/rex-tui/releases"
PLATFORMS = {
    "Linux x86-64": "x86_64-unknown-linux-gnu",
    "Linux ARM64": "aarch64-unknown-linux-gnu",
    "macOS Intel": "x86_64-apple-darwin",
    "macOS Apple Silicon": "aarch64-apple-darwin",
    "Windows x64": "x86_64-pc-windows-msvc",
    "Arch Linux and Omarchy x86-64": None,
}
OPTIONAL_INSTALLERS = {"rex-tui-installer.sh", "rex-tui-installer.ps1"}


def documented_commands(install):
    sections = re.split(r"^### (.+)$", install, flags=re.MULTILINE)
    headings = sections[1::2]
    if len(headings) != len(PLATFORMS) or set(headings) != PLATFORMS.keys():
        raise ValueError("Install must document each preview platform exactly once")
    commands = {}
    for platform, section in zip(headings, sections[2::2]):
        blocks = re.findall(r"^```(\w+)\n(.*?)^```$", section, re.MULTILINE | re.DOTALL)
        if len(blocks) != 1:
            raise ValueError(f"{platform}: expected one install command block")
        language, command = blocks[0]
        commands[platform] = language, command.rstrip("\n")
    return commands


def expected_command(target, download_url, version, assets):
    if target is None:
        pattern = rf"rex-tui-{re.escape(version)}-\d+-x86_64\.pkg\.tar\.zst"
        asset, = (name for name in assets if re.fullmatch(pattern, name))
        return asset, "sh", f"curl -fLO {download_url}/{asset} && sudo pacman -U {asset}"
    if target.endswith("-windows-msvc"):
        asset = f"rex-tui-{target}.zip"
        return asset, "powershell", (
            f"Invoke-WebRequest -UseBasicParsing -Uri {download_url}/{asset} -OutFile {asset} -ErrorAction Stop; "
            f"Expand-Archive -LiteralPath {asset} -DestinationPath . -ErrorAction Stop"
        )
    asset = f"rex-tui-{target}.tar.xz"
    return asset, "sh", f"curl -fLO {download_url}/{asset} && tar -xf {asset}"


def check(readme, manifest_dir):
    install, = re.findall(r"^## Install\n(.*?)(?=^## |\Z)", readme, re.MULTILINE | re.DOTALL)
    tag, = re.findall(rf"{re.escape(RELEASES)}/tag/(rex-tui-v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\)", install)
    download_url = f"{RELEASES}/download/{tag}"
    manifest = json.loads((manifest_dir / f"{tag}.json").read_text(encoding="utf-8"))
    is_prerelease_tag = "-" in tag.removeprefix("rex-tui-v")
    if (
        manifest["tag_name"] != tag
        or manifest.get("draft") is True
        or not isinstance(manifest.get("prerelease"), bool)
        or (is_prerelease_tag and manifest["prerelease"] is not True)
    ):
        raise ValueError(f"{tag} must match a published GitHub release")

    assets = {asset["name"]: asset["digest"] for asset in manifest["assets"]}
    if len(assets) != len(manifest["assets"]):
        raise ValueError("The GitHub manifest contains duplicate assets")
    checksum_bytes = (manifest_dir / f"{tag}.SHA256SUMS").read_bytes()
    checksums = {}
    for line in checksum_bytes.decode("ascii").splitlines():
        digest, name = line.split("  ", 1)
        if not re.fullmatch(r"[0-9a-f]{64}", digest) or name in checksums:
            raise ValueError(f"Invalid or duplicate SHA256SUMS entry: {line}")
        checksums[name] = f"sha256:{digest}"
    if assets != {**checksums, "SHA256SUMS": f"sha256:{hashlib.sha256(checksum_bytes).hexdigest()}"}:
        raise ValueError("SHA256SUMS and GitHub release asset digests disagree")

    documented = documented_commands(install)
    expected_assets = set()
    version = tag.removeprefix("rex-tui-v")
    for platform, target in PLATFORMS.items():
        asset, language, command = expected_command(target, download_url, version, assets)
        if documented[platform] != (language, command):
            raise ValueError(f"{platform}: expected the published {asset} install command")
        expected_assets.add(asset)

    extra_assets = checksums.keys() - expected_assets
    if not extra_assets.issubset(OPTIONAL_INSTALLERS) or not expected_assets.issubset(checksums.keys()):
        raise ValueError("Documented platform packages and published assets disagree")
    expected_urls = {f"{download_url}/{name}" for name in expected_assets | {"SHA256SUMS"}}
    optional_urls = {f"{download_url}/{name}" for name in extra_assets}
    actual_urls = re.findall(r"https://[^\s)]+/releases/download/[^\s)]+", install)
    if (
        len(actual_urls) != len(set(actual_urls))
        or not expected_urls.issubset(actual_urls)
        or not set(actual_urls).issubset(expected_urls | optional_urls)
    ):
        raise ValueError("Install must link each published asset and SHA256SUMS exactly once")
    return tag


def check_source_build(guide, pkgbuild):
    """makepkg names its package from pkgver and pkgrel; the guide's `pacman -U` must agree."""
    fields = {}
    for key in ("pkgver", "pkgrel"):
        values = re.findall(rf"^{key}=(\S+)$", pkgbuild, re.MULTILINE)
        if len(values) != 1:
            raise ValueError(f"tui/PKGBUILD must declare one literal {key}")
        fields[key] = values[0]
    package = f"rex-tui-{fields['pkgver']}-{fields['pkgrel']}-x86_64.pkg.tar.zst"
    sections = re.findall(
        r"^## Install on Arch Linux and Omarchy\n(.*?)(?=^## |\Z)", guide, re.MULTILINE | re.DOTALL
    )
    if len(sections) != 1:
        raise ValueError("tui/README.md must have one Arch source-build section")
    named = re.findall(r"rex-tui-[^\s/]*\.pkg\.tar\.zst", sections[0])
    if named != [package]:
        raise ValueError(
            f"tui/README.md must install the package tui/PKGBUILD builds, {package}, "
            f"not {', '.join(named) or 'nothing'}"
        )
    return package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--readme", type=Path, default=ROOT / "README.md")
    parser.add_argument("--manifest-dir", type=Path, default=ROOT / "tui" / "releases")
    parser.add_argument("--tui-readme", type=Path, default=ROOT / "tui" / "README.md")
    parser.add_argument("--pkgbuild", type=Path, default=ROOT / "tui" / "PKGBUILD")
    args = parser.parse_args()
    try:
        tag = check(args.readme.read_text(encoding="utf-8"), args.manifest_dir)
        package = check_source_build(
            args.tui_readme.read_text(encoding="utf-8"), args.pkgbuild.read_text(encoding="utf-8")
        )
    except (KeyError, OSError, ValueError) as error:
        parser.exit(1, f"Preview install check failed: {error}\n")
    print(f"{tag}: verified six platform commands and SHA256SUMS")
    print(f"{package}: verified the source-build install command")


if __name__ == "__main__":
    main()
