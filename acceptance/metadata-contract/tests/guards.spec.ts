// The generic reference guards (kn-dev spec p2/08 → Guards G1–G3): the graph is the one source of
// "in use" for every config type. Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, errorWithCode, expectErrorAt, show } from '../support/api';
import { createLinkedPair, dropLinkedPair, type LinkedPair } from '../support/builders';
import { graph, item, items, nodeId } from '../support/config';
import { forSlice, sliceBuilt } from '../support/slices';

interface Dependant {
  readonly type: string;
  readonly key: string;
  readonly path: string;
}

test.describe('reference guards', forSlice('p2/08'), () => {
  let pair: LinkedPair | null = null;

  test.beforeAll(async ({ request }) => {
    if (sliceBuilt('p2/08')) pair = await createLinkedPair(request);
  });

  test.afterAll(async ({ request }) => {
    if (pair !== null) await dropLinkedPair(request, pair);
  });

  test('a collection another collection looks up is in use, with or without force (G2)', async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a, b } = pair;
    for (const query of ['', '?confirmDestructive=true']) {
      const refused = await call(request, 'DELETE', `/api/collections/${a.id}${query}`);
      const error = errorWithCode(refused, 409, 'IN_USE');
      expect(error.detail, show(refused)).toBe(`collections '${a.name}' is used by fields '${b.name}.ref'; change or delete them first`);
      expect(error.meta?.dependants as Dependant[]).toEqual([{ type: 'fields', key: `${b.name}.ref`, path: '/referenceCollectionId' }]);
      expect(error.meta?.dependantCount).toBe(1);
    }
    const still = await call(request, 'GET', `/api/collections/${a.id}`);
    expect(still.status, show(still)).toBe(200);
    expect(await item(request, 'fields', `${a.name}.title`)).toBeDefined();
  });

  test("a collection's display field is in use (G2)", async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a } = pair;
    const refused = await call(request, 'DELETE', `/api/fields/${a.titleId}?confirmDestructive=true`);
    const error = errorWithCode(refused, 409, 'IN_USE');
    expect(error.meta?.dependants as Dependant[]).toEqual([{ type: 'collections', key: a.name, path: '/displayFieldId' }]);
    expect(error.meta?.dependantCount).toBe(1);
    const still = await call(request, 'GET', `/api/fields/${a.titleId}`);
    expect(still.status, show(still)).toBe(200);
  });

  test('a setting value with an undefined key keeps enum (G1 skips a reported pointer)', async ({ request }) => {
    const refused = await call(request, 'POST', '/api/setting-values', {
      data: { type: 'setting-values', attributes: { scope: 'tenant', key: 'acc.p208.no-such-setting', value: 1 } },
    });
    expectErrorAt(refused, 400, '/data/attributes/key', 'enum');
  });

  test('a field with an unknown type keeps VALIDATION_FAILED (G1 skips a reported pointer)', async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const refused = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'odd', displayName: 'Odd', fieldType: 'ACC_P208_NOPE' },
        relationships: { collectionId: { data: { type: 'collections', id: pair.a.id } } },
      },
    });
    expectErrorAt(refused, 400, '/data/attributes/fieldType', 'VALIDATION_FAILED');
  });

  // Last: it deletes the pair.
  test('a delete cascades through the graph (G3)', async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a, b } = pair;
    const dropB = await call(request, 'DELETE', `/api/collections/${b.id}?confirmDestructive=true`);
    expect(dropB.status, show(dropB)).toBe(204);
    const g = await graph(request, ['collections', 'fields']);
    const ids = new Set(g.nodes.map(nodeId));
    expect(ids.has(`collections/${b.name}`)).toBe(false);
    expect([...ids].filter((id) => id.startsWith(`fields/${b.name}.`))).toEqual([]);
    expect(g.edges.filter((e) => e.from.key.startsWith(`${b.name}.`) || e.to.key === b.name)).toEqual([]);

    const dropA = await call(request, 'DELETE', `/api/collections/${a.id}?confirmDestructive=true`);
    expect(dropA.status, `${a.name} is no longer in use: ${show(dropA)}`).toBe(204);
    expect((await items(request, 'fields')).filter((it) => it.key.startsWith(`${a.name}.`))).toEqual([]);
    pair = null;
  });
});
