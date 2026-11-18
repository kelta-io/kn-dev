import { describe, expect, it } from 'vitest';

import { configWorld } from '../../testing/config.ts';
import { ORIGIN, SLUG } from '../../testing/fakes.ts';
import { cli } from '../../testing/seed.ts';

const PICKLIST = 'global-picklists';

describe('kelta config <type> list (kn-dev spec p5/20 C18)', () => {
  it('every page', async () => {
    const { rt, config } = await configWorld();
    config.pageSize = 2;
    for (const name of ['a', 'b', 'c', 'd', 'e']) config.put(PICKLIST, { name });
    expect(await cli(rt, ['config', PICKLIST, 'list', '--output', 'json'])).toBe(0);
    expect((JSON.parse(rt.captured.out) as Array<{ key: string }>).map((i) => i.key)).toEqual([
      'a',
      'b',
      'c',
      'd',
      'e',
    ]);
    const first = new URL(rt.requests.find((r) => r.url.includes('/items'))?.url ?? '');
    expect(first.searchParams.get('page[size]')).toBe('1000');
  });

  it("a next link off the tenant's API is refused", async () => {
    for (const next of [
      'https://evil.example/acme/api/admin/config/types/global-picklists/items?page[number]=2',
      `${ORIGIN}/other/api/admin/config/types/global-picklists/items?page[number]=2`,
      `/${SLUG}/ui/x`,
      `//evil.example/${SLUG}/api/x`,
    ]) {
      const { rt, config } = await configWorld();
      config.pageSize = 1;
      config.nextLink = () => next;
      config.put(PICKLIST, { name: 'a' });
      config.put(PICKLIST, { name: 'b' });
      expect(await cli(rt, ['config', PICKLIST, 'list']), next).toBe(1);
      expect(rt.captured.err).toContain('INVALID_RESPONSE');
      expect(rt.requests.every((r) => r.url.startsWith(`${ORIGIN}/${SLUG}/api/`))).toBe(true);
    }
  });

  it('filters and --prefix', async () => {
    const { rt, config } = await configWorld();
    for (const name of ['accounts.a', 'accounts.b', 'orders.a']) config.put(PICKLIST, { name });
    expect(
      await cli(rt, [
        'config',
        PICKLIST,
        'list',
        '--prefix',
        'accounts.',
        '--provenance',
        'tenant',
        '--in-tree',
        'true',
      ]),
    ).toBe(0);
    expect(
      rt.captured.out
        .trim()
        .split('\n')
        .map((l) => l.split('\t')[0]),
    ).toEqual(['accounts.a', 'accounts.b']);
    const sent = new URL(rt.requests.find((r) => r.url.includes('/items'))?.url ?? '');
    expect(sent.searchParams.get('filter[provenance]')).toBe('tenant');
    expect(sent.searchParams.get('filter[inTree]')).toBe('true');
    expect(await cli(rt, ['config', PICKLIST, 'list', '--in-tree', 'maybe'])).toBe(2);
  });

  it('text columns', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', displayName: 'Priority' });
    config.put(PICKLIST, { name: 'q' });
    expect(await cli(rt, ['config', PICKLIST, 'list'])).toBe(0);
    expect(rt.captured.out).toBe('p\ttenant\t-\tPriority\nq\ttenant\t-\t-\n');
  });
});
