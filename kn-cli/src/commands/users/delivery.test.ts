import { describe, expect, it } from 'vitest';

import { ISSUER } from '../../testing/fakes.ts';
import { cli } from '../../testing/seed.ts';
import { world } from '../../testing/world.ts';

const ID = '0f9c2f50-0000-4000-8000-000000000001';

describe('invite and reset are delivery requests (kn-dev spec p5/21 C22, R14, R15)', () => {
  it('invite posts user-invitations to the issuer and prints the operation id', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'invite', ID, '--output', 'json'])).toBe(0);
    const post = rt.requests.find((r) => r.method === 'POST');
    expect(post?.url).toBe(`${ISSUER}/user-invitations`);
    expect(post?.headers['content-type']).toBe('application/vnd.api+json');
    expect(post?.headers.accept).toBe('application/vnd.api+json');
    expect(JSON.parse(post?.body ?? '{}')).toEqual({ data: { type: 'user-invitations', attributes: { userId: ID } } });
    const doc = JSON.parse(rt.captured.out) as { data: { type: string; attributes: { state: string } } };
    expect(doc.data).toMatchObject({ type: 'user-invitations', attributes: { state: 'PENDING' } });
    expect(fake.issued.map((i) => i.route)).toEqual(['user-invitations']);
  });

  it('reset-password is dangerous', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'reset-password', ID])).toBe(2);
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['users', 'reset-password', ID, '--yes'])).toBe(0);
    expect(fake.issued.map((i) => i.route)).toEqual(['admin-password-resets']);
    expect(rt.requests.at(-1)?.url).toBe(`${ISSUER}/admin-password-resets`);
  });

  it('the answer says queued, not delivered', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['users', 'invite', ID])).toBe(0);
    expect(rt.captured.out).toMatch(
      /^invitation queued for .+: operation \S+, link valid until 2026-12-01T00:00:00Z\. The mail is queued, not yet delivered\.\n$/,
    );
  });
});
