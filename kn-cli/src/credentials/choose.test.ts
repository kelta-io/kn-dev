import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeKeychain, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, configOf, recordFiles } from '../testing/seed.ts';
import { chooseStore } from './stores.ts';

describe('choosing the store (spec p5/19 C13)', () => {
  it('auto falls back to file on unavailable with one notice', async () => {
    const rt = fakeRuntime({ keychain: fakeKeychain('unavailable') });
    const store = await chooseStore(rt, 'auto');
    expect(store.kind).toBe('file');
    expect(rt.captured.err.trim().split('\n')).toHaveLength(1);
    expect(rt.captured.err).toContain('file');
  });

  it('a slow keychain is waited for', async () => {
    const keychain = fakeKeychain('ok');
    keychain.delayMs = 300;
    const rt = fakeRuntime({ keychain });
    const store = await chooseStore(rt, 'auto');
    expect(store.kind).toBe('keychain');
    expect(rt.captured.err).toBe('');
  });

  it('keychain fails when unavailable', async () => {
    const rt = fakeRuntime({ keychain: fakeKeychain('unavailable') });
    await expect(chooseStore(rt, 'keychain')).rejects.toMatchObject({
      code: 'CREDENTIAL_STORE_UNAVAILABLE',
      exitCode: 3,
    });
    const platform = new FakePlatform();
    const env = fakeRuntime({
      keychain: fakeKeychain('unavailable'),
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'keychain' },
    });
    expect(await cli(env, ['auth', 'login', '--base-url', BASE, '--no-browser', '--output', 'json'])).toBe(3);
    expect(env.captured.err).toContain('CREDENTIAL_STORE_UNAVAILABLE');
    expect(env.captured.err).not.toContain('authorize?');
  });

  it('a profile reads only its recorded store', async () => {
    const keychain = fakeKeychain('ok');
    const platform = new FakePlatform();
    const rt = fakeRuntime({ keychain, handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'auto' } });
    expect(await browserLogin(rt)).toBe(0);
    expect(configOf(rt).profiles.acme?.store).toBe('keychain');
    expect(recordFiles(rt)).toEqual([]);
    expect(keychain.items.size).toBe(1);
    // A later command reads the keychain only, even when the environment now prefers the file
    const later = { ...rt, env: { ...rt.env, KN_CREDENTIAL_STORE: 'file' } };
    const calls = keychain.calls;
    expect(await cli(later as typeof rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(keychain.calls).toBeGreaterThan(calls);
    expect(recordFiles(rt)).toEqual([]);
  });
});
