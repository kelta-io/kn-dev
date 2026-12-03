"""The standalone tree of one SDK area, for its mirror repository (spec ops/monorepo D13).

scripts/monorepo/export.sh drives it; each subcommand is one step and runs from the repository root.

    export.py tree <commit> <area> <out>        git archive of <area>/ at <commit>, every listed
                                                symlink dereferenced, mirror/, the agent guides and
                                                every private packages/* out
    export.py copy <commit> <path> <out>        one more path of <commit> into <out> (a file or a tree)
    export.py cargo-manifest <commit> <area>    the area's Cargo.toml: <area>/mirror/Cargo.toml.in with
                                                the SDK subset of the root [workspace.dependencies]
    export.py npm-pin <tree>                    every `workspace:` range in the tree's package.json files
                                                becomes the exact version of that workspace package
"""
from __future__ import annotations

import json
import posixpath
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

SYMLINKS = 'monorepo/symlinks.txt'
LINK_MODE = '120000'
# Never part of a mirror: the template directory itself and the monorepo agent guides.
DROPPED = ('mirror', 'CLAUDE.md', '.claude')
MARKER = '@WORKSPACE_DEPENDENCIES@'
DEPENDENCY_SECTIONS = re.compile(r'^\[(?:target\.[^\]]+\.)?(?:dev-|build-)?dependencies\]$')
DEPENDENCY_TABLE = re.compile(r'^\[(?:target\.[^\]]+\.)?(?:dev-|build-)?dependencies\.([A-Za-z0-9_-]+)\]$')
WORKSPACE_KEY = re.compile(r'^([A-Za-z0-9_-]+)(?:\.workspace\s*=\s*true|\s*=\s*\{[^}]*\bworkspace\s*=\s*true)')


class Problem(Exception):
    pass


def git(*args: str) -> str:
    return subprocess.run(['git', *args], check=True, capture_output=True, text=True).stdout


def show(commit: str, path: str) -> str:
    return git('show', f'{commit}:{path}')


def mode(commit: str, path: str) -> str | None:
    """The tree entry's git mode at <commit>, or None when it does not exist."""
    entry = git('ls-tree', commit, '--', path).strip()
    return entry.split()[0] if entry else None


def resolve(commit: str, link: str) -> str:
    """The repository path a symlink at <commit> leads to, following chains, never leaving the tree."""
    seen = set()
    path = link
    while mode(commit, path) == LINK_MODE:
        if path in seen:
            raise Problem(f'{link}: a symlink loop')
        seen.add(path)
        path = posixpath.normpath(posixpath.join(posixpath.dirname(path), show(commit, path)))
        if path == '..' or path.startswith('../') or path.startswith('/'):
            raise Problem(f'{link}: resolves outside the repository')
    if mode(commit, path) is None:
        raise Problem(f'{link}: resolves to {path}, which does not exist at {commit[:12]}')
    return path


def extract(commit: str, path: str, out: Path) -> None:
    """<path> at <commit> written to <out>: a blob as a file, a tree as a directory."""
    with tempfile.TemporaryDirectory(prefix='kn-export-') as scratch:
        archive = Path(scratch) / 'a.tar'
        subprocess.run(['git', 'archive', '--format=tar', '-o', str(archive), commit, '--', path], check=True)
        with tarfile.open(archive) as tar:
            for member in tar.getmembers():
                if member.issym() or member.islnk():
                    raise Problem(f'{member.name}: a link inside an exported path')
            tar.extractall(scratch, filter='data')
        source = Path(scratch) / path
        out.parent.mkdir(parents=True, exist_ok=True)
        source.rename(out)


def listed_links(commit: str, area: str) -> list[str]:
    lines = show(commit, SYMLINKS).splitlines()
    return [line.strip() for line in lines
            if line.strip() and not line.startswith('#') and line.strip().startswith(f'{area}/')]


def tree(commit: str, area: str, out: Path) -> None:
    if out.exists():
        raise Problem(f'{out} already exists')
    links = listed_links(commit, area)
    actual = [line.split('\t', 1)[1] for line in git('ls-tree', '-r', commit, '--', f'{area}/').splitlines()
              if line.split()[0] == LINK_MODE]
    unlisted = sorted(set(actual) - set(links))
    if unlisted:
        raise Problem(f'symlinks not in {SYMLINKS}: {", ".join(unlisted)}')
    with tempfile.TemporaryDirectory(prefix='kn-export-') as scratch:
        archive = Path(scratch) / 'a.tar'
        subprocess.run(['git', 'archive', '--format=tar', '-o', str(archive), commit, '--', f'{area}/'], check=True)
        with tarfile.open(archive) as tar:
            # Listed links are written below from their targets; nothing else may be a link.
            members = [member for member in tar.getmembers() if member.name not in links]
            tar.extractall(scratch, members=members, filter='data')
        Path(scratch, area).rename(out)
    for link in links:
        target = out / link[len(area) + 1:]
        if target.exists() or target.is_symlink():
            raise Problem(f'{link}: still present after the archive')
        extract(commit, resolve(commit, link), target)
    for name in DROPPED:
        path = out / name
        if path.is_dir():
            subprocess.run(['rm', '-rf', '--', str(path)], check=True)
        elif path.exists():
            path.unlink()
    # A private workspace package is the monorepo's own (kn-dev's `@kn/mcp-view`, spec p8/08 R21:
    # it reads kn-protocol in place) and is never released, so it is not part of the mirror.
    for manifest in sorted(out.glob('packages/*/package.json')):
        if json.loads(manifest.read_text()).get('private') is True:
            subprocess.run(['rm', '-rf', '--', str(manifest.parent)], check=True)
    left = [str(path) for path in out.rglob('*') if path.is_symlink()]
    if left:
        raise Problem(f'symlinks left in the export: {", ".join(left)}')


