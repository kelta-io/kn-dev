"""Staging preview cannot copy arbitrary images or another job's preparation packet."""
import copy
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

import yaml

import candidate_request as c
from distribution import Problem
import staging_candidate as s


class StagingCandidateTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.env = {'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'workflow_dispatch',
                    'GITHUB_RUN_ATTEMPT': '1', 'GITHUB_SHA': 'f' * 40, 'GITHUB_RUN_ID': '123'}
        names = s.service_set(s.d.ROOT, 2)
        self.request = {'name': 'implemented-platform-cohort',
                        'services': {n: {'commit': 'a' * 40, 'runId': 10 + i, 'artifactId': 100 + i}
                                     for i, n in enumerate(sorted(names))},
                        'nodeSdk': {'runId': 20, 'artifactId': 200},
                        'formulaWasm': {'runId': 21, 'artifactId': 201}}
        self.candidate = {'mode': 'source-candidate', 'phase': 2, 'name': self.request['name'],
                          'services': {n: {'repo': names[n]['repo'], 'commit': v['commit'],
                                          'image': 'ghcr.io/kelta-io/' + n + '@sha256:' + 'b' * 64}
                                       for n, v in self.request['services'].items()},
                          'candidate': {'nodeSdk': self.request['nodeSdk'],
                                        'publishers': {n: {k: v[k] for k in ('runId', 'artifactId')}
                                                       for n, v in self.request['services'].items()}}}
        self.write_packet()

    def write(self, name, body):
        path = self.root / name
        path.write_bytes(body)
        path.chmod(0o600)

    def write_packet(self):
        candidate = yaml.safe_dump(self.candidate).encode()
        request = c.canonical(self.request)
        formula = c.canonical({'fixture': 'binding tests only; authoritative producer runs before copy'})
        receipt = {'schema': 1, 'kind': 'verified-candidate-preparation',
                   'workflowSource': {'commit': self.env['GITHUB_SHA'], 'runId': '123', 'attempt': 1},
                   'candidateSha256': hashlib.sha256(candidate).hexdigest(),
                   'requestSha256': hashlib.sha256(request).hexdigest(),
                   'formulaProofSha256': hashlib.sha256(formula).hexdigest()}
        for name, body in [('candidate.yaml', candidate), ('request.json', request),
                           ('formula-proof.json', formula), ('receipt.json', c.canonical(receipt))]:
            self.write(name, body)

    def test_complete_bound_packet_returns_only_six_immutable_first_party_images(self):
        rows = s.plan(self.root, self.env)
        self.assertEqual({r[0] for r in rows}, set(s.service_set(s.d.ROOT, 2)))
        self.assertEqual(len(rows), 6)
        self.assertTrue(all(r[1] == 'a' * 40 and r[2].endswith('@sha256:' + 'b' * 64) for r in rows))

    def test_dispatch_main_first_attempt_and_workflow_binding_required(self):
        for key, value in [('GITHUB_REF', 'refs/heads/unreviewed'), ('GITHUB_EVENT_NAME', 'pull_request'),
                           ('GITHUB_RUN_ATTEMPT', '2'), ('GITHUB_SHA', 'e' * 40), ('GITHUB_RUN_ID', '124')]:
            with self.subTest(key=key), self.assertRaises(Problem):
                s.plan(self.root, {**self.env, key: value})

    def test_changed_preparation_member_cannot_copy(self):
        for name in s.FILES - {'receipt.json'}:
            with self.subTest(name=name):
                self.write_packet()
                with (self.root / name).open('ab') as out:
                    out.write(b' ')
                with self.assertRaises(Problem):
                    s.plan(self.root, self.env)

    def test_rebound_candidate_must_still_match_requested_source_and_publisher(self):
        self.candidate['services']['kn-core']['commit'] = 'e' * 40
        self.write_packet()
        with self.assertRaises(Problem):
            s.plan(self.root, self.env)

    def test_wrong_owner_tag_or_service_image_refused_even_with_matching_hash(self):
        original = copy.deepcopy(self.candidate)
        for image in ['https://example.invalid/image', 'ghcr.io/other/kn-core@sha256:' + 'b' * 64,
                      'ghcr.io/kelta-io/kn-core:latest', 'ghcr.io/kelta-io/kn-shell@sha256:' + 'b' * 64]:
            self.candidate = copy.deepcopy(original)
            self.candidate['services']['kn-core']['image'] = image
            self.write_packet()
            with self.subTest(image=image), self.assertRaises(Problem):
                s.plan(self.root, self.env)

    def test_missing_extra_link_and_public_members_refused(self):
        file = self.root / 'formula-proof.json'
        file.chmod(0o644)
        with self.assertRaises(Problem):
            s.plan(self.root, self.env)
        self.write_packet()
        (self.root / 'extra').write_text('unverified')
        with self.assertRaises(Problem):
            s.plan(self.root, self.env)
        (self.root / 'extra').unlink()
        file.unlink()
        with self.assertRaises(Problem):
            s.plan(self.root, self.env)
        file.symlink_to(self.root / 'request.json')
        with self.assertRaises(Problem):
            s.plan(self.root, self.env)

    def test_workflow_mirror_is_opt_in_after_strict_preparation(self):
        workflow = yaml.safe_load((s.d.ROOT / '.github/workflows/distribution.yml').read_text())
        inputs = workflow[True]['workflow_dispatch']['inputs']
        self.assertIs(inputs['mirror_to_staging']['default'], False)
        steps = workflow['jobs']['distribution']['steps']
        prepare = next(i for i, step in enumerate(steps) if step.get('id') == 'candidate')
        mirror = next(i for i, step in enumerate(steps) if step.get('name') == 'Mirror verified candidate to staging')
        self.assertGreater(mirror, prepare)
        self.assertEqual(steps[mirror]['if'], "github.event_name == 'workflow_dispatch' && inputs.mirror_to_staging == true")
        self.assertEqual(steps[mirror]['env']['VERIFIED_DIRECTORY'], '${{ steps.candidate.outputs.directory }}')
        self.assertIn('python scripts/staging_candidate.py', steps[mirror]['run'])
        self.assertLess(steps[mirror]['run'].index('python scripts/staging_candidate.py'), steps[mirror]['run'].index('auth login'))
        self.assertIn('crane" digest', steps[mirror]['run'])


if __name__ == '__main__':
    unittest.main()
