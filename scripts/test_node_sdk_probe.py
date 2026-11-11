"""Portable provenance-before-execution and clean-consumer boundary tests, never live proof."""
import copy
import json
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import node_sdk_probe as probe
from distribution import Problem
import test_candidate_distribution as fixtures
WEB, D = fixtures.WEB, fixtures.D


class InstalledNodeProbeTest(unittest.TestCase):
    def setUp(self):
        fixture = fixtures.CandidateTest('test_full_candidate_construct_check_roundtrip_and_digest_env')
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        self.data, self.sources = fixture.data, fixture.sources
        self.root = fixture.root
        inventory = self.root / 'private-inventory'
        inventory.write_text('controlled fixture')
        inventory.chmod(0o600)
        self.env = {'API_BASE_URL': 'http://app.localhost/acme', 'API_TOKEN': 'private-api-canary',
                    'KN_GATE_SECRETS': str(inventory), 'PATH': '/usr/bin:/bin',
                    'GITHUB_TOKEN': 'private-actions-canary', 'NODE_OPTIONS': '--import=untrusted',
                    'NPM_TOKEN': 'private-npm-canary', 'NODE_PATH': '/untrusted/workspace'}
        for name in ['acceptance/metadata-contract/node_modules/typescript/bin/tsc',
                     'acceptance/sdk-node/probe.mjs', 'acceptance/support/run-secrets.mjs']:
            file = self.root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text('// controlled unit seam; no package code is executed')
        (self.root / 'acceptance/metadata-contract/node_modules/@types/node').mkdir(parents=True)
        self.calls = []

    def execute(self, args, **options):
        self.calls.append((args, options))
        self.assertTrue(self.sources.ci, 'authoritative CI verification precedes npm or Node')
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
            return b'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n'
        return b''

    def test_verified_archive_precedes_clean_install_and_live_probe(self):
        result = probe.run(self.data, self.sources, self.root, self.env, self.execute)
        self.assertTrue(result.startswith('PASS installed Node SDK'))
        self.assertEqual(len(self.calls), 2)
        args = self.calls[0][0]
        self.assertIn('--offline', args)
        self.assertIn('--ignore-scripts', args)
        self.assertIn('--omit=optional', args)
        self.assertEqual(self.sources.ci, [(WEB, D, 'typescript-browser')])
        self.assertFalse(self.calls[0][1]['cwd'].exists(), 'private consumer is removed')

    def test_bad_checksum_dirty_proof_missing_checks_or_wrong_run_never_executes(self):
        key = ('node', WEB, D, 3, 33)
        original = copy.deepcopy(self.sources.artifacts[key])
        for changed in [{'checksum': 'sha256:' + '0' * 64}, {'dirty': True},
                        {'installedTests': []}, {'runId': 4}, {'commit': 'f' * 40}]:
            files = copy.deepcopy(original)
            proof_doc = json.loads(files['node-proof.json'])
            proof_doc.update(changed)
            files['node-proof.json'] = json.dumps(proof_doc).encode()
            self.sources.artifacts[key] = files
            with self.subTest(changed=changed), self.assertRaises(Problem):
                probe.run(self.data, self.sources, self.root, self.env, self.execute)
            self.assertEqual(self.calls, [])

    def test_failed_authoritative_source_or_missing_artifact_never_executes(self):
        with patch.object(self.sources, 'candidate_ci', side_effect=Problem('not qualified')):
            with self.assertRaises(Problem):
                probe.run(self.data, self.sources, self.root, self.env, self.execute)
        self.sources.artifacts.clear()
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, self.env, self.execute)
        self.assertEqual(self.calls, [])

    def test_missing_real_fixture_and_missing_compiler_fail_closed(self):
        for name in ('API_TOKEN', 'API_BASE_URL', 'KN_GATE_SECRETS'):
            env = dict(self.env)
            del env[name]
            with self.subTest(name=name), self.assertRaises(Problem):
                probe.run(self.data, self.sources, self.root, env, self.execute)
        (self.root / 'acceptance/metadata-contract/node_modules/typescript/bin/tsc').unlink()
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, self.env, self.execute)
        self.assertEqual(self.calls, [])

    def test_missing_unsafe_or_symlinked_inventory_cannot_execute(self):
        inventory = Path(self.env['KN_GATE_SECRETS'])
        inventory.chmod(0o644)
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, self.env, self.execute)
        inventory.chmod(0o600)
        link = self.root / 'inventory-link'
        link.symlink_to(inventory)
        env = {**self.env, 'KN_GATE_SECRETS': str(link)}
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, env, self.execute)
        inventory.unlink()
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, self.env, self.execute)
        self.assertEqual(self.calls, [])

    def test_unexpected_result_is_never_a_passing_retained_result(self):
        with self.assertRaises(Problem):
            probe.run(self.data, self.sources, self.root, self.env, lambda *_a, **_k: b'private-reply-canary')

    def test_subprocess_diagnostics_keep_only_a_fixed_stage(self):
        for marker, expected in [(b'STAGE CRUD', 'CRUD'), (b'STAGE private-token-canary', 'import')]:
            reply = subprocess.CompletedProcess(['node'], 1, b'private-response-canary', marker + b'\nprivate-compiler-canary')
            with patch('node_sdk_probe.subprocess.run', return_value=reply):
                with self.assertRaises(probe.ProbeFailure) as raised:
                    probe.command(['node', 'probe.mjs'], cwd=self.root, env={}, timeout=1)
            self.assertEqual(raised.exception.stage, expected)
            self.assertNotIn('private-', str(raised.exception))

    def test_released_or_different_sdk_source_cannot_select_an_archive(self):
        for mutate in (lambda d: d.pop('mode'), lambda d: d['libraries']['kn-sdk-web'].update(repo='other/repo')):
            data = copy.deepcopy(self.data)
            mutate(data)
            with self.assertRaises(Problem):
                probe.run(data, self.sources, self.root, self.env, self.execute)
        self.assertEqual(self.calls, [])

    def released(self, phase=3):
        """The fixture candidate as a released file of `phase`, its artifact in gate.nodeSdk."""
        data = copy.deepcopy(self.data)
        node = data.pop('candidate')['nodeSdk']
        data.pop('mode')
        data['phase'] = phase
        for library in data['libraries'].values():
            library.setdefault('tag', 'v1.0.0')
        data['gate']['nodeSdk'] = node
        return data

    def test_a_released_distribution_selects_its_gate_node_sdk(self):
        # Spec p3/16 C5: a released file from phase 2 names the artifact in gate.nodeSdk.
        self.assertTrue(probe.run(self.released(), self.sources, self.root, self.env, self.execute).startswith('PASS installed Node SDK'))
        before = len(self.calls)
        for phase, mutate in ((1, lambda d: None), (3, lambda d: d['gate'].pop('nodeSdk'))):
            data = self.released(phase)
            mutate(data)
            with self.subTest(phase=phase), self.assertRaises(Problem):
                probe.run(data, self.sources, self.root, self.env, self.execute)
        self.assertEqual(len(self.calls), before)


if __name__ == '__main__':
    unittest.main()
