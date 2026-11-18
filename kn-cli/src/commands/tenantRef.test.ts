import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { sent, world } from '../testing/world.ts';

describe('a tenant argument (kn-dev spec p5/21 C24)', () => {
  it('a slug resolves through the admin tenants list', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tenants', 'get', 'beta'])).toBe(0);
    expect(sent(rt)[0]).toBe('GET /api/admin/tenants?filter%5Bslug%5D%5Beq%5D=beta&fields%5Btenants%5D=slug');
    expect(sent(rt)[1]).toBe(`GET /api/admin/tenants/${fake.tenants[0]?.id}`);
  });

  it('none is TENANT_NOT_FOUND', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['tenants', 'get', 'gamma'])).toBe(4);
    expect(rt.captured.err).toContain('TENANT_NOT_FOUND');
    expect(await cli(rt, ['tenants', 'get', 'bad slug'])).toBe(2);
  });

  it('an id passes through', async () => {
    const { rt, fake } = await world();
    const id = fake.tenants[0]?.id as string;
    expect(await cli(rt, ['tenants', 'get', id.toUpperCase()])).toBe(0);
    expect(sent(rt)).toEqual([`GET /api/admin/tenants/${id}`]);
  });

  it('--tenant sends tenantId', async () => {
    const { rt, fake } = await world();
    const user = '0f9c2f50-0000-4000-8000-0000000000ff';
    expect(await cli(rt, ['users', 'claim-link', user, '--tenant', 'beta', '--yes'])).toBe(0);
    expect(fake.issued[0]?.attributes).toEqual({ userId: user, tenantId: fake.tenants[0]?.id });
  });
});
