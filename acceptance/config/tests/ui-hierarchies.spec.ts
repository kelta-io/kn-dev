/**
 * P2.42 — `ui-hierarchies`, a tree as config (kn-dev spec specs/p2/42-tree.md → C1–C3; inventory
 * row `shell.tree`).
 *
 * A tree is a config row: plan, apply and export carry it, its levels are checked against
 * kn-protocol's `ui-hierarchy-levels.v1`, and a level holds no join chain, read-model field or
 * status history. The change broadcast (rule 3) is every config type's: kn-core
 * `core_metadata::config::tests::phase1_types` lists it as a config type.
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
