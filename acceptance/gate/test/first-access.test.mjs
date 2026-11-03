import test from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const run = promisify(execFile);
const script = fileURLToPath(new URL('../../platform/identity-first-access.sh', import.meta.url));
test('real first-access helper checks successful claim content independently of tenant browser title', async () => {
  const directory = mkdtempSync(path.join(tmpdir(), 'kn-claim-heading-'));
  let status = 200;
  let title = 'Tenant Display Name';
  let heading = 'Password set';
  const server = http.createServer((request, response) => {
    request.resume();
    request.on('end', () => {
      response.setHeader('content-type', 'text/html');
      if (request.method === 'GET') response.end('<form method="post" action="/dev/claim"><input name="newPassword"></form>');
      else {
        response.statusCode = status;
        response.end(`<title>${title}</title><h1>${heading}</h1>`);
      }
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  writeFileSync(path.join(directory, 'kn-claim-link'), `${origin}/dev/claim#claim-canary`);
  writeFileSync(path.join(directory, 'docker'), `#!/usr/bin/env bash
set -eu
if [[ "$1" == inspect ]]; then printf 'KN_BOOTSTRAP_ADMIN_EMAIL=admin@example.test\\n'
elif [[ " $* " == *" ps "* ]]; then printf 'bootstrap-container\\n'
elif [[ " $* " == *" cp "* ]]; then tar -cf - -C "$STUB_LINK_DIR" kn-claim-link
else exit 2
fi
`, { mode: 0o700 });
  const env = { ...process.env, PATH: `${directory}:${process.env.PATH}`, STUB_LINK_DIR: directory,
    OIDC_PASSWORD: 'claim-password-canary', COMPOSE: 'docker compose', TENANT_SLUG: '', KN_GATE_SECRETS: '' };
  try {
    const success = await run('bash', [script], { env });
    assert.match(success.stdout, new RegExp(`OIDC_ISSUER=${origin}/dev`));
    assert(!success.stdout.includes('claim-canary'));
    for (const invalid of [
      { status: 200, title: 'Password set', heading: 'Link expired' },
      { status: 400, title: 'Tenant Display Name', heading: 'Password set' },
    ]) {
      ({ status, title, heading } = invalid);
      await assert.rejects(run('bash', [script], { env }));
    }
  } finally {
    await new Promise(resolve => server.close(resolve));
    rmSync(directory, { recursive: true, force: true });
  }
});
