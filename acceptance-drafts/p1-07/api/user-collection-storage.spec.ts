/**
 * P1.07 — record CRUD on a user collection whose table this slice made (spec R14, R16, R17).
 *
 * `@contract`: runs on today's Kelta first, then on Kelta Next (spec §6). Status: not yet run.
 * Destination: kn-acceptance `api/`, next to the router-golden suites (README.md → Landing).
 *
 * The collections and fields are fixtures made through the admin API (support.ts), which may
 * differ between the stacks; only the record calls are the contract.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  HTTP_SLICES,
  postRecord,
  referenceIn,
  relationTo,
  resourceOf,
  runsWhen,
  show,
  slicesBuilt,
  targetOf,
  tenantA,
  type UserCollection,
} from '../support';

test.describe('P1.07 user collection storage', () => {
  test.skip(!slicesBuilt(...HTTP_SLICES), runsWhen(...HTTP_SLICES));

  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    // Referencing collections first: Kelta Next refuses to delete a referenced one (spec C13).
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection.id);
    }
    made.length = 0;
  });

  test('each basic type round-trips through a record', { tag: '@contract' }, async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'body', type: 'TEXT' },
      { name: 'count', type: 'INTEGER' },
      { name: 'big', type: 'LONG' },
      { name: 'ratio', type: 'DOUBLE' },
      { name: 'flag', type: 'BOOLEAN' },
      { name: 'day', type: 'DATE' },
      { name: 'at', type: 'DATETIME' },
      { name: 'meta', type: 'JSON' },
    ]);
    made.push(collection);

    const values = {
      title: 'Grüße ✓ — "quoted"',
      body: 'x'.repeat(5000),
      count: 2147483647,
      big: 9007199254740991,
      ratio: 0.125,
      flag: true,
      day: '2026-03-01',
      at: '2026-03-01T12:34:56Z',
      meta: { list: [1, 'two', null], nested: { yes: true } },
    };
    const created = await postRecord(request, tenantA, collection.name, values);
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;

    const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
    expect(read.status, show(read)).toBe(200);
    const got = resourceOf(read).attributes;
    expect(got.title).toBe(values.title);
    expect(got.body).toBe(values.body);
    expect(got.count).toBe(values.count);
    expect(got.big).toBe(values.big);
    expect(got.ratio).toBe(values.ratio);
    expect(got.flag).toBe(values.flag);
    expect(String(got.day).slice(0, 10)).toBe(values.day);
    expect(Date.parse(String(got.at)), `at = ${String(got.at)}`).toBe(Date.parse(values.at));
    expect(got.meta).toEqual(values.meta);
  });

  test('deleting a LOOKUP target clears the reference', { tag: '@contract' }, async ({ request }) => {
    const target = await createUserCollection(request, tenantA, [{ name: 'label', type: 'STRING' }]);
    made.push(target);
    const source = await createUserCollection(request, tenantA, [
      { name: 'label', type: 'STRING' },
      { name: 'ref', type: 'LOOKUP', relationships: targetOf(target.id) },
    ]);
    made.push(source);

    const targetRecord = await postRecord(request, tenantA, target.name, { label: 'target' });
    expect(targetRecord.status, show(targetRecord)).toBe(201);
    const targetId = resourceOf(targetRecord).id;
    const sourceRecord = await postRecord(request, tenantA, source.name, { label: 'source' }, {
      ref: relationTo(target.name, targetId),
    });
    expect(sourceRecord.status, show(sourceRecord)).toBe(201);
    const sourceId = resourceOf(sourceRecord).id;

    const before = await call(request, tenantA, 'GET', `/api/${source.name}/${sourceId}`);
    expect(referenceIn(resourceOf(before), 'ref'), show(before)).toBe(targetId);

    const deleted = await call(request, tenantA, 'DELETE', `/api/${target.name}/${targetId}`);
    expect(deleted.status, show(deleted)).toBe(204);

    const after = await call(request, tenantA, 'GET', `/api/${source.name}/${sourceId}`);
    expect(after.status, show(after)).toBe(200);
    expect(referenceIn(resourceOf(after), 'ref'), show(after)).toBeNull();
    expect(resourceOf(after).attributes.label).toBe('source');
  });

  test('deleting a MASTER_DETAIL parent deletes its children', { tag: '@contract' }, async ({ request }) => {
    const parent = await createUserCollection(request, tenantA, [{ name: 'label', type: 'STRING' }]);
    made.push(parent);
    const child = await createUserCollection(request, tenantA, [
      { name: 'label', type: 'STRING' },
      { name: 'parent', type: 'MASTER_DETAIL', relationships: targetOf(parent.id) },
    ]);
    made.push(child);

    const parentRecord = await postRecord(request, tenantA, parent.name, { label: 'parent' });
    expect(parentRecord.status, show(parentRecord)).toBe(201);
    const parentId = resourceOf(parentRecord).id;
    const childIds: string[] = [];
    for (const label of ['one', 'two']) {
      const created = await postRecord(request, tenantA, child.name, { label }, { parent: relationTo(parent.name, parentId) });
      expect(created.status, show(created)).toBe(201);
      childIds.push(resourceOf(created).id);
    }

    const deleted = await call(request, tenantA, 'DELETE', `/api/${parent.name}/${parentId}`);
    expect(deleted.status, show(deleted)).toBe(204);

    for (const id of childIds) {
      const read = await call(request, tenantA, 'GET', `/api/${child.name}/${id}`);
      expect(read.status, `child ${id}: ${show(read)}`).toBe(404);
    }
  });
});
