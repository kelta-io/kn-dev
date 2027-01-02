/**
 * P9.05 — the read surfaces at a node: search, `_aggregate`, metrics, history, collection
 * definitions, view renders and shared list views (spec: kn-dev/specs/p9/05-read-surfaces.md
 * → §2 R2, R5, R7, R9–R14, R16, R23–R25, R28). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 *
 * The fixture (support/surfaces.ts) puts one record of `nodeCol` (down) and `upCol`
 * (down-and-up) at root, A, A1, A2 and B, and one of `sharedCol` (tenant) at the root. The
 * person holds System Administrator at A and at A1, so every refusal here is reach, not a grant.
 * The node-move case moves A2 and puts it back; it runs last (one worker, file order).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, isRecord, moveNode, resourceOf, resourcesOf, RUN } from '../support/org-tree';
import { patchRecord, toNode } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import {
  aggregate,
  aggregateCount,
  aroundNow,
  buildSurfaces,
  createMetric,
  deleteMetric,
  groupKeys,
  history,
  metricTotal,
  nodesOf,
  recordAt,
  search,
  searchIds,
  tearDownSurfaces,
  type Surfaces,
} from '../support/surfaces';

const NOT_ENFORCED = 'ORG_NODE_NOT_ENFORCED';

test.describe('P9.05 read surfaces', forSlice('p9/05'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let surfaces: Surfaces | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(300_000);
    await checkHeadroom(request);
    surfaces = await buildSurfaces(playwright, request, 'rs');
  });

  test.afterAll(async ({ request }) => {
    await tearDownSurfaces(request, surfaces);
  });

  function s(): Surfaces {
    return surfaces as Surfaces;
  }

  function rec(collection: 'nodeCol' | 'upCol' | 'sharedCol', node: 'root' | 'A' | 'A1' | 'A2' | 'B'): string {
    return s().records[s()[collection].name][node] as string;
  }

  test('root collections stay unreadable on every surface', async ({ request }) => {
    // R2: _aggregate and history answer 03 R36's refusal; definitions leave a root collection out
    // (R23) unless the tree table opens it to a node admin (p9/13 R4: users, org-nodes,
    // org-node-types), so the definition case names profiles
    const { atA } = s();
    expectError(await call(request, atA, 'GET', '/api/users/_aggregate'), 403, NOT_ENFORCED);
    expectError(await call(request, atA, 'GET', `/api/users/${s().person.id}/_history`), 403, NOT_ENFORCED);
    expectError(await call(request, atA, 'GET', '/api/collection-definitions/profiles'), 404, 'COLLECTION_NOT_FOUND');
  });

  test('search finds only records in reach', async ({ request }) => {
    // R5: A finds its subtree's; A1 its own; neither B's nor the root's of a down collection
    const { nodeCol, atA, atA1, word } = s();
    const atAHits = await searchIds(request, atA, word);
    const atA1Hits = await searchIds(request, atA1, word);
    expect(nodesOf(s(), nodeCol, atAHits)).toEqual(['A', 'A1', 'A2']);
    expect(nodesOf(s(), nodeCol, atA1Hits)).toEqual(['A1']);
    // no hit names a record outside the fixture's expected set: rank never leaks an outside row
    const expectedAtA1 = [rec('nodeCol', 'A1'), rec('upCol', 'A1'), rec('upCol', 'A'), rec('upCol', 'root'), rec('sharedCol', 'root')];
    expect([...atA1Hits].sort()).toEqual([...expectedAtA1].sort());
    // a label is the live record's, read under the caller's scope (p2/32 C5)
    const answer = await search(request, atA1, word);
    const hits = Array.isArray(answer.body.data) ? answer.body.data.filter(isRecord) : [];
    const own = hits.find((hit) => hit.id === rec('nodeCol', 'A1'));
    expect(own !== undefined && isRecord(own.meta) ? own.meta.label : undefined).toBe(`${word} A1`);
  });

  test('search follows down-and-up and tenant collections', async ({ request }) => {
    // R5: down-and-up adds the ancestors' records, never a sibling's; tenant is read everywhere
    const { upCol, sharedCol, atA, atA1, word } = s();
    expect(nodesOf(s(), upCol, await searchIds(request, atA1, word))).toEqual(['root', 'A', 'A1']);
    expect(nodesOf(s(), upCol, await searchIds(request, atA, word))).toEqual(['root', 'A', 'A1', 'A2']);
    for (const client of [atA, atA1]) {
      expect(nodesOf(s(), sharedCol, await searchIds(request, client, word)), client.label).toEqual(['root']);
    }
  });

  test('a moved record leaves search at once', async ({ request }) => {
    // R7: search decides reach on the live record, so a move needs no reindex and no wait
    const { nodeCol, tree, atA1 } = s();
    const term = `zqmv${RUN}`;
    const id = await recordAt(request, nodeCol, term, tree.a1);
    try {
      const deadline = Date.now() + 60_000;
      while (!(await searchIds(request, admin, term)).includes(id) && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
      expect(await searchIds(request, atA1, term), 'found at A1 once indexed').toEqual([id]);
      expectStatus(await patchRecord(request, admin, nodeCol, id, {}, toNode(tree.b)), 200);
      expect(await searchIds(request, atA1, term), 'gone at A1 in the next request').toEqual([]);
      expect(await searchIds(request, admin, term), 'still indexed for the root').toEqual([id]);
    } finally {
      await call(request, admin, 'DELETE', `/api/${nodeCol.name}/${id}`);
    }
  });

  test('_aggregate counts only reach', async ({ request }) => {
    // R9: the list's rows, the same at every surface
    const { nodeCol, upCol, sharedCol, atA, atA1 } = s();
    expect(await aggregateCount(request, admin, nodeCol)).toBe(5);
    expect(await aggregateCount(request, atA, nodeCol)).toBe(3);
    expect(await aggregateCount(request, atA1, nodeCol)).toBe(1);
    expect(await aggregateCount(request, atA1, upCol), 'A1, A and the root').toBe(3);
    expect(await aggregateCount(request, atA, upCol), 'A, A1, A2 and the root').toBe(4);
    expect(await aggregateCount(request, atA1, sharedCol)).toBe(1);
    // a filter narrows inside reach, never widens it
    const outside = encodeURIComponent(`${s().word} B`);
    expect(await aggregateCount(request, atA, nodeCol, `filter[name]=${outside}`)).toBe(0);
  });

  test('an ancestor\'s aggregate rolls up its subtree', async ({ request }) => {
    // R9: A's groups are its own and its descendants' rows, nothing else
    const { nodeCol, atA, word } = s();
    expect(await groupKeys(request, atA, nodeCol, 'name')).toEqual([`${word} A`, `${word} A1`, `${word} A2`]);
    const answer = await aggregate(request, atA, nodeCol, 'groupBy=name');
    expect(resourceOf(answer).attributes.groups).not.toContainEqual(expect.objectContaining({ key: { name: `${word} B` } }));
  });

  test('metric results count only reach', async ({ request }) => {
    // R10: every aggregate of a metric runs under the caller's read decision at its binding
    const name = await createMetric(request, s().nodeCol, 'rs');
    try {
      expect(await metricTotal(request, admin, name)).toBe(5);
      expect(await metricTotal(request, s().atA, name)).toBe(3);
      expect(await metricTotal(request, s().atA1, name)).toBe(1);
      // broken down by name, with a comparison: at A1 only A1's record is a group
      const groups = await call(request, s().atA1, 'GET', `/api/metric-definitions/${name}/results?${aroundNow()}&groupBy=name&compareTo=previous`);
      expect(groups.status, JSON.stringify(groups.body)).toBe(200);
      const text = JSON.stringify(groups.body);
      expect(text).toContain(`${s().word} A1`);
      for (const node of ['root', 'A', 'A2', 'B']) {
        expect(text, `${node}'s record is out of A1's reach`).not.toContain(`"${s().word} ${node}"`);
      }
    } finally {
      await deleteMetric(request, name);
    }
  });

  test('metric definitions at a node answer as at the root', async ({ request }) => {
    // R11: decided at the binding; the base filter is never served (p8/09 R7)
    const name = await createMetric(request, s().nodeCol, 'rd', { filter: { name: { eq: `${s().word} A1` } } });
    try {
      const one = await call(request, s().atA1, 'GET', `/api/metric-definitions/${name}`);
      expect(one.status, JSON.stringify(one.body)).toBe(200);
      expect(resourceOf(one).attributes).not.toHaveProperty('filter');
      expect(JSON.stringify(one.body), 'the base filter\'s constant is never served').not.toContain(`${s().word} A1`);
      const listed = await call(request, s().atA1, 'GET', `/api/metric-definitions?filter[q]=${encodeURIComponent(name)}`);
      expect(resourcesOf(listed).map((row) => row.id)).toContain(name);
    } finally {
      await deleteMetric(request, name);
    }
  });

  test('record history at a node: in reach readable, sibling and ancestor 404', async ({ request }) => {
    // R12: history follows the live record's reach; 404 as for a record the caller cannot list
    const { nodeCol, upCol, atA1 } = s();
    expectStatus(await history(request, atA1, nodeCol, rec('nodeCol', 'A1')), 200);
    expectStatus(await history(request, atA1, upCol, rec('upCol', 'A')), 200);
    for (const [collection, id] of [
      [nodeCol, rec('nodeCol', 'A2')],
      [nodeCol, rec('nodeCol', 'A')],
      [nodeCol, rec('nodeCol', 'B')],
      [upCol, rec('upCol', 'A2')],
    ] as const) {
      expectStatus(await history(request, atA1, collection, id), 404);
      expectStatus(await history(request, atA1, collection, id, '/1'), 404);
      expectStatus(await call(request, atA1, 'GET', `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=1`), 404);
    }
  });

  test('history follows a moved record', async ({ request }) => {
    // R12 (§5 Q1, decided 2026-12-13): moved into reach, every version shows, the earlier ones too
    const { nodeCol, tree, atA1 } = s();
    const id = await recordAt(request, nodeCol, `zqhist${RUN} before`, tree.a2);
    try {
      expectStatus(await history(request, atA1, nodeCol, id), 404);
      expectStatus(await patchRecord(request, admin, nodeCol, id, { name: `zqhist${RUN} after` }, toNode(tree.a1)), 200);
      const versions = await history(request, atA1, nodeCol, id);
      expect(versions.status, JSON.stringify(versions.body)).toBe(200);
      expect(resourcesOf(versions).length, 'the version written at A2 is there').toBeGreaterThanOrEqual(2);
      expectStatus(await patchRecord(request, admin, nodeCol, id, {}, toNode(tree.b)), 200);
      expectStatus(await history(request, atA1, nodeCol, id), 404);
    } finally {
      await call(request, admin, 'DELETE', `/api/${nodeCol.name}/${id}`);
    }
  });

  test('collection history and revert are root-only', async ({ request }) => {
    // R13, R14: the gate's refusal, before any handler; the root is unchanged
    const { nodeCol, atA } = s();
    expectError(await call(request, atA, 'GET', `/api/${nodeCol.name}/_history`), 403, NOT_ENFORCED);
    expectError(await call(request, atA, 'POST', `/api/${nodeCol.name}/${rec('nodeCol', 'A')}/_revert`, { data: { type: 'metadata-reverts', attributes: { version: 1 } } }), 403, NOT_ENFORCED);
    expectStatus(await call(request, admin, 'GET', `/api/${nodeCol.name}/_history`), 200);
  });

  test('system history is refused at a node', async ({ request }) => {
    // R16: the system path checks no row condition, so every system collection's history is refused
    const view = await sharedView(request, 'sh');
    try {
      expectError(await call(request, s().atA, 'GET', `/api/list-views/${view}/_history`), 403, NOT_ENFORCED);
      expectStatus(await call(request, admin, 'GET', `/api/list-views/${view}/_history`), 200);
    } finally {
      await call(request, admin, 'DELETE', `/api/list-views/${view}`);
    }
  });

  test('collection definitions at a node leave root collections out', async ({ request }) => {
    // R23: self; the caller's readable collections at its binding. A root collection is left out
    // unless the tree table opens it to a node admin who holds its read (p9/13 R4)
    const listed = await call(request, s().atA, 'GET', '/api/collection-definitions?page[size]=500');
    expect(listed.status, JSON.stringify(listed.body)).toBe(200);
    const names = resourcesOf(listed).map((row) => String(row.attributes.name ?? row.id));
    expect(names).toContain(s().nodeCol.name);
    expect(names).not.toContain('profiles');
    expectStatus(await call(request, s().atA, 'GET', `/api/collection-definitions/${s().nodeCol.name}`), 200);
  });

  test('a view render at a node answers the definition', async ({ request }) => {
    // R24: self; an app view renders, a setup view and an unknown one are the render's own 404
    const made: string[] = [];
    const view = async (area: string): Promise<string> => {
      const name = `acc.p905-${area}-${RUN}`;
      const created = await call(request, admin, 'POST', '/api/ui-views', {
        data: {
          type: 'ui-views',
          attributes: {
            name, displayName: `Acc ${area}`, area, active: true, published: true, requiredPermission: null,
            definition: {
              schemaVersion: 1, state: {}, actions: {}, sources: {},
              nodes: [{ kind: 'component', id: 'total', type: 'kn.stat', componentVersion: '1.0.0', slots: {}, events: {}, props: { label: 'Acc', value: 1, format: { kind: 'integer' } } }],
            },
          },
        },
      });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      made.push(resourceOf(created).id);
      return name;
    };
    try {
      expectStatus(await call(request, s().atA, 'GET', `/api/ui-views/${await view('app')}/render`), 200);
      const setup = await view('setup');
      expectStatus(await call(request, admin, 'GET', `/api/ui-views/${setup}/render`), 200);
      expectError(await call(request, s().atA, 'GET', `/api/ui-views/${setup}/render`), 404, 'VIEW_NOT_FOUND');
      expectError(await call(request, s().atA, 'GET', `/api/ui-views/acc-p905-none-${RUN}/render`), 404, 'VIEW_NOT_FOUND');
    } finally {
      for (const id of made) await call(request, admin, 'DELETE', `/api/ui-views/${id}`);
    }
  });

  async function sharedView(request: Parameters<typeof call>[0], tag: string): Promise<string> {
    const made = await call(request, admin, 'POST', '/api/list-views', {
      data: {
        type: 'list-views',
        attributes: { name: `acc-p905-${tag}-${RUN}`.toLowerCase().replace(/_/g, '-'), displayName: `Acc ${tag}`, columns: ['name'] },
        relationships: { collectionId: { data: { type: 'collections', id: s().nodeCol.id } } },
      },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    return resourceOf(made).id;
  }

  test('shared list views are read at a node, read-only', async ({ request }) => {
    // R25, R26 (§5 Q2, decided 2026-12-13): treeScope root-write
    const view = await sharedView(request, 'lv');
    try {
      for (const client of [s().atA, s().atA1]) {
        expectStatus(await call(request, client, 'GET', `/api/list-views/${view}`), 200);
        const listed = await call(request, client, 'GET', `/api/list-views?page[size]=200`);
        expect(resourcesOf(listed).map((row) => row.id), client.label).toContain(view);
      }
      const write = { data: { type: 'list-views', id: view, attributes: { displayName: 'changed at a node' } } };
      expectError(await call(request, s().atA, 'PATCH', `/api/list-views/${view}`, write), 403, 'ORG_NODE_READ_ONLY');
      expectError(await call(request, s().atA, 'DELETE', `/api/list-views/${view}`), 403, 'ORG_NODE_READ_ONLY');
      const created = await call(request, s().atA, 'POST', '/api/list-views', {
        data: {
          type: 'list-views',
          attributes: { name: `acc-p905-lvn-${RUN}`, displayName: 'at a node', columns: ['name'] },
          relationships: { collectionId: { data: { type: 'collections', id: s().nodeCol.id } } },
        },
      });
      expectError(created, 403, 'ORG_NODE_READ_ONLY');
      expect(resourceOf(await call(request, admin, 'GET', `/api/list-views/${view}`)).attributes.displayName).toBe('Acc lv');
    } finally {
      await call(request, admin, 'DELETE', `/api/list-views/${view}`);
    }
  });

  test('a shared view of a root collection is not served at a node', async ({ request }) => {
    // R25 (reviewer bot B2): no list view of a root collection exists to serve. Only user
    // collections take list views (p2/28), and a user collection is never `root`; readThrough's
    // drop of root collections below the root is the unit test
    // core_authz::read_scope::tests::read_through_drops_root_collections_off_root.
    const users = resourcesOf(await call(request, admin, 'GET', '/api/collections?filter[name]=users'))[0];
    expect(users, 'the users collection').toBeDefined();
    const made = await call(request, admin, 'POST', '/api/list-views', {
      data: {
        type: 'list-views',
        attributes: { name: `acc-p905-users-${RUN}`, displayName: 'Acc users', columns: ['email'] },
        relationships: { collectionId: { data: { type: 'collections', id: users.id } } },
      },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(400);
    const listed = await call(request, s().atA, 'GET', '/api/list-views?page[size]=200');
    for (const row of resourcesOf(listed)) {
      expect(row.relationships, JSON.stringify(row)).not.toMatchObject({ collectionId: { data: { id: users.id } } });
    }
  });

  test('a personal list view at a node stays the caller\'s', async ({ request }) => {
    // R25: /api/me/list-views is self at every binding (04 Q1)
    const made = await call(request, s().atA, 'POST', '/api/me/list-views', {
      data: {
        type: 'list-views',
        attributes: { name: `acc-p905-me-${RUN}`, displayName: 'mine', columns: ['name'] },
        relationships: { collectionId: { data: { type: 'collections', id: s().nodeCol.id } } },
      },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const id = resourceOf(made).id;
    try {
      expect(resourcesOf(await call(request, s().atA, 'GET', '/api/me/list-views')).map((row) => row.id)).toContain(id);
      expect(resourcesOf(await call(request, admin, 'GET', '/api/me/list-views')).map((row) => row.id)).not.toContain(id);
    } finally {
      expectStatus(await call(request, s().atA, 'DELETE', `/api/me/list-views/${id}`), 204);
    }
  });

  test('the root binding is unchanged on every surface', async ({ request }) => {
    // R28
    const { nodeCol, upCol, sharedCol, word } = s();
    const hits = await searchIds(request, admin, word);
    expect(nodesOf(s(), nodeCol, hits)).toEqual(['root', 'A', 'A1', 'A2', 'B']);
    expect(nodesOf(s(), upCol, hits)).toEqual(['root', 'A', 'A1', 'A2', 'B']);
    expect(nodesOf(s(), sharedCol, hits)).toEqual(['root']);
    expect(await aggregateCount(request, admin, upCol)).toBe(5);
    expectStatus(await history(request, admin, nodeCol, rec('nodeCol', 'B')), 200);
    expectStatus(await call(request, admin, 'GET', '/api/users/_aggregate'), 200);
    const names = resourcesOf(await call(request, admin, 'GET', '/api/collection-definitions?page[size]=500')).map((row) => String(row.attributes.name ?? row.id));
    expect(names).toContain('users');
  });

  test('a node move changes every surface\'s reach at once', async ({ request }) => {
    // R7, design call 1: a move rewrites closure rows only; the next request reads the moved tree
    const { nodeCol, tree, atA, word } = s();
    expectStatus(await moveNode(request, admin, tree.a2, tree.b), 200);
    try {
      expect(nodesOf(s(), nodeCol, await searchIds(request, atA, word))).toEqual(['A', 'A1']);
      expect(await aggregateCount(request, atA, nodeCol)).toBe(2);
      expectStatus(await history(request, atA, nodeCol, rec('nodeCol', 'A2')), 404);
    } finally {
      expectStatus(await moveNode(request, admin, tree.a2, tree.a), 200);
    }
    expect(nodesOf(s(), nodeCol, await searchIds(request, atA, word)), 'A2 is back in reach').toEqual(['A', 'A1', 'A2']);
    expect(await aggregateCount(request, atA, nodeCol)).toBe(3);
    expectStatus(await history(request, atA, nodeCol, rec('nodeCol', 'A2')), 200);
  });
});
