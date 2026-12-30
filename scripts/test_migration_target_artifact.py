"""Checks for the CI-only archive selection and same-run executable integrity contract."""
import importlib.util
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location(
    "migration_target_artifact", Path(__file__).resolve().parents[1] / ".github/scripts/migration-target-artifact.py")
artifact = importlib.util.module_from_spec(spec)
spec.loader.exec_module(artifact)


class ArtifactTest(unittest.TestCase):
    def test_nightly_leaves_the_rehearsals_targets_out(self):
        # nightly.yml runs every ignored test, and these fail without the rehearsal's artifact.
        root = Path(__file__).resolve().parents[1]
        nightly = (root / ".github/workflows/nightly.yml").read_text()
        for name in artifact.REQUIRED_TESTS:
            self.assertIn(f"test(={name})", nightly)

    def test_nextest_metadata_selects_lib_only(self):
        # nextest 0.9.152 can put a lib test under debug/build or debug/deps.
        for location in ("debug/deps", "debug/build/kn-core/abc/out"):
            path = f"{location}/kn_core-deadbeef"
            entry = {"binary-id": "kn-core", "binary-name": "kn_core", "kind": "lib",
                     "binary-path": f"/checkout/target/{path}"}
            metadata = {"rust-build-meta": {"target-directory": "/checkout/target"},
                        "rust-binaries": {"kn-core": entry, "kn-core::bin/test": {}}}
            self.assertEqual(artifact.archive_member(metadata), f"target/{path}")
            for bad in ("/outside/kn_core-deadbeef", "/checkout/target/../kn_core-deadbeef"):
                entry["binary-path"] = bad
                with self.assertRaises(ValueError):
                    artifact.archive_member(metadata)
            entry["binary-path"] = f"/checkout/target/{path}"
            entry["kind"] = "bin"
            with self.assertRaises(ValueError):
                artifact.archive_member(metadata)

    def test_manifest_rejects_changed_bytes_checkout_and_run(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / artifact.BINARY
            header = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HH", 3, 62)
            binary.write_bytes(header + b"fixture")
            identity = {"version": 1, "commit": "a" * 40, "run_id": "123"}
            manifest = {**identity, "sha256": artifact.digest(binary), "size": binary.stat().st_size,
                        "test_listing_sha256": "b" * 64}
            (root / artifact.MANIFEST).write_text(json.dumps(manifest))
            self.assertEqual(artifact.verify_contents(root, identity), (binary, "b" * 64))
            for key, value in (("commit", "c" * 40), ("run_id", "456")):
                with self.assertRaises(ValueError):
                    artifact.verify_contents(root, {**identity, key: value})
            binary.write_bytes(header + b"tamper!")
            with self.assertRaises(ValueError):
                artifact.verify_contents(root, identity)
            binary.write_bytes(header[:18] + struct.pack("<H", 183))
            with self.assertRaises(ValueError):
                artifact.validate_elf(binary)

    def test_listing_rejects_missing_required_test(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / artifact.BINARY
            binary.touch()
            listing = "\n".join(f"{name}: test" for name in sorted(artifact.REQUIRED_TESTS)) + "\n"
            with mock.patch.object(artifact.shutil, "which", return_value="/usr/bin/file"), \
                    mock.patch.object(artifact.subprocess, "run", return_value=mock.Mock(returncode=0, stdout="", stderr="")):
                with mock.patch.object(artifact.subprocess, "check_output", side_effect=["ELF executable", listing]):
                    self.assertEqual(len(artifact.test_listing(binary)), 64)
                with mock.patch.object(artifact.subprocess, "check_output", side_effect=["ELF executable", "unrelated: test\n"]):
                    with self.assertRaises(ValueError):
                        artifact.test_listing(binary)

    def test_listing_retains_compatibility_checks_without_optional_file_tool(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / artifact.BINARY
            binary.touch()
            listing = "\n".join(f"{name}: test" for name in sorted(artifact.REQUIRED_TESTS)) + "\n"
            with mock.patch.object(artifact.shutil, "which", return_value=None):
                with mock.patch.object(artifact.subprocess, "run", return_value=mock.Mock(returncode=0, stdout="", stderr="")) as linked:
                    with mock.patch.object(artifact.subprocess, "check_output", return_value=listing) as listed:
                        self.assertEqual(len(artifact.test_listing(binary)), 64)
                        linked.assert_called_once_with(["ldd", str(binary)], text=True, capture_output=True)
                        listed.assert_called_once_with([str(binary), "--list"], text=True)
                with mock.patch.object(artifact.subprocess, "run", return_value=mock.Mock(returncode=1, stdout="", stderr="missing library")):
                    with self.assertRaises(ValueError):
                        artifact.test_listing(binary)


if __name__ == "__main__":
    unittest.main()
