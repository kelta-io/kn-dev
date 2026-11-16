import { describe, expect, it } from 'vitest';

import { profileConnection } from '../auth/session.ts';
import { readBaseUrl } from '../config/baseUrl.ts';
import { loadConfig } from '../config/store.ts';
import { QUIET } from '../http/verbose.ts';
import { BASE, FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, storedRecord } from '../testing/seed.ts';
import { fileStore, type SecretStore } from './stores.ts';

async function setup() {
  const platform = new FakePlatform();
  const rt = fakeRuntime({
    handler: platform.handler,
    env: { KN_CREDENTIAL_STORE: 'file', KN_CLI_REFRESH_SKEW_SECONDS: '3600' },
  });
  expect(await browserLogin(rt)).toBe(0);
  const config = loadConfig(rt);
  const profile = config.profiles.acme;
  if (profile === undefined) throw new Error('no profile');
  return { platform, rt, profile };
}

describe('refresh failures (spec p5/19 C17)', () => {
  it('a failed write revokes the new refresh token and deletes the old record', async () => {
    const { platform, rt, profile } = await setup();
    const real = fileStore(rt);
    const failing: SecretStore = { ...real, kind: 'file', write: async () => Promise.reject(new Error('disk full')) };
    const connection = profileConnection(rt, QUIET, { name: 'acme', profile, base: readBaseUrl(BASE), store: failing });
    await expect(connection.token()).rejects.toMatchObject({ code: 'CREDENTIAL_STORE_WRITE_FAILED', exitCode: 1 });
    expect(platform.revoked).toHaveLength(1);
    const family = [...platform.families.values()][0];
    expect(platform.revoked[0]).toBe(family?.current);
    expect(family?.live).toBe(false);
    expect(storedRecord(rt)).toBeNull();
  });

  it('a lost refresh answer is not retried (SESSION_UNCERTAIN)', async () => {
    const { platform, rt, profile } = await setup();
    const before = storedRecord(rt);
    platform.failRefresh = 'lost';
    const connection = profileConnection(rt, QUIET, {
      name: 'acme',
      profile,
      base: readBaseUrl(BASE),
      store: fileStore(rt),
    });
    await expect(connection.token()).rejects.toMatchObject({ code: 'SESSION_UNCERTAIN', exitCode: 3 });
    expect(platform.refreshCount).toBe(1);
    expect(storedRecord(rt)).toEqual(before);
  });
});
