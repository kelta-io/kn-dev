"""Verify an image's OCI provenance by digest, and read its metadata from GHCR (spec ops/monorepo D8).

`verify` follows index -> manifest -> config by content digest and reads the selected platform's
`org.opencontainers.image.source` and `.revision` labels; it never trusts a transport tag, an index
annotation or a CI push log. `Registry` reads manifests and blobs from GHCR by full digest only,
with a pull-only token, and drops credentials on a redirect.
"""

from __future__ import annotations

import base64
import hashlib
import json
import re
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable

SHA = re.compile(r"^[0-9a-f]{40}$")
DIGEST = re.compile(r"^sha256:[0-9a-f]{64}$")
HTTP_TIMEOUT = 30
MANIFEST_ACCEPT = ", ".join(
    [
        "application/vnd.oci.image.index.v1+json",
        "application/vnd.oci.image.manifest.v1+json",
        "application/vnd.docker.distribution.manifest.list.v2+json",
        "application/vnd.docker.distribution.manifest.v2+json",
    ]
)
FIRST_PARTY = r"ghcr\.io/kelta-io/[a-z0-9]+(?:[._-][a-z0-9]+)*(?:/[a-z0-9]+(?:[._-][a-z0-9]+)*)*"


class Problem(Exception):
    """A pin or check that cannot go on: one line for the user."""

INDEX = {"application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json"}
MANIFEST = {"application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.v2+json"}
CONFIG = {"application/vnd.oci.image.config.v1+json", "application/vnd.docker.container.image.v1+json"}
MAX_DOCUMENT = 16 * 1024 * 1024


def document(raw: bytes, digest: str, size: int | None = None) -> dict:
    if not DIGEST.fullmatch(digest):
        raise Problem("OCI provenance requires a full sha256 digest")
    if len(raw) > MAX_DOCUMENT or (size is not None and len(raw) != size):
        raise Problem(f"OCI document size mismatch or limit exceeded: {digest}")
    if "sha256:" + hashlib.sha256(raw).hexdigest() != digest:
        raise Problem(f"OCI content does not match its digest: {digest}")
    try:
        value = json.loads(raw)
    except (ValueError, UnicodeDecodeError):
        raise Problem(f"OCI document is not JSON: {digest}") from None
    if not isinstance(value, dict):
        raise Problem(f"OCI document is not an object: {digest}")
    return value


def descriptor(value: dict, types: set[str]) -> tuple[str, int]:
    if not isinstance(value, dict) or value.get("mediaType") not in types:
        raise Problem("OCI descriptor has an unsupported media type")
    digest, size = value.get("digest", ""), value.get("size")
    if not isinstance(digest, str) or not DIGEST.fullmatch(digest) or type(size) is not int or size < 0:
        raise Problem("OCI descriptor requires a sha256 digest and nonnegative size")
    return digest, size


def verify(fetch: Callable[[str, str], bytes], image: str, repo: str, commit: str | None, platform: str) -> dict:
    """Follow index→manifest→config and verify the actual selected platform's labels.

    `fetch(kind, digest)` reads manifests or blobs from the image's registry repository. The
    source label must name `repo`; the revision label must be a full commit, and `commit` when
    given (None: report it, as `revision`). Every index digest and the selected manifest and
    config digests are kept. Ambiguous platform matches fail closed.
    """
    if commit is not None and not SHA.fullmatch(commit):
        raise Problem("the expected revision must be a full commit")
    repository, separator, root = image.partition("@")
    if not separator or not re.fullmatch(FIRST_PARTY, repository) or not DIGEST.fullmatch(root):
        raise Problem("image must use a first-party GHCR digest reference")
    if not re.fullmatch(r"kelta-io/[A-Za-z0-9][A-Za-z0-9._-]*", repo):
        raise Problem("source repository must be first-party")
    parts = platform.split("/")
    if len(parts) not in (2, 3) or not all(parts):
        raise Problem("platform must be os/architecture[/variant]")
    expected = dict(zip(("os", "architecture", "variant"), parts))
    digest, size = root, None
    indexes = []
    for _ in range(8):
        manifest = document(fetch("manifests", digest), digest, size)
        if manifest.get("schemaVersion") != 2:
            raise Problem("OCI manifest schemaVersion must be 2")
        if manifest.get("mediaType") in MANIFEST:
            break
        if manifest.get("mediaType") not in INDEX:
            raise Problem("has no supported runnable image manifest")
        indexes.append(digest)
        entries = manifest.get("manifests")
        if not isinstance(entries, list):
            raise Problem("index must contain manifest descriptors")
        matches = [entry for entry in entries if isinstance(entry, dict) and isinstance(entry.get("platform"), dict) and
                   all((entry.get("platform") or {}).get(key, "") == expected.get(key, "")
                       for key in ("os", "architecture", "variant"))]
        if len(matches) != 1:
            raise Problem(f"index must identify exactly one {platform} image")
        digest, size = descriptor(matches[0], MANIFEST | INDEX)
        if digest in indexes:
            raise Problem("index contains a cycle")
    else:
        raise Problem("index nesting exceeds the verification limit")
    config_digest, config_size = descriptor(manifest.get("config"), CONFIG)
    config = document(fetch("blobs", config_digest), config_digest, config_size)
    if any(config.get(key, "") != expected.get(key, "") for key in ("os", "architecture", "variant")):
        raise Problem("image configuration platform differs from the requested platform")
    settings = config.get("config") or {}
    if not isinstance(settings, dict) or not isinstance(settings.get("Labels", {}), dict):
        raise Problem("image configuration labels must be an object")
    labels = settings.get("Labels", {})
    source = f"https://github.com/{repo}"
    if labels.get("org.opencontainers.image.source") != source:
        raise Problem("image source label does not match its repository")
    revision = labels.get("org.opencontainers.image.revision")
    if not isinstance(revision, str) or not SHA.fullmatch(revision) or (commit is not None and revision != commit):
        raise Problem("image revision label does not match the expected full commit")
    return {"image": image, "platform": platform, "indexDigests": indexes,
            "manifestDigest": digest, "configDigest": config_digest, "source": source, "revision": revision}


