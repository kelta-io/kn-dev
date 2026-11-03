"""Portable private-custody canaries; no candidate package or live application is executed."""
import copy
import json
import os
import subprocess
import sys
from pathlib import Path
import unittest
from unittest.mock import patch

import node_sdk_bundle as bundle
import node_sdk_probe as probe
import test_node_sdk_probe as installed
from distribution import Problem


class BundleTest(unittest.TestCase):
    def setUp(self):
        installed.InstalledNodeProbeTest.setUp(self)
        self.root = self.root.resolve()
        self.output = self.root / 'prepared'
        self.ci = {'repository': installed.WEB, 'commit': installed.D, 'runId': 12, 'attempt': 1,
                   'event': 'push', 'branch': 'main',
                   'jobs': [{'id': 13, 'name': 'ci / TypeScript', 'checkoutCommit': installed.D},
                            {'id': 14, 'name': 'ci / Browser', 'checkoutCommit': installed.D}],
                   'main_history': {'repository': installed.WEB, 'commit': installed.D,
                                    'ref': 'refs/heads/main', 'status': 'ahead', 'merge_base': installed.D}}
        files = self.sources.artifacts[('node', installed.WEB, installed.D, 3, 33)]
        proof = json.loads(files['node-proof.json'])
        proof.update(runAttempt='1', archiveBytes=len(files['sdk-node.tgz']))
        files['node-proof.json'] = json.dumps(proof).encode()
        files['source-ci-proof.json'] = json.dumps(self.ci).encode()
        self.patch = patch.object(self.sources, 'candidate_ci', return_value=self.ci)
        self.patch.start()
        self.addCleanup(self.patch.stop)

    def execute(self, args, **options):
        self.calls.append((args, options))
        self.assertNotIn('GITHUB_TOKEN', options['env'])
        self.assertNotIn('NPM_TOKEN', options['env'])
        self.assertEqual(options['env']['NODE_OPTIONS'], '')
        if args[0] == 'node':
            return b'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n'
        return b''

    def prepare(self):
        bundle.prepare(self.data, self.sources, self.output)

    def edit(self, change):
        file = self.output / 'receipt.json'
        receipt = json.loads(file.read_text())
        change(receipt)
        file.write_text(json.dumps(receipt))

    def run_prepared(self, data=None):
        return probe.run(self.data if data is None else data, None, self.root, self.env, self.execute, prepared=self.output)

    def test_host_authority_then_runner_offline_verification_without_any_actions_client(self):
        self.prepare()
        self.assertEqual({p.name for p in self.output.iterdir()}, bundle.FILES)
        self.assertNotIn('private-actions-canary', (self.output / 'receipt.json').read_text())
        self.assertTrue(self.run_prepared().startswith('PASS installed Node SDK'))
        self.assertEqual(len(self.calls), 2)
        self.assertIn('--offline', self.calls[0][0])
        self.assertFalse(self.calls[0][1]['cwd'].exists())

    def test_mixed_sdk_commit_node_ids_or_other_candidate_field_never_executes(self):
        self.prepare()
        for mutate in [lambda d: d['libraries']['kn-sdk-web'].update(commit='f' * 40),
                       lambda d: d['candidate']['nodeSdk'].update(artifactId=34),
                       lambda d: d.update(name='another-candidate')]:
            changed = copy.deepcopy(self.data)
            mutate(changed)
            with self.subTest(mutate=mutate), self.assertRaises(Problem):
                self.run_prepared(changed)
            self.assertEqual(self.calls, [])

    def test_checksum_only_or_wrong_checkout_receipt_cannot_authorize_execution(self):
        self.prepare()
        original = (self.output / 'receipt.json').read_text()
        changes = [lambda r: r.pop('sourceCi'), lambda r: r['artifactSourceCi'].update(commit='f' * 40),
                   lambda r: r['sourceCi']['jobs'][0].update(checkoutCommit='f' * 40),
                   lambda r: r['sourceCi']['main_history'].update(status='behind'),
                   lambda r: r['nodeProof'].update(runId='4'),
                   lambda r: r['nodeProof'].update(installedTests=[]),
                   lambda r: r.update(extra=True)]
        for change in changes:
            self.edit(change)
            with self.subTest(change=change), self.assertRaises(Problem):
                self.run_prepared()
            self.assertEqual(self.calls, [])
            (self.output / 'receipt.json').write_text(original)

    def test_altered_archive_symlink_and_nonprivate_inputs_cannot_execute(self):
        self.prepare()
        archive = self.output / 'sdk-node.tgz'
        raw = archive.read_bytes()
        archive.write_bytes(raw + b'changed')
        with self.assertRaises(Problem): self.run_prepared()
        archive.write_bytes(raw)
        target = self.root / 'other.tgz'; target.write_bytes(raw); target.chmod(0o600)
        archive.unlink(); archive.symlink_to(target)
        with self.assertRaises(Problem): self.run_prepared()
        archive.unlink(); archive.write_bytes(raw); archive.chmod(0o644)
        with self.assertRaises(Problem): self.run_prepared()
        self.assertEqual(self.calls, [])

    def test_missing_incomplete_and_extra_bundle_files_cannot_execute(self):
        self.prepare()
        (self.output / 'extra').write_text('not allowed')
        with self.assertRaises(Problem): self.run_prepared()
        (self.output / 'extra').unlink()
        (self.output / 'receipt.json').unlink()
        with self.assertRaises(Problem): self.run_prepared()
        self.assertEqual(self.calls, [])

    def test_fifo_is_refused_without_waiting_for_a_writer(self):
        fifo = self.root / 'fifo'
        os.mkfifo(fifo, 0o600)
        source = "from pathlib import Path; from node_sdk_bundle import read_private; from distribution import Problem; import sys\ntry: read_private(Path(sys.argv[1]), 1024)\nexcept Problem: sys.exit(0)\nsys.exit(1)"
        result = subprocess.run([sys.executable, '-c', source, str(fifo)],
                                env={**os.environ, 'PYTHONPATH': str(Path(__file__).parent)},
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=2)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(self.calls, [])

    def test_host_refusal_never_creates_an_executable_success_bundle(self):
        with patch.object(self.sources, 'candidate_ci', side_effect=Problem('not trusted')):
            with self.assertRaises(Problem): self.prepare()
        with self.assertRaises(Problem): self.run_prepared()
        self.assertEqual(self.calls, [])


if __name__ == '__main__': unittest.main()
