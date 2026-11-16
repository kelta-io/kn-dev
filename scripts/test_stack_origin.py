"""scripts/stack-origin.sh against a fake issuer and settings API on loopback: no stack.

Covers spec p4/14 C21: with KN_PHASE=4 the script sets `edge.isolated-ui.origin` to
`module-ui.localhost` on the stack origin's scheme and port, once, keeps it on a rerun, and leaves
a stack whose core has no such setting alone. Spec p5/19 C12: a sign-in whose token answer holds a
refresh token revokes its grant at the discovery document's revocation endpoint before it exits.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import threading
import unittest
from urllib.parse import parse_qs, unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'scripts/stack-origin.sh'
SLUG = 'dev'
ISOLATED = 'edge.isolated-ui.origin'


class Fake:
    """The platform's stored values and every write the script made."""

    def __init__(self, definitions):
        self.definitions = set(definitions)
        self.values = {}
        self.writes = []
        self.state = None
        self.next_id = 1
        # The token answer's refresh token (the seeded CLI client from Phase 5), and the revocations.
        self.refresh = None
        self.revocations = []

    def store(self, key, value):
        if key not in self.values:
            self.values[key] = (str(self.next_id), value)
            self.next_id += 1
        else:
            self.values[key] = (self.values[key][0], value)
        self.writes.append(key)


def handler_for(fake):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, body=None, headers=()):
            data = b'' if body is None else (body if isinstance(body, bytes) else json.dumps(body).encode())
            self.send_response(status)
            for name, value in headers:
                self.send_header(name, value)
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def body(self):
            length = int(self.headers.get('Content-Length') or 0)
            return self.rfile.read(length)

        def do_GET(self):
            url = urlsplit(self.path)
            query = parse_qs(url.query)
            if url.path == f'/auth/{SLUG}/oauth2/authorize':
                if query['client_id'][0] == 'kelta-cli':
                    fake.state = query['state'][0]
                return self.reply(302, headers=[('Location', f'/auth/{SLUG}/login')])
            if url.path == f'/auth/{SLUG}/.well-known/openid-configuration':
                return self.reply(200, {'revocation_endpoint': f'http://{self.headers["Host"]}/auth/{SLUG}/oauth2/revoke'})
            if url.path == f'/auth/{SLUG}/login':
                page = (f'<html><title>Sign in</title><form method="post" action="/auth/{SLUG}/login">'
                        '<input type="hidden" name="flow" value="f1">'
                        '<input name="username"><input name="password" type="password"></form></html>')
                return self.reply(200, page.encode())
            prefix = f'/{SLUG}/api/admin/settings/'
            if url.path.startswith(prefix):
                key = url.path[len(prefix):]
                if key not in fake.definitions:
                    return self.reply(404, {'errors': [{'code': 'NOT_FOUND'}]})
                value = fake.values.get(key, (None, DEFAULTS.get(key)))[1]
                return self.reply(200, {'data': {'type': 'effective-settings', 'id': key,
                                                 'attributes': {'value': value}}})
            if url.path == f'/{SLUG}/api/admin/setting-values':
                key = query['filter[key]'][0]
                rows = []
                if key in fake.values:
                    row_id, value = fake.values[key]
                    rows.append({'type': 'setting-values', 'id': row_id,
                                 'attributes': {'key': key, 'scope': 'platform', 'value': value}})
                return self.reply(200, {'data': rows})
            return self.reply(404)

        def do_POST(self):
            url = urlsplit(self.path)
            raw = self.body()
            if url.path == f'/auth/{SLUG}/login':
                form = parse_qs(raw.decode())
                assert form['flow'] == ['f1'] and form['password'] == ['pw'], form
                location = f'http://127.0.0.1:53682/{SLUG}/auth/callback?code=c1&state={fake.state}'
                return self.reply(303, headers=[('Location', location)])
            if url.path == f'/auth/{SLUG}/oauth2/token':
                answer = {'access_token': 'token-1', 'token_type': 'Bearer'}
                if fake.refresh is not None:
                    answer['refresh_token'] = fake.refresh
                return self.reply(200, answer)
            if url.path == f'/auth/{SLUG}/oauth2/revoke':
                fake.revocations.append((self.headers.get('Content-Type'), parse_qs(raw.decode())))
                return self.reply(200)
            if url.path == f'/{SLUG}/api/admin/setting-values':
                attributes = json.loads(raw)['data']['attributes']
                fake.store(attributes['key'], attributes['value'])
                return self.reply(201, {'data': {'type': 'setting-values', 'id': fake.values[attributes['key']][0]}})
            return self.reply(404)

        def do_PATCH(self):
            url = urlsplit(self.path)
            row_id = unquote(url.path.rsplit('/', 1)[-1])
            value = json.loads(self.body())['data']['attributes']['value']
            for key, (stored_id, _) in fake.values.items():
                if stored_id == row_id:
                    fake.store(key, value)
                    return self.reply(200, {'data': {'type': 'setting-values', 'id': row_id}})
            return self.reply(404)

    return Handler


