import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { bodyOf, sent, world } from '../testing/world.ts';

describe('quotas (kn-dev spec p5/21 C29, C30, R19)', () => {
  it('list reads the quota category with usage', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['quotas', 'list'])).toBe(0);
    expect(sent(rt)).toEqual(['GET /api/admin/settings?filter%5Bcategory%5D%5Beq%5D=quota']);
    expect(rt.captured.out).toBe('key\tlimit\tsource\tusage\nquota.records.max\t100\tplatform\t{"used":3}\n');
  });

  it('--tenant reads the tenant routes', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['quotas', 'list', '--tenant', 'beta'])).toBe(0);
    expect(sent(rt).at(-1)).toBe(
      `GET /api/admin/tenants/${fake.tenants[0]?.id}/settings?filter%5Bcategory%5D%5Beq%5D=quota`,
    );
  });

  it('set and clear need --tenant', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['quotas', 'set', 'quota.records.max', '5', '--yes'])).toBe(2);
    expect(await cli(rt, ['quotas', 'clear', 'quota.records.max', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('--tenant is required');
    expect(rt.requests).toEqual([]);
  });

  it('a key outside the quota category is NOT_A_QUOTA', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['quotas', 'set', 'query.page-size.default', '7', '--tenant', 'beta', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('NOT_A_QUOTA');
    expect(rt.requests.some((r) => r.method !== 'GET')).toBe(false);
  });

  it('set patches the existing value else posts', async () => {
    const { rt, fake } = await world();
    const base = `/api/admin/tenants/${fake.tenants[0]?.id}`;
    expect(await cli(rt, ['quotas', 'set', 'quota.records.max', '7', '--tenant', 'beta', '--yes'])).toBe(0);
    expect(bodyOf(rt, 'POST', `${base}/setting-values`)).toEqual({
      data: { type: 'setting-values', attributes: { key: 'quota.records.max', scope: 'tenant', value: 7 } },
    });
    const id = fake.tenantValues[0]?.id as string;
    expect(await cli(rt, ['quotas', 'set', 'quota.records.max', '8', '--tenant', 'beta', '--yes'])).toBe(0);
    expect(bodyOf(rt, 'PATCH', `${base}/setting-values/${id}`)).toEqual({
      data: { type: 'setting-values', id, attributes: { value: 8 } },
    });
    expect(fake.tenantValues).toHaveLength(1);
  });

  it('none writes null', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['quotas', 'set', 'quota.records.max', 'none', '--tenant', 'beta', '--yes'])).toBe(0);
    expect(fake.tenantValues[0]?.value).toBeNull();
  });

  it('clear deletes the tenant value', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['quotas', 'clear', 'quota.records.max', '--tenant', 'beta', '--yes'])).toBe(0);
    expect(rt.captured.out).toContain('has no value of its own');
    fake.tenantValues.push({ id: 'v-1', key: 'quota.records.max', value: 3 });
    expect(await cli(rt, ['quotas', 'clear', 'quota.records.max', '--tenant', 'beta', '--yes'])).toBe(0);
    expect(sent(rt).at(-1)).toBe(`DELETE /api/admin/tenants/${fake.tenants[0]?.id}/setting-values/v-1`);
    expect(fake.tenantValues).toEqual([]);
  });

  it('a negative or non-integer limit is exit 2', async () => {
    const { rt } = await world();
    for (const bad of ['-1', '1.5', 'lots', '']) {
      expect(await cli(rt, ['quotas', 'set', 'quota.records.max', bad, '--tenant', 'beta', '--yes']), bad).toBe(2);
    }
    expect(rt.requests).toEqual([]);
  });
});
