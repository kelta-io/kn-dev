import copy
import hashlib
import io
import json
import subprocess
import tarfile
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

import yaml

import candidate_distribution as c
import distribution as d
from test_candidate_sources import manifest, lock, source
from test_distribution import FakeSources, PW
import candidate_metadata

A, B, C, D = (letter * 40 for letter in 'abcd')
SDK = 'kelta-io/kn-sdk-rust'
WEB = 'kelta-io/kn-sdk-web'


class Sources(FakeSources):
    def __init__(self):
        super().__init__()
        self.ci = []
        self.metadata = []
        self.artifacts = {}
        self.receipts = {}

    def candidate_ci(self, repo, commit, runtime):
        self.ci.append((repo, commit, runtime))
        return {'commit': commit}

    def cargo_metadata(self, repo, commit, manifest):
        self.metadata.append((repo, commit, manifest))
        return json.dumps({'packages': tomllib.loads(self.read(repo, commit, manifest.replace('Cargo.toml', 'Cargo.lock'))).get('package', [])})

    def image_provenance(self, image, repo, commit, platform):
        value = self.receipts[(repo, commit)]
        if value['image'] != image:
            raise d.Problem('image is unavailable or has wrong source')
        return copy.deepcopy(value)

    def candidate_artifact(self, kind, repo, commit, run, artifact):
        try:
            return self.artifacts[(kind, repo, commit, run, artifact)]
        except KeyError:
            raise d.Problem('artifact unavailable') from None


class CandidateTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        (self.root / 'compose.gate.yaml').write_text('services:\n  core:\n    image: ${KN_CORE_IMAGE}\n  shell:\n    image: ${KN_SHELL_IMAGE}\n')
        suite = self.root / 'acceptance/api'
        suite.mkdir(parents=True)
        (suite / 'package.json').write_text(json.dumps({'devDependencies': {'@playwright/test': '1.64.1'}}))
        (self.root / 'distribution.yaml').write_text(yaml.safe_dump({'gate': {'playwright': PW}}))
        self.sources = s = Sources()
        s.trees[('kelta-io/kn-core', B)] = {'Cargo.toml': manifest(), 'Cargo.lock': lock(source())}
        s.trees[(SDK, A)] = {'Cargo.toml': '[package]\nname="sdk"', 'Cargo.lock': 'version=4'}
        ref = f'git+ssh://git@github.com/{WEB}.git#{D}&path:/packages/sdk'
        npm_lock = {'lockfileVersion': '9.0', 'importers': {'.': {'dependencies': {'@kn/sdk': {'specifier': ref, 'version': ref}}}},
                    'packages': {'@kn/sdk@' + ref: {'resolution': {'type': 'git', 'repo': 'git@github.com:' + WEB + '.git', 'commit': D, 'path': '/packages/sdk'}}}}
        s.trees[('kelta-io/kn-shell', C)] = {'package.json': json.dumps({'dependencies': {'@kn/sdk': ref}}),
                                                       'pnpm-lock.yaml': yaml.safe_dump(npm_lock)}
        s.trees[(WEB, D)] = {'package.json': '{}', 'packages/sdk/package.json': '{}'}
        self.sets = {'kn-core': B, 'kn-shell': C}
        self.refs = {'kn-core': {'runId': 1, 'artifactId': 11}, 'kn-shell': {'runId': 2, 'artifactId': 22}}
        self.node = {'runId': 3, 'artifactId': 33}
        for name, commit, number, kind in [('kn-core', B, 1, 'rust'), ('kn-shell', C, 2, 'web')]:
            repo = 'kelta-io/' + name
            receipt = {'image': f'ghcr.io/kelta-io/{name}@sha256:' + str(number) * 64,
                       'source': 'https://github.com/' + repo, 'commit': commit, 'platform': 'linux/amd64'}
            s.receipts[(repo, commit)] = receipt
            evidence = {'image-proof.json': json.dumps(receipt).encode()}
            if kind == 'rust':
                evidence['metadata/cargo-metadata.json'] = s.cargo_metadata(repo, commit, 'Cargo.toml').encode()
            else:
                evidence['metadata/pnpm-lock.yaml'] = s.read(repo, commit, 'pnpm-lock.yaml').encode()
            s.artifacts[(kind, repo, commit, number, number * 11)] = evidence
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode='w:gz') as tar:
            for path, value in [('PROVENANCE.json', {'repository': WEB, 'commit': D, 'dirty': False}), ('package.json', {'private': True})]:
                body = json.dumps(value).encode()
                member = tarfile.TarInfo('package/' + path)
                member.size = len(body)
                tar.addfile(member, io.BytesIO(body))
        node_bytes = archive.getvalue()
        s.artifacts[('node', WEB, D, 3, 33)] = {'sdk-node.tgz': node_bytes, 'node-proof.json': json.dumps({
            'repository': WEB, 'commit': D, 'dirty': False, 'runId': '3',
            'checksum': 'sha256:' + hashlib.sha256(node_bytes).hexdigest(),
            'installedTests': ['Node HTTP/PAT/ETag', 'CLI generation/check', 'strict NodeNext without DOM or React']}).encode()}
        digest = d.image_digest(PW)
        s.images[('mcr.microsoft.com/playwright', 'v1.64.1-noble')] = digest
        s.images[('mcr.microsoft.com/playwright', digest)] = digest
        self.data = c.construct(self.sets, self.refs, self.node, s, self.root)
        s.metadata.clear()
        s.ci.clear()

    def test_full_candidate_construct_check_roundtrip_and_digest_env(self):
        self.assertEqual(d.check(self.data, self.sources, self.root), [])
        self.assertEqual(d.schema_problems(self.data), [])
        self.assertEqual(yaml.safe_load(d.dump(self.data)), self.data)
        self.assertTrue(all('@sha256:' in line for line in d.env_lines(self.data)))
        self.assertIn((SDK, A, 'Cargo.toml'), self.sources.metadata)
        self.assertIn((WEB, D, 'typescript-browser'), self.sources.ci)

    def test_legacy_schema_still_requires_library_tags(self):
        released = copy.deepcopy(self.data)
        del released['mode'], released['candidate']
        self.assertTrue(d.schema_problems(released))
        with self.assertRaisesRegex(d.Problem, 'released-only'):
            d.pin(self.data, {}, self.sources, self.root)

    def test_graph_skew_fails_before_cargo_or_artifacts(self):
        self.sources.trees[('kelta-io/kn-core', B)]['Cargo.lock'] = lock(source('e' * 40))
        self.assertTrue(d.check(self.data, self.sources, self.root))
        self.assertEqual(self.sources.metadata, [])

    def test_new_stack_module_cannot_be_silently_omitted(self):
        with (self.root / 'compose.gate.yaml').open('a') as output:
            output.write('  notify:\n    image: ${KN_NOTIFY_IMAGE}\n')
        self.assertTrue(any('actual stacks' in problem for problem in d.check(self.data, self.sources, self.root)))
        self.assertEqual(self.sources.metadata, [])

    def test_live_cargo_graph_and_source_ci_are_mandatory(self):
        with patch.object(self.sources, 'cargo_metadata', return_value='{"packages":[]}'):
            self.assertTrue(d.check(self.data, self.sources, self.root))
        with patch.object(self.sources, 'candidate_ci', side_effect=d.Problem('source CI unavailable')):
            with self.assertRaisesRegex(d.Problem, 'source CI unavailable'):
                d.check(self.data, self.sources, self.root)

    def test_descriptive_tags_are_optional_but_must_peel_correctly(self):
        self.data['libraries']['kn-sdk-rust']['tag'] = 'v-described'
        self.assertTrue(any('descriptive tag' in problem for problem in d.check(self.data, self.sources, self.root)))
        self.sources.tags[(SDK, 'v-described')] = A
        self.assertEqual(d.check(self.data, self.sources, self.root), [])

    def test_browser_distribution_comes_from_metadata_and_digest_must_exist(self):
        (self.root / 'distribution.yaml').write_text(yaml.safe_dump({'gate': {'playwright': PW.replace('noble', 'jammy')}}))
        self.sources.images[('mcr.microsoft.com/playwright', 'v1.64.1-jammy')] = d.image_digest(PW)
        data = c.construct(self.sets, self.refs, self.node, self.sources, self.root)
        self.assertIn('-jammy@', data['gate']['playwright'])
        del self.sources.images[('mcr.microsoft.com/playwright', d.image_digest(PW))]
        self.assertTrue(any('browser digest' in problem for problem in d.check(data, self.sources, self.root)))

    def test_missing_service_or_publisher_and_mutable_image_are_rejected(self):
        for location, key in [('services', 'kn-core'), ('publishers', 'kn-shell')]:
            data = copy.deepcopy(self.data)
            del (data[location] if location == 'services' else data['candidate'][location])[key]
            self.assertTrue(d.check(data, self.sources, self.root))
        self.data['services']['kn-core']['image'] = 'ghcr.io/kelta-io/kn-core:latest'
        self.assertTrue(d.check(self.data, self.sources, self.root))
        with self.assertRaisesRegex(d.Problem, 'digest-pinned'):
            d.env_lines(self.data)

    def test_wrong_receipt_and_missing_artifact_fail(self):
        artifact = self.sources.artifacts[('rust', 'kelta-io/kn-core', B, 1, 11)]
        artifact['image-proof.json'] = b'{}'
        self.assertTrue(any('receipt' in problem for problem in d.check(self.data, self.sources, self.root)))
        del self.sources.artifacts[('rust', 'kelta-io/kn-core', B, 1, 11)]
        with self.assertRaisesRegex(d.Problem, 'unavailable'):
            d.check(self.data, self.sources, self.root)

    def test_published_metadata_and_web_lock_must_match(self):
        self.sources.artifacts[('rust', 'kelta-io/kn-core', B, 1, 11)]['metadata/cargo-metadata.json'] = b'{"packages":[]}'
        self.assertTrue(d.check(self.data, self.sources, self.root))
        self.sources.artifacts[('web', 'kelta-io/kn-shell', C, 2, 22)]['metadata/pnpm-lock.yaml'] = b'wrong'
        self.assertTrue(any('pnpm lock' in problem for problem in d.check(self.data, self.sources, self.root)))

    def test_node_clean_provenance_installed_checks_and_checksum_are_required(self):
        files = self.sources.artifacts[('node', WEB, D, 3, 33)]
        original = files['node-proof.json']
        for key, value in [('dirty', True), ('runId', '4'), ('installedTests', [])]:
            proof = json.loads(original)
            proof[key] = value
            files['node-proof.json'] = json.dumps(proof).encode()
            self.assertTrue(d.check(self.data, self.sources, self.root))
        proof = json.loads(original)
        proof['checksum'] = 'sha256:' + '0' * 64
        files['node-proof.json'] = json.dumps(proof).encode()
        with self.assertRaisesRegex(d.Problem, 'checksum mismatch'):
            d.check(self.data, self.sources, self.root)

    def test_no_implicit_service_sources_or_short_sha_fallback(self):
        for sets in ({'kn-core': B}, {**self.sets, 'kn-core': 'main'}):
            with self.assertRaises(d.Problem):
                c.construct(sets, self.refs, self.node, self.sources, self.root)

    def test_cli_writes_only_verified_separate_candidate(self):
        target = self.root / 'candidates/p2.yaml'
        with patch.object(d, 'ROOT', self.root), patch.object(d, 'LiveSources', return_value=self.sources):
            self.assertEqual(d.main(['--file', str(target), 'candidate', '--set', 'kn-core=' + B,
                                     '--set', 'kn-shell=' + C, '--artifact', 'kn-core=1:11',
                                     '--artifact', 'kn-shell=2:22', '--node-artifact', '3:33']), 0)
            self.assertEqual(yaml.safe_load(target.read_text()), self.data)
            original = target.read_bytes()
            del self.sources.artifacts[('rust', 'kelta-io/kn-core', B, 1, 11)]
            self.assertEqual(d.main(['--file', str(target), 'candidate', '--set', 'kn-core=' + B,
                                     '--set', 'kn-shell=' + C, '--artifact', 'kn-core=1:11',
                                     '--artifact', 'kn-shell=2:22', '--node-artifact', '3:33']), 1)
            self.assertEqual(target.read_bytes(), original)
            with self.assertRaises(SystemExit) as error:
                d.main(['--file', str(self.root / 'distribution.yaml'), 'candidate', '--node-artifact', '3:33'])
            self.assertEqual(error.exception.code, 2)