DEFAULTS = {
    'identity.clients': [{'clientId': 'kelta-platform', 'redirectUris': ['http://localhost:5173/auth/callback']}],
    'identity.cors.allowed-origins': ['http://localhost:5173'],
    'platform.public-base-url': '',
    'net.egress.allowed-hosts': [],
    ISOLATED: '',
}


class StackOrigin(unittest.TestCase):
    def serve(self, definitions):
        fake = Fake(definitions)
        server = ThreadingHTTPServer(('127.0.0.1', 0), handler_for(fake))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return fake, server.server_address[1]

    def run_script(self, port, phase):
        env = {
            'PATH': os.environ['PATH'],
            'ADMIN_PASSWORD': 'pw',
            'ADMIN_EMAIL': 'admin@example.test',
            'TENANT_SLUG': SLUG,
            'STACK_ORIGIN': f'http://127.0.0.1:{port}',
            'KN_PHASE': str(phase),
            'SETTLE_SECONDS': '5',
            'HTTP_TIMEOUT': '5',
        }
        result = subprocess.run(['bash', str(SCRIPT)], env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, '')
        return result.stderr

    def test_phase_4_sets_the_isolated_origin_once_and_keeps_it(self):
        fake, port = self.serve(DEFAULTS)
        log = self.run_script(port, 4)
        self.assertEqual(fake.values[ISOLATED][1], f'http://module-ui.localhost:{port}')
        self.assertIn(f'set {ISOLATED} to http://module-ui.localhost:{port}', log)
        self.assertEqual(fake.writes.count(ISOLATED), 1)
        log = self.run_script(port, 4)
        self.assertEqual(fake.writes.count(ISOLATED), 1)
        self.assertIn(f'{ISOLATED} is already http://module-ui.localhost:{port}', log)

    def test_before_phase_4_the_isolated_origin_is_not_touched(self):
        fake, port = self.serve(DEFAULTS)
        self.run_script(port, 3)
        self.assertNotIn(ISOLATED, fake.writes)

    def test_a_stack_without_the_setting_is_left_alone(self):
        fake, port = self.serve(set(DEFAULTS) - {ISOLATED})
        log = self.run_script(port, 4)
        self.assertNotIn(ISOLATED, fake.writes)
        self.assertIn('isolated module UI stays off', log)

    def test_a_sign_in_with_a_refresh_token_revokes_its_grant(self):
        fake, port = self.serve(DEFAULTS)
        fake.refresh = 'refresh-1'
        log = self.run_script(port, 1)
        self.assertEqual(fake.revocations, [('application/x-www-form-urlencoded', {
            'token': ['refresh-1'], 'token_type_hint': ['refresh_token'], 'client_id': ['kelta-cli']})])
        self.assertNotIn('not revoked', log)
        self.assertNotIn('refresh-1', log)

    def test_a_sign_in_without_a_refresh_token_revokes_nothing(self):
        fake, port = self.serve(DEFAULTS)
        self.run_script(port, 1)
        self.assertEqual(fake.revocations, [])


if __name__ == '__main__':
    unittest.main()