# --- the registry ---------------------------------------------------------------------------


class SafeRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        if urllib.parse.urlsplit(newurl).scheme != "https":
            raise Problem("registry refused an insecure redirect")
        redirected = super().redirect_request(request, fp, code, msg, headers, newurl)
        if redirected is not None:
            for name, _ in redirected.header_items():
                if name.lower() in ("authorization", "proxy-authorization", "cookie"):
                    redirected.remove_header(name)
        return redirected


class Registry:
    def __init__(self, repository: str, token: str | None, *, opener=None):
        if not re.fullmatch(FIRST_PARTY, repository):
            raise Problem("image metadata requires a first-party GHCR repository")
        self.repository = repository
        self.path = repository.removeprefix("ghcr.io/")
        self.token = token
        self.bearer = None
        self.opener = opener or urllib.request.build_opener(SafeRedirect())

    def _read(self, request, limit=MAX_DOCUMENT):
        with self.opener.open(request, timeout=HTTP_TIMEOUT) as response:
            data = response.read(limit + 1)
        if len(data) > limit:
            raise Problem("registry metadata exceeds its size limit")
        return data

    def _authorize(self, challenge: str):
        if not challenge.lower().startswith("bearer "):
            raise Problem("registry did not supply supported authentication")
        params = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
        if params.get("realm") != "https://ghcr.io/token" or params.get("service") != "ghcr.io":
            raise Problem("registry authentication endpoint is not trusted")
        query = urllib.parse.urlencode({"service": "ghcr.io", "scope": f"repository:{self.path}:pull"})
        request = urllib.request.Request("https://ghcr.io/token?" + query)
        if self.token:
            basic = base64.b64encode(("x:" + self.token).encode()).decode()
            request.add_header("Authorization", "Basic " + basic)
        try:
            body = json.loads(self._read(request, 64 * 1024))
        except (ValueError, UnicodeDecodeError):
            raise Problem("registry authentication returned invalid metadata") from None
        bearer = (body.get("token") or body.get("access_token")) if isinstance(body, dict) else None
        if not isinstance(bearer, str) or not bearer or len(bearer) > 16 * 1024 or any(ord(c) < 32 for c in bearer):
            raise Problem("registry returned no valid pull token")
        self.bearer = bearer

    def _authenticate(self, challenge):
        try:
            self._authorize(challenge)
        except urllib.error.HTTPError as error:
            error.close()
            raise Problem(f"registry pull authentication failed (HTTP {error.code})") from None
        except OSError:
            raise Problem("registry authentication request failed") from None

    def fetch(self, kind: str, digest: str) -> bytes:
        if kind not in ("manifests", "blobs") or not DIGEST.fullmatch(digest):
            raise Problem("registry reads metadata only by full digest")
        if self.token and not self.bearer:
            # Private packages can conceal existence with 404 rather than challenge.
            # GHCR's fixed token endpoint and explicit pull-only scope are trusted.
            self._authenticate('Bearer realm="https://ghcr.io/token",service="ghcr.io"')
        url = f"https://ghcr.io/v2/{self.path}/{kind}/{digest}"
        for attempt in range(2):
            request = urllib.request.Request(url, headers={"Accept": MANIFEST_ACCEPT})
            if self.bearer:
                request.add_header("Authorization", "Bearer " + self.bearer)
            try:
                return self._read(request)
            except urllib.error.HTTPError as error:
                challenge = error.headers.get("WWW-Authenticate", "")
                error.close()
                if error.code == 401 and attempt == 0 and urllib.parse.urlsplit(error.url).hostname == "ghcr.io":
                    self._authenticate(challenge)
                    continue
                raise Problem(f"registry metadata unavailable (HTTP {error.code}); no provenance fallback is allowed") from None
            except (urllib.error.URLError, OSError):
                raise Problem("registry metadata request failed") from None
        raise Problem("registry authentication did not permit metadata access")
