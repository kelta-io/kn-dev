import io
import json
import unittest
import zipfile

import candidate_artifacts as c
from distribution import Problem
from test_candidate_ci import COMMIT, LOG, REPO


def zip_bytes(files):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, 'w') as archive:
        for name, body in files:
            archive.writestr(name, body)
    return buffer.getvalue()


class Actions:
    repo = REPO

    def __init__(self):
        self.run = {'id': 123, 'run_attempt': 2, 'repository': {'full_name': REPO},
                    'head_repository': {'full_name': REPO}, 'head_branch': 'main',
                    'head_sha': COMMIT, 'event': 'workflow_dispatch', 'status': 'completed',
                    'conclusion': 'success', 'path': '.github/workflows/node-candidate.yml'}
        self.jobs = [{'id': 44, 'name': 'candidate', 'status': 'completed', 'conclusion': 'success'}]
        self.artifact = {'id': 55, 'expired': False, 'name': f'sdk-node-{COMMIT}-123-2', 'size_in_bytes': 1000}
        self.files = [('source-ci-proof.json', json.dumps({'repository': REPO, 'commit': COMMIT})),
                      ('node-proof.json', '{}'), ('sdk-node.tgz', b'archive')]
        self.log = LOG
        self.history = []
        self.downloads = 0

    def main_history(self, commit):
        self.history.append(commit)

    def get(self, path, **kwargs):
        if path == 'actions/runs/123':
            return self.run
        if path == 'actions/jobs/44/logs':
            return self.log
        if path == 'actions/artifacts/55/zip':
            self.downloads += 1
            return zip_bytes(self.files)
        raise AssertionError(path)

    def pages(self, path, key):
        return self.jobs if key == 'jobs' else [self.artifact]


class ArtifactTest(unittest.TestCase):
    def test_rust_reusable_caller_requires_its_exact_nested_job_name(self):
        actions = Actions()
        actions.repo = 'kelta-io/kn-core'
        actions.run['repository']['full_name'] = actions.repo
        actions.run['head_repository']['full_name'] = actions.repo
        actions.run['path'] = '.github/workflows/source-candidate.yml'
        actions.jobs[0]['name'] = 'candidate / candidate'
        actions.artifact['name'] = f'image-candidate-{COMMIT}-123-2'
        actions.files = [('source-ci-proof.json', json.dumps({'repository': actions.repo, 'commit': COMMIT})),
                         ('image-proof.json', '{}'), ('metadata/cargo-metadata.json', '{}')]
        self.assertIn('image-proof.json', c.Artifacts(actions).read('rust', COMMIT, 123, 55))
        actions.jobs[0]['name'] = 'unrelated / candidate'
        with self.assertRaises(Problem):
            c.Artifacts(actions).read('rust', COMMIT, 123, 55)

    def test_manual_publisher_exact_checkout_and_current_attempt_evidence(self):
        actions = Actions()
        files = c.Artifacts(actions).read('node', COMMIT, 123, 55)
        self.assertEqual(files['sdk-node.tgz'], b'archive')
        self.assertEqual(actions.history, [COMMIT])

    def test_workflow_implementation_and_selected_older_source_both_need_ancestry(self):
        actions = Actions()
        actions.run['head_sha'] = 'b' * 40
        c.Artifacts(actions).read('node', COMMIT, 123, 55)
        self.assertEqual(actions.history, ['b' * 40, COMMIT])

    def test_untrusted_failed_or_wrong_workflow_run_never_downloads(self):
        for key, value in [('event', 'pull_request'), ('head_branch', 'feature'),
                           ('conclusion', 'failure'), ('status', 'in_progress'),
                           ('path', '.github/workflows/docs.yml')]:
            actions = Actions()
            actions.run[key] = value
            with self.subTest(key=key), self.assertRaises(Problem):
                c.Artifacts(actions).read('node', COMMIT, 123, 55)
            self.assertEqual(actions.downloads, 0)

    def test_skipped_job_or_wrong_actual_checkout_is_not_publisher_evidence(self):
        for skipped in (True, False):
            actions = Actions()
            if skipped:
                actions.jobs[0]['conclusion'] = 'skipped'
            else:
                actions.log = LOG.replace(COMMIT, 'b' * 40)
            with self.assertRaises(Problem):
                c.Artifacts(actions).read('node', COMMIT, 123, 55)
            self.assertEqual(actions.downloads, 0)

    def test_expired_wrong_attempt_or_wrong_id_never_downloads(self):
        for key, value in [('expired', True), ('name', f'sdk-node-{COMMIT}-123-1'),
                           ('id', 99), ('size_in_bytes', c.MAX_ZIP + 1)]:
            actions = Actions()
            actions.artifact[key] = value
            with self.subTest(key=key), self.assertRaises(Problem):
                c.Artifacts(actions).read('node', COMMIT, 123, 55)
            self.assertEqual(actions.downloads, 0)

    def test_uploaded_source_proof_must_match(self):
        actions = Actions()
        actions.files[0] = ('source-ci-proof.json', json.dumps({'repository': REPO, 'commit': 'b' * 40}))
        with self.assertRaisesRegex(Problem, 'source proof differs'):
            c.Artifacts(actions).read('node', COMMIT, 123, 55)

    def test_zip_paths_duplicates_unexpected_and_missing_files_are_rejected(self):
        required = {'proof.json'}
        for files in [[('../proof.json', '{}')], [('proof.json', '{}'), ('proof.json', '{}')],
                      [('extra.json', '{}')], []]:
            with self.subTest(files=files), self.assertRaises(Problem):
                c.unpack(zip_bytes(files), required)

    def test_zip_links_and_oversized_proof_are_rejected(self):
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, 'w') as archive:
            info = zipfile.ZipInfo('proof.json')
            info.external_attr = 0o120777 << 16
            archive.writestr(info, 'target')
        with self.assertRaisesRegex(Problem, 'links'):
            c.unpack(buffer.getvalue(), {'proof.json'})
        with self.assertRaisesRegex(Problem, 'proof exceeds'):
            c.unpack(zip_bytes([('proof.json', ' ' * (256 * 1024 + 1))]), {'proof.json'})


if __name__ == '__main__':
    unittest.main()
