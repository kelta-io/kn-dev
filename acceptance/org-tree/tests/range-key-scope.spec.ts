// P2/48 R7 and R10: compare the same key and date range at two distinct org nodes.
import { test } from '@playwright/test';
import { idPrefixFor } from '../../support/wire';
import { admin, call, cleanUp, expectError, expectStatus, resourceOf, RUN } from '../support/org-tree';
import { buildTree, createCollection, deleteCollection, toNode, type Collection } from '../support/reach';
import { forSlice } from '../support/slices';

test('node range keys permit the same period across nodes, tenant range keys refuse it', forSlice('p9/03'), async ({ request }) => {
  const tree = await buildTree(request, 'range-key');
  let collection: Collection | undefined;
  try {
    const name = `acc_p903_ranges_${RUN}`.replace(/-/g, '_');
    const rates = await createCollection(request, 'ranges', { treeScope: 'node', idPrefix: idPrefixFor(name) });
    collection = rates;
    for (const [name, required] of [['startsOn', true], ['endsOn', false]] as const) {
      expectStatus(await call(request, admin, 'POST', '/api/fields', {
        data: {
          type: 'fields',
          attributes: { name, displayName: name, fieldType: 'DATE', required },
          relationships: { collectionId: { data: { type: 'collections', id: rates.id } } },
        },
      }), 201);
    }
    const setScope = (scope: 'node' | 'tenant') => call(request, admin, 'PATCH', `/api/collections/${rates.id}`, {
      data: {
        type: 'collections',
        id: rates.id,
        attributes: { rangeKeys: [{ key: ['name'], from: 'startsOn', to: 'endsOn', scope }] },
      },
    });
    const postAt = (node: string) => call(request, admin, 'POST', `/api/${rates.name}`, {
      data: {
        type: rates.name,
        attributes: { name: 'plan', startsOn: '2026-01-01', endsOn: '2026-12-31' },
        relationships: toNode(node),
      },
    });

    expectStatus(await setScope('node'), 200);
    expectStatus(await postAt(tree.a), 201);
    expectError(await postAt(tree.a), 409, 'RANGE_OVERLAP');
    const second = await postAt(tree.b);
    expectStatus(second, 201);

    expectError(await setScope('tenant'), 400, 'rangeOverlap');
    expectStatus(await call(request, admin, 'DELETE', `/api/${rates.name}/${resourceOf(second).id}`), 204);
    expectStatus(await setScope('tenant'), 200);
    expectError(await postAt(tree.b), 409, 'RANGE_OVERLAP');
  } finally {
    try {
      if (collection) await deleteCollection(request, collection);
    } finally {
      await cleanUp(request, admin, [tree.a1, tree.a2, tree.a, tree.b], tree.types);
    }
  }
});
