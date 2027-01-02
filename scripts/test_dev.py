"""`./dev` and the website's `scripts/start.sh` against a fake Docker and a fake registry: no stack, no network (spec ops/dev-quickstart).

`KN_DEV_COMMAND` and `KN_START_COMMAND` name other files to test. The real stack, from a fresh clone to a signed-in browser, is acceptance/quickstart.
"""
import json
import os
import pty
import shutil
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
COMMAND = Path(os.environ.get('KN_DEV_COMMAND', ROOT / 'dev'))
START = Path(os.environ.get('KN_START_COMMAND', ROOT / 'scripts/start.sh'))
RAW = 'https://raw.githubusercontent.com/kelta-io/kn-dev/'
PASSWORD = 'kn-dev-correct-horse-battery'

DOCKER = r'''#!/usr/bin/env python3
import json, os, sys
fake = json.load(open(os.environ['FAKE']))
args = sys.argv[1:]
seen = {k: v for k, v in os.environ.items() if k.startswith(('KN_', 'COMPOSE_'))}
with open(os.environ['FAKE'] + '.calls', 'a') as calls:
    calls.write(json.dumps({'args': args, 'env': seen}) + '\n')
if args[:2] == ['compose', 'version']:
    print('Docker Compose version v5.0.0'); sys.exit(0)
if args[0] == 'info':
    if fake.get('down'):
        print('Cannot connect to the Docker daemon', file=sys.stderr); sys.exit(1)
    print(fake.get('memory', 8_000_000_000)); sys.exit(0)
if args[:2] == ['image', 'inspect']:
    sys.exit(1)
if 'ps' in args and 'running' in args:
    print('abc' if fake.get('running') else '', end=''); sys.exit(0)
if 'ps' in args:
    if fake.get('fail'):
        print(fake['fail'] + ' exited 78')
    sys.exit(0)
if 'logs' in args:
    print('the reason it stopped'); sys.exit(0)
if 'up' in args and fake.get('fail'):
    print('service did not complete', file=sys.stderr); sys.exit(1)
'''

CURL = r'''#!/usr/bin/env python3
import json, os, sys
fake = json.load(open(os.environ['FAKE']))
args = sys.argv[1:]
url = next(a for a in args if a.startswith('http'))
with open(os.environ['FAKE'] + '.urls', 'a') as urls:
    urls.write(url + '\n')
if fake.get('offline') and 'ghcr.io' in url:
    sys.exit(6)
if url.startswith('https://raw.githubusercontent.com/kelta-io/kn-dev/'):
    path = url.split('/kn-dev/', 1)[1]
    if path not in fake['files']:
        sys.exit(22)
    open(args[args.index('-o') + 1], 'w').write(fake['files'][path]); sys.exit(0)
if 'ghcr.io/token' in url:
    print('{"token":"t"}'); sys.exit(0)
if '/manifests/' in url:
    sys.exit(0 if url.rsplit('/', 1)[1] in fake['published'] else 22)
status = fake.get('authorize', 302) if '/oauth2/authorize' in url else 200
print(status, end='')
'''

