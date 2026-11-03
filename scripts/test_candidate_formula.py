"""Formula producer attempt/source/hash binding and committed SDK asset comparison."""
import copy
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import candidate_formula as f
from distribution import Problem
from test_candidate_artifacts import zip_bytes
from test_candidate_ci import COMMIT, LOG


def bundle():
    files = {name: ('generated ' + name).encode() for name in f.CODE}
    files['core_formula_wasm_bg.wasm'] = b'\x00asm\x01\0\0\0fixture'
    manifest = {'sourceCommit': COMMIT, 'engineVersion': '1.0.0', 'tzdbVersion': '2026e',
                'rustc': 'rustc 1.99.1 (fixture)', 'wasmBindgen': 'wasm-bindgen 0.2.130',
                'files': {name: hashlib.sha256(body).hexdigest() for name, body in files.items()},
                'wasmBytes': len(files['core_formula_wasm_bg.wasm']), 'totalVectors': 365}
    report = {'passed': True, 'failureCount': 0, 'diagnostics': [], 'files': [
        {'file': name, 'total': count, 'passed': count} for name, count in [
            ('java-unit.vectors.json', 44), ('probes.vectors.json', 91),
            ('shared-parity.vectors.json', 92), ('ts-unit.vectors.json', 138)]]}
    files.update({'manifest.json': json.dumps(manifest).encode(), 'conformance.json': json.dumps(report).encode(),
                  'package.json': b'{"type":"module","private":true}'})
    return files


class Actions:
    repo = f.REPOSITORY

    def __init__(self):
        self.run = {'id': 123, 'run_attempt': 2, 'repository': {'id': 7, 'full_name': self.repo},
                    'head_repository': {'id': 7, 'full_name': self.repo}, 'event': 'push',
                    'head_branch': 'main', 'head_sha': COMMIT, 'status': 'completed',
                    'conclusion': 'success', 'path': '.github/workflows/formula-wasm.yml'}
        self.jobs = [{'id': 44, 'run_id': 123, 'run_attempt': 2, 'name': 'Exact WASM conformance',
                      'status': 'completed', 'conclusion': 'success',
                      'started_at': '2026-11-03T08:00:00Z', 'completed_at': '2026-11-03T08:02:00Z'}]
        self.artifact = {'id': 55, 'expired': False, 'name': f'formula-wasm-{COMMIT}',
                         'size_in_bytes': 1000, 'created_at': '2026-11-03T08:01:30Z',
                         'workflow_run': {'id': 123, 'head_sha': COMMIT, 'head_branch': 'main',
                                          'repository_id': 7, 'head_repository_id': 7}}
        self.files = bundle()
        self.log = LOG
        self.history = []
        self.downloads = 0
        self.source_ci = True

    def verify(self, commit, checks):
        if not self.source_ci:
            raise Problem('native source CI unavailable')
        if commit != COMMIT or checks != {'ci / Rust'}:
            raise AssertionError((commit, checks))
        return {'commit': commit, 'runId': 321}

    def main_history(self, commit):
        self.history.append(commit)

    def pages(self, path, key):
        if path == 'actions/runs/123/attempts/2/jobs' and key == 'jobs':
            return self.jobs
        if path == 'actions/runs/123/artifacts' and key == 'artifacts':
            return [self.artifact]
        raise AssertionError(path)

    def get(self, path, **kwargs):
        if path == 'actions/runs/123':
            return self.run
        if path == 'actions/jobs/44/logs':
            return self.log
        if path == 'actions/artifacts/55/zip':
            self.downloads += 1
            return zip_bytes(self.files.items())
        raise AssertionError(path)


