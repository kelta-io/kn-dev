import { describe, expect, it } from 'vitest';

import { ORIGIN, SLUG } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { sent, world } from '../testing/world.ts';

async function rows(n: number) {
  const w = await world();
  w.fake.pageSize = 2;
  for (let i = 0; i < n; i += 1) w.fake.put('accounts', { name: `r${i}` });
  return w;
}

describe('pages (kn-dev spec p5/21 C5, C6, R2)', () => {
  it('--all follows links.next through numbered and keyset pages', async () => {
    const { rt } = await rows(5);
    expect(await cli(rt, ['records', 'list', 'accounts', '--all', '--output', 'json'])).toBe(0);
    const doc = JSON.parse(rt.captured.out) as { data: unknown[]; meta: { pages: number; truncated: boolean } };
    expect(doc.data).toHaveLength(5);
    expect(doc.meta).toEqual({ pages: 3, truncated: false });

    const keyset = await world();
    keyset.fake.pageSize = 2;
    keyset.fake.nextLinks.set('/api/admin/config/audit', (page) =>
      page <= 3 ? `${ORIGIN}/${SLUG}/api/admin/config/audit?filter[before]=pos${page}&page[number]=${page}` : null,
    );
    expect(await cli(keyset.rt, ['audit', 'config', '--all', '--output', 'json'])).toBe(0);
    expect((JSON.parse(keyset.rt.captured.out) as { data: unknown[] }).data).toHaveLength(5);
    expect(
      sent(keyset.rt).filter((r) => r.includes('filter%5Bbefore%5D') || r.includes('filter[before]')),
    ).toHaveLength(2);
  });

  it('a next link off the tenant API is NEXT_LINK_REFUSED and prints nothing', async () => {
    for (const next of [
      'https://evil.example/acme/api/accounts?page[number]=2',
      `${ORIGIN}/other/api/accounts?page[number]=2`,
      `/${SLUG}/ui/accounts`,
      `//evil.example/${SLUG}/api/accounts`,
      `${ORIGIN}.evil.example/${SLUG}/api/accounts`,
    ]) {
      const { rt, fake } = await rows(3);
      fake.nextLinks.set('/api/accounts', () => next);
      expect(await cli(rt, ['records', 'list', 'accounts', '--all']), next).toBe(1);
      expect(rt.captured.err).toContain('NEXT_LINK_REFUSED');
      expect(rt.captured.out).toBe('');
      expect(rt.requests.every((r) => r.url.startsWith(`${ORIGIN}/${SLUG}/api/`))).toBe(true);
    }
  });

  it('a next link with a dot segment is refused', async () => {
    for (const next of [`/${SLUG}/api/../admin/x`, `/${SLUG}/api/./accounts`, `/${SLUG}/api/%2e%2e/x`]) {
      const { rt, fake } = await rows(3);
      fake.nextLinks.set('/api/accounts', () => next);
      expect(await cli(rt, ['records', 'list', 'accounts', '--all']), next).toBe(1);
      expect(rt.captured.err).toContain('NEXT_LINK_REFUSED');
    }
  });

  it('--max stops, warns once and exits 0', async () => {
    const { rt } = await rows(5);
    expect(await cli(rt, ['records', 'list', 'accounts', '--all', '--max', '3', '--output', 'json'])).toBe(0);
    const doc = JSON.parse(rt.captured.out) as { data: unknown[]; meta: { truncated: boolean } };
    expect(doc.data).toHaveLength(3);
    expect(doc.meta.truncated).toBe(true);
    expect(rt.captured.err.match(/stopped at 3: more rows exist/g)).toHaveLength(1);
    expect(sent(rt).filter((r) => r.startsWith('GET /api/accounts'))).toHaveLength(2);
    expect(await cli(rt, ['records', 'list', 'accounts', '--all', '--max', '0'])).toBe(2);
  });

  it('--size is sent as page[size] unclamped', async () => {
    const { rt } = await rows(1);
    expect(await cli(rt, ['records', 'list', 'accounts', '--size', '5000'])).toBe(0);
    expect(sent(rt).at(-1)).toContain('page%5Bsize%5D=5000');
    expect(await cli(rt, ['records', 'list', 'accounts', '--size', '0'])).toBe(2);
  });

  it('one page says more rows exist', async () => {
    const { rt } = await rows(3);
    expect(await cli(rt, ['records', 'list', 'accounts'])).toBe(0);
    expect(rt.captured.out.trim().split('\n').at(-1)).toBe('more rows: use --all');
    expect(sent(rt).filter((r) => r.startsWith('GET /api/accounts'))).toHaveLength(1);
  });
});
