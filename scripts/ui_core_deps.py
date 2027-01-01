#!/usr/bin/env python3
"""The UI core's dependency guard (kn-dev spec p2/46 R2).

`kn-ui-core` and `kn-ui-core-wasm` are pure: no runtime, socket, TLS, randomness or uuid. This
fails when `cargo tree -e normal --target all` of either names a forbidden crate. It reads cargo's
own resolution, features included: `Cargo.lock` alone unifies features across the workspace and
would report optional dependencies the core never enables (rust_decimal's `rand`). CI runs it in
the `UI core WASM` job, which has cargo and runs whenever the core's graph can change.

    python3 scripts/ui_core_deps.py

`scripts/test_ui_core_deps.py` gives it failing fixtures.
"""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
from typing import Callable, List

ROOT = Path(__file__).resolve().parents[1]
ROOTS = ('kn-chart', 'kn-ui-core', 'kn-ui-core-wasm')
FORBIDDEN = ('tokio', 'mio', 'socket2', 'hyper', 'reqwest', 'ring', 'rustls', 'getrandom', 'uuid')


def forbidden(name: str) -> bool:
    return name in FORBIDDEN or name.startswith('openssl')


def problems_in(package: str, tree: str) -> List[str]:
    """The forbidden crates in one `cargo tree --prefix none` listing."""
    names = sorted({line.split()[0] for line in tree.splitlines() if line.strip()})
    return [f'{package} depends on {name} (spec p2/46 R2)' for name in names if forbidden(name)]


def cargo_tree(package: str) -> str:
    return subprocess.run(
        ['cargo', 'tree', '--locked', '-p', package, '-e', 'normal', '--target', 'all', '--prefix', 'none'],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout


def problems(tree: Callable[[str], str] = cargo_tree) -> List[str]:
    return [line for package in ROOTS for line in problems_in(package, tree(package))]


def main() -> int:
    found = problems()
    for line in found:
        print(f'::error::{line}')
    if not found:
        print(f'The UI core is pure: {", ".join(ROOTS)} reach no {", ".join(FORBIDDEN)} or openssl*.')
    return 1 if found else 0


if __name__ == '__main__':
    sys.exit(main())
