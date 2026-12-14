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
  let reads = [];
  let posts = [];
  let getCount = 0;
  let postCount = 0;
  const server = http.createServer((request, response) => {
    request.resume();
    request.on('end', () => {
      response.setHeader('content-type', 'text/html');
      if (request.method === 'GET') {
        getCount++;
        response.statusCode = reads.shift() ?? 200;
        response.end('<form method="post" action="/dev/claim"><input name="newPassword"></form>');
      }
      else {
        postCount++;
        const unseen = posts.shift();
        if (unseen !== undefined) {
          // A replica that has not observed the tenant: kn-identity's bodyless 404, or another body.
          response.statusCode = 404;
          response.end(unseen);
          return;
        }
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
elif [[ "$1" == rm || " $* " == *" run "* ]]; then exit 0
elif [[ "$1" == cp || " $* " == *" cp "* ]]; then tar -cf - -C "$STUB_LINK_DIR" kn-claim-link
else exit 2
fi
`, { mode: 0o700 });
  // Only the fake bootstrap transport uses this shim; it executes no external work.
  writeFileSync(path.join(directory, 'timeout'), '#!/usr/bin/env bash\nshift\nexec "$@"\n', { mode: 0o700 });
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
    status = 200; title = 'Tenant Display Name'; heading = 'Password set';
    // A case that must succeed after retries takes the longest deadline: it ends as soon as the
    // stub answers 200, so it is no slower, and a busy runner that slows each round trip cannot
    // run it out (CI runs 49023034828 and 49063126635: two refused posts outlived a 5 s deadline).
    // Only the cases that check the deadline itself set a short one, and they assert upper bounds.
    const patient = { ...env, TENANT_SLUG: 'gate-a', SETTLE_SECONDS: '120' };
    reads = [404, 200]; getCount = 0; postCount = 0;
    await run('bash', [script], { env: patient });
    assert.equal(getCount, 2);
    assert.equal(postCount, 1);
    reads = [403, 200]; getCount = 0; postCount = 0;
    await assert.rejects(run('bash', [script], { env: patient }));
    assert.equal(getCount, 1);
    assert.equal(postCount, 0);
    reads = [404, 404, 404, 404]; getCount = 0; postCount = 0;
    await assert.rejects(run('bash', [script], { env: { ...env, TENANT_SLUG: 'gate-a', SETTLE_SECONDS: '1' } }));
    assert.ok(getCount <= 2);
    assert.equal(postCount, 0);
    // A post that reaches a replica which has not observed the tenant yet is sent again.
    reads = []; posts = ['', '']; getCount = 0; postCount = 0;
    await run('bash', [script], { env: patient });
    assert.equal(getCount, 1);
    assert.equal(postCount, 3);
    // A 404 with a body, or a bodyless 404 for the stack's own admin, is final.
    reads = []; posts = ['<h1>Not found</h1>']; getCount = 0; postCount = 0;
    await assert.rejects(run('bash', [script], { env: patient }));
    assert.equal(postCount, 1);
    reads = []; posts = ['']; getCount = 0; postCount = 0;
    await assert.rejects(run('bash', [script], { env }));
    assert.equal(postCount, 1);
    // The deadline bounds the retries.
    reads = []; posts = ['', '', '', '', '', '']; getCount = 0; postCount = 0;
    await assert.rejects(run('bash', [script], { env: { ...env, TENANT_SLUG: 'gate-a', SETTLE_SECONDS: '1' } }));
    assert.ok(postCount <= 3);
    posts = [];
  } finally {
    await new Promise(resolve => server.close(resolve));
    rmSync(directory, { recursive: true, force: true });
  }
});
