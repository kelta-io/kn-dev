"""Verify immutable candidate OCI provenance before a stack is started (p2/39).

Registry transport supplies bytes; this module never trusts a transport tag, an index
annotation or CI push-log digest as evidence of the runnable platform's source.
"""

from __future__ import annotations

import hashlib
import json
import re
from collections.abc import Callable

from distribution import DIGEST, SHA, Problem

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


def verify(fetch: Callable[[str, str], bytes], image: str, repo: str, commit: str, platform: str) -> dict:
    """Follow index→manifest→config and verify the actual selected platform's labels.

    `fetch(kind, digest)` reads manifests or blobs from the image's registry repository.
    Preserve every index digest and selected manifest/config digest for runtime comparison.
    Ambiguous platform matches fail closed rather than selecting an arbitrary build.
    """
    if not SHA.fullmatch(commit):
        raise Problem("candidate revision must be a full commit")
    repository, separator, root = image.partition("@")
    if not separator or not re.fullmatch(r"ghcr\.io/kelta-io/[a-z0-9]+(?:[._-][a-z0-9]+)*(?:/[a-z0-9]+(?:[._-][a-z0-9]+)*)*", repository) or not DIGEST.fullmatch(root):
        raise Problem("candidate image must use a first-party GHCR digest reference")
    if not re.fullmatch(r"kelta-io/[A-Za-z0-9][A-Za-z0-9._-]*", repo):
        raise Problem("candidate source repository must be first-party")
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
            raise Problem("candidate has no supported runnable image manifest")
        indexes.append(digest)
        entries = manifest.get("manifests")
        if not isinstance(entries, list):
            raise Problem("candidate index must contain manifest descriptors")
        matches = [entry for entry in entries if isinstance(entry, dict) and isinstance(entry.get("platform"), dict) and
                   all((entry.get("platform") or {}).get(key, "") == expected.get(key, "")
                       for key in ("os", "architecture", "variant"))]
        if len(matches) != 1:
            raise Problem(f"candidate index must identify exactly one {platform} image")
        digest, size = descriptor(matches[0], MANIFEST | INDEX)
        if digest in indexes:
            raise Problem("candidate index contains a cycle")
    else:
        raise Problem("candidate index nesting exceeds the verification limit")
    config_digest, config_size = descriptor(manifest.get("config"), CONFIG)
    config = document(fetch("blobs", config_digest), config_digest, config_size)
    if any(config.get(key, "") != expected.get(key, "") for key in ("os", "architecture", "variant")):
        raise Problem("candidate image configuration platform differs from the requested platform")
    settings = config.get("config") or {}
    if not isinstance(settings, dict) or not isinstance(settings.get("Labels", {}), dict):
        raise Problem("candidate image configuration labels must be an object")
    labels = settings.get("Labels", {})
    source = f"https://github.com/{repo}"
    if labels.get("org.opencontainers.image.source") != source:
        raise Problem("candidate image source label does not match its repository")
    if labels.get("org.opencontainers.image.revision") != commit:
        raise Problem("candidate image revision label does not match its selected source commit")
    return {"image": image, "platform": platform, "indexDigests": indexes,
            "manifestDigest": digest, "configDigest": config_digest, "source": source, "commit": commit}
