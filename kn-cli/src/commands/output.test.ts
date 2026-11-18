import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { world } from '../testing/world.ts';

describe('output (kn-dev spec p5/21 C7, R8)', () => {
  it('json prints the document unchanged', async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', { name: 'A' });
    expect(await cli(rt, ['records', 'list', 'accounts', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out)).toEqual({
      data: [{ type: 'accounts', id: record.id, attributes: { name: 'A' }, relationships: {} }],
      links: { next: null },
    });
  });

  it('--all merges data and included without duplicates', async () => {
    const { rt, fake } = await world();
    let page = 0;
    fake.answers.set('GET /api/accounts', () => {
      page += 1;
      return new Response(
        JSON.stringify({
          data: [{ type: 'accounts', id: `a${page}` }],
          included: [
            { type: 'users', id: 'u1' },
            { type: 'users', id: `u${page + 1}` },
          ],
          links: { next: page < 2 ? '/acme/api/accounts?page[number]=2' : null },
        }),
        { headers: { 'Content-Type': 'application/vnd.api+json' } },
      );
    });
    expect(await cli(rt, ['records', 'list', 'accounts', '--all', '--output', 'json'])).toBe(0);
    const doc = JSON.parse(rt.captured.out) as { data: Array<{ id: string }>; included: Array<{ id: string }> };
    expect(doc.data.map((d) => d.id)).toEqual(['a1', 'a2']);
    expect(doc.included.map((d) => d.id)).toEqual(['u1', 'u2', 'u3']);
  });

  it('the text table is id, display field, then fields', async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', {
      name: 'Acme',
      amount: 3,
      big: 9,
      ratio: 0.5,
      price: 2,
      share: 1,
      done: true,
    });
    record.relationships.owner = { data: { type: 'users', id: 'u-9' } };
    expect(await cli(rt, ['records', 'list', 'accounts'])).toBe(0);
    expect(rt.captured.out).toBe(`id\tname\tamount\tbig\tratio\tprice\tshare\n${record.id}\tAcme\t3\t9\t0.5\t2\t1\n`);
    expect(await cli(rt, ['records', 'list', 'accounts', '--fields', 'owner,done'])).toBe(0);
    expect(rt.captured.out.split('\n').slice(-3, -1)).toEqual([
      'id\tname\towner\tdone',
      `${record.id}\tAcme\tu-9\ttrue`,
    ]);
  });

  it('no rows', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'accounts'])).toBe(0);
    expect(rt.captured.out).toBe('no rows\n');
    expect(await cli(rt, ['records', 'list', 'accounts', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out.slice('no rows\n'.length)).data).toEqual([]);
  });

  it('a hidden field is absent', async () => {
    const { rt, fake } = await world();
    fake.put('accounts', { name: 'A', apiKey: 'hidden-value' });
    expect(await cli(rt, ['records', 'list', 'accounts', '--fields', 'name,apiKey'])).toBe(0);
    expect(rt.captured.out).not.toContain('hidden-value');
    expect(rt.captured.out.split('\n')[1]).toMatch(/\tA\t-$/);
  });
});
