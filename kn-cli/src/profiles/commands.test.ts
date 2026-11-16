import { describe, expect, it } from 'vitest';

import { FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, configOf, recordFiles, storedRecord } from '../testing/seed.ts';

async function twoProfiles() {
  const platform = new FakePlatform();
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  expect(await browserLogin(rt)).toBe(0);
  expect(await browserLogin(rt, ['--profile', 'second'])).toBe(0);
  rt.captured.out = '';
  rt.captured.err = '';
  return { platform, rt };
}

describe('profile commands (spec p5/19 C8, R5)', () => {
  it('rename moves no secret', async () => {
    const { rt } = await twoProfiles();
    const files = recordFiles(rt).sort();
    const id = configOf(rt).profiles.second?.id;
    expect(await cli(rt, ['profile', 'rename', 'second', 'renamed'])).toBe(0);
    expect(recordFiles(rt).sort()).toEqual(files);
    expect(configOf(rt).profiles.renamed?.id).toBe(id);
    expect(configOf(rt).profiles.second).toBeUndefined();
    expect(await cli(rt, ['api', 'GET', '/api/me', '--profile', 'renamed'])).toBe(0);
    expect(await cli(rt, ['profile', 'rename', 'renamed', 'acme', '--output', 'json'])).toBe(5);
    expect(rt.captured.err).toContain('PROFILE_EXISTS');
    expect(await cli(rt, ['profile', 'show', 'nope', '--output', 'json'])).toBe(4);
    expect(await cli(rt, ['profile', 'use', 'nope'])).toBe(4);
  });

  it('remove signs out first', async () => {
    const { platform, rt } = await twoProfiles();
    const id = configOf(rt).profiles.second?.id;
    const before = recordFiles(rt).length;
    expect(await cli(rt, ['profile', 'remove', 'second'])).toBe(0);
    expect(platform.revoked).toHaveLength(1);
    expect(recordFiles(rt)).toHaveLength(before - 1);
    expect(recordFiles(rt).some((f) => f.includes(id ?? '?'))).toBe(false);
    rt.captured.out = '';
    expect(await cli(rt, ['profile', 'list', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out)).toEqual([
      { name: 'acme', baseUrl: 'https://kelta.example/acme', method: 'oauth', store: 'file', active: true },
    ]);
    expect(storedRecord(rt)).not.toBeNull();
  });
});
