import { describe, expect, it } from 'vitest';

import { ORIGIN, SLUG } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { sent, world } from '../testing/world.ts';

function query(rt: Parameters<typeof sent>[0], prefix: string): URLSearchParams {
  return new URLSearchParams(
    sent(rt)
      .find((r) => r.startsWith(prefix))
      ?.split('?')[1],
  );
}

describe('audit (kn-dev spec p5/21 C32, R21)', () => {
  it('events filters category, type, user and time', async () => {
    const { rt, fake } = await world();
    expect(
      await cli(rt, [
        'audit',
        'events',
        '--category',
        'sign-in',
        '--type',
        'user.signed-in',
        '--user',
        'ada@example.com',
        '--since',
        '2026-11-01T00:00:00Z',
        '--until',
        '2026-11-02T00:00:00Z',
      ]),
    ).toBe(0);
    const q = query(rt, 'GET /api/audit-events');
    expect(q.get('filter[category][eq]')).toBe('sign-in');
    expect(q.get('filter[eventType][eq]')).toBe('user.signed-in');
    expect(q.get('filter[user][eq]')).toBe(fake.users[0]?.id);
    expect(q.get('filter[occurredAt][gte]')).toBe('2026-11-01T00:00:00Z');
    expect(q.get('filter[occurredAt][lt]')).toBe('2026-11-02T00:00:00Z');
    expect(q.get('sort')).toBe('-occurredAt');
  });

  it('config pages by links.next', async () => {
    const { rt, fake } = await world();
    fake.pageSize = 2;
    fake.nextLinks.set('/api/admin/config/audit', (page) =>
      page <= 3 ? `${ORIGIN}/${SLUG}/api/admin/config/audit?filter[before]=p${page}&page[number]=${page}` : null,
    );
    expect(
      await cli(rt, ['audit', 'config', '--type', 'collections', '--since', '2026-11-01T00:00:00Z', '--all']),
    ).toBe(0);
    const q = query(rt, 'GET /api/admin/config/audit');
    expect(q.get('filter[configType][eq]')).toBe('collections');
    expect(q.get('filter[since]')).toBe('2026-11-01T00:00:00Z');
    expect(sent(rt).filter((r) => r.startsWith('GET /api/admin/config/audit'))).toHaveLength(3);
  });

  it('platform filters by tenant', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['audit', 'platform', '--tenant', 'beta', '--type', 'tenant.created'])).toBe(0);
    const q = query(rt, 'GET /api/admin/audit-events');
    expect(q.get('filter[targetTenantId][eq]')).toBe(fake.tenants[0]?.id);
    expect(q.get('filter[eventType][eq]')).toBe('tenant.created');
  });

  it('a non-RFC-3339 --since is exit 2', async () => {
    const { rt } = await world();
    for (const bad of ['yesterday', '2026-11-01', '2026-13-01T00:00:00Z']) {
      expect(await cli(rt, ['audit', 'events', '--since', bad]), bad).toBe(2);
    }
    expect(await cli(rt, ['audit', 'config', '--until', 'now'])).toBe(2);
    expect(rt.requests).toEqual([]);
  });
});
