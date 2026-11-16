#!/usr/bin/env python3
"""The symlink rule (spec ops/monorepo D6): every symlink in the tree resolves inside the repo,
never through a directory that holds a symlink, and is listed in monorepo/symlinks.txt.

  python3 scripts/symlinks.py --check   exit 1 on a violation
"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = ROOT / "monorepo" / "symlinks.txt"


def tracked_links(root: Path) -> list[str]:
    out = subprocess.run(["git", "-C", str(root), "ls-files", "-s"], check=True, capture_output=True, text=True)
    return sorted(line.split("\t", 1)[1] for line in out.stdout.splitlines() if line.startswith("120000 "))


def listed(root: Path) -> list[str]:
    f = root / "monorepo" / "symlinks.txt"
    if not f.exists():
        return []
    return sorted(x.split("#", 1)[0].strip() for x in f.read_text().splitlines() if x.split("#", 1)[0].strip())


def problems(root: Path) -> list[str]:
    out = []
    links = tracked_links(root)
    for missing in sorted(set(links) - set(listed(root))):
        out.append(f"{missing}: a symlink not listed in monorepo/symlinks.txt")
    for extra in sorted(set(listed(root)) - set(links)):
        out.append(f"{extra}: listed in monorepo/symlinks.txt but not a tracked symlink")
    real_root = root.resolve()
    for link in links:
        p = root / link
        target = os.readlink(p)
        if os.path.isabs(target):
            out.append(f"{link}: absolute target {target}")
            continue
        resolved = (p.parent / target).resolve()
        if real_root not in resolved.parents and resolved != real_root:
            out.append(f"{link}: resolves outside the repo ({target})")
            continue
        if not resolved.exists():
            out.append(f"{link}: dangling ({target})")
            continue
        if resolved.is_dir():
            for dirpath, dirnames, filenames in os.walk(resolved):
                for n in dirnames + filenames:
                    if os.path.islink(os.path.join(dirpath, n)):
                        out.append(f"{link}: its directory holds a symlink ({os.path.join(dirpath, n)})")
        # The link's own parents must be real directories (no link through a link).
        rel = Path(link).parent
        while str(rel) not in ("", "."):
            if (root / rel).is_symlink():
                out.append(f"{link}: lies under the symlink {rel}")
            rel = rel.parent
    return out


def main(argv: list[str]) -> int:
    probs = problems(ROOT)
    for p in probs:
        print(p)
    return 1 if probs else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
