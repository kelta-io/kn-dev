import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, cleanUp, expectError, expectStatus, patchNode, resourceOf, resourcesOf } from '../support/org-tree';
import { buildTree, createCollection, toNode, type Collection } from '../support/reach';
import { forSlice } from '../support/slices';

const JOBS = 'defined-value-revalidations';
const RESULTS = 'defined-value-revalidation-results';
const SETS = 'field-definition-sets';

async function create(request: APIRequestContext, type: string, attributes: Record<string, unknown>, relationships = {}) {
  const result = await call(request, admin, 'POST', `/api/${type}`, { data: { type, attributes, relationships } });
  expectStatus(result, 201);
  return resourceOf(result).id;
}

async function addField(request: APIRequestContext, collection: Collection) {
  return create(request, 'fields', {
    name: 'details', displayName: 'Details', fieldType: 'DEFINED_VALUES',
    fieldTypeConfig: { select: { kind: 'name' }, nodeInheritance: 'nearest' },
  }, { collectionId: { data: { type: 'collections', id: collection.id } } });
}

async function publish(request: APIRequestContext, field: string, effectiveFrom: string) {
  const id = await create(request, SETS, { effectiveFrom }, { field: { data: { type: 'fields', id: field } } });
  await create(request, 'field-definitions', { key: 'value', label: 'Value', itemType: 'STRING', required: true }, {
    set: { data: { type: SETS, id } },
  });
  const result = await call(request, admin, 'POST', `/api/${SETS}/${id}/_publish`, {});
  expectStatus(result, 200);
  return id;
}

async function seed(request: APIRequestContext, collection: Collection, placements: [string, string][], created: string[]) {
  const field = await addField(request, collection);
  const older = await publish(request, field, '2020-01-01');
  const records = [];
  for (const [name, node] of placements) {
    const id = await create(request, collection.name, { name, details: { values: { value: name } } }, toNode(node));
    created.push(id);
    records.push({ id, name, node });
  }
  expectStatus(await call(request, admin, 'PATCH', `/api/${SETS}/${older}`, {
    data: { type: SETS, id: older, attributes: { effectiveTo: '2022-01-01' } },
  }), 200);
  const newer = await publish(request, field, '2022-01-02');
  return { records, older, newer };
}

async function revalidate(request: APIRequestContext, collection: Collection, dryRun: boolean) {
  const submitted = await call(request, admin, 'POST', `/api/${JOBS}`, {
    data: { type: JOBS, attributes: { collection: collection.name, field: 'details', dryRun } },
  });
  expectStatus(submitted, 202);
  const { id } = resourceOf(submitted);
  const get = () => call(request, admin, 'GET', `/api/${JOBS}/${id}`);
  await expect.poll(async () => {
    const result = await get();
    return result.status === 200 && ['SUCCEEDED', 'FAILED'].includes(String(resourceOf(result).attributes.status));
  }, { timeout: 45_000 }).toBe(true);
  const result = await get();
  expect(resourceOf(result).attributes.status, JSON.stringify(result.body)).toBe('SUCCEEDED');
  return { id, meta: result.body.meta };
}

async function expectPin(request: APIRequestContext, collection: Collection, record: { id: string; name: string; node: string }, set: string) {
  const result = await call(request, admin, 'GET', `/api/${collection.name}/${record.id}`);
  expectStatus(result, 200);
  const row = resourceOf(result);
  expect(row.relationships?.orgNode?.data?.id).toBe(record.node);
  expect(row.attributes.details).toEqual({ set, values: { value: record.name } });
}

test.describe('P10.11 revalidation across org nodes', forSlice('p10/11'), () => {
  for (const suspend of [false, true]) {
    test(suspend ? 'R39 skips a suspended subtree and still commits the live branches'
      : 'R39 previews and commits records at the root and in separate branches', async ({ request }) => {
      test.setTimeout(120_000);
      const tree = await buildTree(request, suspend ? 'defined-reval-suspend' : 'defined-reval');
      let collection: Collection | undefined;
      const created: string[] = [];
      try {
        collection = await createCollection(request, suspend ? 'defined_suspended' : 'defined_nodes', {
          treeScope: 'node', trackHistory: true,
        });
        const { records, older, newer } = await seed(request, collection, [
          ['root', tree.root], ['grandchild', tree.a1], ['sibling', tree.b],
        ], created);
        if (suspend) expectStatus(await patchNode(request, admin, tree.a, { status: 'SUSPENDED' }), 200);
        try {
          const eligible = records.filter(record => !suspend || record.node !== tree.a1);
          const counts = { pass: eligible.length, unchanged: 0, fail: 0, failures: [] };
          const preview = await revalidate(request, collection, true);
          expect(preview.meta).toMatchObject(counts);
          for (const record of records) await expectPin(request, collection, record, older);

          const applied = await revalidate(request, collection, false);
          expect(applied.meta).toMatchObject(counts);
          const log = await call(request, admin, 'GET', `/api/${RESULTS}?filter[run][eq]=${applied.id}`);
          expectStatus(log, 200);
          expect(resourcesOf(log)).toEqual([]);
          for (const record of records) {
            const changed = eligible.includes(record);
            await expectPin(request, collection, record, changed ? newer : older);
            const history = await call(request, admin, 'GET', `/api/${collection.name}/${record.id}/_history`);
            expectStatus(history, 200);
            expect(resourcesOf(history).filter(version => version.attributes.changeSource === 'REVALIDATION')).toHaveLength(changed ? 1 : 0);
          }
          const repeated = await revalidate(request, collection, false);
          expect(repeated.meta).toMatchObject({ pass: 0, unchanged: eligible.length, fail: 0 });
        } finally {
          if (suspend) expectStatus(await patchNode(request, admin, tree.a, { status: 'ACTIVE' }), 200);
        }
      } finally {
        try {
          if (collection) {
            for (const id of created) {
              expectStatus(await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`), 204);
            }
            const dropped = await call(request, admin, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
            // A published definition set prevents deleting its field (R41).
            if (dropped.status !== 204) expectError(dropped, 409, 'IN_USE');
          }
        } finally {
          await cleanUp(request, admin, [tree.a1, tree.a2, tree.a, tree.b], tree.types);
        }
      }
    });
  }
});
