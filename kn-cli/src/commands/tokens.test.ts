import { readFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { cli, recordFiles } from '../testing/seed.ts';
import { bodyOf, sent, world } from '../testing/world.ts';
import { expiresAtOf } from './tokens.ts';

const DAY = 86_400_000;

describe('tokens (kn-dev spec p5/21 C26–C28, R17, R18)', () => {
  it('own routes without --user, admin routes with it', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'ci'])).toBe(0);
    expect(rt.requests.at(-1)?.url).toBe('https://kelta.example/acme/api/me/tokens');
    const bob = fake.users[1]?.id;
    expect(await cli(rt, ['tokens', 'create', '--name', 'ci', '--user', 'bob@example.com', '--yes'])).toBe(0);
    expect(sent(rt).at(-1)).toBe(`POST /api/admin/users/${bob}/tokens`);
    expect(await cli(rt, ['tokens', 'list', '--user', 'bob@example.com'])).toBe(0);
    expect(sent(rt).at(-1)).toBe(`GET /api/admin/users/${bob}/tokens`);
    expect(await cli(rt, ['tokens', 'revoke', 't-1', '--user', bob as string, '--yes'])).toBe(0);
    expect(sent(rt).at(-1)).toBe(`DELETE /api/admin/users/${bob}/tokens/t-1`);
  });

  it('list shows no token', async () => {
    const { rt, platform } = await world();
    platform.pats.set('p', { id: 'tok-1', token: 'klt_SECRETLISTVALUE' });
    expect(await cli(rt, ['tokens', 'list'])).toBe(0);
    expect(rt.captured.out.split('\n')[0]).toBe('id\tname\ttokenPrefix\tcreatedAt\texpiresAt\tlastUsedAt');
    expect(rt.captured.out).toContain('tok-1');
    expect(rt.captured.out).not.toContain('klt_SECRETLISTVALUE');
  });

  it('revoke is dangerous', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['tokens', 'revoke', 'tok-1'])).toBe(2);
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['tokens', 'revoke', 'tok-1', '--yes'])).toBe(0);
    expect(sent(rt).at(-1)).toBe('DELETE /api/me/tokens/tok-1');
  });

  it('--expires-in is now plus days, default 30', async () => {
    const now = Date.parse('2026-11-18T00:00:00Z');
    expect(expiresAtOf({}, now)).toBe(new Date(now + 30 * DAY).toISOString());
    expect(expiresAtOf({ expiresIn: '2' }, now)).toBe(new Date(now + 2 * DAY).toISOString());
    for (const bad of ['0', '-1', '1.5', 'x'])
      expect(() => expiresAtOf({ expiresIn: bad }, now)).toThrow(/INVALID_ARGUMENTS/);
    const { rt } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'a'])).toBe(0);
    const sentAt = Date.parse(
      String(
        (bodyOf(rt, 'POST', '/api/me/tokens') as { data: { attributes: { expiresAt: string } } }).data.attributes
          .expiresAt,
      ),
    );
    expect(sentAt - rt.now()).toBe(30 * DAY);
  });

  it('--expires-at is sent as given', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'a', '--expires-at', '2027-01-01T00:00:00+01:00'])).toBe(0);
    expect(bodyOf(rt, 'POST', '/api/me/tokens')).toEqual({
      data: { type: 'personal-access-tokens', attributes: { name: 'a', expiresAt: '2027-01-01T00:00:00+01:00' } },
    });
    expect(await cli(rt, ['tokens', 'create', '--name', 'a', '--expires-at', 'tomorrow'])).toBe(2);
    expect(
      await cli(rt, ['tokens', 'create', '--name', 'a', '--expires-at', '2027-01-01T00:00:00Z', '--expires-in', '3']),
    ).toBe(2);
    expect(await cli(rt, ['tokens', 'create'])).toBe(2);
  });

  it('no client cap', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'long', '--expires-in', '3650'])).toBe(0);
  });

  it('--user makes create dangerous', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'x', '--user', 'bob@example.com'])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(rt.requests.some((r) => r.method === 'POST')).toBe(false);
  });

  it('the token is on stdout once, the notice on stderr', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'ci'])).toBe(0);
    const minted = fake.tokens[0]?.token as string;
    expect(rt.captured.out).toBe(`${minted}\n`);
    expect(rt.captured.err).toContain('it is not shown again');
    expect(rt.captured.err).not.toContain(minted);
  });

  it('json prints the document', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'ci', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out).data.attributes.token).toBe(fake.tokens[0]?.token);
    expect(rt.captured.err).toBe('');
  });

  it('the store, config and verbose output hold no minted token', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tokens', 'create', '--name', 'ci', '--verbose'])).toBe(0);
    const minted = fake.tokens[0]?.token as string;
    expect(rt.captured.err).not.toContain(minted);
    const files = [path.join(rt.dir, 'config.json'), ...recordFiles(rt)];
    for (const file of files) expect(readFileSync(file, 'utf-8')).not.toContain(minted);
  });
});
