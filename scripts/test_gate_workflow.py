"""Execute the official workflow's plan job before credentials or stack work (spec p3/16 C3, C5, C6)."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]

LIST = """schema: 1
phase: {phase}
timeouts:
  run: {run}
  job: 36000
"""


class GatePlanTest(unittest.TestCase):
    def setUp(self):
        self.workflow = yaml.safe_load((ROOT / '.github/workflows/gate.yml').read_text())
        steps = self.workflow['jobs']['plan']['steps']
        self.script = next(step for step in steps if step.get('id') == 'plan')['run']
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        subprocess.run(['git', 'init', '-q', self.tmp.name], check=True)
        self.track('distribution.yaml', 'name: phase-1\n')
        self.track('acceptance/gate/p1.yaml', LIST.format(phase=1, run=270))

    def track(self, path, text='fixture\n'):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)
        subprocess.run(['git', 'add', '--', path], cwd=self.root, check=True)

    def plan(self, phase='1', distribution='distribution.yaml'):
        output = self.root / 'github-output'
        output.write_text('')
        result = subprocess.run(['bash', '-c', self.script], cwd=self.root,
                                env={**os.environ, 'KN_GATE_PHASE_INPUT': phase, 'KN_GATE_DISTRIBUTION': distribution,
                                     'GITHUB_OUTPUT': str(output)},
                                capture_output=True, text=True)
        outputs = dict(line.split('=', 1) for line in output.read_text().splitlines() if '=' in line)
        return result, outputs

    def test_phase_one_default_stays_available(self):
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs, {'phase': '1', 'run': '270', 'job': '585', 'out': 'out', 'toolchain': 'false'})

    def test_any_committed_phase_is_accepted_and_an_uncommitted_one_refused(self):
        for phase in ('2', '3', '12'):
            with self.subTest(phase=phase):
                result, _ = self.plan(phase)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('complete checked gate list', result.stderr)
                (self.root / f'acceptance/gate/p{phase}.yaml').write_text(LIST.format(phase=phase, run=300))
                self.assertNotEqual(self.plan(phase)[0].returncode, 0, 'an untracked list is refused')
                self.track(f'acceptance/gate/p{phase}.yaml', LIST.format(phase=phase, run=300))
                result, outputs = self.plan(phase)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(outputs['phase'], phase)

    def test_the_upload_path_is_out_pn_from_phase_2(self):
        for phase in ('2', '3'):
            self.track(f'acceptance/gate/p{phase}.yaml', LIST.format(phase=phase, run=300))
            self.assertEqual(self.plan(phase)[1]['out'], f'out/p{phase}')
        self.assertEqual(self.plan('1')[1]['out'], 'out')
        upload = next(step for step in self.workflow['jobs']['topology']['steps'] if step.get('name') == 'Upload the runs')
        self.assertEqual(upload['with']['path'], '${{ needs.plan.outputs.out }}/${{ matrix.topology }}/')
        self.assertTrue(upload['with']['name'].startswith('p${{ needs.plan.outputs.phase }}-gate-'))

    def test_the_toolchain_step_runs_from_phase_2(self):
        for phase in ('2', '3'):
            self.track(f'acceptance/gate/p{phase}.yaml', LIST.format(phase=phase, run=300))
            self.assertEqual(self.plan(phase)[1]['toolchain'], 'true')
        self.assertEqual(self.plan('1')[1]['toolchain'], 'false')
        self.track('candidates/phase-2.yaml')
        self.assertEqual(self.plan('1', 'candidates/phase-2.yaml')[1]['toolchain'], 'true')
        toolchain = next(step for step in self.workflow['jobs']['topology']['steps']
                         if step.get('name') == 'Candidate metadata Rust toolchain')
        self.assertEqual(toolchain['if'], "needs.plan.outputs.toolchain == 'true'")

    def test_a_push_runs_the_distributions_phase(self):
        (self.root / 'scripts').mkdir()
        shutil.copy(ROOT / 'scripts/distribution.py', self.root / 'scripts/distribution.py')
        self.track('acceptance/gate/p3.yaml', LIST.format(phase=3, run=330))
        self.track('distribution.yaml', 'name: phase-3\nphase: 3\n')
        result, outputs = self.plan('')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs['phase'], '3')
        self.track('distribution.yaml', 'name: phase-1\n')
        self.assertEqual(self.plan('')[1]['phase'], '1', 'a file without phase is a Phase 1 release')
        self.assertEqual(self.workflow['jobs']['plan']['steps'][-1]['env']['KN_GATE_PHASE_INPUT'], '${{ inputs.phase }}')
        self.assertNotIn('KN_GATE_PHASE', self.workflow.get('env', {}), 'no workflow-level phase that ignores a push')

    def test_the_plan_jobs_budgets_come_from_the_list(self):
        self.track('acceptance/gate/p3.yaml', LIST.format(phase=3, run=400))
        result, outputs = self.plan('3')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((outputs['run'], outputs['job']), ('400', str(2 * 400 + 45)))
        topology = self.workflow['jobs']['topology']
        self.assertEqual(topology['needs'], 'plan')
        self.assertEqual(topology['timeout-minutes'], '${{ fromJSON(needs.plan.outputs.job) }}')
        for name in ('Run 1', 'Run 2'):
            step = next(step for step in topology['steps'] if step.get('name') == name)
            self.assertEqual(step['timeout-minutes'], '${{ fromJSON(needs.plan.outputs.run) }}')
        for run in ('0', '"270"', None):
            with self.subTest(run=run):
                text = 'schema: 1\nphase: 3\ntimeouts:\n  job: 1\n' + (f'  run: {run}\n' if run else '')
                self.track('acceptance/gate/p3.yaml', text)
                result, _ = self.plan('3')
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('no positive timeouts.run', result.stderr)

    def test_the_plan_job_holds_no_credential(self):
        plan = self.workflow['jobs']['plan']
        self.assertNotIn('secrets.', yaml.safe_dump(plan))
        self.assertEqual(self.workflow['jobs']['report']['needs'], ['plan', 'topology'])

    def test_untracked_missing_and_unsafe_candidates_fail(self):
        (self.root / 'candidates').mkdir()
        (self.root / 'candidates/untracked.yaml').write_text('fixture\n')
        for path in ('candidates/untracked.yaml', 'candidates/missing.yaml',
                     'candidates/../distribution.yaml', '/tmp/candidate.yaml', 'other.yaml'):
            with self.subTest(path=path):
                self.assertNotEqual(self.plan(distribution=path)[0].returncode, 0)

    def test_symlink_and_invalid_phase_fail(self):
        (self.root / 'candidates').mkdir()
        (self.root / 'candidates/link.yaml').symlink_to('../distribution.yaml')
        subprocess.run(['git', 'add', 'candidates/link.yaml'], cwd=self.root, check=True)
        self.assertNotEqual(self.plan(distribution='candidates/link.yaml')[0].returncode, 0)
        for phase in ('0', '3', '../1', '1 ', '01'):
            with self.subTest(phase=phase):
                self.assertNotEqual(self.plan(phase)[0].returncode, 0)


if __name__ == '__main__':
    unittest.main()
