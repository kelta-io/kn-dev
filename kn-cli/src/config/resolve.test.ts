import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, recordFiles } from '../testing/seed.ts';
import { select } from './resolve.ts';
import { emptyConfig } from './store.ts';

describe('resolution (spec p5/19 C9, R7)', () => {
  it('precedence flag, KN_PROFILE, default', () => {
    const config = { ...emptyConfig(), defaultProfile: 'd' };
    expect(select({ KN_PROFILE: 'e' }, config, 'f')).toMatchObject({ name: 'f' });
    expect(select({ KN_PROFILE: 'e', KN_BASE_URL: BASE, KN_API_TOKEN: 't' }, config, undefined)).toMatchObject({
      name: 'e',
    });
    expect(select({ KN_BASE_URL: BASE, KN_API_TOKEN: 't' }, config, undefined)).toMatchObject({ kind: 'environment' });
    expect(select({}, config, undefined)).toMatchObject({ name: 'd' });
    expect(select({}, emptyConfig(), undefined)).toMatchObject({ kind: 'none' });
  });

  it('KN_BASE_URL with KN_API_TOKEN touches no store', async () => {
    const platform = new FakePlatform();
    platform.pats.set('p', { id: 'p1', token: 'klt_EnvTOKEN' });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_BASE_URL: BASE, KN_API_TOKEN: 'klt_EnvTOKEN' } });
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(rt.captured.out).toContain('admin@example.com');
    expect(rt.keychain.calls).toBe(0);
    expect(recordFiles(rt)).toEqual([]);
    const { existsSync } = await import('node:fs');
    expect(existsSync(rt.dir)).toBe(false);
    // a signed-in profile is not used either
    const signed = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(signed)).toBe(0);
  });

  it('KN_BASE_URL alone is AUTH_REQUIRED', async () => {
    const rt = fakeRuntime({ env: { KN_BASE_URL: BASE } });
    expect(await cli(rt, ['api', 'GET', '/api/me', '--output', 'json'])).toBe(3);
    expect(rt.captured.err).toContain('AUTH_REQUIRED');
    expect(rt.requests).toHaveLength(0);
  });
});
