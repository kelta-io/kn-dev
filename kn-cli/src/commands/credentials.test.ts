import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime, token } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { envWorld, FakeWorld } from '../testing/world.ts';

const USER = '0f9c2f50-0000-4000-8000-000000000001';

function commands(): string[][] {
  const out = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-pat-')), 'link');
  return [
    ['tokens', 'create', '--name', 'x'],
    ['users', 'invite', USER],
    ['users', 'reset-password', USER, '--yes'],
    ['users', 'claim-link', USER, '--yes'],
    ['tenants', 'create', '--slug', 'g', '--name', 'G', '--admin-email', 'a@g.example.com', '--claim-link-out', out],
  ];
}

describe('a credential-issuing command needs a session (kn-dev spec p5/21 C4)', () => {
  it('each credential-issuing command refuses a PAT profile and a klt_ KN_API_TOKEN with SESSION_REQUIRED before any request', async () => {
    const { rt } = envWorld();
    for (const argv of commands()) {
      rt.requests.length = 0;
      rt.captured.err = '';
      expect(await cli(rt, [...argv, '--output', 'json']), argv.join(' ')).toBe(3);
      expect(rt.captured.err).toContain('SESSION_REQUIRED');
      expect(rt.captured.err).toContain('kelta auth login');
      expect(rt.requests, argv.join(' ')).toEqual([]);
    }

    const platform = new FakePlatform();
    new FakeWorld().install(platform);
    const pat = token('klt');
    platform.pats.set('p', { id: 'tok-1', token: pat });
    const profile = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    profile.stdin = `${pat}\n`;
    expect(await cli(profile, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
    for (const argv of commands()) {
      profile.requests.length = 0;
      expect(await cli(profile, argv), argv.join(' ')).toBe(3);
      expect(profile.requests).toEqual([]);
    }
  });

  it('a non-PAT environment token is sent', async () => {
    const { rt } = envWorld('opaque-access-token');
    expect(await cli(rt, ['tokens', 'create', '--name', 'x'])).toBe(0);
  });
});
