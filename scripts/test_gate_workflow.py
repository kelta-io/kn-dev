"""Execute the official workflow's input preflight before credentials or stack work."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]


class GateSelectionTest(unittest.TestCase):
    def setUp(self):
        workflow = yaml.safe_load((ROOT / '.github/workflows/gate.yml').read_text())
        steps = workflow['jobs']['topology']['steps']
        selection = next(i for i, step in enumerate(steps) if step.get('name') == 'Validate gate selection')
        self.assertLess(selection, next(i for i, step in enumerate(steps) if step.get('name') == 'Private repo access'))
        self.script = steps[selection]['run']
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        subprocess.run(['git', 'init', '-q', self.tmp.name], check=True)
        self.track('distribution.yaml')
        self.track('acceptance/gate/p1.yaml')

    def track(self, path):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text('fixture\n')
        subprocess.run(['git', 'add', '--', path], cwd=self.root, check=True)

    def select(self, phase='1', distribution='distribution.yaml'):
        return subprocess.run(['bash', '-c', self.script], cwd=self.root,
                              env={**os.environ, 'KN_GATE_PHASE': phase, 'KN_GATE_DISTRIBUTION': distribution},
                              capture_output=True, text=True)

    def test_phase_one_default_stays_available(self):
        self.assertEqual(self.select().returncode, 0)

    def test_phase_two_requires_complete_checked_list(self):
        self.track('candidates/phase-2.yaml')
        result = self.select('2', 'candidates/phase-2.yaml')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('complete checked gate list', result.stderr)
        (self.root / 'acceptance/gate/p2.yaml').write_text('untracked fixture\n')
        self.assertNotEqual(self.select('2', 'candidates/phase-2.yaml').returncode, 0)
        self.track('acceptance/gate/p2.yaml')
        self.assertEqual(self.select('2', 'candidates/phase-2.yaml').returncode, 0)

    def test_untracked_missing_and_unsafe_candidates_fail(self):
        (self.root / 'candidates').mkdir()
        (self.root / 'candidates/untracked.yaml').write_text('fixture\n')
        for path in ('candidates/untracked.yaml', 'candidates/missing.yaml',
                     'candidates/../distribution.yaml', '/tmp/candidate.yaml', 'other.yaml'):
            with self.subTest(path=path):
                self.assertNotEqual(self.select(distribution=path).returncode, 0)

    def test_symlink_and_invalid_phase_fail(self):
        (self.root / 'candidates').mkdir()
        (self.root / 'candidates/link.yaml').symlink_to('../distribution.yaml')
        subprocess.run(['git', 'add', 'candidates/link.yaml'], cwd=self.root, check=True)
        self.assertNotEqual(self.select(distribution='candidates/link.yaml').returncode, 0)
        for phase in ('0', '3', '../1', ''):
            self.assertNotEqual(self.select(phase).returncode, 0)
