"""Ensure every run's host-only Node verification receives private Actions authority."""
from pathlib import Path
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]


class MilestoneHostAuthorityTest(unittest.TestCase):
    def test_both_fresh_run_steps_receive_the_preflight_read_credential(self):
        workflow = yaml.safe_load((ROOT / '.github/workflows/milestone.yml').read_text())
        steps = workflow['jobs']['topology']['steps']
        preflight = next(s for s in steps if s.get('name') == 'Strict source-candidate and milestone preflight')
        runs = [s for s in steps if 'scripts/gate.sh run ' in s.get('run', '')]
        self.assertEqual(len(runs), 2)
        expected = '${{ secrets.KN_GATE_GH_TOKEN || github.token }}'
        self.assertEqual(preflight['env']['KN_GATE_GH_TOKEN'], expected)
        for step in runs:
            self.assertEqual(step['env']['KN_GATE_GH_TOKEN'], expected)
        # Authority is scoped to the host steps rather than global workflow/job environment.
        self.assertNotIn('KN_GATE_GH_TOKEN', workflow.get('env', {}))
        self.assertNotIn('KN_GATE_GH_TOKEN', workflow['jobs']['topology'].get('env', {}))

    def test_installed_consumer_environment_drops_actions_credentials(self):
        import os
        import tempfile
        from node_sdk_probe import consumer_environment
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            secret_file = root / 'secrets'
            secret_file.touch(mode=0o600)
            environment = {**os.environ, 'API_BASE_URL': 'http://core.test', 'API_TOKEN': 'tenant-fixture',
                           'KN_GATE_SECRETS': str(secret_file), 'KN_GATE_GH_TOKEN': 'private-actions-canary',
                           'GITHUB_TOKEN': 'private-actions-canary', 'GH_TOKEN': 'private-actions-canary'}
            clean = consumer_environment(environment, root)
            self.assertNotIn('private-actions-canary', clean.values())
            for name in ('KN_GATE_GH_TOKEN', 'GITHUB_TOKEN', 'GH_TOKEN'):
                self.assertNotIn(name, clean)
