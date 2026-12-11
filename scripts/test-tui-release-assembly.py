#!/usr/bin/env python3
"""Exercise the release assembler with disposable producer artifacts."""

import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ASSEMBLER = Path(__file__).with_name("assemble-tui-release.py").resolve()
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

    def assemble(self):
        return subprocess.run(
            [sys.executable, ASSEMBLER, self.raw, self.output],
            cwd=self.root, capture_output=True, text=True,
        )

    def assert_refused(self, diagnostic):
        result = self.assemble()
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


if __name__ == "__main__":
    unittest.main()
