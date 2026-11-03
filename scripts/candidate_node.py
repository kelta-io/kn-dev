"""Verify the private SDK Node archive without extracting or executing it (p2/39)."""

import hashlib
import gzip
import io
import json
import tarfile
from pathlib import Path

from distribution import DIGEST, SHA, Problem

MAX_ARCHIVE = 64 * 1024 * 1024
MAX_UNPACKED = 100 * 1024 * 1024


def _archive(path: Path):
    # Bound the physical stream too, including PAX metadata hidden from member sizes.
    with gzip.open(path, "rb") as compressed:
        raw = compressed.read(MAX_UNPACKED + 1)
    if len(raw) > MAX_UNPACKED:
        raise Problem("Node candidate exceeds its unpacked size limit")
    return tarfile.open(fileobj=io.BytesIO(raw), mode="r:")


def verify(path: Path, commit: str, checksum: str) -> dict:
    if not SHA.fullmatch(commit) or not DIGEST.fullmatch(checksum):
        raise Problem("Node candidate requires full source and archive checksum")
    if path.stat().st_size > MAX_ARCHIVE:
        raise Problem("Node candidate archive exceeds its size limit")
    digest = hashlib.sha256()
    with path.open("rb") as archive:
        for chunk in iter(lambda: archive.read(1024 * 1024), b""):
            digest.update(chunk)
    if "sha256:" + digest.hexdigest() != checksum:
        raise Problem("Node candidate archive checksum mismatch")
    seen, metadata = set(), {}
    total = 0
    try:
        with _archive(path) as archive:
            for member in archive:
                name = member.name.rstrip("/") if member.isdir() else member.name
                parts = name.split("/")
                if parts[0] != "package" or any(part in ("", ".", "..") for part in parts) or name in seen:
                    raise Problem("Node candidate archive has an unsafe or duplicate path")
                if not member.isfile() and not member.isdir():
                    raise Problem("Node candidate archive may not contain links or special files")
                seen.add(name)
                total += member.size
                if total > MAX_UNPACKED:
                    raise Problem("Node candidate exceeds its unpacked size limit")
                if name in ("package/PROVENANCE.json", "package/package.json"):
                    if not member.isfile() or member.size > 256 * 1024:
                        raise Problem("Node candidate metadata is not a bounded regular file")
                    metadata[name] = json.load(archive.extractfile(member))
    except (tarfile.TarError, ValueError, UnicodeDecodeError, OSError, EOFError) as error:
        raise Problem(f"Node candidate archive is invalid: {error}") from None
    provenance = metadata.get("package/PROVENANCE.json")
    package = metadata.get("package/package.json")
    if not isinstance(provenance, dict) or provenance.get("repository") != "kelta-io/kn-sdk-web" or provenance.get("commit") != commit or provenance.get("dirty") is not False:
        raise Problem("Node candidate must have clean exact-source SDK provenance")
    if not isinstance(package, dict) or package.get("private") is not True:
        raise Problem("Node candidate package must remain private")
    return {"repository": "kelta-io/kn-sdk-web", "commit": commit, "dirty": False,
            "checksum": checksum, "archiveBytes": path.stat().st_size}
