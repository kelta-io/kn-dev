import hashlib
import io
import json
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

import candidate_node as c
from distribution import Problem

COMMIT = "a" * 40


class NodeProvenanceTest(unittest.TestCase):
    def archive(self, provenance=None, extra=None, private=True):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        path = Path(tmp.name) / "sdk.tgz"
        provenance = provenance if provenance is not None else {"repository": "kelta-io/kn-sdk-web", "commit": COMMIT, "dirty": False}
        files = [("package/PROVENANCE.json", json.dumps(provenance).encode()), ("package/package.json", json.dumps({"private": private}).encode())]
        with tarfile.open(path, "w:gz") as archive:
            for name, content in files + (extra or []):
                member = tarfile.TarInfo(name)
                member.size = len(content)
                archive.addfile(member, io.BytesIO(content))
        checksum = "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()
        return path, checksum

    def test_clean_private_archive_is_bound_to_commit_and_checksum(self):
        path, checksum = self.archive()
        self.assertEqual(c.verify(path, COMMIT, checksum)["checksum"], checksum)

    def test_dirty_wrong_repository_or_commit_is_rejected(self):
        original = {"repository": "kelta-io/kn-sdk-web", "commit": COMMIT, "dirty": False}
        for key, value in (("dirty", True), ("dirty", "false"), ("commit", "b" * 40), ("repository", "other/project")):
            path, checksum = self.archive({**original, key: value})
            with self.subTest(key=key, value=value), self.assertRaisesRegex(Problem, "exact-source"):
                c.verify(path, COMMIT, checksum)

    def test_checksum_or_public_package_is_rejected(self):
        path, checksum = self.archive(private=False)
        with self.assertRaisesRegex(Problem, "remain private"):
            c.verify(path, COMMIT, checksum)
        with self.assertRaisesRegex(Problem, "checksum mismatch"):
            c.verify(path, COMMIT, "sha256:" + "b" * 64)

    def test_duplicate_or_unsafe_archive_paths_are_rejected(self):
        for name in ("package/PROVENANCE.json", "package/../PROVENANCE.json", "/package/file", "package//file"):
            path, checksum = self.archive(extra=[(name, b"{}")])
            with self.subTest(name=name), self.assertRaisesRegex(Problem, "unsafe or duplicate"):
                c.verify(path, COMMIT, checksum)

    def test_link_cannot_replace_provenance(self):
        path, _ = self.archive()
        with tarfile.open(path, "w:gz") as archive:
            link = tarfile.TarInfo("package/PROVENANCE.json")
            link.type = tarfile.SYMTYPE
            link.linkname = "/somewhere/else"
            archive.addfile(link)
        checksum = "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()
        with self.assertRaisesRegex(Problem, "links or special files"):
            c.verify(path, COMMIT, checksum)

    def test_physical_unpacked_stream_is_bounded(self):
        path, checksum = self.archive()
        with patch.object(c, "MAX_UNPACKED", 1024), self.assertRaisesRegex(Problem, "unpacked size limit"):
            c.verify(path, COMMIT, checksum)


if __name__ == "__main__":
    unittest.main()
