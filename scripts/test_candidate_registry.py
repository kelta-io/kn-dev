import io
import json
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
import urllib.error
import urllib.parse
import urllib.request
from email.message import Message

import candidate_registry as c
from distribution import Problem
from distribution import LiveSources
from test_candidate_images import Registry as ImageFixtures

DIGEST = "sha256:" + "a" * 64


class Opener:
    def __init__(self, realm="https://ghcr.io/token", status=401):
        self.calls = []
        self.realm = realm
        self.status = status

    def open(self, request, timeout):
        self.calls.append(request)
        if request.full_url.startswith("https://ghcr.io/token?"):
            return io.BytesIO(json.dumps({"token": "pull-only-token"}).encode())
        if request.get_header("Authorization") == "Bearer pull-only-token":
            return io.BytesIO(b'{"schemaVersion":2}')
        headers = Message()
        headers["WWW-Authenticate"] = f'Bearer realm="{self.realm}",service="ghcr.io",scope="repository:other:push"'
        raise urllib.error.HTTPError(request.full_url, self.status, "refused", headers, None)


class RegistryTest(unittest.TestCase):
    def test_live_sources_connects_registry_to_immutable_image_verification(self):
        fixtures = ImageFixtures()
        image = fixtures.image()
        source = LiveSources(Path("unused-cache"))
        with patch.object(source, "_user_token", return_value="test-token"), patch.object(source, "_from_ci_log", side_effect=AssertionError("no fallback")), patch("candidate_registry.Registry", return_value=SimpleNamespace(fetch=fixtures.fetch)) as registry:
            evidence = source.image_provenance("ghcr.io/kelta-io/kn-core@" + image["digest"], "kelta-io/kn-core", "a" * 40, "linux/amd64")
            self.assertEqual(evidence["manifestDigest"], image["digest"])
            registry.assert_called_once_with("ghcr.io/kelta-io/kn-core", "test-token")

    def test_anonymous_pull_does_not_add_basic_credentials(self):
        opener = Opener()
        registry = c.Registry("ghcr.io/kelta-io/kn-core", None, opener=opener)
        registry.fetch("manifests", DIGEST)
        self.assertIsNone(opener.calls[1].get_header("Authorization"))

    def test_metadata_response_is_bounded(self):
        class Large:
            def open(self, request, timeout):
                return io.BytesIO(b"x" * 100)
        registry = c.Registry("ghcr.io/kelta-io/kn-core", None, opener=Large())
        with self.assertRaisesRegex(Problem, "size limit"):
            registry._read(urllib.request.Request("https://ghcr.io"), limit=10)

    def test_pull_scope_and_credentials_stay_on_their_correct_endpoints(self):
        opener = Opener()
        registry = c.Registry("ghcr.io/kelta-io/kn-core", "github-test-token", opener=opener)
        self.assertEqual(registry.fetch("manifests", DIGEST), b'{"schemaVersion":2}')
        self.assertTrue(opener.calls[0].get_header("Authorization").startswith("Basic "))
        scope = urllib.parse.parse_qs(urllib.parse.urlsplit(opener.calls[0].full_url).query)["scope"]
        self.assertEqual(scope, ["repository:kelta-io/kn-core:pull"])
        self.assertEqual(opener.calls[1].get_header("Authorization"), "Bearer pull-only-token")
        registry.fetch("blobs", DIGEST)
        self.assertEqual(len(opener.calls), 3)  # reuse the scoped bearer

    def test_untrusted_token_realm_never_receives_credentials(self):
        opener = Opener(realm="https://elsewhere.invalid/token")
        registry = c.Registry("ghcr.io/kelta-io/kn-core", None, opener=opener)
        with self.assertRaisesRegex(Problem, "not trusted"):
            registry.fetch("manifests", DIGEST)
        self.assertEqual(len(opener.calls), 1)

    def test_unreadable_registry_has_no_ci_log_fallback(self):
        opener = Opener(status=403)
        registry = c.Registry("ghcr.io/kelta-io/kn-core", None, opener=opener)
        with self.assertRaisesRegex(Problem, "no provenance fallback"):
            registry.fetch("manifests", DIGEST)
        self.assertEqual(len(opener.calls), 1)

    def test_redirect_drops_credentials_and_refuses_http(self):
        request = urllib.request.Request("https://ghcr.io/blob", headers={"Authorization": "Bearer secret", "Cookie": "secret", "Accept": "application/json"})
        redirect = c.SafeRedirect()
        redirected = redirect.redirect_request(request, None, 302, "found", {}, "https://storage.invalid/blob")
        self.assertIsNone(redirected.get_header("Authorization"))
        self.assertIsNone(redirected.get_header("Cookie"))
        self.assertEqual(redirected.get_header("Accept"), "application/json")
        with self.assertRaisesRegex(Problem, "insecure redirect"):
            redirect.redirect_request(request, None, 302, "found", {}, "http://storage.invalid/blob")

    def test_invalid_repository_digest_or_operation_fails_before_network(self):
        for repo in ("elsewhere/kn-core", "ghcr.io/kelta-io/../other", "ghcr.io/kelta-io/kn-core:latest"):
            with self.subTest(repo=repo), self.assertRaises(Problem):
                c.Registry(repo, None)
        opener = Opener()
        registry = c.Registry("ghcr.io/kelta-io/kn-core", None, opener=opener)
        for kind, digest in (("tags", DIGEST), ("manifests", "latest")):
            with self.assertRaises(Problem):
                registry.fetch(kind, digest)
        self.assertEqual(opener.calls, [])


if __name__ == "__main__":
    unittest.main()
