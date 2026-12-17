"""scripts/stack-origin.sh against a fake issuer and settings API on loopback: no stack.

Covers spec p4/16 C19: the script never sets `edge.isolated-ui.origin`, the retired isolated
module UI origin, in any phase. Spec p5/19 C12: a sign-in whose token answer holds a
refresh token revokes its grant at the discovery document's revocation endpoint before it exits.
Kn-dev spec p9/10 §6: with KN_DOMAINS=1 it writes the domains overlay's fixtures, the tenant's
quotas at scope tenant, and a rerun writes nothing again.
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

    def store(self, key, value, scope='platform'):
        stored = (key, scope)
        if stored not in self.values:
            self.values[stored] = (str(self.next_id), value)
            self.next_id += 1
        else:
            self.values[stored] = (self.values[stored][0], value)
        self.writes.append(key if scope == 'platform' else stored)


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
                value = fake.values.get((key, 'platform'), (None, DEFAULTS.get(key)))[1]
                return self.reply(200, {'data': {'type': 'effective-settings', 'id': key,
                                                 'attributes': {'value': value}}})
            if url.path == f'/{SLUG}/api/admin/setting-values':
                key = query['filter[key]'][0]
                scope = query['filter[scope]'][0]
                rows = []
                if (key, scope) in fake.values:
                    row_id, value = fake.values[(key, scope)]
                    rows.append({'type': 'setting-values', 'id': row_id,
                                 'attributes': {'key': key, 'scope': scope, 'value': value}})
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
                fake.store(attributes['key'], attributes['value'], attributes['scope'])
                stored = (attributes['key'], attributes['scope'])
                return self.reply(201, {'data': {'type': 'setting-values', 'id': fake.values[stored][0]}})
            return self.reply(404)

        def do_PATCH(self):
            url = urlsplit(self.path)
            row_id = unquote(url.path.rsplit('/', 1)[-1])
            value = json.loads(self.body())['data']['attributes']['value']
            for (key, scope), (stored_id, _) in fake.values.items():
                if stored_id == row_id:
                    fake.store(key, value, scope)
                    return self.reply(200, {'data': {'type': 'setting-values', 'id': row_id}})
            return self.reply(404)

    return Handler


DEFAULTS = {
    'identity.clients': [{'clientId': 'kelta-platform', 'redirectUris': ['http://localhost:5173/auth/callback']}],
    'identity.cors.allowed-origins': ['http://localhost:5173'],
    'platform.public-base-url': '',
    'net.egress.allowed-hosts': [],
    'apis.call.private-hosts': [],
    ISOLATED: '',
    'domains.dns.resolvers': [],
    'domains.acme.directory-url': None,
    'domains.acme.terms-of-service-agreed': False,
    'domains.takeover.confirm-seconds': 300,
    'quota.max-custom-domains': 25,
    'quota.custom-domain-adds-per-day': 20,
}


class StackOrigin(unittest.TestCase):
    def serve(self, definitions):
        fake = Fake(definitions)
        server = ThreadingHTTPServer(('127.0.0.1', 0), handler_for(fake))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return fake, server.server_address[1]

    def run_script(self, port, phase, extra=None):
        env = {
            'PATH': os.environ['PATH'],
            'ADMIN_PASSWORD': 'pw',
            'ADMIN_EMAIL': 'admin@example.test',
            'TENANT_SLUG': SLUG,
            'STACK_ORIGIN': f'http://127.0.0.1:{port}',
            'KN_PHASE': str(phase),
            'SETTLE_SECONDS': '5',
            'HTTP_TIMEOUT': '5',
            **(extra or {}),
        }
        result = subprocess.run(['bash', str(SCRIPT)], env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, '')
        return result.stderr

    def test_no_phase_sets_the_retired_isolated_origin(self):
        # A stack whose core still knows the setting (a pin before p4/16) is not written either.
        fake, port = self.serve(DEFAULTS)
        for phase in (3, 4):
            log = self.run_script(port, phase)
            self.assertNotIn(ISOLATED, fake.writes)
            self.assertNotIn('module-ui.localhost', log)
            self.assertNotIn('isolated', log)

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

    def test_the_domains_overlay_writes_its_fixtures(self):
        fake, port = self.serve(DEFAULTS)
        self.run_script(port, 1)
        # Without KN_DOMAINS nothing of the overlay is written.
        self.assertEqual([w for w in fake.writes if 'domains' in str(w) or not isinstance(w, str)], [])
        self.run_script(port, 1, {'KN_DOMAINS': '1'})
        platform = {key: value for (key, scope), (_, value) in fake.values.items() if scope == 'platform'}
        self.assertEqual(platform['domains.dns.resolvers'], ['10.254.53.53:8053'])
        self.assertEqual(platform['domains.acme.directory-url'], 'https://pebble:14000/dir')
        self.assertIs(platform['domains.acme.terms-of-service-agreed'], True)
        self.assertEqual(platform['domains.takeover.confirm-seconds'], 5)
        self.assertIn('pebble:14000', platform['net.egress.allowed-hosts'])
        for key in ('quota.max-custom-domains', 'quota.custom-domain-adds-per-day'):
            self.assertIn((key, 'tenant'), fake.values)
            self.assertIsNone(fake.values[(key, 'tenant')][1])
            self.assertNotIn(key, platform)
        # A rerun finds the platform fixtures in place and writes none of them again.
        before = len([w for w in fake.writes if isinstance(w, str) and w.startswith('domains.')])
        self.run_script(port, 1, {'KN_DOMAINS': '1'})
        after = len([w for w in fake.writes if isinstance(w, str) and w.startswith('domains.')])
        self.assertEqual(before, after)

    def test_the_connectors_overlay_lists_the_vendor_stand_in(self):
        fake, port = self.serve(DEFAULTS)
        self.run_script(port, 1)
        platform = {key: value for (key, scope), (_, value) in fake.values.items() if scope == 'platform'}
        self.assertNotIn('vendor.stand-in.test:443', str(platform.get('net.egress.allowed-hosts')))
        self.run_script(port, 1, {'KN_CONNECTORS': '1'})
        platform = {key: value for (key, scope), (_, value) in fake.values.items() if scope == 'platform'}
        self.assertIn('vendor.stand-in.test:443', platform['net.egress.allowed-hosts'])
        self.assertIn('vendor.stand-in.test:443', platform['apis.call.private-hosts'])


if __name__ == '__main__':
    unittest.main()
