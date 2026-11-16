"""The Node SDK bundle (spec ops/monorepo D9): built on the gate host from the checkout when the
SDK's inputs are the platform's, then revalidated before anything runs. No package is executed."""
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

import node_sdk_bundle as bundle
from distribution import Problem

PLATFORM = 'a' * 40
HEAD = 'b' * 40


def archive(commit=HEAD, dirty=False, private=True, extra=None):
    """An npm-pack-shaped archive: package/package.json and package/PROVENANCE.json."""
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode='w:gz') as tar:
        files = {'package/package.json': {'name': '@kn/sdk', 'private': private},
                 'package/PROVENANCE.json': {'repository': 'kelta-io/kn-sdk-web', 'commit': commit, 'dirty': dirty},
                 'package/dist/index.js': 'export {}'}
        files.update(extra or {})
        for name, body in files.items():
            data = (body if isinstance(body, str) else json.dumps(body)).encode()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


def distribution(commit=PLATFORM):
    return {'schema': 2, 'phase': 5, 'name': 'phase-5', 'platform': {'commit': commit},
            'images': {'kn': {'digest': 'sha256:' + '1' * 64, 'builtFrom': commit}}, 'modules': {},
            'infrastructure': {}, 'gate': {'playwright': 'mcr.microsoft.com/playwright:v1.64.1-noble@sha256:' + 'f' * 64}}


class Host:
    """The host's commands: git answers, pnpm builds, npm pack writes `packed`."""

    def __init__(self, packed=None, sdk_changed=False, ancestor=True):
        self.packed = archive() if packed is None else packed
        self.sdk_changed, self.ancestor, self.calls = sdk_changed, ancestor, []

    def __call__(self, args, cwd):
        self.calls.append(args)
        if args[:2] == ['git', 'rev-parse']:
            return HEAD + '\n'
        if args[:3] == ['git', 'merge-base', '--is-ancestor'] and not self.ancestor:
            raise subprocess.CalledProcessError(1, args)
        if args[:3] == ['git', 'diff', '--quiet'] and self.sdk_changed:
            raise subprocess.CalledProcessError(1, args)
        if args[:2] == ['npm', 'pack']:
            Path(args[args.index('--pack-destination') + 1], 'kn-sdk-0.11.2.tgz').write_bytes(self.packed)
        return ''


class BundleTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.output = self.root / 'prepared'

    def prepare(self, host=None, data=None):
        bundle.prepare(data or distribution(), self.output, self.root, host or Host())

    def test_a_bundle_of_the_platforms_sdk_verifies(self):
        host = Host()
        self.prepare(host)
        self.assertEqual({p.name for p in self.output.iterdir()}, bundle.FILES)
        raw, receipt = bundle.verify_prepared(distribution(), self.output)
        self.assertEqual(raw, host.packed)
        self.assertEqual((receipt['platformCommit'], receipt['sourceCommit']), (PLATFORM, HEAD))
        diff = next(c for c in host.calls if c[:3] == ['git', 'diff', '--quiet'])
        self.assertEqual(diff[3:5], [PLATFORM, HEAD])
        self.assertIn('kn-sdk-web/packages/sdk', diff)

    def test_an_sdk_changed_since_the_platform_commit_is_refused(self):
        for host in (Host(sdk_changed=True), Host(ancestor=False)):
            with self.subTest(), self.assertRaisesRegex(Problem, 'is not the SDK of platform'):
                self.prepare(host)
            self.assertFalse(self.output.exists())

    def test_the_old_form_is_refused(self):
        with self.assertRaisesRegex(Problem, 'current-form'):
            self.prepare(data={'schema': 1, 'name': 'x', 'services': {}, 'libraries': {}, 'infrastructure': {}, 'gate': {}})

    def test_a_dirty_foreign_public_or_unsafe_archive_is_refused(self):
        for packed in (archive(dirty=True), archive(commit='c' * 40), archive(private=False),
                       archive(extra={'package/../escape': 'x'})):
            with self.subTest(), self.assertRaises(Problem):
                self.prepare(Host(packed=packed))
            self.assertFalse(self.output.exists())

    def test_an_altered_linked_or_shared_archive_is_refused(self):
        self.prepare()
        file = self.output / 'sdk-node.tgz'
        raw = file.read_bytes()
        file.write_bytes(raw + b'changed')
        with self.assertRaises(Problem):
            bundle.verify_prepared(distribution(), self.output)
        target = self.root / 'other.tgz'
        target.write_bytes(raw)
        target.chmod(0o600)
        file.unlink()
        file.symlink_to(target)
        with self.assertRaises(Problem):
            bundle.verify_prepared(distribution(), self.output)
        file.unlink()
        file.write_bytes(raw)
        file.chmod(0o644)
        with self.assertRaises(Problem):
            bundle.verify_prepared(distribution(), self.output)

    def test_another_platform_or_receipt_or_membership_is_refused(self):
        self.prepare()
        with self.assertRaisesRegex(Problem, 'differs from the distribution'):
            bundle.verify_prepared(distribution('c' * 40), self.output)
        (self.output / 'extra').write_text('x')
        with self.assertRaisesRegex(Problem, 'membership'):
            bundle.verify_prepared(distribution(), self.output)
        (self.output / 'extra').unlink()
        file = self.output / 'receipt.json'
        receipt = json.loads(file.read_text())
        receipt['sourceCommit'] = 'c' * 40
        file.write_text(json.dumps(receipt))
        with self.assertRaises(Problem):
            bundle.verify_prepared(distribution(), self.output)

    def test_fifo_is_refused_without_waiting_for_a_writer(self):
        fifo = self.root / 'fifo'
        os.mkfifo(fifo, 0o600)
        source = ("from pathlib import Path; from node_sdk_bundle import read_private; from distribution import Problem; import sys\n"
                  "try: read_private(Path(sys.argv[1]), 1024)\nexcept Problem: sys.exit(0)\nsys.exit(1)")
        result = subprocess.run([sys.executable, '-c', source, str(fifo)],
                                env={**os.environ, 'PYTHONPATH': str(Path(__file__).parent)},
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
        self.assertEqual(result.returncode, 0)


if __name__ == '__main__':
    unittest.main()
