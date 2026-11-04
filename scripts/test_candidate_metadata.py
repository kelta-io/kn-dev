import json
import io
import sys
import tempfile
import unittest
from pathlib import Path

import candidate_metadata as c
from distribution import Problem


class MetadataTest(unittest.TestCase):
    def test_failure_categories_are_bounded_static_and_do_not_reflect_credentials(self):
        cases = [(b'Permission denied (publickey) https://private-canary@github.com/repo', 'git-auth'),
                 (b'lock file needs to be updated but --locked was passed', 'locked-resolution'),
                 (b'failed to fetch https://private-canary@github.com/repo', 'dependency-fetch'),
                 (b'package requires rustc 1.99', 'toolchain'),
                 (b'private-canary: unknown error', 'command')]
        for raw, expected in cases:
            stream = io.BytesIO(raw)
            stream.seek(0, 2)
            self.assertEqual(c.failure_stage(stream), expected)
        stream = io.BytesIO(b'Permission denied (publickey)' + b'x' * (64 * 1024 + 1))
        stream.seek(0, 2)
        self.assertEqual(c.failure_stage(stream), 'command')

    def test_real_failed_command_retains_only_static_category(self):
        with self.assertRaises(Problem) as raised:
            c.command([sys.executable, '-c', "import sys; sys.stderr.write('Permission denied: private-canary'); sys.exit(101)"], self.root)
        self.assertEqual(str(raised.exception), 'candidate metadata command failed (exit 101; stage: git-auth)')
        self.assertNotIn('private-canary', str(raised.exception))

    def test_candidate_workflows_explicitly_use_authenticated_git_cli_transport(self):
        for name in ['distribution.yml', 'milestone.yml', 'gate.yml']:
            text = (Path(__file__).resolve().parents[1] / '.github/workflows' / name).read_text()
            self.assertIn('CARGO_NET_GIT_FETCH_WITH_CLI: "true"', text)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.source = "git+https://github.com/kelta-io/kn-sdk-rust?rev=" + "a" * 40 + "#" + "a" * 40
        (self.root / "Cargo.toml").write_text('[package]\nname="fixture"\nversion="0.1.0"\n')
        (self.root / "Cargo.lock").write_text('version=4\n[[package]]\nname="renamed-crate"\nversion="0.1.0"\nsource="' + self.source + '"\n')
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "fixture")
        self.commit = self.git("rev-parse", "HEAD").strip()
        self.output = json.dumps({"packages": [{"name": "renamed-crate", "source": self.source}]})
        self.calls = []

    def git(self, *args):
        return c.command(["git", *args], self.root)

    def execute(self, args, checkout):
        self.calls.append(args)
        return self.output if args[0] == "cargo" else c.command(args, checkout)

    def test_actual_clean_git_checkout_and_locked_all_feature_resolution(self):
        proof = c.verify(self.root, self.commit, run=self.execute)
        self.assertEqual(proof["commit"], self.commit)
        self.assertEqual(len(proof["lockSha256"]), 64)
        self.assertIn(["cargo", "metadata", "--locked", "--all-features", "--format-version", "1",
                       "--manifest-path", "Cargo.toml"], self.calls)

    def test_wrong_commit_or_dirty_checkout_never_runs_cargo(self):
        with self.assertRaisesRegex(Problem, "exact source"):
            c.verify(self.root, "b" * 40, run=self.execute)
        (self.root / "untracked").write_text("dirty")
        with self.assertRaisesRegex(Problem, "clean checkout"):
            c.verify(self.root, self.commit, run=self.execute)
        self.assertFalse(any(args[0] == "cargo" for args in self.calls))

    def test_metadata_source_identity_must_match_lock_even_for_renamed_crate(self):
        self.output = json.dumps({"packages": [{"name": "renamed-crate", "source": self.source.replace("?rev=", "?tag=")}]})
        with self.assertRaisesRegex(Problem, "absent from"):
            c.verify(self.root, self.commit, run=self.execute)

    def test_missing_or_malformed_metadata_fails(self):
        for output in ('{}', 'not json', '{"packages":[]}'):
            self.output = output
            with self.subTest(output=output), self.assertRaises(Problem):
                c.verify(self.root, self.commit, run=self.execute)

    def test_cargo_must_not_mutate_source_or_lock(self):
        def mutate(args, checkout):
            if args[0] == "cargo":
                (self.root / "Cargo.lock").write_text("version=4\n")
                return self.output
            return self.execute(args, checkout)
        with self.assertRaisesRegex(Problem, "clean checkout"):
            c.verify(self.root, self.commit, run=mutate)

    def test_path_escape_and_missing_workspace_lock_fail(self):
        for manifest in ("../Cargo.toml", "/Cargo.toml", ".git/Cargo.toml", "missing/Cargo.toml"):
            with self.subTest(manifest=manifest), self.assertRaises(Problem):
                c.verify(self.root, self.commit, manifest, run=self.execute)
        (self.root / "Cargo.lock").unlink()
        with self.assertRaisesRegex(Problem, "workspace Cargo.lock"):
            c.verify(self.root, self.commit, run=self.execute)


if __name__ == "__main__":
    unittest.main()
