#!/usr/bin/env python3
"""Run the installed Node SDK against real Core, from the gate host's prepared bundle only.

The bundle (scripts/node_sdk_bundle.py) is revalidated before npm or Node runs; the runner has no
GitHub access (spec ops/monorepo D9).
"""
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

from distribution import Problem, ROOT, load_file
from node_sdk_bundle import verify_prepared

STAGES = {'install', 'import', 'metadata', 'CLI', 'compile', 'CRUD', 'cleanup'}


class ProbeFailure(Problem):
    def __init__(self, stage):
        self.stage = stage if stage in STAGES else 'import'
        super().__init__('installed Node probe failed at ' + self.stage)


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


def run(data, prepared, root=ROOT, environment=None, execute=command):
    environment = os.environ if environment is None else environment
    raw, receipt = verify_prepared(data, prepared)
    with tempfile.TemporaryDirectory(prefix='kn-installed-sdk-') as temporary:
        directory = Path(temporary)
        archive = directory / 'sdk-node.tgz'
        archive.write_bytes(raw)
        env = consumer_environment(environment, directory)
        env['KN_SDK_NODE_COMMIT'] = receipt['sourceCommit']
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
        shutil.copyfile(root / 'acceptance/support/wire.ts', directory / 'wire.ts')
        output = execute(['node', 'probe.mjs', str(compiler), str(type_roots)],
                         cwd=directory, env=env, timeout=180)
        expected = b'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n'
        if output != expected:
            raise Problem('installed Node probe did not produce its fixed successful result')
        return expected.decode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--distribution', required=True, type=Path)
    parser.add_argument('--prepared', required=True, type=Path, help="the gate host's private bundle")
    args = parser.parse_args()
    try:
        print(run(load_file(args.distribution), args.prepared), end='')
        return 0
    except ProbeFailure as error:
        print('FAIL installed Node SDK real Core probe (stage: ' + error.stage + ')', file=sys.stderr)
        return 1
    except (Exception, SystemExit):
        print('FAIL installed Node SDK real Core probe (redacted)', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
