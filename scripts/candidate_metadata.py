"""Verify actual locked Cargo resolution in an exact, clean source checkout (p2/39).

Run only on trusted source: Cargo configuration can select external tooling. This
does not build code or publish anything. Publisher orchestration must separately
prove main ancestry and successful exact-source CI.
"""

import argparse
import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from candidate_sources import metadata_problems
from distribution import Problem, SHA

MAX_OUTPUT = 32 * 1024 * 1024


def failure_stage(errors):
    """Classify bounded private stderr without reflecting URLs, keys or payloads."""
    errors.seek(max(0, errors.tell() - 64 * 1024))
    detail = errors.read(64 * 1024).lower()
    if any(marker in detail for marker in (b'permission denied', b'authentication failed',
                                          b'could not read username', b'publickey')):
        return 'git-auth'
    if b'lock file' in detail and b'needs to be updated' in detail:
        return 'locked-resolution'
    if any(marker in detail for marker in (b'failed to fetch', b'failed to get', b'failed to load source')):
        return 'dependency-fetch'
    if b'rustc' in detail and (b'requires' in detail or b'not supported' in detail):
        return 'toolchain'
    return 'command'


def command(args, checkout, timeout=300):
    # Use files so a large Cargo response cannot consume unbounded process memory.
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        try:
            result = subprocess.run(args, cwd=checkout, stdout=output, stderr=errors,
                                    timeout=timeout, check=False)
        except subprocess.TimeoutExpired:
            raise Problem("candidate metadata command timed out") from None
        except OSError:
            raise Problem("candidate metadata command could not start") from None
        if result.returncode:
            # Cargo/git errors can contain authenticated URLs; do not retain stderr.
            stage = failure_stage(errors)
            raise Problem(f"candidate metadata command failed (exit {result.returncode}; stage: {stage})")
        if output.tell() > MAX_OUTPUT:
            raise Problem("candidate metadata output exceeds its size limit")
        output.seek(0)
        try:
            return output.read().decode("utf-8")
        except UnicodeDecodeError:
            raise Problem("candidate metadata output is not UTF-8") from None


def verify(checkout: Path, commit: str, manifest: str = "Cargo.toml", *, run=command):
    if not SHA.fullmatch(commit):
        raise Problem("candidate metadata requires a full source commit")
    checkout = checkout.resolve(strict=True)
    relative = Path(manifest)
    if relative.is_absolute() or any(part in ("..", ".git") for part in relative.parts) or relative.name != "Cargo.toml":
        raise Problem("candidate metadata requires a repository-relative Cargo.toml")
    path = checkout / relative
    if not path.is_file() or path.resolve().is_relative_to(checkout) is False:
        raise Problem("candidate metadata manifest is missing or outside the checkout")
    lock = path.with_name("Cargo.lock")
    if not lock.is_file() or not lock.resolve().is_relative_to(checkout):
        raise Problem("candidate metadata requires the workspace Cargo.lock")

    def clean():
        actual = run(["git", "rev-parse", "HEAD"], checkout).strip()
        root = run(["git", "rev-parse", "--show-toplevel"], checkout).strip()
        if actual != commit or Path(root).resolve() != checkout:
            raise Problem("candidate metadata checkout does not match its exact source")
        if run(["git", "status", "--porcelain", "--untracked-files=all"], checkout).strip():
            raise Problem("candidate metadata requires a clean checkout")

    clean()
    for tracked in (path, lock):
        run(["git", "ls-files", "--error-unmatch", "--", tracked.relative_to(checkout).as_posix()], checkout)
    before = lock.read_bytes()
    output = run(["cargo", "metadata", "--locked", "--all-features", "--format-version", "1",
                  "--manifest-path", relative.as_posix()], checkout)
    clean()
    if lock.read_bytes() != before:
        raise Problem("candidate metadata changed Cargo.lock")
    try:
        problems = metadata_problems(before.decode("utf-8"), output)
    except (ValueError, KeyError, TypeError, AttributeError):
        raise Problem("candidate metadata returned an invalid dependency graph") from None
    if problems:
        raise Problem("; ".join(problems))
    return {"commit": commit, "manifest": relative.as_posix(),
            "lockSha256": hashlib.sha256(before).hexdigest(),
            "metadataSha256": hashlib.sha256(output.encode()).hexdigest(),
            "locked": True, "allFeatures": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkout", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--manifest", default="Cargo.toml")
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.checkout, args.commit, args.manifest), indent=2))
    except (Problem, OSError) as error:
        print(f"candidate-metadata: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
