import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { sent, world } from '../../testing/world.ts';

describe('a user argument (kn-dev spec p5/21 C20, C21)', () => {
  it('an email is lower-cased and resolved', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'invite', 'ADA@Example.com'])).toBe(0);
    expect(sent(rt)[0]).toBe(
      'GET /api/users?filter%5Bemail%5D%5Beq%5D=ada%40example.com&fields%5Busers%5D=email%2Cstatus',
    );
    expect(fake.issued[0]?.attributes).toEqual({ userId: fake.users[0]?.id });
  });

  it('none is USER_NOT_FOUND', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'invite', 'nobody@example.com'])).toBe(4);
    expect(rt.captured.err).toContain('USER_NOT_FOUND');
    expect(fake.issued).toEqual([]);
    expect(await cli(rt, ['users', 'invite', 'not-an-email'])).toBe(2);
  });

  it('--tenant takes only an id', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'invite', 'ada@example.com', '--tenant', 'beta'])).toBe(2);
    expect(fake.issued).toEqual([]);
    const id = '0f9c2f50-0000-4000-8000-0000000000ff';
    expect(await cli(rt, ['users', 'invite', id, '--tenant', 'beta'])).toBe(0);
    expect(fake.issued[0]?.attributes).toEqual({ userId: id, tenantId: fake.tenants[0]?.id });
  });
});
