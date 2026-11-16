import { describe, expect, it } from 'vitest';

import { readBaseUrl } from '../config/baseUrl.ts';
import { emptyConfig } from '../config/store.ts';
import { BASE, FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, configOf, storedRecord } from '../testing/seed.ts';
import { bindProfile } from './binding.ts';

describe('profile binding (spec p5/19 C7, R6)', () => {
  it('first login names the profile after the slug', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    const config = configOf(rt);
    expect(config.defaultProfile).toBe('acme');
    expect(config.profiles.acme).toMatchObject({ baseUrl: BASE, method: 'oauth', store: 'file' });
    expect(bindProfile(emptyConfig(), undefined, readBaseUrl(BASE))).toEqual({
      name: 'acme',
      existing: null,
      makeDefault: true,
    });
  });

  it('another base URL without --profile changes nothing', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    const before = JSON.stringify(configOf(rt));
    const record = storedRecord(rt);
    const requests = rt.requests.length;
    expect(
      await cli(rt, ['auth', 'login', '--base-url', 'https://kelta.example/other', '--no-browser', '--output', 'json']),
    ).toBe(2);
    expect(rt.captured.err).toContain('PROFILE_TENANT_MISMATCH');
    expect(rt.requests.length).toBe(requests);
    expect(JSON.stringify(configOf(rt))).toBe(before);
    expect(storedRecord(rt)).toEqual(record);
  });

  it('names are 1-64 of [A-Za-z0-9._-]', () => {
    const base = readBaseUrl(BASE);
    for (const good of ['a', 'A.b_c-1', 'x'.repeat(64)]) expect(bindProfile(emptyConfig(), good, base).name).toBe(good);
    for (const bad of ['', 'x'.repeat(65), 'a b', 'a/b', '..', 'é']) {
      expect(() => bindProfile(emptyConfig(), bad, base)).toThrow(
        expect.objectContaining({ code: 'INVALID_ARGUMENTS' }),
      );
    }
  });
});
