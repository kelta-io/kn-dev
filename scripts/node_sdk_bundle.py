"""Trusted-host Node artifact custody; runner revalidates before executing without GH access.

The receipt is not a cryptographic signature. Authority comes from the trusted host's
existing authenticated Actions checks and direct private runner copy, exactly as image
provenance is supplied by the host. Runner rejects altered/mixed bytes and identities.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import tempfile

from distribution import Problem, LiveSources, load_file, schema_problems
from candidate_node import verify as verify_archive, MAX_ARCHIVE
from node_sdk_probe import verified_archive

NAME = 'installed-node-sdk-bundle'
FILES = {'receipt.json', 'sdk-node.tgz'}
REPO = 'kelta-io/kn-sdk-web'


def digest(data):
    return 'sha256:' + hashlib.sha256(data).hexdigest()


def same_json(left, right):
    return json.dumps(left, sort_keys=True, separators=(',', ':'), allow_nan=False) == json.dumps(right, sort_keys=True, separators=(',', ':'), allow_nan=False)


def selected(data):
    if schema_problems(data) or data.get('mode') != 'source-candidate' or data.get('phase') != 2:
        raise Problem('prepared Node SDK requires a valid phase2 source candidate')
    sdk = data['libraries'].get('kn-sdk-web', {})
    if sdk.get('repo') != REPO:
        raise Problem('prepared Node SDK requires selected first-party source')
    return {'repository': REPO, 'commit': sdk['commit'], 'nodeSdk': data['candidate']['nodeSdk']}


def positive(value):
    return type(value) is int and value > 0


def check_ci(proof, commit):
    if (not isinstance(proof, dict) or set(proof) != {'repository', 'commit', 'runId', 'attempt', 'event', 'branch', 'jobs', 'main_history'} or
            proof['repository'] != REPO or proof['commit'] != commit or proof['event'] != 'push' or proof['branch'] != 'main' or
            not positive(proof['runId']) or not positive(proof['attempt']) or not isinstance(proof['jobs'], list)):
        raise Problem('prepared Node source CI authority is incomplete')
    history = proof['main_history']
    if (not isinstance(history, dict) or set(history) != {'repository', 'commit', 'ref', 'status', 'merge_base'} or
            history['repository'] != REPO or history['commit'] != commit or history['merge_base'] != commit or
            history['ref'] != 'refs/heads/main' or history['status'] not in ('ahead', 'identical')):
        raise Problem('prepared Node source is not proven on trusted main')
    jobs = proof['jobs']
    if len(jobs) != 2 or {job.get('name') for job in jobs if isinstance(job, dict)} != {'ci / TypeScript', 'ci / Browser'}:
        raise Problem('prepared Node source lacks exact runtime checks')
    for job in jobs:
        if set(job) != {'id', 'name', 'checkoutCommit'} or not positive(job['id']) or job['checkoutCommit'] != commit:
            raise Problem('prepared Node actual runtime checkout differs')


def private_directory(directory):
    info = directory.lstat()
    if (not stat.S_ISDIR(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o700 or info.st_uid != os.getuid() or
            directory.resolve() != directory.absolute()):
        raise Problem('prepared Node bundle must be an owned private physical directory')


def read_private(path, maximum):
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


def verify_prepared(data, directory):
    directory = Path(directory).absolute()
    private_directory(directory)
    if {path.name for path in directory.iterdir()} != FILES:
        raise Problem('prepared Node bundle membership differs')
    receipt = json.loads(read_private(directory / 'receipt.json', 2 * 1024 * 1024))
    identity = selected(data)
    if (not isinstance(receipt, dict) or set(receipt) != {'schema', 'kind', 'candidateSha256', 'selected', 'sourceCi', 'artifactSourceCi', 'nodeProof', 'archive'} or
            receipt['schema'] != 1 or type(receipt['schema']) is not int or receipt['kind'] != NAME or
            receipt['candidateSha256'] != digest(json.dumps(data, sort_keys=True, separators=(',', ':')).encode()) or
            not same_json(receipt['selected'], identity)):
        raise Problem('prepared Node bundle differs from selected candidate')
    for proof in (receipt['sourceCi'], receipt['artifactSourceCi']):
        check_ci(proof, identity['commit'])
    node = receipt['nodeProof']
    if (not isinstance(node, dict) or set(node) != {'repository', 'commit', 'dirty', 'checksum', 'archiveBytes', 'installedTests', 'runId', 'runAttempt'} or
            node['repository'] != REPO or node['commit'] != identity['commit'] or node['dirty'] is not False or
            str(node['runId']) != str(identity['nodeSdk']['runId']) or
            not str(node['runAttempt']).isdigit() or int(node['runAttempt']) < 1 or
            type(node['archiveBytes']) is not int or not 0 < node['archiveBytes'] <= MAX_ARCHIVE or
            not isinstance(node['installedTests'], list) or any(not isinstance(item, str) for item in node['installedTests']) or set(node['installedTests']) != {'Node HTTP/PAT/ETag', 'CLI generation/check', 'strict NodeNext without DOM or React'}):
        raise Problem('prepared Node publisher proof differs from selected artifact')
    archive = directory / 'sdk-node.tgz'
    raw = read_private(archive, MAX_ARCHIVE)
    # Re-open only our own immutable-in-practice private copy, not the caller-controlled
    # pathname. All archive bytes were obtained through O_NOFOLLOW and bounded reads above.
    with tempfile.TemporaryDirectory(prefix='kn-node-bytes-') as temporary:
        copy = Path(temporary) / 'sdk-node.tgz'
        copy.write_bytes(raw)
        metadata = verify_archive(copy, identity['commit'], node['checksum'])
    if node['archiveBytes'] != len(raw) or not same_json(receipt['archive'], metadata):
        raise Problem('prepared Node archive size/provenance differs')
    return raw


def prepare(data, sources, directory):
    directory = Path(directory).absolute()
    directory.mkdir(mode=0o700)
    private_directory(directory)
    evidence = {}
    with tempfile.TemporaryDirectory(prefix='kn-node-host-') as temporary:
        archive = verified_archive(data, sources, Path(temporary), evidence)
        raw = archive.read_bytes()
    receipt = {'schema': 1, 'kind': NAME,
               'candidateSha256': digest(json.dumps(data, sort_keys=True, separators=(',', ':')).encode()),
               'selected': selected(data), **evidence}
    for name, body in [('sdk-node.tgz', raw), ('receipt.json', json.dumps(receipt, sort_keys=True).encode())]:
        fd = os.open(directory / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'wb') as stream:
            stream.write(body)
    verify_prepared(data, directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--distribution', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix='kn-node-authority-') as cache:
            prepare(load_file(args.distribution), LiveSources(Path(cache)), args.output)
        return 0
    except Exception:
        print('Node SDK preparation failed (redacted)', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
