"""Content-addressed OCI fixtures: no registry credentials, Docker or network."""

import hashlib
import json
import unittest

import oci_verify as c
from oci_verify import Problem

COMMIT = "a" * 40
REPO = "kelta-io/kn-core"
IMAGE = "ghcr.io/kelta-io/kn-core"
PLATFORM = {"os": "linux", "architecture": "amd64"}
MANIFEST, INDEX, CONFIG = sorted(c.MANIFEST)[-1], sorted(c.INDEX)[-1], sorted(c.CONFIG)[-1]


class Registry:
    def __init__(self):
        self.objects = {}

    def put(self, doc, media_type):
        raw = json.dumps(doc).encode()
        digest = "sha256:" + hashlib.sha256(raw).hexdigest()
        self.objects[digest] = raw
        return {"digest": digest, "size": len(raw), "mediaType": media_type}

    def fetch(self, kind, digest):
        return self.objects[digest]

    def image(self, revision=COMMIT, source=f"https://github.com/{REPO}", platform=None):
        config = self.put({**(platform or PLATFORM), "config": {"Labels": {
            "org.opencontainers.image.revision": revision,
            "org.opencontainers.image.source": source,
        }}}, CONFIG)
        return self.put({"schemaVersion": 2, "mediaType": MANIFEST, "config": config, "layers": []}, MANIFEST)

    def index(self, *entries, **extra):
        return self.put({"schemaVersion": 2, "mediaType": INDEX, "manifests": list(entries), **extra}, INDEX)


class ProvenanceTest(unittest.TestCase):
    def setUp(self):
        self.registry = Registry()

    def verify(self, descriptor, platform="linux/amd64"):
        return c.verify(self.registry.fetch, IMAGE + "@" + descriptor["digest"], REPO, COMMIT, platform)

    def test_direct_manifest_binds_actual_config(self):
        image = self.registry.image()
        evidence = self.verify(image)
        self.assertEqual(evidence["manifestDigest"], image["digest"])
        self.assertEqual(evidence["indexDigests"], [])
        self.assertEqual(evidence["revision"], COMMIT)

    def test_without_an_expected_commit_the_revision_is_reported(self):
        image = self.registry.image(revision="b" * 40)
        evidence = c.verify(self.registry.fetch, IMAGE + "@" + image["digest"], REPO, None, "linux/amd64")
        self.assertEqual(evidence["revision"], "b" * 40)
        short = self.registry.image(revision="abc")
        with self.assertRaisesRegex(Problem, "revision label"):
            c.verify(self.registry.fetch, IMAGE + "@" + short["digest"], REPO, None, "linux/amd64")

    def test_multi_platform_index_retains_selected_manifest_and_config(self):
        selected = self.registry.image()
        arm = self.registry.image(platform={"os": "linux", "architecture": "arm64"})
        index = self.registry.index({**arm, "platform": {"os": "linux", "architecture": "arm64"}}, {**selected, "platform": PLATFORM})
        evidence = self.verify(index)
        self.assertEqual(evidence["indexDigests"], [index["digest"]])
        self.assertEqual(evidence["manifestDigest"], selected["digest"])
        self.assertTrue(evidence["configDigest"].startswith("sha256:"))

    def test_index_annotations_cannot_mask_wrong_platform_revision(self):
        selected = self.registry.image(revision="b" * 40)
        index = self.registry.index({**selected, "platform": PLATFORM}, annotations={"org.opencontainers.image.revision": COMMIT})
        with self.assertRaisesRegex(Problem, "revision label"):
            self.verify(index)

    def test_wrong_source_and_missing_revision_are_rejected(self):
        for image in (self.registry.image(source="https://github.com/kelta-io/kn-edge"), self.registry.image(revision="")):
            with self.subTest(image=image), self.assertRaises(Problem):
                self.verify(image)

    def test_content_digest_and_descriptor_size_must_match(self):
        selected = self.registry.image()
        index = self.registry.index({**selected, "size": selected["size"] + 1, "platform": PLATFORM})
        with self.assertRaisesRegex(Problem, "size mismatch"):
            self.verify(index)
        self.registry.objects[selected["digest"]] += b" "
        with self.assertRaisesRegex(Problem, "does not match"):
            self.verify(selected)

    def test_index_and_config_platform_must_agree(self):
        selected = self.registry.image(platform={"os": "linux", "architecture": "arm64"})
        index = self.registry.index({**selected, "platform": PLATFORM})
        with self.assertRaisesRegex(Problem, "configuration platform"):
            self.verify(index)
        variant = self.registry.image(platform={**PLATFORM, "variant": "v3"})
        with self.assertRaisesRegex(Problem, "configuration platform"):
            self.verify(variant)

    def test_missing_or_ambiguous_platform_is_rejected(self):
        selected = {**self.registry.image(), "platform": PLATFORM}
        for index in (self.registry.index(), self.registry.index(selected, selected)):
            with self.subTest(index=index), self.assertRaisesRegex(Problem, "exactly one"):
                self.verify(index)

    def test_nested_indexes_preserve_the_chain_and_have_a_depth_limit(self):
        leaf = self.registry.image()
        nested = self.registry.index({**leaf, "platform": PLATFORM})
        root = self.registry.index({**nested, "platform": PLATFORM})
        self.assertEqual(self.verify(root)["indexDigests"], [root["digest"], nested["digest"]])
        for _ in range(8):
            root = self.registry.index({**root, "platform": PLATFORM})
        with self.assertRaisesRegex(Problem, "nesting exceeds"):
            self.verify(root)

    def test_transport_tags_and_short_commits_are_rejected(self):
        image = self.registry.image()
        for ref, commit in ((IMAGE + ":latest", COMMIT), (IMAGE + ":tag@" + image["digest"], COMMIT), (IMAGE + "@" + image["digest"], "abc")):
            with self.subTest(ref=ref), self.assertRaises(Problem):
                c.verify(self.registry.fetch, ref, REPO, commit, "linux/amd64")


if __name__ == "__main__":
    unittest.main()
