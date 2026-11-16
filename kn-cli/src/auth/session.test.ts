import { describe, expect, it } from 'vitest';

import { FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, storedRecord } from '../testing/seed.ts';

async function signedIn(configure: (platform: FakePlatform) => void = () => {}) {
  const platform = new FakePlatform();
  configure(platform);
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  expect(await browserLogin(rt)).toBe(0);
  rt.captured.out = '';
  rt.captured.err = '';
  return { platform, rt };
}

describe('the session (spec p5/19 C1)', () => {
  it('refreshes within the skew', async () => {
    const { platform, rt } = await signedIn();
    const before = storedRecord(rt);
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(platform.refreshCount).toBe(0);
    rt.setNow(rt.now() + 850_000); // 50 s before expiry, within the default 60 s skew
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(platform.refreshCount).toBe(1);
    expect(storedRecord(rt)?.refreshToken).not.toBe(before?.refreshToken);
    expect(await cli(rt, ['api', 'GET', '/api/me'], undefined)).toBe(0);
    expect(platform.refreshCount).toBe(1);
  });

  it('a 401 refreshes once and resends once', async () => {
    const { platform, rt } = await signedIn();
    const record = storedRecord(rt);
    platform.access.delete(record?.accessToken ?? ''); // the server no longer takes this access token
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(platform.refreshCount).toBe(1);
    const sent = rt.requests.filter((r) => r.url.endsWith('/acme/api/me'));
    expect(sent).toHaveLength(2);
    // A second 401 after the refresh is final: exit 3, no third send
    platform.extra = (request) =>
      request.url.endsWith('/acme/api/me')
        ? new Response(JSON.stringify({ errors: [{ status: '401' }] }), {
            status: 401,
            headers: { 'Content-Type': 'application/vnd.api+json' },
          })
        : new Response(null, { status: 599 });
    rt.requests.length = 0;
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(3);
    expect(rt.requests.filter((r) => r.url.endsWith('/acme/api/me'))).toHaveLength(2);
  });

  it('invalid_grant deletes the record and fails SESSION_ENDED', async () => {
    const { platform, rt } = await signedIn();
    for (const family of platform.families.values()) family.live = false;
    expect(await cli(rt, ['api', 'GET', '/api/me', '--output', 'json'], undefined)).toBe(3);
    expect(rt.captured.err).toContain('"SESSION_ENDED"');
    expect(storedRecord(rt)).toBeNull();
  });

  it('no refresh token keeps the access token alone', async () => {
    const { platform, rt } = await signedIn((p) => {
      p.issueRefresh = false;
    });
    const record = storedRecord(rt);
    expect(record?.kind).toBe('oauth');
    expect(record?.refreshToken).toBeUndefined();
    expect(await cli(rt, ['auth', 'status', '--output', 'json', '--offline'])).toBe(0);
    expect(JSON.parse(rt.captured.out)).toMatchObject({ authenticated: true, refreshable: false });
    rt.setNow(rt.now() + 3_600_000);
    expect(await cli(rt, ['api', 'GET', '/api/me', '--output', 'json'])).toBe(3);
    expect(rt.captured.err).toContain('SESSION_ENDED');
    expect(platform.refreshCount).toBe(0);
  });
});
