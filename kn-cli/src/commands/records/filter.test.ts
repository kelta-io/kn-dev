import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { sent, world } from '../../testing/world.ts';

function listQuery(lines: string[]): URLSearchParams {
  const line = lines.find((r) => r.startsWith('GET /api/accounts')) ?? '';
  return new URLSearchParams(line.split('?')[1] ?? '');
}

describe('filters and sort (kn-dev spec p5/21 C10, R1, R7)', () => {
  it('field=value and field.op=value', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'accounts', '--filter', 'name=A=B', '--filter', 'amount.gte=40'])).toBe(0);
    const q = listQuery(sent(rt));
    expect(q.get('filter[name]')).toBe('A=B');
    expect(q.get('filter[amount][gte]')).toBe('40');
    expect(await cli(rt, ['records', 'list', 'accounts', '--filter', 'id.in=a,b'])).toBe(0);
  });

  it('an unknown filter field is UNKNOWN_FIELD', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'accounts', '--filter', 'amont.gt=1'])).toBe(2);
    expect(rt.captured.err).toContain('UNKNOWN_FIELD');
    expect(sent(rt).some((r) => r.startsWith('GET /api/accounts'))).toBe(false);
  });

  it('no = or an empty part is exit 2', async () => {
    const { rt } = await world();
    for (const bad of ['amount', '=1', '.eq=1', 'amount.=1']) {
      expect(await cli(rt, ['records', 'list', 'accounts', '--filter', bad]), bad).toBe(2);
    }
    expect(rt.requests).toEqual([]);
  });

  it('operator and value are sent as given', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'accounts', '--filter', 'amount.weird=not a number'])).toBe(0);
    expect(listQuery(sent(rt)).get('filter[amount][weird]')).toBe('not a number');
  });

  it('sort, fields and include', async () => {
    const { rt } = await world();
    expect(
      await cli(rt, [
        'records',
        'list',
        'accounts',
        '--sort',
        'name,-amount',
        '--fields',
        'name,amount',
        '--include',
        'owner',
      ]),
    ).toBe(0);
    const q = listQuery(sent(rt));
    expect(q.get('sort')).toBe('name,-amount');
    expect(q.get('fields[accounts]')).toBe('name,amount');
    expect(q.get('include')).toBe('owner');
  });
});
