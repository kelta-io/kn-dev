"""Run the publisher's actual guard/preflight before any Docker or package mutation."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import yaml


class PublishTest(unittest.TestCase):
    def setUp(self):
        action = Path(__file__).resolve().parents[1] / '.github/actions/publish-candidate/action.yml'
        self.script = yaml.safe_load(action.read_text())['runs']['steps'][0]['run']
        self.preflight = self.script.split("<<'PY'\n", 1)[1].split('\nPY\n', 1)[0]
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.source = self.root / 'source'
        self.source.mkdir()
        (self.source / 'Cargo.lock').write_text('version=4\n')
        self.git('init', '-q')
        self.git('add', '.')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
        self.commit = self.git('rev-parse', 'HEAD').strip()
        self.proof = self.root / 'proof.json'
        self.data = {'repository': 'kelta-io/kn-fixture', 'commit': self.commit,
                     'main_history': {'merge_base': self.commit, 'status': 'identical'},
                     'jobs': [{'name': 'ci / Rust', 'checkoutCommit': self.commit}]}
        self.env = {**os.environ, 'SOURCE_COMMIT': self.commit, 'SOURCE_REPOSITORY': 'kelta-io/kn-fixture',
                    'IMAGE_NAME': 'kn-fixture', 'BUILD_CONTEXT': '.', 'SOURCE_PROOF': str(self.proof),
                    'SOURCE_RUNTIME': 'rust', 'PYTHONPATH': str(action.parents[3] / 'scripts')}

    def git(self, *args):
        return subprocess.check_output(['git', *args], cwd=self.source, text=True, stderr=subprocess.DEVNULL)

    def execute(self):
        self.proof.write_text(json.dumps(self.data))
        return subprocess.run([sys.executable, '-c', self.preflight], cwd=self.source,
                              env=self.env, capture_output=True, timeout=10)

    def dependency_check(self, name, body):
        directory = self.root / 'evidence/metadata'
        directory.mkdir(parents=True, exist_ok=True)
        (directory / name).write_text(body)
        self.env['CANDIDATE_EVIDENCE'] = str(directory.parent)
        script = self.script.split("<<'PY'\n")[2].split('\nPY\n', 1)[0]
        return subprocess.run([sys.executable, '-c', script], cwd=self.source,
                              env=self.env, capture_output=True, timeout=10)

    def commit_source(self):
        self.git('add', '-A')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture update')
        self.commit = self.git('rev-parse', 'HEAD').strip()
        self.env['SOURCE_COMMIT'] = self.commit
        self.data['commit'] = self.commit
        self.data['main_history']['merge_base'] = self.commit
        for job in self.data['jobs']:
            job['checkoutCommit'] = self.commit

    def web(self):
        (self.source / 'Cargo.lock').unlink()
        ref = 'git+ssh://git@github.com/kelta-io/kn-sdk-web.git#' + 'a' * 40 + '&path:/packages/sdk'
        (self.source / 'package.json').write_text(json.dumps({'dependencies': {'@kn/sdk': ref}}))
        self.lock = {'lockfileVersion': '9.0', 'importers': {'.': {'dependencies': {'@kn/sdk': {'specifier': ref, 'version': ref}}}},
                     'packages': {'@kn/sdk@' + ref: {'resolution': {'type': 'git', 'repo': 'git@github.com:kelta-io/kn-sdk-web.git', 'commit': 'a' * 40, 'path': '/packages/sdk'}}}}
        (self.source / 'pnpm-lock.yaml').write_text(yaml.safe_dump(self.lock))
        self.data['jobs'] = [{'name': 'ci / TypeScript'}]
        self.env['SOURCE_RUNTIME'] = 'typescript'
        self.commit_source()

    def test_clean_source_and_matching_verified_proof_pass_preflight(self):
        result = self.execute()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_web_uses_frozen_git_lock_without_requiring_cargo(self):
        self.web()
        result = self.execute()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_committed_stale_web_resolution_cannot_build(self):
        self.web()
        self.lock['importers']['.']['dependencies']['@kn/sdk']['version'] = self.lock['importers']['.']['dependencies']['@kn/sdk']['version'].replace('a' * 40, 'b' * 40)
        (self.source / 'pnpm-lock.yaml').write_text(yaml.safe_dump(self.lock))
        self.commit_source()
        result = self.execute()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'version differs', result.stderr)

    def test_web_requires_matching_typescript_and_optional_browser_checkouts(self):
        self.web()
        self.data['jobs'][0]['name'] = 'ci / Rust'
        self.assertNotEqual(self.execute().returncode, 0)
        self.data['jobs'][0]['name'] = 'ci / TypeScript'
        self.env['SOURCE_RUNTIME'] = 'typescript-browser'
        self.assertNotEqual(self.execute().returncode, 0)
        self.data['jobs'].append({'name': 'ci / Browser', 'checkoutCommit': self.commit})
        self.assertEqual(self.execute().returncode, 0)

    def test_symlink_lock_and_unknown_runtime_are_rejected(self):
        self.env['SOURCE_RUNTIME'] = 'unknown'
        self.assertNotEqual(self.execute().returncode, 0)
        self.web()
        outside = self.root / 'outside.yaml'
        outside.write_text('must-not-be-read')
        (self.source / 'pnpm-lock.yaml').unlink()
        (self.source / 'pnpm-lock.yaml').symlink_to(outside)
        self.commit_source()
        result = self.execute()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'tracked regular build input required', result.stderr)

    def test_both_dependency_artifacts_are_validated_before_push(self):
        self.assertEqual(self.dependency_check('cargo-metadata.json', '{"packages":[]}').returncode, 0)
        self.web()
        lock = (self.source / 'pnpm-lock.yaml').read_text()
        self.assertEqual(self.dependency_check('pnpm-lock.yaml', lock).returncode, 0)
        result = self.dependency_check('pnpm-lock.yaml', 'wrong')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'published pnpm lock differs', result.stderr)

    def test_source_mutation_during_build_prevents_publication(self):
        (self.source / 'Cargo.lock').write_text('version=3\n')
        result = self.dependency_check('cargo-metadata.json', '{"packages":[]}')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'source changed during build', result.stderr)

    def test_wrong_source_or_missing_ancestry_and_jobs_cannot_build(self):
        for key, value in [('commit', 'a' * 40), ('repository', 'kelta-io/kn-other'),
                           ('main_history', {}), ('jobs', [])]:
            with self.subTest(key=key):
                old = self.data[key]
                self.data[key] = value
                self.assertNotEqual(self.execute().returncode, 0)
                self.data[key] = old

    def test_dirty_source_and_escaped_context_cannot_build(self):
        (self.source / 'untracked').write_text('dirty')
        self.assertNotEqual(self.execute().returncode, 0)
        (self.source / 'untracked').unlink()
        self.env['BUILD_CONTEXT'] = '..'
        self.assertNotEqual(self.execute().returncode, 0)

    def test_untrusted_callers_exit_before_python_or_docker(self):
        for ref, event in [('refs/heads/feature', 'workflow_dispatch'),
                           ('refs/heads/main', 'pull_request_target'),
                           ('refs/pull/1/merge', 'pull_request'), ('refs/tags/v1', 'push')]:
            with self.subTest(ref=ref, event=event):
                result = subprocess.run(['bash', '-c', self.script], cwd=self.source,
                                        env={'PATH': '', 'CALLER_REF': ref, 'CALLER_EVENT': event},
                                        executable='/bin/bash', capture_output=True, timeout=5)
                self.assertEqual(result.returncode, 1)


if __name__ == '__main__':
    unittest.main()
