"""Execute reusable Rust CI input validation without modifying test behavior."""
import os
from pathlib import Path
import subprocess
import unittest
import yaml

ROOT = Path(__file__).resolve().parents[1]


class RustTestBudget(unittest.TestCase):
    def setUp(self):
        self.workflow = yaml.safe_load((ROOT / '.github/workflows/rust-ci.yml').read_text())
        self.job = self.workflow['jobs']['rust']
        self.steps = self.job['steps']
        self.validation = next(i for i, s in enumerate(self.steps) if s.get('name') == 'Validate test budget')
        self.script = self.steps[self.validation]['run']

    def check_budget(self, budget):
        return subprocess.run(['bash', '-c', self.script], env={**os.environ, 'TEST_TIMEOUT_MINUTES': budget},
                              capture_output=True, text=True)

    def test_bounds_accept_only_integer_minutes(self):
        for budget in range(1, 46):
            self.assertEqual(self.check_budget(str(budget)).returncode, 0)
        for budget in ('', '0', '-1', '46', '50', '1.5', '01', '20;exit 0', '1e1', ' 20'):
            with self.subTest(budget=budget):
                result = self.check_budget(budget)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('integer from 1 to 45', result.stdout)

    def test_default_and_job_ceiling_remain_bounded(self):
        call = self.workflow.get('on', self.workflow.get(True))['workflow_call']
        setting = call['inputs']['test-timeout-minutes']
        self.assertEqual(setting['type'], 'number')
        self.assertEqual(setting['default'], 20)
        self.assertEqual(self.job['timeout-minutes'], 60)
        test = next(s for s in self.steps if s.get('name') == 'Tests')
        self.assertEqual(test['timeout-minutes'], '${{ inputs.test-timeout-minutes }}')
        self.assertEqual(test['run'], 'cargo nextest run --workspace --locked --no-tests=pass --no-fail-fast --run-ignored "$RUN_IGNORED"')
        access = next(i for i, s in enumerate(self.steps) if s.get('name') == 'Private crate access')
        self.assertLess(self.validation, access)


if __name__ == '__main__':
    unittest.main()
