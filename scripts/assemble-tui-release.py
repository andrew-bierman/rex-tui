#!/usr/bin/env python3
"""Validate the Rex TUI producer artifacts and assemble release packages and installers."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import tomllib

PORTABLE = {
    "x86_64-unknown-linux-gnu": "tar.xz",
    "aarch64-unknown-linux-gnu": "tar.xz",
    "x86_64-apple-darwin": "tar.xz",
    "aarch64-apple-darwin": "tar.xz",
    "x86_64-pc-windows-msvc": "zip",
}
INSTALLERS = ("rex-tui-installer.sh", "rex-tui-installer.ps1")


def arch_filename():
    with Path("tui/Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    pkgbuild = Path("tui/PKGBUILD").read_text(encoding="utf-8")
    if re.findall(r"^pkgver=(.*)$", pkgbuild, re.MULTILINE) != [version]:
        raise ValueError("tui/PKGBUILD pkgver does not match tui/Cargo.toml")
    releases = re.findall(r"^pkgrel=(.*)$", pkgbuild, re.MULTILINE)
    if len(releases) != 1 or not re.fullmatch(r"[1-9][0-9]*(?:\.[0-9]+)?", releases[0]):
        raise ValueError("tui/PKGBUILD must declare one literal pkgrel")
    return f"rex-tui-{version}-{releases[0]}-x86_64.pkg.tar.zst"


def validate_producer(directory, package, manifest):
    entries = {path.name: path for path in directory.iterdir()}
    if package not in entries:
        raise ValueError(f"missing payload: {directory / package}")
    checksum = f"{package}.sha256"
    allowed = {package, manifest, checksum} if manifest else {package}
    unexpected = entries.keys() - allowed
    if unexpected:
        raise ValueError(f"unexpected file in {directory}: {', '.join(sorted(unexpected))}")
    for path in entries.values():
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"expected a regular file: {path}")
        if path.stat().st_size == 0:
            raise ValueError(f"empty file: {path}")

    payload = entries[package]
    with payload.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if checksum in entries:
        fields = entries[checksum].read_text(encoding="ascii").split()
        if len(fields) != 2 or fields[0].lower() != digest or fields[1].removeprefix("*") != package:
            raise ValueError(f"checksum verification failed for {payload}")
    return payload, digest


def validate_installers(directory, digests_by_name):
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError(f"expected an installers directory: {directory}")
    installers = []
    for name in INSTALLERS:
        path = directory / name
        if not path.exists():
            raise ValueError(f"missing installer: {path}")
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"expected a regular file: {path}")
        if path.stat().st_size == 0:
            raise ValueError(f"empty file: {path}")
        text = path.read_text(encoding="utf-8")
        if name == "rex-tui-installer.sh":
            for target, extension in PORTABLE.items():
                if extension != "tar.xz":
                    continue
                archive = f"rex-tui-{target}.{extension}"
                expected = digests_by_name[archive]
                if expected not in text:
                    raise ValueError(f"{name} is missing verified SHA-256 for {archive}")
        elif name == "rex-tui-installer.ps1":
            archive = "rex-tui-x86_64-pc-windows-msvc.zip"
            expected = digests_by_name[archive]
            if "$rex_tui_checksums" not in text or expected not in text:
                raise ValueError(f"{name} is missing patched SHA-256 verification for {archive}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        installers.append((path, digest))
    return installers


def assemble(raw, output, installers_dir=None):
    expected = {
        f"rex-tui-portable-{target}": (f"rex-tui-{target}.{extension}", f"{target}-dist-manifest.json")
        for target, extension in PORTABLE.items()
    }
    expected["rex-tui-arch-x86_64"] = (arch_filename(), None)

    producers = {path.name: path for path in raw.iterdir()}
    missing = expected.keys() - producers.keys()
    unexpected = producers.keys() - expected.keys()
    if missing:
        raise ValueError(f"missing producer artifacts: {', '.join(sorted(missing))}")
    if unexpected:
        raise ValueError(f"unexpected producer artifacts: {', '.join(sorted(unexpected))}")

    payloads = []
    for producer, (package, manifest) in expected.items():
        directory = producers[producer]
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError(f"expected a producer directory: {directory}")
        payloads.append(validate_producer(directory, package, manifest))

    if installers_dir is not None:
        digests_by_name = {payload.name: digest for payload, digest in payloads}
        payloads.extend(validate_installers(installers_dir, digests_by_name))

    output.mkdir()
    with (output / "SHA256SUMS").open("w", encoding="ascii") as sums:
        for payload, digest in sorted(payloads, key=lambda entry: entry[0].name):
            shutil.copyfile(payload, output / payload.name)
            sums.write(f"{digest}  {payload.name}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("raw", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--installers-dir", type=Path, default=None)
    args = parser.parse_args()
    try:
        assemble(args.raw, args.output, installers_dir=args.installers_dir)
    except (OSError, ValueError) as error:
        parser.exit(1, f"release assembly: {error}\n")


if __name__ == "__main__":
    main()
