#!/usr/bin/env python3
"""Run the installed SDK against real Core only after strict source/artifact verification."""
import argparse
import json
import os
import re
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

from candidate_distribution import object_of
from candidate_node import verify as verify_archive
from distribution import LiveSources, Problem, ROOT, distribution_phase, load_file, schema_problems

STAGES = {'install', 'import', 'metadata', 'CLI', 'compile', 'CRUD', 'cleanup'}


class ProbeFailure(Problem):
    def __init__(self, stage):
        self.stage = stage if stage in STAGES else 'import'
        super().__init__('installed Node probe failed at ' + self.stage)


CHECKS = {'Node HTTP/PAT/ETag', 'CLI generation/check', 'strict NodeNext without DOM or React'}


def node_sdk_reference(data):
    """The installed Node SDK's publisher artifact: a phase 2 source candidate's
    `candidate.nodeSdk`, or a released distribution's `gate.nodeSdk` from phase 2 on (spec p3/16
    C5). The artifact is verified against the pinned kn-sdk-web commit the same way in both."""
    if schema_problems(data):
        raise Problem('installed Node probe requires a valid distribution')
    if data.get('mode') == 'source-candidate':
        if data.get('phase') != 2:
            raise Problem('installed Node probe requires a valid phase2 source candidate')
        return data['candidate']['nodeSdk']
    if distribution_phase(data) < 2 or not isinstance(data['gate'].get('nodeSdk'), dict):
        raise Problem('installed Node probe requires a released gate.nodeSdk from phase 2')
    return data['gate']['nodeSdk']


def verified_archive(data, sources, directory, evidence=None):
    """No npm/Node/package execution is permitted in this verification stage."""
    ref = node_sdk_reference(data)
    sdk = data['libraries'].get('kn-sdk-web')
    if not sdk or sdk['repo'] != 'kelta-io/kn-sdk-web':
        raise Problem('installed Node probe requires the selected SDK source')
    source_ci = sources.candidate_ci(sdk['repo'], sdk['commit'], 'typescript-browser')
    files = sources.candidate_artifact('node', sdk['repo'], sdk['commit'], ref['runId'], ref['artifactId'])
    proof = object_of(files, 'node-proof.json')
    if (proof.get('repository') != sdk['repo'] or proof.get('commit') != sdk['commit'] or
            proof.get('dirty') is not False or str(proof.get('runId')) != str(ref['runId']) or
            not isinstance(proof.get('installedTests'), list) or
            any(not isinstance(item, str) for item in proof['installedTests']) or
            not isinstance(proof.get('checksum'), str) or
            not CHECKS.issubset(proof['installedTests'])):
        raise Problem('installed Node artifact proof differs from candidate source or checks')
    archive = directory / 'sdk-node.tgz'
    archive.write_bytes(files['sdk-node.tgz'])
    metadata = verify_archive(archive, sdk['commit'], proof.get('checksum', ''))
    if evidence is not None:
        evidence.update(sourceCi=source_ci, nodeProof=proof,
                        artifactSourceCi=object_of(files, 'source-ci-proof.json'), archive=metadata)
    return archive


def consumer_environment(environment, directory):
    # Never forward Actions/deploy/package credentials, NODE_OPTIONS or npm user configuration.
    required = ('API_BASE_URL', 'API_TOKEN', 'KN_GATE_SECRETS')
    if any(not environment.get(name) for name in required):
        raise Problem('installed Node probe requires real tenant and private scan fixtures')
    try:
        info = Path(environment['KN_GATE_SECRETS']).lstat()
    except OSError:
        raise Problem('installed Node probe fixture inventory is unavailable') from None
    if (not stat.S_ISREG(info.st_mode) or stat.S_IMODE(info.st_mode) != 0o600 or
            info.st_uid != os.getuid() or info.st_nlink != 1):
        raise Problem('installed Node probe requires a private owned fixture inventory')
    # npm refuses one file as both its user and global config, so each gets its own empty one.
    (directory / '.npmrc-user').touch()
    (directory / '.npmrc-global').touch()
    private_environment = {name: environment[name] for name in required}
    private_environment['KN_GATE_SECRETS'] = str(Path(environment['KN_GATE_SECRETS']).resolve(strict=True))
    return {**private_environment,
            'PATH': environment.get('PATH', '/usr/bin:/bin'), 'HOME': str(directory),
            'TMPDIR': str(directory), 'NODE_PATH': '', 'NODE_OPTIONS': '',
            'npm_config_cache': str(directory / '.npm-cache'),
            'npm_config_userconfig': str(directory / '.npmrc-user'),
            'npm_config_globalconfig': str(directory / '.npmrc-global'),
            'npm_config_offline': 'true', 'npm_config_ignore_scripts': 'true'}


