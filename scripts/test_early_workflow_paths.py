"""Run the gate's pre-credential path guard without Python 3.9's pathlib API."""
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
        # gate.yml's guard is its plan job (spec p3/16 C3), which runs before any credential.
        for workflow, job, step_name, phase_variable in (
            ('gate.yml', 'plan', 'Plan the gate', 'KN_GATE_PHASE_INPUT'),
        ):
            with self.subTest(workflow=workflow), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                document = yaml.safe_load((ROOT / '.github/workflows' / workflow).read_text())
                steps = document['jobs'][job]['steps']
                index = next(i for i, s in enumerate(steps) if s.get('name') == step_name)
                if job == 'plan':
                    self.assertNotIn('secrets.', yaml.safe_dump(document['jobs']['plan']))
                    self.assertEqual(document['jobs']['topology']['needs'], 'plan')
                else:
                    self.assertLess(index, next(i for i, s in enumerate(steps) if s.get('name') == 'Private repo access'))
                script = steps[index]['run'].split("python3 - <<'PYTHON'\n", 1)[1].rsplit('\nPYTHON', 1)[0]
                bootstrap = "import pathlib; del pathlib.PurePath.is_relative_to\n" + script
                subprocess.run(['git', 'init', '-q', directory], check=True)
                for name in ('release/valid.yaml', 'acceptance/gate/p1.yaml'):
                    path = root / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('timeouts: {run: 270}\n' if name.endswith('p1.yaml') else 'fixture\n')
                subprocess.run(['git', 'add', '.'], cwd=root, check=True)
                environment = {**os.environ, phase_variable: '1', 'GITHUB_OUTPUT': str(root / 'github-output')}
                (root / 'release/untracked.yaml').write_text('untracked\n')
                (root / 'release/link.yaml').symlink_to('valid.yaml')
                for selected, success in (
                    ('release/valid.yaml', True), ('release/untracked.yaml', False),
                    ('release/missing.yaml', False), ('release/link.yaml', False),
                    ('release/../release/valid.yaml', False), ('/tmp/outside.yaml', False),
                ):
                    with self.subTest(selected=selected):
                        result = subprocess.run([sys.executable, '-c', bootstrap], cwd=root,
                                                env={**environment, 'KN_GATE_DISTRIBUTION': selected},
                                                text=True, capture_output=True)
                        self.assertEqual(result.returncode == 0, success, result.stderr)
                        self.assertNotIn('AttributeError', result.stderr)
                # An ancestor symlink must not make an outside file admissible.
                (root / 'release/valid.yaml').unlink()
                (root / 'release/untracked.yaml').unlink()
                (root / 'release/link.yaml').unlink()
                (root / 'release').rmdir()
                with tempfile.TemporaryDirectory() as outside:
                    (Path(outside) / 'valid.yaml').write_text('outside\n')
                    (root / 'release').symlink_to(outside, target_is_directory=True)
                    result = subprocess.run([sys.executable, '-c', bootstrap], cwd=root,
                                            env={**environment, 'KN_GATE_DISTRIBUTION': 'release/valid.yaml'},
                                            text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('inside', result.stderr)
