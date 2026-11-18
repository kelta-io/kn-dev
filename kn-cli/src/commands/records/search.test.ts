import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { sent, world } from '../../testing/world.ts';

describe('records search (kn-dev spec p5/21 C13, R6)', () => {
  it('filter[text] and page[size]', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'search', 'acme corp', '--size', '500'])).toBe(0);
    const line = sent(rt).at(-1) ?? '';
    expect(line.startsWith('GET /api/_search?')).toBe(true);
    const q = new URLSearchParams(line.split('?')[1]);
    expect(q.get('filter[text]')).toBe('acme corp');
    expect(q.get('page[size]')).toBe('500');
  });

  it('no client length check', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'search', 'a'])).toBe(0);
    expect(sent(rt)).toHaveLength(1);
    expect(rt.captured.out).toBe('no rows\n');
  });

  it('the text columns', async () => {
    const { rt, fake } = await world();
    const a = fake.put('accounts', { name: 'Acme One' });
    const b = fake.put('accounts', { name: 'Acme Two' });
    expect(await cli(rt, ['records', 'search', 'Acme'])).toBe(0);
    expect(rt.captured.out).toBe(
      `collection\tdisplay\tid\trank\naccounts\tAcme One\t${a.id}\t1\naccounts\tAcme Two\t${b.id}\t2\n`,
    );
  });
});
