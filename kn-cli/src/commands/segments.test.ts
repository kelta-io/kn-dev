import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { sent, world } from '../testing/world.ts';

describe('path segments (kn-dev spec p5/21 C8)', () => {
  it('empty, slash, backslash, control, dot and dot-dot are INVALID_ARGUMENTS before any request', async () => {
    const { rt } = await world();
    for (const bad of ['', 'a/b', 'a\\b', 'a\u0001b', '.', '..']) {
      for (const argv of [
        ['records', 'list', bad],
        ['records', 'get', 'accounts', bad],
        ['flow-runs', 'get', bad],
        ['flow-runs', 'cancel', bad, '--yes'],
        ['tokens', 'revoke', bad, '--yes'],
        ['quotas', 'clear', bad, '--tenant', 'beta', '--yes'],
      ]) {
        expect(await cli(rt, argv), JSON.stringify(argv)).toBe(2);
      }
    }
    expect(rt.captured.err).toContain('INVALID_ARGUMENTS');
    expect(rt.requests).toEqual([]);
  });

  it('ids are percent-encoded as one segment', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'get', 'accounts', 'a b?c#d'])).toBe(4);
    expect(rt.requests.at(-1)?.url).toBe('https://kelta.example/acme/api/accounts/a%20b%3Fc%23d');
  });

  it('records list me reads no /api/me', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'me'])).toBe(4);
    expect(sent(rt).some((r) => r.startsWith('GET /api/me'))).toBe(false);
  });
});
