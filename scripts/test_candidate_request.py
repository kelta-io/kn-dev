import copy
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import candidate_request as c
from distribution import Problem


class RequestTest(unittest.TestCase):
    def setUp(self):
        self.request = {'name': 'implemented-platform-cohort', 'services': {
            'kn': {'commit': 'a' * 40, 'runId': 10, 'artifactId': 20},
            'kn-shell': {'commit': 'b' * 40, 'runId': 11, 'artifactId': 21}},
            'nodeSdk': {'runId': 12, 'artifactId': 22}, 'formulaWasm': {'runId': 13, 'artifactId': 23}}

    def test_closed_request_passes_only_literal_arguments_to_existing_constructor(self):
        request = c.parse(json.dumps(self.request), {'kn', 'kn-shell'})
        args = c.arguments(request, Path('/owned'))
        self.assertEqual(args[:5], ['--file', '/owned/candidates/implemented-platform-cohort.yaml',
                                   'candidate', '--name', 'implemented-platform-cohort'])
        self.assertIn('kn=' + 'a' * 40, args)
        self.assertEqual(args[-2:], ['--node-artifact', '12:22'])

    def test_unknown_missing_path_command_short_commit_and_invalid_ids_fail(self):
        mutations = [lambda r: r.update(output='/tmp/other'),
                     lambda r: r.update(name='$(untrusted-command)'),
                     lambda r: r['services'].pop('kn-shell'),
                     lambda r: r['services'].update(other=r['services']['kn']),
                     lambda r: r['services']['kn'].update(commit='a' * 7),
                     lambda r: r['services']['kn'].update(runId=True),
                     lambda r: r['services']['kn'].update(artifactId=0),
                     lambda r: r['nodeSdk'].update(runId='12'),
                     lambda r: r['services']['kn'].update(ref='main'),
                     lambda r: r['formulaWasm'].update(runId=False)]
        for mutate in mutations:
            value = copy.deepcopy(self.request)
            mutate(value)
            with self.assertRaises(Problem):
                c.parse(json.dumps(value), {'kn', 'kn-shell'})
        for raw in ['x' * 32769, '{"name":"one","name":"two"}', '[]']:
            with self.assertRaises(Problem):
                c.parse(raw, {'kn', 'kn-shell'})

    def candidate(self):
        return {'mode': 'source-candidate', 'phase': 2, 'name': self.request['name'],
                'services': {k: {'commit': v['commit']} for k, v in self.request['services'].items()},
                'candidate': {'nodeSdk': self.request['nodeSdk'], 'publishers': {
                    k: {key: v[key] for key in ('runId', 'artifactId')}
                    for k, v in self.request['services'].items()}}}

    def test_constructed_identity_or_artifact_cannot_drift_from_request(self):
        c.bind(self.request, self.candidate())
        for mutate in [lambda r: r['services']['kn'].update(commit='c' * 40),
                       lambda r: r['candidate']['publishers']['kn'].update(artifactId=99),
                       lambda r: r['candidate']['nodeSdk'].update(artifactId=99),
                       lambda r: r.update(name='another')]:
            candidate = copy.deepcopy(self.candidate())
            mutate(candidate)
            with self.assertRaises(Problem):
                c.bind(self.request, candidate)

    def test_private_retained_receipt_binds_exact_yaml_and_request_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            candidate = root / 'candidate.yaml'
            candidate.write_bytes(b'exact verified yaml\n')
            output = root / 'output'
            output.mkdir(mode=0o700)
            c.retain(self.request, candidate, output, {'commit': 'd' * 40, 'runId': '123', 'attempt': 1}, {'sourceCommit': 'a' * 40})
            receipt = json.loads((output / 'receipt.json').read_bytes())
            self.assertEqual(receipt['candidateSha256'], hashlib.sha256(candidate.read_bytes()).hexdigest())
            self.assertEqual(receipt['requestSha256'], hashlib.sha256((output / 'request.json').read_bytes()).hexdigest())
            self.assertEqual((output / 'candidate.yaml').read_bytes(), candidate.read_bytes())
            self.assertEqual(receipt['formulaProofSha256'], hashlib.sha256((output / 'formula-proof.json').read_bytes()).hexdigest())
            for path in output.iterdir():
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(Problem):
                c.retain(self.request, candidate, output, {}, {})

    def test_non_dispatch_branch_or_rerun_never_reaches_constructor(self):
        for environment in [{}, {'GITHUB_REF': 'refs/heads/feature'},
                            {'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'pull_request'},
                            {'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_RUN_ATTEMPT': '2'}]:
            with patch.dict(os.environ, environment, clear=True), patch('sys.argv', ['candidate_request', '--output', '/unused']), patch.object(c.d, 'main') as construct:
                self.assertEqual(c.main(), 1)
                construct.assert_not_called()

    def test_failed_authoritative_construction_never_retains_success_artifact(self):
        environment = {'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'workflow_dispatch',
                       'GITHUB_RUN_ATTEMPT': '1', 'KN_CANDIDATE_REQUEST': json.dumps(self.request)}
        with patch.dict(os.environ, environment, clear=True), patch('sys.argv', ['candidate_request', '--output', '/unused']), patch.object(c, 'service_set', return_value={'kn': {}, 'kn-shell': {}}), patch.object(c.d, 'main', return_value=1) as construct, patch.object(c, 'retain') as retain:
            self.assertEqual(c.main(), 1)
            construct.assert_called_once()
            retain.assert_not_called()

    def test_failed_formula_qualification_blocks_retained_candidate(self):
        environment = {'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'workflow_dispatch',
                       'GITHUB_RUN_ATTEMPT': '1', 'KN_CANDIDATE_REQUEST': json.dumps(self.request)}
        with patch.dict(os.environ, environment, clear=True), patch('sys.argv', ['candidate_request', '--output', '/unused']), patch.object(c, 'service_set', return_value={'kn': {}, 'kn-shell': {}}), patch.object(c.d, 'main', return_value=0), patch.object(c.d, 'load_file', return_value=self.candidate()), patch.object(c, 'qualify_formula', side_effect=Problem('untrusted Formula source')) as formula, patch.object(c, 'retain') as retain:
            self.assertEqual(c.main(), 1)
            formula.assert_called_once()
            retain.assert_not_called()


if __name__ == '__main__':
    unittest.main()
