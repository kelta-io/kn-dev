import { mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { bodyOf, sent, world } from '../testing/world.ts';

function outPath(): string {
  return path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-tenant-')), 'link');
}

const CREATE = ['tenants', 'create', '--slug', 'gamma', '--name', 'Gamma', '--admin-email', 'a@gamma.example.com'];

describe('tenants (kn-dev spec p5/21 C31, R20)', () => {
  it('list, get, create, update', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tenants', 'list', '--status', 'ACTIVE'])).toBe(0);
    expect(sent(rt).at(-1)).toBe('GET /api/admin/tenants?filter%5Bstatus%5D%5Beq%5D=ACTIVE');
    expect(rt.captured.out).toContain(`${fake.tenants[0]?.id}\tbeta\tBeta\tACTIVE\tfree`);
    expect(await cli(rt, ['tenants', 'get', 'beta', '--output', 'json'])).toBe(0);
    expect(await cli(rt, [...CREATE, '--admin-first-name', 'Ann', '--output', 'json'])).toBe(0);
    expect(bodyOf(rt, 'POST', '/api/admin/tenants')).toEqual({
      data: {
        type: 'tenants',
        attributes: { slug: 'gamma', name: 'Gamma', adminEmail: 'a@gamma.example.com', adminFirstName: 'Ann' },
      },
    });
    expect(await cli(rt, ['tenants', 'update', 'beta', '--name', 'Beta Two'])).toBe(0);
    expect(fake.tenants[0]?.name).toBe('Beta Two');
    expect(await cli(rt, ['tenants', 'update', 'beta'])).toBe(2);
    expect(await cli(rt, ['tenants', 'create', '--slug', 'x'])).toBe(2);
  });

  it('--tier is edition', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tenants', 'update', 'beta', '--tier', 'pro'])).toBe(0);
    expect(fake.tenants[0]?.edition).toBe('pro');
    expect(await cli(rt, [...CREATE, '--tier', 'pro'])).toBe(0);
    expect(
      (bodyOf(rt, 'POST', '/api/admin/tenants') as { data: { attributes: Record<string, unknown> } }).data.attributes
        .edition,
    ).toBe('pro');
  });

  it('a status change is dangerous', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['tenants', 'update', 'beta', '--status', 'SUSPENDED'])).toBe(2);
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['tenants', 'update', 'beta', '--status', 'SUSPENDED', '--yes'])).toBe(0);
    expect(fake.tenants[0]?.status).toBe('SUSPENDED');
  });

  it("create --claim-link-out mints the admin's link into a 0600 file", async () => {
    const { rt, fake } = await world();
    const out = outPath();
    expect(await cli(rt, [...CREATE, '--claim-link-out', out])).toBe(0);
    expect(statSync(out).mode & 0o777).toBe(0o600);
    const link = readFileSync(out, 'utf-8').trim();
    expect(rt.captured.out).not.toContain(link);
    expect(fake.issued[0]?.route).toBe('claim-links');
    const tenantId = (
      JSON.parse(rt.requests.find((r) => r.url.endsWith('/claim-links'))?.body ?? '{}') as {
        data: { attributes: { tenantId: string; userId: string } };
      }
    ).data.attributes;
    expect(tenantId.tenantId).not.toBe(fake.tenants[0]?.id);
    expect(tenantId.userId).toMatch(/^rec_0{20}/);
  });

  it('a failed link after a create says the tenant exists and exits 1', async () => {
    const { rt } = await world();
    const out = outPath();
    writeFileSync(out, 'taken');
    expect(await cli(rt, [...CREATE, '--claim-link-out', out])).toBe(1);
    expect(rt.captured.err).toContain('the tenant gamma was created');
    expect(rt.captured.err).toContain('kelta users claim-link');
    expect(rt.captured.err).toContain('FILE_EXISTS');
    expect(rt.captured.out).toContain('created tenant gamma');
  });
});
