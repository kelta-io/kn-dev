"""Execute the official workflow's plan job before credentials or stack work (spec p3/16 C3, C5, C6),
and release.yml's Phase 9 pair (spec p9/14 R37)."""
import hashlib
import json
import os
import sys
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

    def plan(self, phase='1', distribution='distribution.yaml', runs='', groups='', reuse_target=''):
        output = self.root / 'github-output'
        output.write_text('')
        result = subprocess.run(['bash', '-c', self.script], cwd=self.root,
                                env={**os.environ, 'KN_GATE_PHASE_INPUT': phase, 'KN_GATE_DISTRIBUTION': distribution,
                                     'KN_GATE_RUNS_INPUT': runs, 'KN_GATE_GROUPS_INPUT': groups,
                                     'REUSE_TARGET': reuse_target, 'GITHUB_OUTPUT': str(output)},
                                capture_output=True, text=True)
        outputs = dict(line.split('=', 1) for line in output.read_text().splitlines() if '=' in line)
        return result, outputs

    def test_phase_one_default_stays_available(self):
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs, {'phase': '1', 'run': '270', 'job': '315', 'out': 'out', 'runs': '1',
                                   'groups': '', 'grouped': '0', 'topologies': '["all-in-one", "split"]'})

    def test_the_split_fixture_binding_selects_only_the_authorized_phase_five_pair(self):
        self.track('acceptance/gate/p5.yaml', LIST.format(phase=5, run=300))
        subprocess.run(['git', '-c', 'user.name=Gate test', '-c', 'user.email=gate@example.invalid',
                        'commit', '-qm', 'test checkout'], cwd=self.root, check=True)
        target = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=self.root, text=True).strip()
        result, outputs = self.plan('5', runs='2', reuse_target=target)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(outputs['topologies']), ['split'])
        self.assertEqual(outputs['runs'], '2')
        for phase, runs, ref in [('5', '1', target), ('1', '2', target), ('5', '2', 'f' * 40)]:
            with self.subTest(phase=phase, runs=runs, ref=ref):
                result, _ = self.plan(phase, runs=runs, reuse_target=ref)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('split fixture evidence', result.stderr)

    def test_groups_are_checked_against_the_list(self):
        # Spec p6/11 C4: `groups` names groups of a grouped list; an ungrouped list refuses any.
        result, _ = self.plan(groups='core')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('has no gate groups', result.stderr)
        self.track('acceptance/gate/p6.yaml', LIST.format(phase=6, run=240)
                   + 'groups:\n  core: { slices: [p6/01], needs: [], why: core }\n'
                   + '  api: { slices: [p6/02], needs: [core], why: api }\n')
        result, outputs = self.plan('6')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((outputs['groups'], outputs['grouped']), ('', '1'), 'a push runs every group')
        result, outputs = self.plan('6', groups='api, core')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs['groups'], 'api,core')
        for bad, message in (('gone', 'gone'), ('Api', 'comma-separated')):
            with self.subTest(groups=bad):
                result, _ = self.plan('6', groups=bad)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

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

    def test_a_push_runs_the_distributions_phase(self):
        (self.root / 'scripts').mkdir()
        for name in ('distribution.py', 'oci_verify.py'):
            shutil.copy(ROOT / 'scripts' / name, self.root / 'scripts' / name)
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
        result, outputs = self.plan('3', runs='2')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((outputs['run'], outputs['job'], outputs['runs']), ('400', str(2 * 400 + 45), '2'))
        result, outputs = self.plan('3')
        self.assertEqual((outputs['job'], outputs['runs']), (str(400 + 45), '1'), 'no input (a push): one run')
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

    def test_untracked_missing_and_unsafe_distributions_fail(self):
        (self.root / 'other').mkdir()
        (self.root / 'other/untracked.yaml').write_text('fixture\n')
        for path in ('other/untracked.yaml', 'other/missing.yaml',
                     'other/../distribution.yaml', '/tmp/distribution.yaml', 'other.yaml'):
            with self.subTest(path=path):
                self.assertNotEqual(self.plan(distribution=path)[0].returncode, 0)

    def test_symlink_and_invalid_phase_fail(self):
        (self.root / 'other').mkdir()
        (self.root / 'other/link.yaml').symlink_to('../distribution.yaml')
        subprocess.run(['git', 'add', 'other/link.yaml'], cwd=self.root, check=True)
        self.assertNotEqual(self.plan(distribution='other/link.yaml')[0].returncode, 0)
        for phase in ('0', '3', '../1', '1 ', '01'):
            with self.subTest(phase=phase):
                self.assertNotEqual(self.plan(phase)[0].returncode, 0)



