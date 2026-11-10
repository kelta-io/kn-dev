"""Execute reusable Rust CI input validation without modifying test behavior."""
import os
from pathlib import Path
import subprocess
import tempfile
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


class TagRuns(unittest.TestCase):
    """A v* tag of a commit on origin/main skips Rust; Image and the gate still run."""

    def setUp(self):
        self.workflow = yaml.safe_load((ROOT / '.github/workflows/rust-ci.yml').read_text())
        self.jobs = self.workflow['jobs']
        steps = self.jobs['changes']['steps']
        self.script = next(s for s in steps if s.get('id') == 'tests')['run']
        self.repo = tempfile.TemporaryDirectory()
        git = ['git', '-C', self.repo.name, '-c', 'user.name=t', '-c', 'user.email=t@t']
        subprocess.run(git[:3] + ['init', '-q'], check=True)
        subprocess.run(git + ['commit', '-q', '--allow-empty', '-m', 'main'], check=True)
        subprocess.run(git[:3] + ['update-ref', 'refs/remotes/origin/main', 'HEAD'], check=True)
        subprocess.run(git + ['commit', '-q', '--allow-empty', '-m', 'off main'], check=True)
        self.off_main = subprocess.run(git[:3] + ['rev-parse', 'HEAD'], check=True, capture_output=True,
                                       text=True).stdout.strip()
        subprocess.run(git[:3] + ['checkout', '-q', '--detach', 'origin/main'], check=True)

    def tearDown(self):
        self.repo.cleanup()

    def decide(self, rust='true', ref_type='tag', tag_tests='false', head=None):
        if head:
            subprocess.run(['git', '-C', self.repo.name, 'checkout', '-q', '--detach', head], check=True)
        with tempfile.NamedTemporaryFile('r') as output:
            env = {**os.environ, 'RUST': rust, 'REF_TYPE': ref_type, 'REF_NAME': 'v1.0.0',
                   'TAG_TESTS': tag_tests, 'GITHUB_OUTPUT': output.name}
            subprocess.run(['bash', '-c', self.script], cwd=self.repo.name, env=env, check=True,
                           capture_output=True)
            return output.read().strip()

    def test_tag_on_main_skips_rust(self):
        self.assertEqual(self.decide(), 'tests=false')

    def test_tag_off_main_runs_rust(self):
        self.assertEqual(self.decide(head=self.off_main), 'tests=true')

    def test_tag_tests_input_runs_rust(self):
        self.assertEqual(self.decide(tag_tests='true'), 'tests=true')

    def test_branch_push_and_pull_request_run_rust(self):
        self.assertEqual(self.decide(ref_type='branch'), 'tests=true')
        self.assertEqual(self.decide(ref_type=''), 'tests=true')

    def test_no_rust_change_never_runs_rust(self):
        self.assertEqual(self.decide(rust='false', ref_type='branch'), 'tests=false')

    def test_rust_follows_tests_and_image_follows_changes(self):
        self.assertEqual(self.jobs['rust']['if'], "needs.changes.outputs.tests == 'true'")
        self.assertEqual(self.jobs['image']['if'], "needs.changes.outputs.rust == 'true' && inputs.image")
        self.assertEqual(self.jobs['changes']['steps'][0]['with']['fetch-depth'], 0)

    def test_wiring_checks_run_in_the_rust_job(self):
        self.assertNotIn('wiring', self.jobs)
        names = [s.get('id') or s.get('name') for s in self.jobs['rust']['steps']]
        self.assertLess(names.index('sql-guard'), names.index('Validate test budget'))
        self.assertIn('No self-registration (spec p1/01, C5)', names)


if __name__ == '__main__':
    unittest.main()
