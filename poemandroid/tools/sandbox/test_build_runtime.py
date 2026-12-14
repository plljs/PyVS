"""Offline runtime client refresh: preserve upstream files and reject unverified input."""
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("poem_runtime_builder", Path(__file__).with_name("build-runtime.py"))
runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runtime)


class ClientRefreshTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        root = Path(self.folder.name)
        self.asset = root / "rootfs.tar.xz"
        self.kotlin = root / "BundledRuntime.kt"
        self.manifest = root / "packages.json"
        self.client = root / "poem"
        self.client.write_bytes(b"#!/usr/bin/env python3\nprint('Poem')\n")
        self.output = root / "next.tar.xz"
        self.packages = [{"name": "python3", "version": "3.12.16-r0"}]
        self.addCleanup(patch.stopall)
        patch.multiple(runtime, ASSET=str(self.asset), KOTLIN=str(self.kotlin), MANIFEST=str(self.manifest), CLIENT=str(self.client)).start()
        self.lock = patch.object(runtime, "read_lock", return_value=({"version": "3.22.7"}, self.packages)).start()
        self.fixture()

    def fixture(self, linked_client=False):
        with tarfile.open(self.asset, "w:xz") as archive:
            for name, data in [("etc/base.conf", b"unchanged package bytes"), ("usr/local/bin/poem", b"old client")]:
                member = tarfile.TarInfo(name)
                member.mode, member.mtime, member.size = 0o640, 42, len(data)
                if linked_client and name.endswith("poem"):
                    member.type, member.linkname, member.size = tarfile.SYMTYPE, "/outside", 0
                    archive.addfile(member)
                else:
                    archive.addfile(member, io.BytesIO(data))
            link = tarfile.TarInfo("bin/sh")
            link.type, link.linkname = tarfile.SYMTYPE, "/bin/busybox"
            archive.addfile(link)
        self.metadata(runtime.sha256(self.asset.read_bytes()))

    def metadata(self, digest):
        version = "3.22.7-" + digest[:12]
        self.kotlin.write_text(f'const val SHA256 = "{digest}"\nconst val VERSION = "{version}"\n', encoding="utf-8")
        self.manifest.write_text(json.dumps({"version": version, "alpine": "3.22.7", "packages": self.packages}), encoding="utf-8")

    def test_updates_only_the_app_script_and_preserves_upstream_metadata_and_links(self):
        result = runtime.refresh_client(str(self.output))
        with tarfile.open(self.output, "r:xz") as archive:
            self.assertEqual(self.client.read_bytes(), archive.extractfile("usr/local/bin/poem").read())
            self.assertEqual(0o755, archive.getmember("usr/local/bin/poem").mode)
            self.assertEqual(b"unchanged package bytes", archive.extractfile("etc/base.conf").read())
            self.assertEqual(0o640, archive.getmember("etc/base.conf").mode)
            self.assertEqual(42, archive.getmember("etc/base.conf").mtime)
            self.assertEqual("/bin/busybox", archive.getmember("bin/sh").linkname)
        self.assertEqual(self.packages, result["packages"])
        self.assertEqual(3, result["entries"])
        self.assertEqual(runtime.sha256(self.output.read_bytes()), result["sha256"])

    def test_rejects_a_checksum_mismatch_without_touching_the_output(self):
        self.metadata("0" * 64)
        self.output.write_bytes(b"keep existing output")
        with self.assertRaises(SystemExit):
            runtime.refresh_client(str(self.output))
        self.assertEqual(b"keep existing output", self.output.read_bytes())

    def test_dependency_changes_require_a_full_build(self):
        self.lock.return_value = ({"version": "3.22.7"}, [{"name": "python3", "version": "other"}])
        with self.assertRaises(SystemExit):
            runtime.refresh_client(str(self.output))
        self.assertFalse(self.output.exists())

    def test_linked_app_client_is_refused(self):
        self.fixture(linked_client=True)
        with self.assertRaises(SystemExit):
            runtime.refresh_client(str(self.output))
        self.assertFalse(self.output.exists())

    def test_repeat_refresh_is_byte_identical(self):
        result = runtime.refresh_client(str(self.output))
        first = self.output.read_bytes()
        self.asset.write_bytes(first)
        self.metadata(result["sha256"])
        runtime.refresh_client(str(self.output))
        self.assertEqual(first, self.output.read_bytes())

    def test_failed_flush_preserves_the_previous_archive(self):
        self.output.write_bytes(b"previous archive")
        with patch.object(runtime.os, "fsync", side_effect=OSError("disk unavailable")):
            with self.assertRaises(OSError):
                runtime.refresh_client(str(self.output))
        self.assertEqual(b"previous archive", self.output.read_bytes())
        self.assertFalse(Path(str(self.output) + ".tmp").exists())


if __name__ == "__main__":
    unittest.main()