class GateReportCheckoutTest(unittest.TestCase):
    """The report job's merge checks platform.commit against this checkout's history (run 46718814366)."""

    def test_report_and_topology_check_out_the_whole_history(self):
        jobs = yaml.safe_load((ROOT / '.github/workflows/gate.yml').read_text())['jobs']
        for name in ('topology', 'report'):
            checkout = next(s for s in jobs[name]['steps'] if str(s.get('uses', '')).startswith('actions/checkout@'))
            self.assertEqual(checkout.get('with', {}).get('fetch-depth'), 0, name)

# A stand-in for gh (spec p9/14 R37): `run list`, `api .../artifacts` and `run download` read FAKE_GH,
# {"runs": [id, ...], "artifacts": {id: {name: gate result or null}}}; `pr create` records its call.
FAKE_GH = """#!/usr/bin/env python3
import json, os, sys
fake = json.load(open(os.environ["FAKE_GH"]))
args = sys.argv[1:]
with open(os.environ["FAKE_GH"] + ".calls", "a") as calls:
    calls.write(" ".join(args) + "\\n")
if args[:2] == ["run", "list"]:
    print("\\n".join(str(i) for i in fake["runs"]))
elif args[0] == "api":
    run = args[[a for a in args if a.startswith("repos/")] and args.index([a for a in args if a.startswith("repos/")][0])].split("/")[-2]
    for name in fake["artifacts"].get(run, {}):
        print(name)
elif args[:2] == ["run", "download"]:
    run, name, out = args[2], args[args.index("-n") + 1], args[args.index("-D") + 1]
    result = fake["artifacts"].get(run, {}).get(name)
    os.makedirs(os.path.join(out, "report"), exist_ok=True)
    if result is not None:
        json.dump(result, open(os.path.join(out, "report", "gate.json"), "w"))
elif args[:2] == ["pr", "create"]:
    pass
else:
    sys.exit("fake gh: unexpected " + " ".join(args))
"""

# A stand-in for python in the PR step: distribution.py's pin writes platform.version; isolation.py's
# generate writes the release report, naming the result it read; anything else is the real one.
FAKE_PYTHON = """#!/bin/sh
case "$1" in
  scripts/distribution.py) printf 'version: %s\\n' "$VERSION" >> distribution.yaml ;;
  inventory/gen/isolation.py)
    [ "$2 $3" = "generate --release" ] || exit 9
    printf '# report of %s\\n' "$(cat "reports/releases/$4/p9-gate.json")" > "reports/releases/$4/org-tree-isolation.md" ;;
  *) exec "$REAL_PYTHON" "$@" ;;
esac
"""

DISTRIBUTION = 'schema: 2\nphase: 9\nname: phase-9\nplatform: { commit: ' + 'a' * 40 + ' }\n'


