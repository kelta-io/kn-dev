import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { FakeConfig } from '../testing/config.ts';
import { BASE, FakePlatform, type FakeRuntime, fakeRuntime, json, pushableStdin, SLUG } from '../testing/fakes.ts';
import { browserLogin, cli, recordFiles, storedRecord } from '../testing/seed.ts';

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

  it('no token in any output of the config commands and approve (kn-dev spec p5/20, p5/15 C14)', async () => {
    const platform = new FakePlatform();
    const config = new FakeConfig();
    config.install(platform);
    config.put('global-picklists', { name: 'p', values: [] });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    const record = storedRecord(rt);
    rt.stdin = JSON.stringify({ deletes: [{ type: 'global-picklists', key: 'p' }] });
    const approveDigest = config.plan({ deletes: [{ type: 'global-picklists', key: 'p' }] }).digest;
    for (const argv of [
      ['config', '--verbose'],
      ['config', '--help'],
      ['config', 'global-picklists', 'list', '--verbose', '--output', 'json'],
      ['config', 'global-picklists', 'get', 'p', '--verbose'],
      ['config', 'global-picklists', 'schema'],
      ['config', 'global-picklists', 'apply', '--name', 'q', '--yes', '--verbose', '--show-values'],
      ['config', 'global-picklists', 'apply', '--name', 'r', '--verbose'],
      ['config', 'global-picklists', 'delete', 'q', '--yes', '--verbose', '--output', 'json'],
      ['config', 'no-such-type', 'list'],
      ['approve', '--digest', approveDigest, '-f', '-', '--yes', '--verbose'],
      ['approve', '--digest', approveDigest, '-f', '-', '--yes', '--verbose', '--output', 'json'],
    ]) {
      await cli(rt, argv);
    }
    const seen = rt.captured.out + rt.captured.err + nonStoreFiles(rt);
    for (const secret of [record?.accessToken, record?.refreshToken, storedRecord(rt)?.accessToken]) {
      if (secret === undefined) continue;
      expect(seen.includes(secret), 'a stored token leaked').toBe(false);
    }
    expect(rt.captured.err).toContain('Authorization: [redacted]');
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

  it('no session token, secret field value or minted token in the p5/21 commands (kn-dev spec p5/21 C11, C28)', async () => {
    const { world } = await import('../testing/world.ts');
    const { rt, fake } = await world();
    const record = storedRecord(rt);
    const secretValue = 'sk_live_LEAKCANARY42';
    rt.stdin = `${secretValue}\n`;
    await cli(rt, ['records', 'create', 'accounts', '--set', 'name=A', '--set-stdin', 'apiKey', '--verbose']);
    await cli(rt, ['records', 'create', 'accounts', '--set', `apiKey=${secretValue}`, '--verbose', '--output', 'json']);
    await cli(rt, ['records', 'list', 'accounts', '--verbose', '--output', 'json']);
    await cli(rt, ['tokens', 'create', '--name', 'ci', '--verbose']);
    const minted = fake.tokens[0]?.token as string;
    const tokenOut = rt.captured.out;
    rt.captured.out = '';
    await cli(rt, ['tokens', 'list', '--verbose', '--output', 'json']);
    await cli(rt, ['users', 'invite', fake.users[0]?.id as string, '--verbose']);
    const seen = rt.captured.out + rt.captured.err + nonStoreFiles(rt);
    for (const secret of [record?.accessToken, record?.refreshToken, secretValue, minted]) {
      if (secret === undefined) continue;
      expect(seen.includes(secret), 'a secret leaked').toBe(false);
    }
    // the minted token was printed exactly once, on stdout
    expect(tokenOut.split(minted).length - 1).toBe(1);
    expect(readFileSync(recordFiles(rt)[0] as string, 'utf-8')).not.toContain(minted);
  });

  it('mcp serve (kn-dev spec p5/22 C10)', async () => {
    const platform = new FakePlatform();
    let calls = 0;
    platform.extra = async (request) => {
      if (new URL(request.url).pathname !== `/${SLUG}/modules/kn-mcp`) return new Response(null, { status: 599 });
      calls += 1;
      const message = JSON.parse(await request.text()) as { id: number };
      // A refusal, a lost answer and an answer that echoes nothing secret.
      if (calls === 2 || !platform.authorized(request)) return json({ errors: [{ status: '401' }] }, 401);
      if (calls === 4) throw new TypeError('socket hang up');
      return json({ jsonrpc: '2.0', id: message.id, result: {} });
    };
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    const first = storedRecord(rt);
    const stdin = pushableStdin();
    rt.stdinStream = stdin.stream;
    const running = cli(rt, ['mcp', 'serve', '--verbose']);
    for (let id = 0; id < 5; id += 1) stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/list' })}\n`);
    stdin.end();
    expect(await running).toBe(0);
    for (const family of platform.families.values()) family.live = false;
    const ended = pushableStdin();
    rt.stdinStream = ended.stream;
    const again = cli(rt, ['mcp', 'serve']);
    ended.write('{"jsonrpc":"2.0","id":9,"method":"tools/list"}\n');
    ended.end();
    expect(await again).toBe(0);
    const now = storedRecord(rt);
    const seen = rt.captured.out + rt.captured.err + nonStoreFiles(rt);
    expect(rt.captured.out).toContain('SESSION_ENDED');
    for (const secret of [first?.accessToken, first?.refreshToken, now?.accessToken, now?.refreshToken]) {
      if (secret === undefined) continue;
      expect(seen.includes(secret), 'a token leaked').toBe(false);
    }
  });
});
