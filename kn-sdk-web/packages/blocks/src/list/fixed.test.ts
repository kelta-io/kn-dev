/** `kn.record-list`'s fixed relative values (kn-dev spec p8/18 R14, R15). */
import { describe, expect, it } from 'vitest';
import { field, TASKS } from '../testing/fixtures.ts';
import { type FixedFilter, fixedCriteria, relativeFilters, userFilters } from './fixed.ts';

const schema = {
  ...TASKS,
  fields: [
    ...TASKS.fields,
    field('assignee', 'LOOKUP', {
      reference: { target: 'users', targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
    }),
  ],
};
const moment = { now: '2026-12-06T03:00:00Z', timeZone: 'America/Los_Angeles', userId: 'u-1' };

describe('relativeFilters', () => {
  it('binds each token by its field’s kind, in the user’s zone', () => {
    const filters: FixedFilter[] = [
      { field: 'dueOn', op: 'lte', value: { $today: 'P14D' } },
      { field: 'remindAt', op: 'gte', value: { $today: 'P0D' } },
      { field: 'remindAt', op: 'lt', value: { $now: 'PT6H' } },
      { field: 'assignee', op: 'eq', value: { $user: 'id' } },
      { field: 'title', op: 'eq', value: '$today' },
    ];
    expect(relativeFilters(filters, schema, moment)?.map((filter) => filter.value)).toEqual([
      '2026-12-19',
      '2026-12-05T08:00:00Z',
      '2026-12-06T09:00:00Z',
      'u-1',
      '$today',
    ]);
  });

  it('reads nothing for $user with no user', () => {
    expect(
      relativeFilters([{ field: 'assignee', op: 'eq', value: { $user: 'id' } }], schema, { ...moment, userId: null }),
    ).toBeNull();
  });

  it('leaves a token on the wrong field unsendable, so the list is misconfigured', () => {
    const bound = relativeFilters([{ field: 'title', op: 'eq', value: { $today: 'P0D' } }], schema, moment);
    expect(bound).toEqual([{ field: 'title', op: 'eq', value: undefined }]);
    expect(fixedCriteria(bound ?? [], schema)).toBeNull();
  });

  it('binds the caller’s node on a lookup to org-nodes and on id of org-nodes (kn-dev spec p9/13 R5)', () => {
    const tasks = {
      ...schema,
      fields: [
        ...schema.fields,
        field('orgNode', 'LOOKUP', {
          reference: { target: 'org-nodes', targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
        }),
      ],
    };
    const atNode = { ...moment, orgNodeId: 'n-a' };
    expect(
      relativeFilters([{ field: 'orgNode', op: 'eq', value: { $user: 'orgNode' } }], tasks, atNode)?.[0]?.value,
    ).toBe('n-a');
    const nodes = { ...TASKS, name: 'org-nodes' };
    expect(relativeFilters([{ field: 'id', op: 'eq', value: { $user: 'orgNode' } }], nodes, atNode)?.[0]?.value).toBe(
      'n-a',
    );
    // On `id` of another collection it cannot be bound: the list is misconfigured.
    expect(relativeFilters([{ field: 'id', op: 'eq', value: { $user: 'orgNode' } }], tasks, atNode)).toEqual([
      { field: 'id', op: 'eq', value: undefined },
    ]);
    // No node: the read returns nothing.
    expect(relativeFilters([{ field: 'orgNode', op: 'eq', value: { $user: 'orgNode' } }], tasks, moment)).toBeNull();
    expect(userFilters([{ field: 'orgNode', op: 'eq', value: { $user: 'orgNode' } }], 'u-1', null)).toBeNull();
    expect(userFilters([{ field: 'orgNode', op: 'eq', value: { $user: 'orgNode' } }], 'u-1', 'n-a')).toEqual([
      { field: 'orgNode', op: 'eq', value: 'n-a' },
    ]);
  });
});
