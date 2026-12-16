import { describe, expect, it } from 'vitest';

import { firableTransitions, transitionSets } from './transitions.ts';

const entry = {
  lifecycle: 'quote-flow',
  field: 'stage',
  state: 'draft',
  available: [
    { name: 'submit', displayName: 'Submit', to: 'review', reason: 'none', approvalOnly: true },
    { name: 'retract', displayName: 'Retract', to: 'void', reason: 'required', inputs: ['note', 7] },
    { name: 7 },
  ],
};

describe('transitionSets', () => {
  it('reads meta.transitions and drops malformed members', () => {
    const sets = transitionSets({ meta: { transitions: [entry, { lifecycle: 'x' }, 'no'] } });
    expect(sets).toHaveLength(1);
    expect(sets[0]?.available.map((t) => t.name)).toEqual(['submit', 'retract']);
    expect(sets[0]?.available[1]).toMatchObject({ reason: 'required', effectiveDate: 'none', inputs: ['note'] });
  });

  it('is empty without the member', () => {
    expect(transitionSets({})).toEqual([]);
    expect(transitionSets({ meta: { transitions: 'x' } })).toEqual([]);
  });

  it('offers only what a person fires', () => {
    const [set] = transitionSets({ meta: { transitions: [entry] } });
    expect(set && firableTransitions(set).map((t) => t.name)).toEqual(['retract']);
  });
});
