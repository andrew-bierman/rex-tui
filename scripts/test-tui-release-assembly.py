#!/usr/bin/env python3
"""Exercise the release assembler with disposable producer artifacts, and the install-guide check."""

import hashlib
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ASSEMBLER = Path(__file__).with_name("assemble-tui-release.py").resolve()
INSTALL_CHECK = Path(__file__).with_name("check-tui-preview-install.py").resolve()
PORTABLE = {
    "x86_64-unknown-linux-gnu": "tar.xz",
    "aarch64-unknown-linux-gnu": "tar.xz",
    "x86_64-apple-darwin": "tar.xz",
    "aarch64-apple-darwin": "tar.xz",
    "x86_64-pc-windows-msvc": "zip",
}


class ReleaseAssembly(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="tui-release-")))
        self.raw = self.root / "raw"
        self.output = self.root / "assembled"
        tui = self.root / "tui"
        tui.mkdir()
        (tui / "Cargo.toml").write_text('[package]\nversion = "0.1.3"\n')
        self.pkgbuild = tui / "PKGBUILD"
        self.pkgbuild.write_text("pkgver=0.1.3\npkgrel=2\n")

        self.arch = self.raw / "rex-tui-arch-x86_64" / "rex-tui-0.1.3-2-x86_64.pkg.tar.zst"
        self.arch.parent.mkdir(parents=True)
        self.arch.write_bytes(b"arch package")
        self.portable = {}
        for target, extension in PORTABLE.items():
            producer = self.raw / f"rex-tui-portable-{target}"
            producer.mkdir()
            archive = producer / f"rex-tui-{target}.{extension}"
            archive.write_text(target)
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            archive.with_name(f"{archive.name}.sha256").write_text(
                f"{digest}  {archive.name}\n"
            )
            (producer / f"{target}-dist-manifest.json").write_text("{}\n")
            self.portable[target] = archive
        self.linux = self.portable["x86_64-unknown-linux-gnu"]

    def assemble(self, installers_dir=None):
        command = [sys.executable, ASSEMBLER, self.raw, self.output]
        if installers_dir is not None:
            command.extend(["--installers-dir", installers_dir])
        return subprocess.run(
            command,
            cwd=self.root, capture_output=True, text=True,
        )

    def make_installers(self):
        installers = self.root / "installers"
        installers.mkdir()
        unix_digests = "\n".join(
            f'_checksum_value="{hashlib.sha256(path.read_bytes()).hexdigest()}"'
            for target, path in self.portable.items()
            if PORTABLE[target] == "tar.xz"
        )
        win_digest = hashlib.sha256(
            self.portable["x86_64-pc-windows-msvc"].read_bytes()
        ).hexdigest()
        shell = installers / "rex-tui-installer.sh"
        shell.write_text(f"#!/bin/sh\n{unix_digests}\n", encoding="utf-8")
        ps1 = installers / "rex-tui-installer.ps1"
        ps1.write_text(
            f'$rex_tui_checksums = @{{"rex-tui-x86_64-pc-windows-msvc.zip" = "{win_digest}"}}\n',
            encoding="utf-8",
        )
        return installers, shell, ps1

    def assert_refused(self, diagnostic, installers_dir=None):
        result = self.assemble(installers_dir=installers_dir)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(diagnostic, result.stderr)
        self.assertFalse(self.output.exists())

    def test_complete_set(self):
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = {path.name: path.read_bytes() for path in [self.arch, *self.portable.values()]}
        self.assertEqual({path.name for path in self.output.iterdir()}, expected.keys() | {"SHA256SUMS"})
        sums = (self.output / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(sums, [
            f"{hashlib.sha256(expected[name]).hexdigest()}  {name}" for name in sorted(expected)
        ])
        self.assertEqual({name: (self.output / name).read_bytes() for name in expected}, expected)

    def test_optional_sidecars(self):
        for path in self.linux.parent.iterdir():
            if path != self.linux:
                path.unlink()
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_producer(self):
        self.arch.parent.rename(self.root / self.arch.parent.name)
        self.assert_refused("missing producer")

    def test_missing_payload(self):
        self.linux.unlink()
        self.assert_refused("missing payload")

    def test_duplicate_payload_across_producers(self):
        (self.arch.parent / self.linux.name).write_bytes(self.linux.read_bytes())
        self.assert_refused("unexpected file")

    def test_empty_payload(self):
        self.arch.write_bytes(b"")
        self.assert_refused("empty file")

    def test_unexpected_package(self):
        (self.linux.parent / "extra.zip").write_bytes(b"extra package")
        self.assert_refused("unexpected file")

    def test_unexpected_producer(self):
        (self.raw / "rex-tui-extra").mkdir()
        self.assert_refused("unexpected producer")

    def test_damaged_portable_payload(self):
        self.linux.write_bytes(b"damaged")
        self.assert_refused("checksum verification failed")

    def test_checksum_must_name_its_payload(self):
        sidecar = self.linux.with_name(f"{self.linux.name}.sha256")
        sidecar.write_text(sidecar.read_text().replace(self.linux.name, self.arch.name))
        self.assert_refused("checksum verification failed")

    def test_arch_version_must_match_manifest(self):
        self.pkgbuild.write_text("pkgver=0.1.4\npkgrel=2\n")
        self.assert_refused("does not match")

    def test_complete_set_with_installers(self):
        installers, shell, ps1 = self.make_installers()
        result = self.assemble(installers_dir=installers)
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = {
            path.name: path.read_bytes()
            for path in [self.arch, *self.portable.values(), shell, ps1]
        }
        self.assertEqual({path.name for path in self.output.iterdir()}, expected.keys() | {"SHA256SUMS"})
        sums = (self.output / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(sums, [
            f"{hashlib.sha256(expected[name]).hexdigest()}  {name}" for name in sorted(expected)
        ])

    def test_missing_installer_refused(self):
        installers, shell, _ = self.make_installers()
        shell.unlink()
        self.assert_refused("missing installer", installers_dir=installers)

    def test_unpatched_powershell_installer_refused(self):
        installers, _, ps1 = self.make_installers()
        ps1.write_text("# unpatched\n", encoding="utf-8")
        self.assert_refused("missing patched SHA-256 verification", installers_dir=installers)

    def test_shell_installer_missing_checksum_refused(self):
        installers, shell, _ = self.make_installers()
        shell.write_text("#!/bin/sh\necho incomplete\n", encoding="utf-8")
        self.assert_refused("missing verified SHA-256", installers_dir=installers)


class SourceBuildGuide(unittest.TestCase):
    GUIDE = (
        "# rex-tui\n\n## Install on Arch Linux and Omarchy\n\n```sh\n"
        "sudo pacman -U dist/{package}\n```\n\n"
        "## Releases\n\nSee rex-tui-9.9.9-9-x86_64.pkg.tar.zst in another section.\n"
    )

    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("install_check", INSTALL_CHECK)
        cls.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.module)

    def check(self, package, pkgbuild="pkgver=0.1.3\npkgrel=2\n"):
        return self.module.check_source_build(self.GUIDE.format(package=package), pkgbuild)

    def test_guide_names_the_built_package(self):
        self.assertEqual(
            self.check("rex-tui-0.1.3-2-x86_64.pkg.tar.zst"), "rex-tui-0.1.3-2-x86_64.pkg.tar.zst"
        )

    def test_stale_version_refused(self):
        with self.assertRaisesRegex(ValueError, "rex-tui-0.1.3-2-x86_64.pkg.tar.zst, not rex-tui-0.1.2-2"):
            self.check("rex-tui-0.1.2-2-x86_64.pkg.tar.zst")

    def test_stale_pkgrel_refused(self):
        with self.assertRaisesRegex(ValueError, "must install the package"):
            self.check("rex-tui-0.1.3-1-x86_64.pkg.tar.zst")

    def test_guide_without_a_package_refused(self):
        with self.assertRaisesRegex(ValueError, "not nothing"):
            self.module.check_source_build("## Install on Arch Linux and Omarchy\n\nmakepkg\n", "pkgver=1\npkgrel=1\n")

    def test_computed_pkgver_refused(self):
        with self.assertRaisesRegex(ValueError, "one literal pkgver"):
            self.check("rex-tui-0.1.3-2-x86_64.pkg.tar.zst", pkgbuild="pkgrel=2\n")

    def test_repository_guide_matches_its_pkgbuild(self):
        tui = INSTALL_CHECK.parents[1] / "tui"
        self.module.check_source_build(
            (tui / "README.md").read_text(encoding="utf-8"), (tui / "PKGBUILD").read_text(encoding="utf-8")
        )


if __name__ == "__main__":
    unittest.main()
