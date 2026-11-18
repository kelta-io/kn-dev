import { describe, expect, it } from 'vitest';

import { ISSUER, json } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { envWorld, world } from '../testing/world.ts';

const USER = '0f9c2f50-0000-4000-8000-000000000001';

describe('the issuer client (kn-dev spec p5/21 C3)', () => {
  it("issuer routes use the profile's recorded issuer", async () => {
    const { rt } = await world();
    expect(await cli(rt, ['users', 'invite', USER])).toBe(0);
    expect(rt.requests.map((r) => r.url)).toEqual([`${ISSUER}/user-invitations`]);
    expect(rt.requests[0]?.headers.authorization).toMatch(/^Bearer at_/);
  });

  it('no redirect is followed', async () => {
    const { rt, fake } = await world();
    fake.answers.set(
      'POST /auth/acme/claim-links',
      () => new Response(null, { status: 302, headers: { Location: 'https://evil.example/' } }),
    );
    expect(await cli(rt, ['users', 'claim-link', USER, '--yes'])).toBe(1);
    expect(rt.captured.err).toContain('REDIRECT_REFUSED');
    expect(rt.requests.every((r) => r.redirect === 'manual')).toBe(true);
    expect(rt.requests.some((r) => r.url.startsWith('https://evil.example'))).toBe(false);
  });

  it('Authorization is redacted in --verbose', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['users', 'invite', USER, '--verbose'])).toBe(0);
    const bearer = rt.requests[0]?.headers.authorization?.replace('Bearer ', '') as string;
    expect(rt.captured.err).toContain('Authorization: [redacted]');
    expect(rt.captured.err).not.toContain(bearer);
  });

  it('an environment connection reads config.json and discovery', async () => {
    const { rt } = envWorld('opaque-access-token');
    expect(await cli(rt, ['users', 'invite', USER])).toBe(0);
    expect(rt.requests.map((r) => r.url)).toEqual([
      'https://kelta.example/cli/config.json',
      `${ISSUER}/.well-known/openid-configuration`,
      `${ISSUER}/user-invitations`,
    ]);
  });

  it('a mismatched discovery issuer is ISSUER_MISMATCH', async () => {
    const { rt, platform } = envWorld('opaque-access-token');
    platform.extra = async (request) =>
      new URL(request.url).pathname.endsWith('/.well-known/openid-configuration')
        ? json({ issuer: 'https://other.example/auth/acme' })
        : new Response(null, { status: 599 });
    expect(await cli(rt, ['users', 'invite', USER])).toBe(3);
    expect(rt.captured.err).toContain('ISSUER_MISMATCH');
    expect(rt.requests.some((r) => r.method === 'POST')).toBe(false);
  });
});