class LiveMetadataPortTest(unittest.TestCase):
    def test_exact_clean_clone_and_cached_actual_metadata_document(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            repository = root / 'repository'
            repository.mkdir()
            (repository / 'Cargo.toml').write_text('[package]\nname="fixture"\nversion="0.1.0"\n')
            (repository / 'Cargo.lock').write_text('version=4\n')
            for args in (['init', '-q'], ['add', '.'],
                         ['-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture']):
                subprocess.run(['git', *args], cwd=repository, check=True, capture_output=True)
            commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repository, text=True).strip()
            # Match LiveSources' real cache: a shallow bare repo with only FETCH_HEAD.
            bare = root / 'bare.git'
            subprocess.run(['git', 'init', '-q', '--bare', str(bare)], check=True)
            subprocess.run(['git', 'fetch', '-q', '--depth', '1', repository.resolve().as_uri(), commit], cwd=bare, check=True)
            original = candidate_metadata.command
            resolutions = []

            def execute(args, checkout):
                if args[0] == 'cargo':
                    resolutions.append(args)
                    return '{"packages":[]}'
                return original(args, checkout)

            live = d.LiveSources(root / 'cache')
            with patch.object(live, '_git_dir', return_value=bare), patch.object(candidate_metadata, 'command', side_effect=execute):
                first = live.cargo_metadata('kelta-io/kn-fixture', commit, 'Cargo.toml')
                self.assertEqual(json.loads(first), {'packages': []})
                self.assertEqual(live.cargo_metadata('kelta-io/kn-fixture', commit, 'Cargo.toml'), first)
            self.assertEqual(len(resolutions), 1)
            self.assertIn('--locked', resolutions[0])
            self.assertIn('--all-features', resolutions[0])


if __name__ == '__main__':
    unittest.main()
