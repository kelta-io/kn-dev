"""Plan staging image copies from this job's freshly verified candidate preparation.

This is not a source verifier: candidate_request.py must finish successfully first. Bind the
four retained files and workflow identity before giving crane any source or destination data.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys

import candidate_request as c
import distribution as d
from candidate_distribution import service_set

FILES = {'candidate.yaml', 'request.json', 'formula-proof.json', 'receipt.json'}


def plan(directory, env):
    if (env.get('GITHUB_REF') != 'refs/heads/main' or env.get('GITHUB_EVENT_NAME') != 'workflow_dispatch'
            or env.get('GITHUB_RUN_ATTEMPT') != '1' or not d.SHA.fullmatch(env.get('GITHUB_SHA', ''))
            or not re.fullmatch(r'[1-9][0-9]*', env.get('GITHUB_RUN_ID', ''))):
        raise d.Problem('staging candidate copy requires a first-attempt main dispatch')
    directory = Path(directory)
    info = directory.lstat()
    if (not stat.S_ISDIR(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o700
            or info.st_uid != os.getuid() or directory.resolve() != directory.absolute()
            or {p.name for p in directory.iterdir()} != FILES):
        raise d.Problem('staging requires the owned verified preparation directory')
    contents = {}
    for name in FILES:
        file = directory / name
        info = file.lstat()
        if (not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o600
                or info.st_uid != os.getuid() or not 0 < info.st_size <= 2 * 1024 * 1024):
            raise d.Problem('unsafe verified preparation member')
        contents[name] = file.read_bytes()
    receipt = json.loads(contents['receipt.json'], object_pairs_hook=c.unique_object)
    if (not c.keys(receipt, ('schema', 'kind', 'workflowSource', 'candidateSha256', 'requestSha256', 'formulaProofSha256'))
            or type(receipt['schema']) is not int or receipt['schema'] != 1
            or receipt['kind'] != 'verified-candidate-preparation'
            or receipt['workflowSource'] != {'commit': env['GITHUB_SHA'], 'runId': env['GITHUB_RUN_ID'], 'attempt': 1}):
        raise d.Problem('verified preparation belongs to another workflow source or run')
    for key, name in [('candidateSha256', 'candidate.yaml'), ('requestSha256', 'request.json'),
                      ('formulaProofSha256', 'formula-proof.json')]:
        if receipt[key] != hashlib.sha256(contents[name]).hexdigest():
            raise d.Problem('verified preparation bytes changed')
    names = service_set(d.ROOT, 2)
    request = c.parse(contents['request.json'].decode(), names)
    candidate = d.load_file(directory / 'candidate.yaml')
    c.bind(request, candidate)
    rows = []
    for name, selected in sorted(candidate['services'].items()):
        if (selected.get('repo') != names[name]['repo']
                or not isinstance(selected.get('image'), str)
                or not re.fullmatch(r'ghcr\.io/kelta-io/' + re.escape(name) + r'@sha256:[0-9a-f]{64}', selected['image'])):
            raise d.Problem('candidate image identity differs from its service')
        rows.append((name, selected['commit'], selected['image']))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', required=True, type=Path)
    args = parser.parse_args()
    try:
        for row in plan(args.directory, os.environ):
            print('\t'.join(row))
        return 0
    except Exception:
        print('Staging candidate preparation binding failed; no copy plan', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
