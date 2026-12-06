/**
 * P2.42 — `ui-hierarchies`, a tree as config (kn-dev spec specs/p2/42-tree.md → C1–C3; inventory
 * row `shell.tree`).
 *
 * A tree is a config row: plan, apply and export carry it, its levels are checked against
 * kn-protocol's `ui-hierarchy-levels.v1`, and a level holds no join chain, read-model field or
 * status history. The change broadcast (rule 3) is every config type's: kn-core
 * `core_metadata::config::tests::phase1_types` lists it as a config type.
 *
 * P8.18 (kn-dev spec specs/p8/18-view-rough-edges.md → R13): a level filter's value takes a
 * relative value (`{"$today": "P0D"}`, `{"$now": "-PT6H"}`, `{"$user": "id"}`), checked against the
 * level's field (`invalidToken` at the value), and a string such as `"$today"` is a literal.
 */
import { expect, test } from '@playwright/test';
import { call, errorWithCode, isRecord, show, uniqueName } from '../support/api';
import { createCollection, createField, dropCollection, type Built } from '../support/fixtures';
import { added, applyTree, authored, exportTree, fileOf, without } from '../support/tree';
import { forSlice } from '../support/slices';

const TYPE = 'ui-hierarchies';

test.describe('ui-hierarchies', forSlice('p2/42'), () => {
  let stages: Built;
  let tasks: Built;

  test.beforeAll(async ({ request }) => {
    stages = await createCollection(request, ['title']);
    tasks = await createCollection(request, ['title']);
    await createField(request, tasks, 'stage', 'LOOKUP', {
      referenceCollectionId: { data: { type: 'collections', id: stages.id } },
    });
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, tasks);
    await dropCollection(request, stages);
  });

  const levels = () => [
    { key: 'stage', collection: stages.name, label: 'title' },
    { key: 'task', collection: tasks.name, parent: { level: 'stage', field: 'stage' }, label: 'title', searchFields: ['title'] },
  ];

  test('plan/apply/export round trip; invalid level refused', async ({ request }) => {
    const name = uniqueName('acc-tree').replace(/_/g, '-');
    const item = { name, displayName: 'Work', levels: levels() };
    const files = added(authored(await exportTree(request)), TYPE, name, item);
    const applied = await applyTree(request, files);
    expect(applied.status, show(applied)).toBe(201);
    try {
      const exported = JSON.parse(fileOf(await exportTree(request), TYPE, name).content) as Record<string, unknown>;
      expect(exported).toMatchObject(item);
      // Members read it through the record API like any config row.
      const read = await call(request, 'GET', `/api/${TYPE}?filter[name][eq]=${name}`);
      expect(read.status, show(read)).toBe(200);
      expect(Array.isArray(read.body.data) && read.body.data.length).toBe(1);
      // A level whose parent names a later key, or a non-root level with no tie, is refused.
      for (const bad of [
        [{ key: 'task', collection: tasks.name, parent: { level: 'stage', field: 'stage' }, label: 'title' }, levels()[0]],
        [levels()[0], { key: 'task', collection: tasks.name, label: 'title' }],
        [levels()[0], { ...levels()[0] }],
      ]) {
        const reply = await call(request, 'POST', `/api/${TYPE}`, {
          data: { type: TYPE, attributes: { name: `${name}-bad`, displayName: 'Bad', levels: bad } },
        });
        errorWithCode(reply, 400, 'level');
      }
      // A collection a tree names cannot be deleted (the level's restricting reference).
      const drop = await call(request, 'DELETE', `/api/collections/${stages.id}?confirmDestructive=true`);
      expect(drop.status, show(drop)).toBe(409);
    } finally {
      const removed = await applyTree(request, without(authored(await exportTree(request)), TYPE, name), { allowDestructive: true });
      expect(removed.status, show(removed)).toBe(201);
    }
  });

  test('schema has no join or history members', async ({ request }) => {
    // C2, C3: the levels' schema closes every object; the old read model has no member.
    const type = await call(request, 'GET', `/api/admin/config/types/${TYPE}`);
    expect(type.status, show(type)).toBe(200);
    const text = JSON.stringify(type.body);
    for (const gone of ['joins', 'history', 'record_label', 'node_kind', 'search_key', 'parent_node', 'effective_at']) {
      expect(text, gone).not.toContain(`"${gone}"`);
    }
    const reply = await call(request, 'POST', `/api/${TYPE}`, {
      data: { type: TYPE, attributes: { name: uniqueName('acc-tree').replace(/_/g, '-'), displayName: 'Old', levels: [{ ...levels()[0], joins: [] }] } },
    });
    expect(reply.status, show(reply)).toBe(400);
    expect(isRecord(reply.body) && JSON.stringify(reply.body.errors)).toContain('joins');
  });
});

test.describe('ui-hierarchies relative values', forSlice('p8/18'), () => {
  let tasks: Built;

  test.beforeAll(async ({ request }) => {
    tasks = await createCollection(request, ['title']);
    await createField(request, tasks, 'dueOn', 'DATE');
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, tasks);
  });

  const write = (request: Parameters<typeof call>[0], filter: unknown[]) =>
    call(request, 'POST', `/api/${TYPE}`, {
      data: {
        type: TYPE,
        attributes: {
          name: uniqueName('acc-tree').replace(/_/g, '-'),
          displayName: 'Due',
          levels: [{ key: 'task', collection: tasks.name, label: 'title', filter }],
        },
      },
    });

  test('a level filter takes a relative token, and a $ string is a literal', async ({ request }) => {
    const filter = [
      { field: 'dueOn', op: 'gte', value: { $today: 'P0D' } },
      { field: 'dueOn', op: 'lt', value: { $today: 'P2W' } },
      // A string is a literal (R13): the retired string tokens are text like any other.
      { field: 'title', op: 'neq', value: '$today' },
      { field: 'title', op: 'neq', value: '$user' },
    ];
    const created = await write(request, filter);
    expect(created.status, show(created)).toBe(201);
    const id = isRecord(created.body.data) ? String(created.body.data.id) : '';
    try {
      const read = await call(request, 'GET', `/api/${TYPE}/${id}`);
      expect(read.status, show(read)).toBe(200);
      const attributes = isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes : {};
      expect(attributes.levels).toEqual([{ key: 'task', collection: tasks.name, label: 'title', filter }]);
    } finally {
      await call(request, 'DELETE', `/api/${TYPE}/${id}`);
    }

    // R11: a token on a field it cannot stand on is refused at its value, by the level's collection.
    for (const bad of [
      { field: 'title', op: 'eq', value: { $today: 'P0D' } },
      { field: 'dueOn', op: 'gte', value: { $now: 'PT0S' } },
      { field: 'title', op: 'eq', value: { $user: 'id' } },
    ]) {
      const error = errorWithCode(await write(request, [bad]), 400, 'invalidToken');
      expect(error.source?.pointer, JSON.stringify(bad)).toBe('/data/attributes/levels/0/filter/0/value');
    }
  });
});
