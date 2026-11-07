"""scripts/test-db.sh against a stub yq, whose steps track stacks as files: no Docker."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'scripts/test-db.sh'

# Plays rust-ci.yml's two steps: `postgres` makes a stack and `postgres-stop` removes the one
# named by $ID, so a stack's file is gone exactly when the script stopped that stack.
STUB_YQ = r'''#!/usr/bin/env bash
case "$1" in
  *'"postgres"'*)
    cat <<'STEP'
id="kn-ci-$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')"
touch "$STUB_STACKS/$id"
echo "id=$id" >> "$GITHUB_OUTPUT"
echo "DATABASE_URL=postgres://$id" >> "$GITHUB_ENV"
STEP
    ;;
  *'"postgres-stop"'*) echo 'rm "$STUB_STACKS/$ID"' ;;
  *) echo stub-image ;;
esac
'''


class TestDb(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name)
        self.runtime = self.temp / 'runtime'
        self.stacks = self.temp / 'stacks'
        bin_dir = self.temp / 'bin'
        for directory in (self.runtime, self.stacks, bin_dir):
            directory.mkdir()
        (bin_dir / 'yq').write_text(STUB_YQ)
        (bin_dir / 'yq').chmod(0o755)
        self.env = {
            **{k: v for k, v in os.environ.items() if k != 'KN_TEST_DB_KEY'},
            'PATH': f'{bin_dir}:{os.environ["PATH"]}',
            'XDG_RUNTIME_DIR': str(self.runtime),
            'STUB_STACKS': str(self.stacks),
        }

    def checkout(self, name):
        path = self.temp / name
        path.mkdir()
        self.git(path, 'init', '-q')
        return path

    def git(self, cwd, *args):
        subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.com', *args],
                       cwd=cwd, check=True, capture_output=True)

    def start(self, command, cwd, key):
        env = self.env if key is None else {**self.env, 'KN_TEST_DB_KEY': key}
        return subprocess.Popen([str(SCRIPT), command], cwd=cwd, env=env, text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def finish(self, process):
        out, err = process.communicate(timeout=30)
        self.assertEqual(process.returncode, 0, err)
        return out

    def up(self, cwd, key=None):
        """The stack id `eval "$(test-db.sh up)"` would connect to."""
        out = self.finish(self.start('up', cwd, key))
        self.assertIn('export DATABASE_URL=postgres://kn-ci-', out)
        return out.split('postgres://')[1].strip()

    def down(self, cwd, key=None):
        self.finish(self.start('down', cwd, key))

    def running(self):
        return {path.name for path in self.stacks.iterdir()}

    def test_two_checkouts_up_at_once_both_stay_up(self):
        a, b = self.checkout('a'), self.checkout('b')
        started = [self.start('up', a, None), self.start('up', b, None)]
        outs = [self.finish(process) for process in started]
        ids = {out.split('postgres://')[1].strip() for out in outs}
        self.assertEqual(len(ids), 2)
        self.assertEqual(self.running(), ids)

    def test_up_replaces_only_its_own_checkouts_stack(self):
        a, b = self.checkout('a'), self.checkout('b')
        first, other = self.up(a), self.up(b)
        second = self.up(a)
        self.assertNotEqual(first, second)
        self.assertEqual(self.running(), {second, other})

    def test_down_removes_only_its_own_checkouts_stack(self):
        a, b = self.checkout('a'), self.checkout('b')
        self.up(a)
        other = self.up(b)
        self.down(a)
        self.assertEqual(self.running(), {other})
        self.down(a)
        self.assertEqual(self.running(), {other})

    def test_a_subdirectory_is_its_checkout(self):
        a = self.checkout('a')
        sub = a / 'crates/x'
        sub.mkdir(parents=True)
        self.up(a)
        second = self.up(sub)
        self.assertEqual(self.running(), {second})
        self.down(a)
        self.assertEqual(self.running(), set())

    def test_each_worktree_of_a_repository_has_its_own_stack(self):
        a = self.checkout('a')
        self.git(a, 'commit', '-q', '--allow-empty', '-m', 'first')
        worktree = self.temp / 'a-wt'
        self.git(a, 'worktree', 'add', '-q', '-b', 'wt', str(worktree))
        ids = {self.up(a), self.up(worktree)}
        self.assertEqual(self.running(), ids)

    def test_keys_separate_sessions_in_one_checkout(self):
        a = self.checkout('a')
        plain, one, two = self.up(a), self.up(a, 'one'), self.up(a, 'two')
        self.assertEqual(self.running(), {plain, one, two})
        self.down(a, 'one')
        self.assertEqual(self.running(), {plain, two})

    def test_a_key_may_be_any_string(self):
        a = self.checkout('a')
        key = '../../some key/$(x)'
        stack = self.up(a, key)
        self.assertEqual({path.parent for path in self.runtime.iterdir()}, {self.runtime})
        self.assertEqual(self.running(), {stack})
        self.down(a, key)
        self.assertEqual(self.running(), set())

    def test_outside_a_repository_the_directory_is_the_key(self):
        a, b = self.temp / 'plain-a', self.temp / 'plain-b'
        a.mkdir()
        b.mkdir()
        ids = {self.up(a), self.up(b)}
        self.assertEqual(self.running(), ids)

    def test_the_old_shared_state_file_is_left_alone(self):
        legacy = self.runtime / 'kn-test-db.id'
        legacy.write_text('kn-ci-running\n')
        (self.stacks / 'kn-ci-running').touch()
        a = self.checkout('a')
        stack = self.up(a)
        self.down(a)
        self.assertEqual(legacy.read_text(), 'kn-ci-running\n')
        self.assertEqual(self.running(), {'kn-ci-running'})
        self.assertNotEqual(stack, 'kn-ci-running')


if __name__ == '__main__':
    unittest.main()