class FormulaTest(unittest.TestCase):
    def test_trusted_main_attempt_reads_exact_artifact_and_matches_sdk_bytes(self):
        actions = Actions()
        files, proof = f.read(actions, COMMIT, 123, 55)
        self.assertEqual(actions.history, [COMMIT])
        self.assertEqual(proof['runAttempt'], 2)
        self.assertEqual(proof['totalVectors'], 365)
        sdk = {name: files[name] for name in f.SDK_FILES}
        self.assertEqual(f.compare_sdk(files, sdk, COMMIT, 'b'*40)['sdkCommit'], 'b'*40)

    def test_pr_other_workflow_wrong_source_or_incomplete_run_cannot_supply_main_proof(self):
        for key, value in [('event', 'pull_request'), ('path', '.github/workflows/ci.yml'),
                           ('head_branch', 'feature/formula'), ('head_sha', 'b'*40),
                           ('status', 'in_progress'), ('conclusion', 'failure'), ('run_attempt', True)]:
            with self.subTest(key=key):
                actions = Actions()
                actions.run[key] = value
                with self.assertRaises(Problem):
                    f.read(actions, COMMIT, 123, 55)
                self.assertEqual(actions.downloads, 0)

    def test_failed_skipped_wrong_attempt_or_duplicate_conformance_jobs_are_refused(self):
        for change in ('failure', 'skipped', 'old-attempt', 'duplicate', 'pending'):
            with self.subTest(change=change):
                actions = Actions()
                if change in ('failure', 'skipped'):
                    actions.jobs[0]['conclusion'] = change
                elif change == 'old-attempt':
                    actions.jobs[0]['run_attempt'] = 1
                elif change == 'duplicate':
                    actions.jobs.append(copy.deepcopy(actions.jobs[0]))
                else:
                    actions.jobs[0]['status'] = 'in_progress'
                with self.assertRaises(Problem):
                    f.read(actions, COMMIT, 123, 55)
                self.assertEqual(actions.downloads, 0)

    def test_formula_success_cannot_replace_unavailable_native_main_source_ci(self):
        actions = Actions()
        actions.source_ci = False
        with self.assertRaisesRegex(Problem, 'native source CI'):
            f.read(actions, COMMIT, 123, 55)
        self.assertEqual(actions.downloads, 0)

    def test_missing_or_wrong_actual_checkout_is_not_replaced_by_head_metadata(self):
        for log in ('', LOG.replace(COMMIT, 'b'*40)):
            actions = Actions()
            actions.log = log
            with self.assertRaises(Problem):
                f.read(actions, COMMIT, 123, 55)
            self.assertEqual(actions.downloads, 0)

    def test_old_attempt_expired_or_wrong_source_artifact_is_refused_before_download(self):
        for change in ('before-job', 'after-job', 'no-timezone', 'expired', 'wrong-origin', 'wrong-name'):
            with self.subTest(change=change):
                actions = Actions()
                if change == 'before-job':
                    actions.artifact['created_at'] = '2026-11-03T07:59:59Z'
                elif change == 'after-job':
                    actions.artifact['created_at'] = '2026-11-03T08:02:01Z'
                elif change == 'no-timezone':
                    actions.artifact['created_at'] = '2026-11-03T08:01:30'
                elif change == 'expired':
                    actions.artifact['expired'] = True
                elif change == 'wrong-origin':
                    actions.artifact['workflow_run']['head_sha'] = 'b'*40
                else:
                    actions.artifact['name'] = 'formula-wasm-other'
                with self.assertRaises(Problem):
                    f.read(actions, COMMIT, 123, 55)
                self.assertEqual(actions.downloads, 0)

    def test_source_version_hash_and_corpus_failures_cannot_be_reported_as_conformance(self):
        for change in ('source', 'hash', 'tzdb', 'count', 'partial', 'duplicate', 'failed', 'diagnostic', 'missing'):
            with self.subTest(change=change):
                files = bundle()
                manifest = json.loads(files['manifest.json'])
                report = json.loads(files['conformance.json'])
                if change == 'source': manifest['sourceCommit'] = 'b'*40
                elif change == 'hash': files['core_formula_wasm.js'] += b'changed after test'
                elif change == 'tzdb': manifest['tzdbVersion'] = 'other'
                elif change == 'count': manifest['totalVectors'] = 1
                elif change == 'partial': report['files'][0]['passed'] = 43
                elif change == 'duplicate': report['files'][1] = report['files'][0]
                elif change == 'failed': report['passed'] = False
                elif change == 'diagnostic': report['diagnostics'] = ['failure']
                else: del files['core_formula_wasm.d.ts']
                files['manifest.json'] = json.dumps(manifest).encode()
                files['conformance.json'] = json.dumps(report).encode()
                with self.assertRaises(Problem): f.verify_bundle(files, COMMIT)

    def test_duplicate_json_keys_and_replaced_sdk_code_or_proof_are_rejected(self):
        files = bundle()
        files['package.json'] = b'{"type":"other","type":"module","private":true}'
        with self.assertRaises(Problem): f.verify_bundle(files, COMMIT)
        files = bundle()
        for name in f.SDK_FILES:
            sdk = {key: files[key] for key in f.SDK_FILES}
            sdk[name] += b'altered'
            with self.assertRaises(Problem): f.compare_sdk(files, sdk, COMMIT, 'b'*40)


class CommittedSdkTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.git('init', '-q')
        self.git('remote', 'add', 'origin', 'https://github.com/kelta-io/kn-sdk-web.git')
        self.directory = self.root / 'packages/formula/wasm'
        self.directory.mkdir(parents=True)
        self.files = {name: value for name, value in bundle().items() if name in f.SDK_FILES}
        for name, value in self.files.items(): (self.directory / name).write_bytes(value)
        self.commit()

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.root), *args], stderr=subprocess.DEVNULL).decode().strip()

    def commit(self):
        self.git('add', '.')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
        self.sha = self.git('rev-parse', 'HEAD')

    def test_clean_exact_sdk_commit_reads_the_actual_git_blobs(self):
        self.assertEqual(f.read_sdk(self.root, self.sha), self.files)

    def test_dirty_wrong_repo_wrong_commit_or_symlink_cannot_supply_committed_assets(self):
        with self.assertRaises(Problem): f.read_sdk(self.root, 'b'*40)
        self.git('remote', 'set-url', 'origin', 'https://github.com/other/repo.git')
        with self.assertRaises(Problem): f.read_sdk(self.root, self.sha)
        self.git('remote', 'set-url', 'origin', 'https://github.com/kelta-io/kn-sdk-web.git')
        target = self.directory / 'core_formula_wasm.js'
        target.write_bytes(b'uncommitted override')
        with self.assertRaises(Problem): f.read_sdk(self.root, self.sha)
        target.unlink()
        target.symlink_to('manifest.json')
        self.commit()
        with self.assertRaises(Problem): f.read_sdk(self.root, self.sha)