def workspace_dependencies(manifest: str) -> list[tuple[str, str]]:
    """The root manifest's `[workspace.dependencies]`, one (name, line) per dependency."""
    entries, inside = [], False
    for line in manifest.splitlines():
        stripped = line.strip()
        if stripped.startswith('['):
            inside = stripped == '[workspace.dependencies]'
            continue
        if inside and stripped and not stripped.startswith('#'):
            name = stripped.split('=', 1)[0].strip()
            entries.append((name, stripped))
    return entries


def used_dependencies(manifest: str) -> set[str]:
    """The names a member manifest takes from the workspace (`x.workspace = true`, `x = {workspace = true}`)."""
    used, section, table = set(), None, None
    for line in manifest.splitlines():
        stripped = line.strip()
        if stripped.startswith('['):
            section = DEPENDENCY_SECTIONS.match(stripped)
            table = DEPENDENCY_TABLE.match(stripped)
            continue
        if section:
            match = WORKSPACE_KEY.match(stripped)
            if match:
                used.add(match.group(1))
        elif table and re.match(r'^workspace\s*=\s*true', stripped):
            used.add(table.group(1))
    return used


def cargo_manifest(commit: str, area: str) -> str:
    template = show(commit, f'{area}/mirror/Cargo.toml.in')
    if template.count(MARKER) != 1:
        raise Problem(f'{area}/mirror/Cargo.toml.in must hold {MARKER} once')
    root = workspace_dependencies(show(commit, 'Cargo.toml'))
    manifests = [line.split('\t', 1)[1] for line in git('ls-tree', '-r', commit, '--', f'{area}/').splitlines()
                 if line.endswith('/Cargo.toml')]
    # A member of another workspace (kn-js-engine) declares [workspace] itself: it brings its own deps.
    used: set[str] = set()
    for path in manifests:
        text = show(commit, path)
        if re.search(r'^\[workspace\]', text, re.M) and path != f'{area}/Cargo.toml':
            continue
        used |= used_dependencies(text)
    known = {name for name, _ in root}
    missing = sorted(used - known)
    if missing:
        raise Problem(f'not in the root [workspace.dependencies]: {", ".join(missing)}')
    lines = []
    for name, line in root:
        if name not in used:
            continue
        path = re.search(r'\bpath\s*=\s*"([^"]+)"', line)
        if path:
            # The SDK boundary (D4): a path dependency of the SDK lives inside the SDK.
            if not path.group(1).startswith(f'{area}/'):
                raise Problem(f'{name}: path dependency {path.group(1)} is outside {area}/')
            line = line.replace(f'"{path.group(1)}"', f'"{path.group(1)[len(area) + 1:]}"')
        lines.append(line)
    text = template.replace(MARKER, '\n'.join(lines))
    tomllib.loads(text)
    return text


def npm_pin(tree_root: Path) -> list[str]:
    manifests = [tree_root / 'package.json', *sorted(tree_root.glob('packages/*/package.json'))]
    documents = {path: json.loads(path.read_text()) for path in manifests}
    versions = {document['name']: document['version'] for document in documents.values()
                if 'name' in document and 'version' in document}
    changed = []
    for path, document in documents.items():
        touched = False
        for field in ('dependencies', 'devDependencies', 'peerDependencies', 'optionalDependencies'):
            for name, spec in (document.get(field) or {}).items():
                if not isinstance(spec, str) or not spec.startswith('workspace:'):
                    continue
                if name not in versions:
                    raise Problem(f'{path}: {name} is a workspace dependency that is not in the export')
                document[field][name] = versions[name]
                touched = True
        if touched:
            path.write_text(json.dumps(document, indent=2) + '\n')
            changed.append(str(path.relative_to(tree_root)))
    return changed


def main(argv: list[str]) -> int:
    try:
        match argv:
            case ['tree', commit, area, out]:
                tree(commit, area, Path(out))
            case ['copy', commit, path, out]:
                extract(commit, path, Path(out))
            case ['cargo-manifest', commit, area]:
                sys.stdout.write(cargo_manifest(commit, area))
            case ['npm-pin', root]:
                for path in npm_pin(Path(root)):
                    print(f'pinned workspace ranges in {path}', file=sys.stderr)
            case _:
                print(__doc__, file=sys.stderr)
                return 2
        return 0
    except (Problem, subprocess.CalledProcessError, KeyError, ValueError) as error:
        print(f'export: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
