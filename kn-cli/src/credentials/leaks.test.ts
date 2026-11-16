import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, type FakeRuntime, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, storedRecord } from '../testing/seed.ts';

/** Every file under the config directory except the store's records. */
function nonStoreFiles(rt: FakeRuntime): string {
  let text = '';
  const walk = (dir: string): void => {
    for (const name of readdirSync(dir)) {
      const file = path.join(dir, name);
      if (statSync(file).isDirectory()) {
        if (name !== 'credentials') walk(file);
      } else text += readFileSync(file, 'utf-8');
    }
  };
  walk(rt.dir);
  return text;
}

describe('no secret outside the store (spec p5/19 C15)', () => {
  it("no secret in config.json, stdout, stderr, errors, the stamp or a child's env", async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'file', KN_CLI_REFRESH_SKEW_SECONDS: '3600' },
    });
    rt.tty.stderr = true; // the passive check runs and writes its stamp
    expect(await browserLogin(rt)).toBe(0);
    const record = storedRecord(rt);
    const canaries = [record?.accessToken, record?.refreshToken].filter((v): v is string => typeof v === 'string');
    for (const argv of [
      ['auth', 'status'],
      ['auth', 'status', '--output', 'json'],
      ['profile', 'list', '--output', 'json'],
      ['profile', 'show'],
      ['api', 'GET', '/api/me', '--verbose'],
      ['api', 'GET', '/api/nothing', '--verbose', '--output', 'json'],
      ['version'],
    ]) {
      await cli(rt, argv);
    }
    const seen = rt.captured.out + rt.captured.err + nonStoreFiles(rt) + JSON.stringify(rt.spawned);
    const now = storedRecord(rt);
    for (const secret of [...canaries, now?.accessToken, now?.refreshToken]) {
      if (secret === undefined) continue;
      expect(seen.includes(secret), 'a stored token leaked').toBe(false);
    }
    // the authorization code and the verifier never appear either
    const tokenRequests = rt.requests.filter((r) => r.url.endsWith('/oauth2/token'));
    const verifier = new URLSearchParams(tokenRequests[0]?.body).get('code_verifier') ?? 'none';
    expect(seen.includes(verifier)).toBe(false);
  });

  it('--verbose prints no issuer body and no cookie', async () => {
    const platform = new FakePlatform();
    platform.extra = (request) =>
      request.url.endsWith('/api/me')
        ? new Response('{"data":{}}', {
            headers: { 'Content-Type': 'application/vnd.api+json', 'Set-Cookie': 'sid=leak' },
          })
        : new Response(null, { status: 599 });
    const rt = fakeRuntime({
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'file', KN_CLI_REFRESH_SKEW_SECONDS: '3600' },
    });
    expect(await browserLogin(rt)).toBe(0);
    rt.captured.err = '';
    expect(await cli(rt, ['api', 'GET', '/api/me', '--verbose', '--header', 'X-Trace: 1'])).toBe(0);
    expect(rt.captured.err).toContain('Authorization: [redacted]');
    expect(rt.captured.err).toContain('(issuer; body not shown)');
    expect(rt.captured.err.toLowerCase()).not.toContain('cookie');
    expect(rt.captured.err).not.toContain('refresh_token');
    expect(rt.captured.err).not.toContain('access_token');
  });

  it('a child gets no KN_API_TOKEN', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'file', KN_API_TOKEN: 'klt_childcanary' },
    });
    const running = cli(rt, ['auth', 'login', '--base-url', BASE, '--timeout', '10']);
    const { until } = await import('../testing/seed.ts');
    await until(() => (rt.spawned.length > 0 ? true : null));
    expect(rt.spawned[0]?.env.KN_API_TOKEN).toBeUndefined();
    expect(JSON.stringify(rt.spawned)).not.toContain('klt_childcanary');
    const { authorizeUrlOf } = await import('../testing/seed.ts');
    const authorize = authorizeUrlOf(rt.captured.err);
    const redirect = new URL(authorize?.searchParams.get('redirect_uri') ?? '');
    redirect.search = `code=c&state=${authorize?.searchParams.get('state')}`;
    await fetch(redirect);
    expect(await running).toBe(0);
  });
});