OPENER = '#!/bin/sh\necho "$@" >> "$FAKE.opened"\n'


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.repo, self.bin = self.tmp / 'repo', self.tmp / 'bin'
        self.repo.mkdir()
        self.bin.mkdir()
        for name, text in [('docker', DOCKER), ('curl', CURL), ('open', OPENER), ('xdg-open', OPENER), ('wslview', OPENER)]:
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        shutil.copy(COMMAND, self.repo / 'dev')
        (self.repo / 'dev').chmod(0o755)
        for name in ['compose.yaml', 'compose/infra.yaml', 'compose/postgres/init.sh', 'compose/kn/key.pem', 'kn-core/a.rs']:
            (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / name).write_text('first\n')
        self.git('init', '-q', '-b', 'main')
        self.first = self.commit('first')
        self.fake = {'published': [self.first]}
        # Ports no other program of this machine holds, unless a case takes the defaults.
        self.ports = {'KN_DEV_HTTP_PORT': free_port(), 'KN_DEV_POSTGRES_PORT': free_port(), 'KN_DEV_NATS_PORT': free_port()}

    def git(self, *args):
        return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.test', *args], cwd=self.repo,
                              check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, message):
        self.git('add', '-A')
        self.git('commit', '-q', '-m', message)
        return self.git('rev-parse', 'HEAD')

    def environment(self, ports=True):
        env = {k: v for k, v in os.environ.items() if not k.startswith(('KN_', 'COMPOSE_', 'GIT_'))}
        env.update(PATH=f'{self.bin}:{env["PATH"]}', FAKE=str(self.tmp / 'fake.json'))
        if ports:
            env.update({k: str(v) for k, v in self.ports.items()})
        (self.tmp / 'fake.json').write_text(json.dumps(self.fake))
        return env

    def dev(self, *args, ports=True):
        return subprocess.run(['./dev', *args], cwd=self.repo, env=self.environment(ports), text=True,
                              capture_output=True, stdin=subprocess.DEVNULL, timeout=60)

    def calls(self, word):
        path = self.tmp / 'fake.json.calls'
        calls = [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
        return [c for c in calls if word in c['args']]

    def lines(self, name):
        path = self.tmp / f'fake.json.{name}'
        return path.read_text().splitlines() if path.exists() else []


class Dev(Case):
    def test_it_prints_the_sign_in_and_opens_the_browser_last(self):
        done = self.dev()
        self.assertEqual(done.returncode, 0, done.stderr)
        address = f'http://localhost:{self.ports["KN_DEV_HTTP_PORT"]}/dev/'
        for text in [address, 'admin@example.test', PASSWORD]:
            self.assertIn(text, done.stdout)
        self.assertEqual(self.lines('opened'), [address])
        # Sign-in was tried with the shell's own client on this origin before anything was printed.
        self.assertTrue(any('/oauth2/authorize' in u and 'client_id=kelta-platform' in u for u in self.lines('urls')))

    def test_it_never_builds_unless_asked(self):
        self.assertEqual(self.dev('--no-open').returncode, 0)
        up = self.calls('up')[0]
        self.assertIn('--no-build', up['args'])
        self.assertEqual(up['env']['KN_IMAGE'], f'ghcr.io/kelta-io/kn:{self.first}')
        self.assertEqual(up['env']['KN_SHELL_IMAGE'], f'ghcr.io/kelta-io/kn-shell:{self.first}')
        self.assertEqual(self.lines('opened'), [])

    def test_build_uses_the_checkout(self):
        self.fake['published'] = []
        self.assertEqual(self.dev('--build', '--no-open').returncode, 0)
        up = self.calls('up')[0]
        self.assertIn('--build', up['args'])
        self.assertNotIn('KN_IMAGE', up['env'])

    def test_a_commit_without_images_takes_its_nearest_published_ancestor(self):
        (self.repo / 'kn-core/a.rs').write_text('mine\n')
        self.commit('mine')
        done = self.dev('--no-open')
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(self.calls('up')[0]['env']['KN_IMAGE'].endswith(self.first))
        self.assertIn('--build', done.stderr, 'it says that the changes are not in the published version')

    def test_an_image_never_runs_with_another_versions_compose_file(self):
        (self.repo / 'compose.yaml').write_text('second\n')
        self.commit('second')
        done = self.dev('--no-open')
        self.assertEqual(done.returncode, 1)
        self.assertEqual(self.calls('up'), [])
        self.assertIn('./dev --build', done.stderr)

    def test_offline_says_so(self):
        self.fake['offline'] = True
        done = self.dev('--no-open')
        self.assertEqual(done.returncode, 1)
        self.assertIn('internet', done.stderr)

    def test_docker_not_running(self):
        self.fake['down'] = True
        done = self.dev()
        self.assertEqual(done.returncode, 1)
        self.assertIn('Docker is not running', done.stderr)
        self.assertNotIn(PASSWORD, done.stdout + done.stderr)
        self.assertEqual(self.lines('opened'), [])

    def test_too_little_memory(self):
        self.fake['memory'] = 1_000_000_000
        done = self.dev()
        self.assertEqual(done.returncode, 1)
        self.assertIn('memory', done.stderr)
        self.assertEqual(self.calls('up'), [])

    def socket_of(self, family):
        """A socket of this family; a kernel without IPv6 refuses to make one (a CI runner may have none)."""
        try:
            return socket.socket(family)
        except OSError:
            if family != socket.AF_INET6:
                raise
            self.skipTest('this machine has no IPv6')

    def test_a_busy_default_port_is_passed_over_on_either_loopback_address(self):
        """Docker binds 127.0.0.1 without an error beside a program on [::1], which a browser may reach."""
        for family, address in [(socket.AF_INET, '127.0.0.1'), (socket.AF_INET6, '::1')]:
            with self.subTest(address), self.socket_of(family) as taken:
                taken.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                try:
                    taken.bind((address, 8080))
                    taken.listen()
                except OSError as error:
                    if family == socket.AF_INET6 and 'assign' in str(error).lower():
                        self.skipTest('this machine has no IPv6 loopback')
                    # Another program holds it already, which is the case under test.
                done = self.dev('--no-open', ports=False)
                self.assertEqual(done.returncode, 0, done.stderr)
                chosen = self.calls('up')[-1]['env']['KN_DEV_HTTP_PORT']
                self.assertNotEqual(chosen, '8080')
                self.assertIn(f'http://localhost:{chosen}/dev/', done.stdout)
                (self.repo / '.git/kn-dev.env').unlink()

    def test_a_port_the_person_set_is_never_moved(self):
        with socket.socket() as taken:
            taken.bind(('127.0.0.1', self.ports['KN_DEV_HTTP_PORT']))
            taken.listen()
            done = self.dev()
        self.assertEqual(done.returncode, 1)
        self.assertIn('KN_DEV_HTTP_PORT', done.stderr)
        self.assertEqual(self.calls('up'), [])

    def test_a_second_run_keeps_the_ports_and_opens_again(self):
        self.assertEqual(self.dev('--no-open', ports=False).returncode, 0)
        first = self.calls('up')[-1]['env']
        self.fake['running'] = True
        self.assertEqual(self.dev(ports=False).returncode, 0)
        again = self.calls('up')[-1]['env']
        for name in self.ports:
            self.assertEqual(again[name], first[name])
        self.assertEqual(len(self.lines('opened')), 1)

    def test_a_linked_worktree_has_a_stack_of_its_own(self):
        self.git('worktree', 'add', '-q', str(self.tmp / 'other'))
        self.assertEqual(self.dev('--no-open').returncode, 0)
        main, self.repo = self.repo, self.tmp / 'other'
        done = self.dev('--no-open')
        self.repo = main
        self.assertEqual(done.returncode, 0, done.stderr)
        projects = {c['env']['COMPOSE_PROJECT_NAME'] for c in self.calls('up')}
        self.assertEqual(len(projects), 2)
        self.assertIn('kelta-next', projects)

    def test_both_loops_of_a_checkout_share_one_stack(self):
        """`./dev env`, which scripts/dev-native.sh asks: the project and the ports `./dev` starts with."""
        def settings():
            done = self.dev('env', ports=False)
            self.assertEqual(done.returncode, 0, done.stderr)
            return dict(line.removeprefix('export ').split('=', 1) for line in done.stdout.splitlines())
        first = settings()
        self.assertEqual(first['COMPOSE_PROJECT_NAME'], 'kelta-next')
        self.assertEqual(len(set(first.values())), 6)
        # A program on the port it already has is its own stack: the answer stays.
        with socket.socket() as own:
            own.bind(('127.0.0.1', int(first['KN_DEV_HTTP_PORT'])))
            own.listen()
            self.assertEqual(settings(), first)
        self.assertEqual(self.dev('--no-open', ports=False).returncode, 0)
        up = self.calls('up')[-1]['env']
        for name in ['COMPOSE_PROJECT_NAME', *self.ports]:
            self.assertEqual(up[name], first[name])
        self.assertEqual(settings(), first, 'a start keeps the ports only dev-native uses')
        # Another worktree never takes them, though nothing listens there now.
        self.git('worktree', 'add', '-q', str(self.tmp / 'other'))
        main, self.repo = self.repo, self.tmp / 'other'
        other = settings()
        self.repo = main
        self.assertEqual(set(other.values()) & set(first.values()), set())

    def test_a_port_it_had_moves_when_another_program_took_it(self):
        self.assertEqual(self.dev('--no-open', ports=False).returncode, 0)
        had = self.calls('up')[-1]['env']['KN_DEV_HTTP_PORT']
        with socket.socket() as taken:
            taken.bind(('127.0.0.1', int(had)))
            taken.listen()
            done = self.dev('--no-open', ports=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertNotEqual(self.calls('up')[-1]['env']['KN_DEV_HTTP_PORT'], had)
        self.assertIn(f'Port {had} is in use', done.stderr)

    def test_a_service_that_stops_shows_its_own_log(self):
        self.fake['fail'] = 'kn-migrate'
        done = self.dev()
        self.assertEqual(done.returncode, 1)
        self.assertIn('kn-migrate', done.stderr)
        self.assertIn('the reason it stopped', done.stderr)
        self.assertNotIn(PASSWORD, done.stdout)
        self.assertEqual(self.lines('opened'), [])

    def test_reset_asks_first(self):
        refused = self.dev('reset')
        self.assertEqual(refused.returncode, 1)
        self.assertEqual(self.calls('down'), [])
        main, other = pty.openpty()
        asked = subprocess.Popen(['./dev', 'reset'], cwd=self.repo, env=self.environment(), stdin=other,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.write(main, b'no\n')
        self.assertEqual(asked.wait(30), 1)
        self.assertEqual(self.calls('down'), [])
        self.assertEqual(self.dev('reset', '--yes').returncode, 0)
        self.assertEqual(self.calls('down')[0]['args'][-2:], ['down', '-v'])

    def test_stop_keeps_the_data(self):
        self.assertEqual(self.dev('stop').returncode, 0)
        self.assertEqual(len(self.calls('stop')), 1)
        self.assertEqual(self.calls('down'), [])

    def test_an_unknown_word_changes_nothing(self):
        for words in [['destroy'], ['--yes'], ['stop', '--build']]:
            with self.subTest(words):
                self.assertEqual(self.dev(*words).returncode, 2)
        self.assertEqual(self.calls('up') + self.calls('down') + self.calls('stop'), [])


class Start(Case):
    """The website's command: `start.sh` on standard input, in an empty folder, with no source code."""

    PIN = 'a' * 40
    KN, SHELL = 'sha256:' + '1' * 64, 'sha256:' + '2' * 64

    def setUp(self):
        super().setUp()
        self.empty, self.home = self.tmp / 'empty', self.tmp / 'kelta'
        self.empty.mkdir()
        self.fake['files'] = {'main/distribution.yaml': self.pin(self.PIN), f'{self.PIN}/dev': COMMAND.read_text()}
        for name in ['compose.yaml', 'compose/infra.yaml', 'compose/postgres/10-kelta-next.sh',
                     'compose/kn/edge-assertion-signing-key.test-only.pem']:
            self.fake['files'][f'{self.PIN}/{name}'] = f'{name} of the pin\n'

    def pin(self, commit):
        return (f'platform: {{ commit: {commit} }}\nimages:\n'
                f'  kn:                 {{ digest: {self.KN}, builtFrom: {commit} }}\n'
                f'  kn-core:            {{ digest: sha256:{"3" * 64}, builtFrom: {commit} }}\n'
                f'  kn-shell:           {{ digest: {self.SHELL}, builtFrom: {commit} }}\n')

    def start(self, *args, script=None):
        env = {**self.environment(), 'KN_DEV_HOME': str(self.home)}
        return subprocess.run(['sh', '-s', '--', *args], cwd=self.empty, env=env, text=True, capture_output=True,
                              input=START.read_text() if script is None else script, timeout=60)

    def test_it_needs_no_source_code(self):
        done = self.start()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(PASSWORD, done.stdout)
        self.assertIn(f'{self.home}/dev stop', done.stdout, 'it says how to stop a stack that has no checkout')
        self.assertEqual(len(self.lines('opened')), 1)
        self.assertEqual(list(self.empty.iterdir()), [], 'the folder it ran in is left alone')
        self.assertTrue(os.access(self.home / 'compose/postgres/10-kelta-next.sh', os.X_OK),
                        'Postgres runs this file, and a download has no executable bit')

    def test_it_runs_the_pinned_digests_with_the_files_of_their_commit(self):
        self.assertEqual(self.start('--no-open').returncode, 0)
        up = self.calls('up')[0]
        self.assertEqual(up['env']['KN_IMAGE'], f'ghcr.io/kelta-io/kn@{self.KN}')
        self.assertEqual(up['env']['KN_SHELL_IMAGE'], f'ghcr.io/kelta-io/kn-shell@{self.SHELL}')
        self.assertIn('--no-build', up['args'])
        raw = {u.removeprefix(RAW).split('/')[0] for u in self.lines('urls') if u.startswith(RAW)}
        self.assertEqual(raw, {'main', self.PIN})
        self.assertEqual([u for u in self.lines('urls') if u.startswith(RAW + 'main/')], [RAW + 'main/distribution.yaml'])

    def test_running_it_again_moves_to_a_newer_pin(self):
        self.assertEqual(self.start('--no-open').returncode, 0)
        newer = 'b' * 40
        for name, text in list(self.fake['files'].items()):
            if name.startswith(self.PIN):
                self.fake['files'][name.replace(self.PIN, newer)] = text.replace('of the pin', 'of the newer pin')
        self.fake['files']['main/distribution.yaml'] = self.pin(newer)
        self.assertEqual(self.start('--no-open').returncode, 0)
        self.assertEqual((self.home / 'compose.yaml').read_text(), 'compose.yaml of the newer pin\n')

    def test_half_a_script_runs_nothing(self):
        text = START.read_text()
        self.start(script=text[:text.rindex('main "$@"')])
        self.assertEqual(self.calls('up'), [])
        self.assertFalse(self.home.exists())

    def test_a_fetch_that_fails_starts_nothing(self):
        for missing in ['main/distribution.yaml', f'{self.PIN}/dev', f'{self.PIN}/compose/infra.yaml']:
            with self.subTest(missing):
                kept = self.fake['files'].pop(missing)
                done = self.start()
                self.fake['files'][missing] = kept
                self.assertEqual(done.returncode, 1)
                self.assertIn('internet', done.stderr)
                self.assertEqual(self.calls('up'), [])

    def test_building_needs_the_source(self):
        done = self.start('--build')
        self.assertEqual(done.returncode, 1)
        self.assertIn('git clone', done.stderr)
        self.assertEqual(self.calls('up'), [])


if __name__ == '__main__':
    unittest.main()