def command(args, *, cwd, env, timeout):
    # Output from npm, compiler or SDK errors can contain source/credential data: retain none.
    completed = subprocess.run(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    if completed.returncode:
        stage = 'install' if args[0] == 'npm' else 'import'
        markers = re.findall(rb'^STAGE (import|metadata|CLI|compile|CRUD|cleanup)$', completed.stderr, re.MULTILINE)
        if args[0] == 'node' and len(markers) == 1:
            stage = markers[0].decode('ascii')
        raise ProbeFailure(stage)
    return completed.stdout


def run(data, sources, root=ROOT, environment=None, execute=command, prepared=None):
    environment = os.environ if environment is None else environment
    with tempfile.TemporaryDirectory(prefix='kn-installed-sdk-') as temporary:
        directory = Path(temporary)
        if prepared is None:
            archive = verified_archive(data, sources, directory)
        else:
            from node_sdk_bundle import verify_prepared
            archive = directory / 'sdk-node.tgz'
            archive.write_bytes(verify_prepared(data, prepared))
        env = consumer_environment(environment, directory)
        env['KN_SDK_NODE_COMMIT'] = data['libraries']['kn-sdk-web']['commit']
        compiler = root / 'acceptance/metadata-contract/node_modules/typescript/bin/tsc'
        type_roots = root / 'acceptance/metadata-contract/node_modules/@types'
        if not compiler.is_file() or not (type_roots / 'node').is_dir():
            raise Problem('installed Node probe requires locked metadata-suite compiler tools')
        # The consumer has no workspace links, aliases, browser or React dependencies.
        (directory / 'package.json').write_text(json.dumps({'private': True, 'type': 'module'}))
        execute(['npm', 'install', '--offline', '--ignore-scripts', '--omit=optional',
                 '--no-audit', '--no-fund', '--no-package-lock', str(archive)],
                cwd=directory, env={key: value for key, value in env.items() if key not in ('API_TOKEN', 'API_BASE_URL', 'KN_GATE_SECRETS')}, timeout=120)
        for package in ('react', '@tanstack/react-query'):
            if (directory / 'node_modules' / package).exists():
                raise Problem('installed Node consumer unexpectedly contains browser peers')
        shutil.copyfile(root / 'acceptance/sdk-node/probe.mjs', directory / 'probe.mjs')
        shutil.copyfile(root / 'acceptance/support/run-secrets.mjs', directory / 'run-secrets.ts')
        output = execute(['node', 'probe.mjs', str(compiler), str(type_roots)],
                         cwd=directory, env=env, timeout=180)
        expected = b'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n'
        if output != expected:
            raise Problem('installed Node probe did not produce its fixed successful result')
        return expected.decode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--distribution', required=True, type=Path)
    parser.add_argument('--prepared', type=Path, help='private trusted-host bundle; runner performs no Actions calls')
    args = parser.parse_args()
    try:
        data = load_file(args.distribution)
        # Existing strict Actions transport validates main history, exact CI checkout,
        # publisher/current attempt and artifact membership before archive execution.
        if args.prepared is not None:
            print(run(data, None, prepared=args.prepared), end='')
        else:
            with tempfile.TemporaryDirectory(prefix='kn-node-source-') as cache:
                print(run(data, LiveSources(Path(cache))), end='')
        return 0
    except ProbeFailure as error:
        print('FAIL installed Node SDK real Core probe (stage: ' + error.stage + ')', file=sys.stderr)
        return 1
    except (Exception, SystemExit):
        print('FAIL installed Node SDK real Core probe (redacted)', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