class ReleasePhase9PairTest(unittest.TestCase):
    """Spec p9/14 R37, C14: release.yml's Phase 9 pair and its release PR."""

    def setUp(self):
        workflow = yaml.safe_load((ROOT / '.github/workflows/release.yml').read_text())
        self.steps = workflow['jobs']['release']['steps']
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.bin = self.base / 'bin'
        self.bin.mkdir()
        (self.bin / 'gh').write_text(FAKE_GH)
        (self.bin / 'gh').chmod(0o755)
        self.runner = self.base / 'runner'
        self.runner.mkdir()
        # origin: a bare repository whose main holds distribution.yaml (and, after the exit, p9-gate.json).
        self.origin = self.base / 'origin.git'
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(self.origin)], check=True)
        self.root = self.base / 'kn-dev'
        subprocess.run(['git', 'clone', '-q', str(self.origin), str(self.root)], check=True, capture_output=True)
        self.git('checkout', '-q', '-b', 'main')
        self.commit_file('distribution.yaml', DISTRIBUTION)
        self.want = hashlib.sha256(DISTRIBUTION.encode()).hexdigest()

    def git(self, *args):
        return subprocess.run(['git', '-C', str(self.root), '-c', 'user.name=t', '-c', 'user.email=t@example.invalid', *args],
                              check=True, capture_output=True, text=True).stdout.strip()

    def commit_file(self, path, text):
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(text)
        self.git('add', path)
        self.git('commit', '-q', '-m', f'add {path}')
        self.git('push', '-q', 'origin', 'main')
        self.commit = self.git('rev-parse', 'HEAD')

    def exit_phase_9(self):
        self.commit_file('reports/p9-gate.json', '{"phase": 9, "passed": true}\n')

    def result(self, **change):
        gate = {'schema': 1, 'kind': 'gate', 'phase': 9, 'passed': True, 'reasons': [],
                'distribution': {'name': 'phase-9', 'sha256': self.want}, 'commits': {'knDev': 'c' * 40}, 'runs': []}
        gate.update(change)
        return gate

    def step(self, name=None, id=None):
        return next(s for s in self.steps if (id and s.get('id') == id) or (name and s.get('name') == name))

    def env(self, fake):
        (self.base / 'fake.json').write_text(json.dumps(fake))
        output = self.runner / 'output'
        output.write_text('')
        return {**os.environ, 'PATH': f'{self.bin}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ["PATH"]}',
                'FAKE_GH': str(self.base / 'fake.json'), 'GITHUB_OUTPUT': str(output), 'GITHUB_REPOSITORY': 'example/kn-dev',
                'GITHUB_STEP_SUMMARY': str(self.runner / 'summary'), 'RUNNER_TEMP': str(self.runner),
                'COMMIT': self.commit, 'GH_TOKEN': 'unused', 'GITHUB_RUN_ID': '1'}

    def pair(self, fake):
        env = self.env(fake)
        result = subprocess.run(['bash', '-c', self.step(id='p9')['run']], cwd=self.root, env=env,
                                capture_output=True, text=True)
        outputs = dict(line.split('=', 1) for line in Path(env['GITHUB_OUTPUT']).read_text().splitlines() if '=' in line)
        return result, outputs

    def test_release_refuses_a_commit_without_a_passing_phase_9_pair_once_p9_gate_json_exists(self):
        self.exit_phase_9()
        for fake in (
            {'runs': [], 'artifacts': {}},
            {'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': self.result(passed=False)}}},
            {'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': self.result(phase=8)}}},
            {'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': self.result(group={'name': 'x'})}}},
            # A topology's artifact, or another run's, is not the pair's report.
            {'runs': [7], 'artifacts': {'7': {'p9-gate-7-1-split': self.result(), 'p9-gate-8-1': self.result()}}},
            {'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': None}}},
        ):
            with self.subTest(fake=fake):
                result, outputs = self.pair(fake)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('has no passing Phase 9 pair', result.stdout + result.stderr)
                self.assertNotIn('required', outputs)
        # A passing pair, even after a failed attempt of the same run, is taken.
        result, outputs = self.pair({'runs': [7, 9], 'artifacts': {
            '7': {'p9-gate-7-1': self.result()},
            '9': {'p9-gate-9-1': self.result(passed=False), 'p9-gate-9-2': self.result()},
        }})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs, {'required': '1'})
        self.assertIn('run 9, artifact p9-gate-9-2', (self.runner / 'summary').read_text())
        self.assertEqual(json.loads((self.runner / 'p9-gate.json').read_text()), self.result())
        # Only workflow_dispatch runs of gate.yml on the commit are asked for.
        calls = (self.base / 'fake.json.calls').read_text()
        self.assertIn(f'run list --repo example/kn-dev --workflow gate.yml --commit {self.commit} --event workflow_dispatch', calls)
        # The check runs before any tag is made.
        names = [s.get('id') or s.get('name') for s in self.steps]
        self.assertLess(names.index('p9'), names.index('Tag every image :platform-v<version>'))
        self.assertLess(names.index('p9'), names.index('Tag platform/v<version>'))

    def test_the_pair_must_carry_the_commits_distribution_sha256(self):
        self.exit_phase_9()
        other = self.result(distribution={'name': 'phase-9', 'sha256': 'f' * 64})
        result, _ = self.pair({'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': other}}})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f'distribution.yaml sha256 {self.want}', result.stdout + result.stderr)
        result, outputs = self.pair({'runs': [7], 'artifacts': {'7': {'p9-gate-7-1': self.result()}}})
        self.assertEqual((result.returncode, outputs), (0, {'required': '1'}), result.stderr)

    def test_before_phase_9s_exit_the_rule_does_not_apply(self):
        result, outputs = self.pair({'runs': [], 'artifacts': {}})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs, {'required': '0'})
        self.assertFalse((self.base / 'fake.json.calls').exists(), 'no gate run is looked up')

    def open_pr(self, required):
        (self.bin / 'python').write_text(FAKE_PYTHON)
        (self.bin / 'python').chmod(0o755)
        env = {**self.env({'runs': [], 'artifacts': {}}), 'VERSION': '2027.1.1', 'PLATFORM': 'a' * 40,
               'P9_REQUIRED': required, 'REAL_PYTHON': sys.executable, 'GIT_AUTHOR_NAME': 't',
               'GIT_AUTHOR_EMAIL': 't@example.invalid', 'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@example.invalid'}
        self.git('fetch', '-q', 'origin')
        step = self.step(name='Open the PR that writes platform.version')
        self.assertEqual(step['env']['P9_REQUIRED'], '${{ steps.p9.outputs.required }}')
        return subprocess.run(['bash', '-c', step['run']], cwd=self.root, env=env, capture_output=True, text=True)

    def test_the_release_pr_commits_the_pairs_result_and_report_under_reports_releases_version(self):
        self.exit_phase_9()
        (self.runner / 'p9-gate.json').write_text('{"the": "pair"}\n')
        result = self.open_pr('1')
        self.assertEqual(result.returncode, 0, result.stderr)
        files = self.git('show', '--name-only', '--format=', 'HEAD').splitlines()
        self.assertEqual(sorted(files), ['distribution.yaml', 'reports/releases/2027.1.1/org-tree-isolation.md',
                                         'reports/releases/2027.1.1/p9-gate.json'])
        self.assertEqual(self.git('show', 'HEAD:reports/releases/2027.1.1/p9-gate.json'), '{"the": "pair"}')
        self.assertEqual(self.git('show', 'HEAD:reports/releases/2027.1.1/org-tree-isolation.md'), '# report of {"the": "pair"}')
        # The exit's evidence is not touched.
        self.assertNotIn('reports/p9-gate.json', files)
        self.assertEqual(self.git('ls-remote', '--heads', 'origin', 'chore/platform-v2027.1.1').split()[1],
                         'refs/heads/chore/platform-v2027.1.1')

    def test_before_the_exit_the_release_pr_holds_distribution_yaml_only(self):
        result = self.open_pr('0')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git('show', '--name-only', '--format=', 'HEAD').splitlines(), ['distribution.yaml'])


if __name__ == '__main__':
    unittest.main()

    def test_a_push_runs_one_diagnostic_and_a_dispatch_the_pair(self):
        """Spec p5/23 Q1: a push to distribution.yaml runs one run per topology; a dispatch takes
        `runs`, default 2, the pair a passing gate needs."""
        runs = self.workflow[True]['workflow_dispatch']['inputs']['runs']
        self.assertEqual((runs['type'], runs['options'], runs['default']), ('choice', ['2', '1'], '2'))
        self.assertEqual(self.workflow['jobs']['plan']['steps'][-1]['env']['KN_GATE_RUNS_INPUT'], '${{ inputs.runs }}')
        self.assertEqual(self.workflow['jobs']['plan']['outputs']['runs'], '${{ steps.plan.outputs.runs }}')
        steps = {step.get('name'): step for step in self.workflow['jobs']['topology']['steps']}
        self.assertNotIn('if', steps['Run 1'])
        self.assertEqual(steps['Run 2']['if'], "needs.plan.outputs.runs == '2'")
        for bad in ('0', '3', 'two'):
            with self.subTest(runs=bad):
                result, _ = self.plan('1', runs=bad)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('runs must be 1 or 2', result.stderr)
