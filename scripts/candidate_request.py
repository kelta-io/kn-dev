"""Bounded manual inputs for the existing authoritative candidate constructor.

This wrapper does not verify sources itself or weaken distribution.py checks. It only
turns a closed data request into arguments, then retains the successfully verified bytes.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys

import distribution as d
from candidate_distribution import service_set

OUTPUT = Path('candidates/implemented-platform-cohort.yaml')


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise d.Problem('candidate request contains duplicate keys')
        result[key] = value
    return result


def keys(value, expected):
    return isinstance(value, dict) and set(value) == set(expected)


def reference(value):
    return keys(value, ('runId', 'artifactId')) and all(type(v) is int and v > 0 for v in value.values())


def parse(raw, names):
    if not isinstance(raw, str) or len(raw.encode()) > 32 * 1024:
        raise d.Problem('candidate request exceeds its bound')
    try:
        value = json.loads(raw, object_pairs_hook=unique_object)
    except (ValueError, UnicodeDecodeError):
        raise d.Problem('candidate request is not valid JSON') from None
    if (not keys(value, ('name', 'services', 'nodeSdk')) or
            not isinstance(value['name'], str) or not re.fullmatch(r'[a-z][a-z0-9-]{0,63}', value['name']) or
            not keys(value['services'], names) or not reference(value['nodeSdk'])):
        raise d.Problem('candidate request has invalid or incomplete identities')
    for selected in value['services'].values():
        if (not keys(selected, ('commit', 'runId', 'artifactId')) or
                not isinstance(selected['commit'], str) or not d.SHA.fullmatch(selected['commit']) or
                not reference({key: selected[key] for key in ('runId', 'artifactId')})):
            raise d.Problem('candidate service requires a full commit and positive publisher IDs')
    return value


def arguments(request, root):
    args = ['--file', str(root / OUTPUT), 'candidate', '--name', request['name']]
    for name, selected in sorted(request['services'].items()):
        args += ['--set', name + '=' + selected['commit'], '--artifact',
                 name + '=' + str(selected['runId']) + ':' + str(selected['artifactId'])]
    node = request['nodeSdk']
    return args + ['--node-artifact', str(node['runId']) + ':' + str(node['artifactId'])]


def bind(request, candidate):
    if (candidate.get('mode') != 'source-candidate' or candidate.get('phase') != 2 or
            candidate.get('name') != request['name'] or
            not keys(candidate.get('services'), request['services']) or
            candidate.get('candidate', {}).get('nodeSdk') != request['nodeSdk']):
        raise d.Problem('constructed candidate differs from request')
    for name, selected in request['services'].items():
        if (candidate['services'][name].get('commit') != selected['commit'] or
                candidate['candidate'].get('publishers', {}).get(name) !=
                {key: selected[key] for key in ('runId', 'artifactId')}):
            raise d.Problem('constructed candidate source/publisher differs from request')


def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False) + '\n').encode()


def retain(request, candidate_path, directory, source):
    info = directory.lstat()
    if (not stat.S_ISDIR(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o700 or
            info.st_uid != os.getuid() or directory.resolve() != directory.absolute() or any(directory.iterdir())):
        raise d.Problem('candidate artifact directory must be empty, private and owned')
    body = candidate_path.read_bytes()
    request_bytes = canonical(request)
    receipt = {'kind': 'verified-candidate-preparation', 'schema': 1, 'workflowSource': source,
               'candidateSha256': hashlib.sha256(body).hexdigest(),
               'requestSha256': hashlib.sha256(request_bytes).hexdigest()}
    for name, contents in [('candidate.yaml', body), ('request.json', request_bytes), ('receipt.json', canonical(receipt))]:
        fd = os.open(directory / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'wb') as stream:
            stream.write(contents)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    try:
        if (os.environ.get('GITHUB_REF') != 'refs/heads/main' or
                os.environ.get('GITHUB_EVENT_NAME') != 'workflow_dispatch' or
                os.environ.get('GITHUB_RUN_ATTEMPT') != '1'):
            raise d.Problem('candidate preparation requires a first-attempt main dispatch')
        request = parse(os.environ.get('KN_CANDIDATE_REQUEST', ''), service_set(d.ROOT, 2))
        # The existing CLI checks all source graphs, native/browser CI, actual checkouts,
        # artifacts, Cargo metadata, installed Node bytes and actual immutable OCI metadata.
        if d.main(arguments(request, d.ROOT)) != 0:
            raise d.Problem('authoritative candidate construction failed')
        path = d.ROOT / OUTPUT
        bind(request, d.load_file(path))
        retain(request, path, args.output.absolute(), {
            'commit': os.environ['GITHUB_SHA'], 'runId': os.environ['GITHUB_RUN_ID'], 'attempt': 1,
        })
        print('Verified candidate preparation complete; integration remains required')
        return 0
    except Exception:
        print('Candidate preparation failed (redacted); no verified artifact', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
