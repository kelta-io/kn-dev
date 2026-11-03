"""Run both pre-toolchain path guards without Python 3.9's pathlib API."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]


class EarlyWorkflowPathsTest(unittest.TestCase):
    def test_guards_accept_tracked_files_and_reject_unsafe_inputs_on_python38_api(self):
        for workflow, step_name in (
            ('gate.yml', 'Validate gate selection'),
            ('milestone.yml', 'Validate tracked milestone and candidate paths'),
        ):
            with self.subTest(workflow=workflow), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                document = yaml.safe_load((ROOT / '.github/workflows' / workflow).read_text())
                steps = document['jobs']['topology']['steps']
                index = next(i for i, s in enumerate(steps) if s.get('name') == step_name)
                self.assertLess(index, next(i for i, s in enumerate(steps) if s.get('name') == 'Private repo access'))
                script = steps[index]['run'].split("python3 - <<'PYTHON'\n", 1)[1].rsplit('\nPYTHON', 1)[0]
                bootstrap = "import pathlib; del pathlib.PurePath.is_relative_to\n" + script
                subprocess.run(['git', 'init', '-q', directory], check=True)
                for name in ('candidates/valid.yaml', 'acceptance/gate/p1.yaml',
                             'acceptance/milestones/implemented-platform-cohort.yaml',
                             'acceptance/milestones/implemented-platform-cohort.cases.json'):
                    path = root / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('fixture\n')
                subprocess.run(['git', 'add', '.'], cwd=root, check=True)
                (root / 'candidates/untracked.yaml').write_text('untracked\n')
                (root / 'candidates/link.yaml').symlink_to('valid.yaml')
                for selected, success in (
                    ('candidates/valid.yaml', True), ('candidates/untracked.yaml', False),
                    ('candidates/missing.yaml', False), ('candidates/link.yaml', False),
                    ('candidates/../candidates/valid.yaml', False), ('/tmp/outside.yaml', False),
                ):
                    with self.subTest(selected=selected):
                        result = subprocess.run([sys.executable, '-c', bootstrap], cwd=root,
                                                env={**os.environ, 'KN_GATE_PHASE': '1', 'KN_GATE_DISTRIBUTION': selected},
                                                text=True, capture_output=True)
                        self.assertEqual(result.returncode == 0, success, result.stderr)
                        self.assertNotIn('AttributeError', result.stderr)
                # An ancestor symlink must not make an outside file admissible.
                (root / 'candidates/valid.yaml').unlink()
                (root / 'candidates/untracked.yaml').unlink()
                (root / 'candidates/link.yaml').unlink()
                (root / 'candidates').rmdir()
                with tempfile.TemporaryDirectory() as outside:
                    (Path(outside) / 'valid.yaml').write_text('outside\n')
                    (root / 'candidates').symlink_to(outside, target_is_directory=True)
                    result = subprocess.run([sys.executable, '-c', bootstrap], cwd=root,
                                            env={**os.environ, 'KN_GATE_PHASE': '1', 'KN_GATE_DISTRIBUTION': 'candidates/valid.yaml'},
                                            text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('inside', result.stderr)
