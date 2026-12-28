#!/usr/bin/env python3
"""Transfer only the exact kn-core lib test harness from the same run's nextest archive."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import struct
import subprocess


BINARY = "kn-core-migration-test"
MANIFEST = "manifest.json"
REQUIRED_TESTS = {
    "tenancy::it::phase7_migration_artifact_to_target",
    "tenancy::it::phase7_migration_rejects_physical_artifact",
    "tenancy::it::identity_migration::phase7_identity_artifact_to_target",
    "authz_it::data_import::phase7_data_import_target",
}


def archive_member(metadata):
    target = PurePosixPath(metadata["rust-build-meta"]["target-directory"])
    entry = metadata["rust-binaries"]["kn-core"]
    if (entry["binary-id"], entry["binary-name"], entry["kind"]) != ("kn-core", "kn_core", "lib"):
        raise ValueError("nextest metadata did not identify the kn-core lib test")
    rel = PurePosixPath(entry["binary-path"]).relative_to(target)
    if not target.is_absolute() or ".." in rel.parts or not re.fullmatch(r"kn_core-[0-9a-f]+", rel.name):
        raise ValueError("unexpected kn-core lib test path in nextest metadata")
    return str(PurePosixPath("target") / rel)


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(chunk)
    return sha.hexdigest()


def regular_file(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"expected regular artifact file: {path.name}")


def validate_elf(path):
    regular_file(path)
    with path.open("rb") as stream:
        header = stream.read(20)
    # ELF64, little endian, ELF version 1, executable or PIE, AMD64.
    if (len(header) != 20 or header[:7] != b"\x7fELF\x02\x01\x01"
            or struct.unpack_from("<HH", header, 16) not in {(2, 62), (3, 62)}):
        raise ValueError("migration target test must be a Linux x86_64 ELF executable")


def test_listing(path):
    path.chmod(0o755)  # GitHub artifact download does not preserve executable permissions.
    # ELF architecture and executable type were checked directly by validate_elf.
    # The optional file(1) output is diagnostics only; minimal CI builders may lack it.
    file_tool = shutil.which("file")
    if file_tool:
        description = subprocess.check_output([file_tool, str(path)], text=True)
        print(description.strip())
    linked = subprocess.run(["ldd", str(path)], text=True, capture_output=True)
    if linked.returncode != 0 or "not found" in linked.stdout + linked.stderr:
        raise ValueError(f"migration target test has unavailable shared libraries:\n{linked.stdout}{linked.stderr}")
    listing = subprocess.check_output([str(path), "--list"], text=True)
    # The build runner's system Python predates str.removesuffix (Python 3.9).
    suffix = ": test"
    tests = {line[:-len(suffix)] for line in listing.splitlines() if line.endswith(suffix)}
    missing = REQUIRED_TESTS - tests
    if missing:
        raise ValueError(f"migration target harness missing required tests: {sorted(missing)}")
    return hashlib.sha256(listing.encode()).hexdigest()


def build_identity():
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    run = os.environ["GITHUB_RUN_ID"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit) or commit != os.environ["GITHUB_SHA"]:
        raise ValueError("migration target checkout does not match workflow commit")
    if not run.isdecimal():
        raise ValueError("invalid workflow run identity")
    return {"version": 1, "commit": commit, "run_id": run}


def verify_contents(directory, identity):
    if {path.name for path in directory.iterdir()} != {BINARY, MANIFEST}:
        raise ValueError("migration target artifact must contain only the binary and manifest")
    manifest_path = directory / MANIFEST
    regular_file(manifest_path)
    manifest = json.loads(manifest_path.read_text())
    binary = directory / BINARY
    validate_elf(binary)
    expected = {**identity, "sha256": digest(binary), "size": binary.stat().st_size}
    if any(manifest.get(key) != value for key, value in expected.items()):
        raise ValueError("migration target test manifest commit/run/digest/size mismatch")
    if not re.fullmatch(r"[0-9a-f]{64}", manifest.get("test_listing_sha256", "")):
        raise ValueError("migration target test manifest has invalid listing hash")
    return binary, manifest["test_listing_sha256"]


def pack(archive, directory):
    metadata = json.loads(subprocess.check_output([
        "tar", "-xOf", str(archive), "target/nextest/binaries-metadata.json",
    ]))
    member = archive_member(metadata)
    directory.mkdir(parents=True, exist_ok=False)
    binary = directory / BINARY
    with binary.open("xb") as stream:
        subprocess.run(["tar", "-xOf", str(archive), member], stdout=stream, check=True)
    validate_elf(binary)
    listing = test_listing(binary)
    manifest = {**build_identity(), "sha256": digest(binary), "size": binary.stat().st_size,
                "test_listing_sha256": listing}
    (directory / MANIFEST).write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Prepared {binary.stat().st_size} bytes from {member}")


def verify(directory):
    binary, listing = verify_contents(directory, build_identity())
    if test_listing(binary) != listing:
        raise ValueError("migration target test listing changed from the archived executable")
    print("Verified exact same-run migration target test executable and listing")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    pack_parser = commands.add_parser("pack")
    pack_parser.add_argument("archive", type=Path)
    pack_parser.add_argument("directory", type=Path)
    verify_parser = commands.add_parser("verify")
    verify_parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.command == "pack":
        pack(args.archive, args.directory)
    else:
        verify(args.directory)


if __name__ == "__main__":
    main()
