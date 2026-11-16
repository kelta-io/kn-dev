"""The installed-package probe's Node SDK, built on the gate host from this checkout (spec ops/monorepo D9).

The host builds `@kn/sdk`'s Node package (`pnpm --filter kn-sdk-web run build:sdk-node`) and packs
it, after proving the SDK's inputs did not change between the distribution's `platform.commit` and
this checkout's HEAD: the archive is the platform's SDK. It writes a private bundle (`sdk-node.tgz`
and `receipt.json`, `0600` in a `0700` directory). The runner revalidates the bundle before it
installs it, with no GitHub access: membership, ownership, the checksum, the archive's paths and
its PROVENANCE.json (the checkout's commit, clean). There is no cross-repository artifact.

    python3 scripts/node_sdk_bundle.py --distribution distribution.yaml --output <new dir>

Needs `pnpm install --frozen-lockfile --filter kn-sdk-web...` done in the checkout.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
import stat
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from distribution import ROOT, SHA, Problem, is_current, load_file, schema_problems

NAME = 'installed-node-sdk-bundle'
FILES = {'receipt.json', 'sdk-node.tgz'}
MAX_ARCHIVE = 64 * 1024 * 1024
MAX_UNPACKED = 100 * 1024 * 1024
# The SDK's inputs: when one changed after platform.commit, this checkout's SDK is not the platform's.
SDK_INPUTS = ('kn-sdk-web/packages/sdk', 'kn-sdk-web/scripts/sdk-node-package.ts', 'kn-sdk-web/package.json',
              'kn-sdk-web/LICENSE', 'kn-protocol/packages/protocol', 'pnpm-lock.yaml')
RECEIPT_KEYS = {'schema', 'kind', 'platformCommit', 'sourceCommit', 'checksum', 'archiveBytes'}


def digest(data: bytes) -> str:
    return 'sha256:' + hashlib.sha256(data).hexdigest()


def platform_commit(data) -> str:
    if schema_problems(data) or not is_current(data):
        raise Problem('the Node SDK bundle needs a valid current-form distribution')
    return data['platform']['commit']


def verify_archive(raw: bytes, commit: str) -> None:
    """The archive's paths are safe, it holds no link, and its PROVENANCE.json names `commit`, clean;
    nothing is extracted or executed."""
    if len(raw) > MAX_ARCHIVE:
        raise Problem('Node SDK archive exceeds its size limit')
    try:
        with gzip.open(io.BytesIO(raw), 'rb') as compressed:
            unpacked = compressed.read(MAX_UNPACKED + 1)
        if len(unpacked) > MAX_UNPACKED:
            raise Problem('Node SDK archive exceeds its unpacked size limit')
        seen, metadata = set(), {}
        with tarfile.open(fileobj=io.BytesIO(unpacked), mode='r:') as archive:
            for member in archive:
                name = member.name.rstrip('/') if member.isdir() else member.name
                parts = name.split('/')
                if parts[0] != 'package' or any(part in ('', '.', '..') for part in parts) or name in seen:
                    raise Problem('Node SDK archive has an unsafe or duplicate path')
                if not member.isfile() and not member.isdir():
                    raise Problem('Node SDK archive may not contain links or special files')
                seen.add(name)
                if name in ('package/PROVENANCE.json', 'package/package.json'):
                    if member.size > 256 * 1024:
                        raise Problem('Node SDK metadata is not a bounded regular file')
                    metadata[name] = json.load(archive.extractfile(member))
    except (tarfile.TarError, OSError, EOFError, ValueError, UnicodeDecodeError) as error:
        raise Problem(f'Node SDK archive is invalid: {error}') from None
    provenance = metadata.get('package/PROVENANCE.json')
    package = metadata.get('package/package.json')
    if not isinstance(provenance, dict) or provenance.get('commit') != commit or provenance.get('dirty') is not False:
        raise Problem('Node SDK archive must come from the clean checkout it names')
    if not isinstance(package, dict) or package.get('private') is not True:
        raise Problem('Node SDK package must remain private')


def private_directory(directory: Path) -> None:
    info = directory.lstat()
    if (not stat.S_ISDIR(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o700 or info.st_uid != os.getuid() or
            directory.resolve() != directory.absolute()):
        raise Problem('prepared Node bundle must be an owned private physical directory')


def read_private(path: Path, maximum: int) -> bytes:
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, 'rb') as stream:
            info = os.fstat(stream.fileno())
            if (not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o600 or info.st_uid != os.getuid() or
                    info.st_nlink != 1 or info.st_size > maximum):
                raise Problem('prepared Node input is not bounded private regular data')
            data = stream.read(maximum + 1)
            if len(data) > maximum:
                raise Problem('prepared Node input exceeds bound')
            return data
    except OSError:
        raise Problem('prepared Node input is unavailable or unsafe') from None


def verify_prepared(data, directory) -> tuple[bytes, dict]:
    """`(archive bytes, receipt)` of a prepared bundle, or Problem."""
    directory = Path(directory).absolute()
    private_directory(directory)
    if {path.name for path in directory.iterdir()} != FILES:
        raise Problem('prepared Node bundle membership differs')
    receipt = json.loads(read_private(directory / 'receipt.json', 64 * 1024))
    if (not isinstance(receipt, dict) or set(receipt) != RECEIPT_KEYS or type(receipt['schema']) is not int or
            receipt['schema'] != 2 or receipt['kind'] != NAME or receipt['platformCommit'] != platform_commit(data) or
            not isinstance(receipt['sourceCommit'], str) or not SHA.fullmatch(receipt['sourceCommit'])):
        raise Problem('prepared Node bundle differs from the distribution')
    raw = read_private(directory / 'sdk-node.tgz', MAX_ARCHIVE)
    if digest(raw) != receipt['checksum'] or len(raw) != receipt['archiveBytes']:
        raise Problem('prepared Node archive checksum or size differs')
    verify_archive(raw, receipt['sourceCommit'])
    return raw, receipt


def _command(args, cwd) -> str:
    return subprocess.run(args, cwd=cwd, check=True, capture_output=True, text=True, timeout=600).stdout


def build(data, root: Path, work: Path, run=_command) -> tuple[bytes, str]:
    """`(archive bytes, source commit)`: the checkout's SDK, packed, when its inputs are the platform's."""
    commit = platform_commit(data)
    head = run(['git', 'rev-parse', 'HEAD'], root).strip()
    if head != commit:
        try:
            run(['git', 'merge-base', '--is-ancestor', commit, head], root)
            run(['git', 'diff', '--quiet', commit, head, '--', *SDK_INPUTS], root)
        except subprocess.CalledProcessError:
            raise Problem(f'the SDK at {head[:12]} is not the SDK of platform {commit[:12]}: '
                          'run the gate from the platform commit, or pin a newer one') from None
    run(['pnpm', '--filter', 'kn-sdk-web', 'run', 'build:sdk-node'], root)
    run(['npm', 'pack', '--silent', '--pack-destination', str(work), str(root / 'kn-sdk-web/build/sdk-node')], root)
    packed = sorted(work.glob('*.tgz'))
    if len(packed) != 1:
        raise Problem('npm pack wrote no single archive')
    return packed[0].read_bytes(), head


def prepare(data, directory, root: Path = ROOT, run=_command) -> None:
    directory = Path(directory).absolute()
    with tempfile.TemporaryDirectory(prefix='kn-node-host-') as temporary:
        raw, head = build(data, root, Path(temporary), run)
    verify_archive(raw, head)
    directory.mkdir(mode=0o700)
    private_directory(directory)
    receipt = {'schema': 2, 'kind': NAME, 'platformCommit': platform_commit(data), 'sourceCommit': head,
               'checksum': digest(raw), 'archiveBytes': len(raw)}
    for name, body in [('sdk-node.tgz', raw), ('receipt.json', json.dumps(receipt, sort_keys=True).encode())]:
        fd = os.open(directory / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'wb') as stream:
            stream.write(body)
    verify_prepared(data, directory)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--distribution', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    try:
        prepare(load_file(args.distribution), args.output)
        return 0
    except Problem as error:
        print(f'Node SDK preparation failed: {error}', file=sys.stderr)
        return 1
    except Exception:  # noqa: BLE001 - tool output can carry paths or tokens: keep none
        print('Node SDK preparation failed (redacted)', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
