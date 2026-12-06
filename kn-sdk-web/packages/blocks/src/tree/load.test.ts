/** A level's relative values bound for the reader (kn-dev spec p8/18 R13, R15, R16). */
import { describe, expect, it } from 'vitest';
import { createFakeServer, type FakeServer } from '../testing/fakeServer.ts';
import { ALL_ALLOWED, FIELD_TYPES, TASKS } from '../testing/fixtures.ts';
import type { TreeLevel } from './levels.ts';
import { kindsWanted, levelFieldKinds, type ReadContext, readCounts, readListPage } from './load.ts';
import { ROOT } from './model.ts';

const server = (): FakeServer =>
  createFakeServer({ collections: [{ schema: TASKS, records: [] }], fieldTypes: FIELD_TYPES });

const level = (filter: TreeLevel['filter']): TreeLevel => ({
  key: 'task',
  collection: 'tasks',
  label: 'title',
  filter,
});

const context = (fake: FakeServer, levels: readonly TreeLevel[], extra: Partial<ReadContext> = {}): ReadContext => ({
  client: fake.client,
  levels,
  permissions: ALL_ALLOWED,
  userId: 'u-1',
  now: '2026-12-06T03:00:00Z',
  timeZone: 'America/Los_Angeles',
  ...extra,
});

const sent = (fake: FakeServer, name: string): (string | null)[] =>
  fake.requests.filter((request) => request.path === '/api/tasks').map((request) => request.url.searchParams.get(name));

describe('a level filter’s relative values', () => {
  it('reads the kinds only of the fields a $today token stands on', async () => {
    const levels = [
      level([
        { field: 'dueOn', op: 'gte', value: { $today: 'P0D' } },
        { field: 'remindAt', op: 'lt', value: { $today: 'P1D' } },
        { field: 'remindAt', op: 'gte', value: { $now: '-PT6H' } },
        { field: 'owner', op: 'eq', value: { $user: 'id' } },
      ]),
    ];
    expect(kindsWanted(levels)).toEqual([
      { collection: 'tasks', field: 'dueOn' },
      { collection: 'tasks', field: 'remindAt' },
    ]);
    const fake = server();
    const kinds = await levelFieldKinds(fake.client, levels);
    expect([...kinds]).toEqual([
      ['tasks.dueOn', 'date'],
      ['tasks.remindAt', 'datetime'],
    ]);
  });

  it('binds $today in the user’s zone: a date on a DATE field, the day’s start on a DATETIME one (R15)', async () => {
    const fake = server();
    const levels = [
      level([
        { field: 'dueOn', op: 'gte', value: { $today: 'P0D' } },
        { field: 'remindAt', op: 'lt', value: { $today: 'P1D' } },
        { field: 'createdAt', op: 'gte', value: { $now: '-PT6H' } },
      ]),
    ];
    const kinds = await levelFieldKinds(fake.client, levels);
    await readListPage(context(fake, levels, { kinds }), ROOT, [], 50);
    expect(sent(fake, 'filter[dueOn][gte]')).toEqual(['2026-12-05']);
    expect(sent(fake, 'filter[remindAt][lt]')).toEqual(['2026-12-06T08:00:00Z']);
    expect(sent(fake, 'filter[createdAt][gte]')).toEqual(['2026-12-05T21:00:00Z']);
  });

  it('sends a $ string as the literal it is (R13)', async () => {
    const fake = server();
    const levels = [level([{ field: 'title', op: 'eq', value: '$today' }])];
    await readListPage(context(fake, levels), ROOT, [], 50);
    expect(sent(fake, 'filter[title][eq]')).toEqual(['$today']);
  });

  it('reads nothing for $user with no one signed in, or a token it cannot bind', async () => {
    const fake = server();
    await readListPage(
      context(fake, [level([{ field: 'owner', op: 'eq', value: { $user: 'id' } }])], { userId: null }),
      ROOT,
      [],
      50,
    );
    // A `$today` whose field kind is unknown binds to nothing.
    await readListPage(context(fake, [level([{ field: 'dueOn', op: 'gte', value: { $today: 'P0D' } }])]), ROOT, [], 50);
    expect(sent(fake, 'filter[owner][eq]')).toEqual([]);
    expect(sent(fake, 'filter[dueOn][gte]')).toEqual([]);
  });

  it('binds a page and its counts at the load’s one instant (R16)', async () => {
    const fake = server();
    const levels: TreeLevel[] = [
      { key: 'task', collection: 'tasks', label: 'title' },
      {
        key: 'sub',
        collection: 'tasks',
        label: 'title',
        parent: { level: 'task', field: 'owner' },
        filter: [{ field: 'createdAt', op: 'gte', value: { $now: 'PT0S' } }],
      },
    ];
    const at = context(fake, levels, { now: '2026-12-05T15:00:00.400Z' });
    await readCounts(at, [{ key: 'task/t1', level: 'task', id: 't1', label: 'One', leaf: false }]);
    await readListPage(at, 'task/t1', [], 50);
    const values = fake.requests
      .map((request) => request.url.searchParams.get('filter[createdAt][gte]'))
      .filter((value) => value !== null);
    expect(values).toEqual(['2026-12-05T15:00:00Z', '2026-12-05T15:00:00Z']);
  });
});
