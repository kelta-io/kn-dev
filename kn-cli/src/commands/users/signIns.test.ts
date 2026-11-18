import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { sent, world } from '../../testing/world.ts';

describe('users sign-ins (kn-dev spec p5/21 C25, R16)', () => {
  it('filters category sign-in and the user, newest first', async () => {
    const { rt, fake } = await world();
    expect(await cli(rt, ['users', 'sign-ins', 'bob@example.com'])).toBe(0);
    const line = sent(rt).find((r) => r.startsWith('GET /api/audit-events')) ?? '';
    const q = new URLSearchParams(line.split('?')[1]);
    expect(q.get('filter[category][eq]')).toBe('sign-in');
    expect(q.get('filter[user][eq]')).toBe(fake.users[1]?.id);
    expect(q.get('sort')).toBe('-occurredAt');
    expect(rt.captured.out.split('\n')[0]).toBe('occurredAt\teventType\toutcome\treason\tid');
  });
});
