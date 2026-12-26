"""The installed Node probe: the prepared bundle is revalidated before a clean consumer installs it
and runs the live probe. No package code is executed here."""
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import node_sdk_bundle as bundle
import node_sdk_probe as probe
from distribution import Problem
from test_node_sdk_bundle import HEAD, Host, distribution


class InstalledNodeProbeTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.data = distribution()
        self.prepared = self.root / 'prepared'
        bundle.prepare(self.data, self.prepared, self.root, Host())
        inventory = self.root / 'private-inventory'
        inventory.write_text('controlled fixture')
        inventory.chmod(0o600)
        self.env = {'API_BASE_URL': 'http://app.localhost/acme', 'API_TOKEN': 'private-api-canary',
                    'KN_GATE_SECRETS': str(inventory), 'PATH': '/usr/bin:/bin',
                    'GITHUB_TOKEN': 'private-actions-canary', 'NODE_OPTIONS': '--import=untrusted',
                    'NPM_TOKEN': 'private-npm-canary', 'NODE_PATH': '/untrusted/workspace'}
        for name in ['acceptance/metadata-contract/node_modules/typescript/bin/tsc',
                     'acceptance/sdk-node/probe.mjs', 'acceptance/support/run-secrets.mjs', 'acceptance/support/wire.ts']:
            file = self.root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text('// controlled unit seam; no package code is executed')
        (self.root / 'acceptance/metadata-contract/node_modules/@types/node').mkdir(parents=True)
        self.calls = []

    def execute(self, args, **options):
        self.calls.append((args, options))
        self.assertNotIn('GITHUB_TOKEN', options['env'])
        self.assertNotIn('NPM_TOKEN', options['env'])
        self.assertEqual(options['env']['NODE_OPTIONS'], '')
        self.assertEqual(options['env']['NODE_PATH'], '')
        if args[0] == 'npm':
            self.assertNotIn('API_TOKEN', options['env'])
            self.assertNotIn('KN_GATE_SECRETS', options['env'])
            # npm exits before installing when one file is both its user and global config.
            user, shared = options['env']['npm_config_userconfig'], options['env']['npm_config_globalconfig']
            self.assertNotEqual(user, shared)
            self.assertTrue(Path(user).is_file() and Path(shared).is_file())
        if args[0] == 'node':
            self.assertEqual(options['env']['KN_SDK_NODE_COMMIT'], HEAD)
            self.assertEqual((options['cwd'] / 'wire.ts').read_bytes(),
                             (self.root / 'acceptance/support/wire.ts').read_bytes())
            return b'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n'
        return b''

    def run_probe(self, env=None, execute=None, data=None):
        return probe.run(data or self.data, self.prepared, self.root, env or self.env, execute or self.execute)

    def test_the_verified_bundle_precedes_clean_install_and_live_probe(self):
        result = self.run_probe()
        self.assertTrue(result.startswith('PASS installed Node SDK'))
        self.assertEqual(len(self.calls), 2)
        args = self.calls[0][0]
        self.assertIn('--offline', args)
        self.assertIn('--ignore-scripts', args)
        self.assertIn('--omit=optional', args)
        self.assertFalse(self.calls[0][1]['cwd'].exists(), 'private consumer is removed')

    def test_an_altered_bundle_or_another_platform_never_executes(self):
        with self.assertRaises(Problem):
            self.run_probe(data=distribution('c' * 40))
        file = self.prepared / 'sdk-node.tgz'
        file.write_bytes(file.read_bytes() + b'x')
        with self.assertRaises(Problem):
            self.run_probe()
        self.assertEqual(self.calls, [])

    def test_missing_real_fixture_and_missing_compiler_fail_closed(self):
        for name in ('API_TOKEN', 'API_BASE_URL', 'KN_GATE_SECRETS'):
            env = dict(self.env)
            del env[name]
            with self.subTest(name=name), self.assertRaises(Problem):
                self.run_probe(env=env)
        (self.root / 'acceptance/metadata-contract/node_modules/typescript/bin/tsc').unlink()
        with self.assertRaises(Problem):
            self.run_probe()
        self.assertEqual(self.calls, [])

    def test_missing_unsafe_or_symlinked_inventory_cannot_execute(self):
        inventory = Path(self.env['KN_GATE_SECRETS'])
        inventory.chmod(0o644)
        with self.assertRaises(Problem):
            self.run_probe()
        inventory.chmod(0o600)
        link = self.root / 'inventory-link'
        link.symlink_to(inventory)
        env = {**self.env, 'KN_GATE_SECRETS': str(link)}
        with self.assertRaises(Problem):
            self.run_probe(env=env)
        inventory.unlink()
        with self.assertRaises(Problem):
            self.run_probe()
        self.assertEqual(self.calls, [])

    def test_unexpected_result_is_never_a_passing_retained_result(self):
        with self.assertRaises(Problem):
            self.run_probe(execute=lambda *_a, **_k: b'private-reply-canary')

    def test_subprocess_diagnostics_keep_only_a_fixed_stage(self):
        for marker, expected in [(b'STAGE CRUD', 'CRUD'), (b'STAGE private-token-canary', 'import')]:
            reply = subprocess.CompletedProcess(['node'], 1, b'private-response-canary', marker + b'\nprivate-compiler-canary')
            with patch('node_sdk_probe.subprocess.run', return_value=reply):
                with self.assertRaises(probe.ProbeFailure) as raised:
                    probe.command(['node', 'probe.mjs'], cwd=self.root, env={}, timeout=1)
            self.assertEqual(raised.exception.stage, expected)
            self.assertNotIn('private-', str(raised.exception))



if __name__ == '__main__':
    unittest.main()
