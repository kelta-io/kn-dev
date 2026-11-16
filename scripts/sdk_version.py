"""The module SDK's released version, read and bumped (spec ops/monorepo D9; sdk-release.yml).

    python3 scripts/sdk_version.py current rust|web
    python3 scripts/sdk_version.py bump rust|web <version>

The SDK version is the version its crates or packages share: kn-sdk-rust's `kn-module` crate,
kn-sdk-web's `@kn/sdk` package. `bump` moves every crate or package at that version to the new one
(and, for Rust, the workspace members' entries in the root Cargo.lock); a crate or package with a
version of its own (kn-extension, the wasm guest stubs) keeps it.
"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(r'^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$')
VERSION_LINE = re.compile(r'^version = "([^"]+)"$', re.M)
NAME_LINE = re.compile(r'^name = "([^"]+)"$', re.M)


class Problem(Exception):
    pass


def _key(version: str) -> tuple[int, ...]:
    return tuple(int(part) for part in version.split('.'))


def rust_manifests(root: Path) -> list[Path]:
    return sorted((root / 'kn-sdk-rust/crates').glob('*/Cargo.toml'))


def web_manifests(root: Path) -> list[Path]:
    return sorted((root / 'kn-sdk-web/packages').glob('*/package.json'))


def current(sdk: str, root: Path = ROOT) -> str:
    if sdk == 'rust':
        match = VERSION_LINE.search((root / 'kn-sdk-rust/crates/kn-module/Cargo.toml').read_text())
        if not match:
            raise Problem('kn-module has no version line')
        return match.group(1)
    if sdk == 'web':
        return json.loads((root / 'kn-sdk-web/packages/sdk/package.json').read_text())['version']
    raise Problem(f'unknown SDK {sdk!r}: rust or web')


def bump(sdk: str, version: str, root: Path = ROOT) -> list[str]:
    """The files changed. The new version must be greater than the current one."""
    if not SEMVER.match(version):
        raise Problem(f'{version!r} is not a semantic version X.Y.Z')
    old = current(sdk, root)
    if _key(version) <= _key(old):
        raise Problem(f'{version} is not greater than the current {old}')
    changed: list[str] = []
    if sdk == 'rust':
        names = set()
        for path in rust_manifests(root):
            text = path.read_text()
            match = VERSION_LINE.search(text)
            if not match or match.group(1) != old:
                continue
            names.add(NAME_LINE.search(text).group(1))
            path.write_text(text[:match.start(1)] + version + text[match.end(1):])
            changed.append(str(path.relative_to(root)))
        lock = root / 'Cargo.lock'
        blocks = lock.read_text().split('\n\n')
        for index, block in enumerate(blocks):
            name = NAME_LINE.search(block)
            # A workspace member has no `source`; a registry or git package of the same name does.
            if (block.startswith('[[package]]') and name and name.group(1) in names
                    and 'source = ' not in block):
                blocks[index] = block.replace(f'version = "{old}"', f'version = "{version}"', 1)
        text = '\n\n'.join(blocks)
        if text != lock.read_text():
            lock.write_text(text)
            changed.append('Cargo.lock')
    else:
        documents = {path: json.loads(path.read_text()) for path in web_manifests(root)}
        names = {document.get('name') for document in documents.values()
                 if document.get('version') == old}
        for path, document in documents.items():
            before = json.dumps(document, indent=2) + '\n'
            if document.get('version') == old:
                document['version'] = version
            # A package's peer range on a sibling moves with it: `^0.11.2` does not admit 0.12.0.
            peers = document.get('peerDependencies', {})
            for name, spec in peers.items():
                if name in names and spec == f'^{old}':
                    peers[name] = f'^{version}'
            after = json.dumps(document, indent=2) + '\n'
            if after != before:
                path.write_text(after)
                changed.append(str(path.relative_to(root)))
    return changed


def main(argv: list[str]) -> int:
    try:
        match argv:
            case ['current', sdk]:
                print(current(sdk))
            case ['bump', sdk, version]:
                for path in bump(sdk, version):
                    print(path)
            case _:
                print(__doc__, file=sys.stderr)
                return 2
        return 0
    except (Problem, OSError, KeyError, ValueError) as error:
        print(f'sdk_version: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
