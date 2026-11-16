import { describe, expect, it } from 'vitest';
import { groupHits, hitRoute } from './search.ts';
import { hit } from './testing.ts';

describe('groupHits', () => {
  it('groups by collection in the order of each group’s best hit, keeping rank order', () => {
    const groups = groupHits(
      [hit('tickets', '1', 'A'), hit('accounts', '2', 'B'), hit('tickets', '3', 'C')],
      new Map([['tickets', 'Tickets']]),
    );
    expect(groups).toEqual([
      { collection: 'tickets', label: 'Tickets', hits: [hit('tickets', '1', 'A'), hit('tickets', '3', 'C')] },
      { collection: 'accounts', label: 'accounts', hits: [hit('accounts', '2', 'B')] },
    ]);
  });
});

describe('hitRoute', () => {
  it('adds the record id to the collection’s record route, or gives null without one', () => {
    const found = { route: 'core.app.record', params: { collection: 'tickets' } };
    expect(hitRoute(hit('tickets', '1', 'A'), () => found)).toEqual({
      route: 'core.app.record',
      params: { collection: 'tickets', id: '1' },
    });
    expect(hitRoute(hit('tickets', '1', 'A'), () => null)).toBeNull();
  });
});
