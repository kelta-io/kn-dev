/**
 * P2.48 — range keys: the collection attribute `rangeKeys`, enforced by a Postgres exclusion
 * constraint (spec p2/48 R1–R7, R9, R10; the Range keys contract).
 *
 * Kelta Next suite (spec §6). Every case waits for p2/48 (`forSlice('p2/48')`,
 * ../support/slices.ts). Environment: see ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  collectionRow,
  createUserCollection,
  deleteCollection,
  errorAtPointer,
  postRecord,
  show,
  tenantA,
  type ApiResult,
  type UserCollection,
} from '../support/collections';
import { errorsWith, patchCollection } from '../support/field-types';
import { forSlice } from '../support/slices';

type Item = { key: string[]; from: string; to: string; scope?: string };

test.describe('P2.48 range keys', forSlice('p2/48'), () => {
  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  /** A collection with a plan key, a DATE period and a DATETIME period. */
  async function collection(request: Parameters<typeof createUserCollection>[0], attributes: Record<string, unknown> = {}): Promise<UserCollection> {
    const created = await createUserCollection(
      request,
      tenantA,
      [
        { name: 'plan', type: 'STRING' },
        { name: 'startsOn', type: 'DATE', required: true },
        { name: 'endsOn', type: 'DATE' },
        { name: 'startsAt', type: 'DATETIME', required: true },
        { name: 'endsAt', type: 'DATETIME' },
        { name: 'optional', type: 'DATE' },
      ],
      attributes,
      { recordAccess: { canRead: true, canCreate: true } },
    );
    made.push(created);
    return created;
  }

  const dates: Item = { key: ['plan'], from: 'startsOn', to: 'endsOn' };
  const times: Item = { key: ['plan'], from: 'startsAt', to: 'endsAt' };

  async function setKeys(request: Parameters<typeof createUserCollection>[0], owner: UserCollection, items: Item[]): Promise<void> {
    const result = await patchCollection(request, tenantA, owner.id, { rangeKeys: items });
    expect(result.status, show(result)).toBe(200);
  }

  async function write(
    request: Parameters<typeof createUserCollection>[0],
    owner: UserCollection,
    attributes: Record<string, unknown>,
    status: number,
  ): Promise<ApiResult> {
    const result = await postRecord(request, tenantA, owner.name, attributes);
    expect(result.status, show(result)).toBe(status);
    return result;
  }

  test('the attribute defaults to [] and takes only valid items', async ({ request }) => {
    const owner = await collection(request);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.rangeKeys).toEqual([]);
    await setKeys(request, owner, [dates]);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.rangeKeys).toEqual([{ ...dates, scope: 'node' }]);

    const unknown = await patchCollection(request, tenantA, owner.id, { rangeKeys: [{ key: ['nope'], from: 'startsOn', to: 'endsOn' }] });
    expect(unknown.status, show(unknown)).toBe(400);
    const mixed = await patchCollection(request, tenantA, owner.id, { rangeKeys: [{ key: ['plan'], from: 'startsOn', to: 'endsAt' }] });
    expect(errorAtPointer(mixed, '/data/attributes/rangeKeys/0', 'rangeKeyType').code).toBe('rangeKeyType');
    const optionalFrom = await patchCollection(request, tenantA, owner.id, { rangeKeys: [{ key: ['plan'], from: 'optional', to: 'endsOn' }] });
    expect(errorAtPointer(optionalFrom, '/data/attributes/rangeKeys/0', 'rangeKeyFromRequired').code).toBe('rangeKeyFromRequired');
    const repeated = await patchCollection(request, tenantA, owner.id, { rangeKeys: [dates, dates] });
    expect(repeated.status, show(repeated)).toBe(400);
    const tooMany = await patchCollection(request, tenantA, owner.id, {
      rangeKeys: [1, 2, 3, 4, 5].map((n) => ({ key: [`plan`], from: 'startsOn', to: 'endsOn', scope: n % 2 ? 'node' : 'tenant', extra: n })),
    });
    expect(tooMany.status, show(tooMany)).toBe(400);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.rangeKeys).toEqual([{ ...dates, scope: 'node' }]);

    const users = await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=users');
    const id = String((users.body.data as { id: string }[])[0].id);
    const system = await patchCollection(request, tenantA, id, { rangeKeys: [{ key: ['email'], from: 'createdAt', to: 'updatedAt' }] });
    expect(errorsWith(system, 403)[0].code, show(system)).toBe('FORBIDDEN');
  });

  test('a named field cannot be deleted', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates]);
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.endsOn}?confirmDestructive=true`);
    expect(errorsWith(refused, 409)[0].code).toBe('IN_USE');
    await setKeys(request, owner, []);
    const deleted = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.endsOn}?confirmDestructive=true`);
    expect(deleted.status, show(deleted)).toBe(204);
  });

  test('a range start stays required until its key is removed', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates]);
    const id = owner.fieldIds.startsOn;
    const change = { data: { type: 'fields', id, attributes: { required: false } } };
    const refused = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, change);
    expect(errorAtPointer(refused, '/data/attributes/required', 'rangeKeyFromRequired').code)
      .toBe('rangeKeyFromRequired');

    const current = await call(request, tenantA, 'GET', `/api/fields/${id}`);
    expect(current.status, show(current)).toBe(200);
    expect((current.body.data as { attributes: { required: boolean } }).attributes.required).toBe(true);

    await setKeys(request, owner, []);
    const allowed = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, change);
    expect(allowed.status, show(allowed)).toBe(200);
    expect((allowed.body.data as { attributes: { required: boolean } }).attributes.required).toBe(false);
  });

  test('adjacent dates do not overlap, a shared end date does (DATE); half-open (DATETIME)', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates, times]);
    const base = { startsAt: '2026-01-01T00:00:00Z', endsAt: '2026-02-01T00:00:00Z' };
    await write(request, owner, { plan: 'a', startsOn: '2026-01-01', endsOn: '2026-12-31', ...base }, 201);
    // R5: the next period starts the day after the closed end; DATETIME starts exactly at the open end.
    await write(request, owner, { plan: 'a', startsOn: '2027-01-01', endsOn: '2027-12-31', startsAt: '2026-02-01T00:00:00Z', endsAt: '2026-03-01T00:00:00Z' }, 201);
    // A date starting on the closed end overlaps.
    const shared = await postRecord(request, tenantA, owner.name, {
      plan: 'a', startsOn: '2026-12-31', endsOn: '2026-12-31', startsAt: '2026-06-01T00:00:00Z', endsAt: '2026-07-01T00:00:00Z',
    });
    expect(errorsWith(shared, 409)[0].code).toBe('RANGE_OVERLAP');
    // Another plan is a different key.
    await write(request, owner, { plan: 'b', startsOn: '2026-01-01', endsOn: '2026-12-31', ...base }, 201);
    // An open-ended period overlaps everything after its start.
    await write(request, owner, { plan: 'c', startsOn: '2026-06-01', startsAt: '2026-06-01T00:00:00Z' }, 201);
    const later = await postRecord(request, tenantA, owner.name, {
      plan: 'c', startsOn: '2030-01-01', endsOn: '2030-02-01', startsAt: '2030-01-01T00:00:00Z', endsAt: '2030-02-01T00:00:00Z',
    });
    expect(errorsWith(later, 409)[0].code).toBe('RANGE_OVERLAP');
  });

  test('an inverted range is 400 before the database', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates, times]);
    const inverted = await postRecord(request, tenantA, owner.name, {
      plan: 'x', startsOn: '2026-05-02', endsOn: '2026-05-01', startsAt: '2026-05-01T00:00:00Z', endsAt: '2026-06-01T00:00:00Z',
    });
    expect(errorAtPointer(inverted, '/data/attributes/endsOn', 'rangeInverted').code).toBe('rangeInverted');
    const empty = await postRecord(request, tenantA, owner.name, {
      plan: 'x', startsOn: '2026-05-01', endsOn: '2026-05-01', startsAt: '2026-05-01T00:00:00Z', endsAt: '2026-05-01T00:00:00Z',
    });
    expect(errorAtPointer(empty, '/data/attributes/endsAt', 'rangeInverted').code).toBe('rangeInverted');
  });

  test('null key values never conflict', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates]);
    const row = { startsOn: '2026-01-01', endsOn: '2026-12-31', startsAt: '2026-01-01T00:00:00Z' };
    await write(request, owner, row, 201);
    await write(request, owner, row, 201);
  });

  test('node scope allows the same period in two nodes, tenant scope refuses', async ({ request }) => {
    const owner = await collection(request, { treeScope: 'node' });
    await setKeys(request, owner, [{ ...dates, scope: 'tenant' }]);
    const row = { plan: 'p', startsOn: '2026-01-01', endsOn: '2026-12-31', startsAt: '2026-01-01T00:00:00Z' };
    await write(request, owner, row, 201);
    const refused = await postRecord(request, tenantA, owner.name, row);
    expect(errorsWith(refused, 409)[0].code).toBe('RANGE_OVERLAP');
    // Two nodes of one tenant are covered by the org-tree suite's placement cases; a node-scope key
    // keeps the node in front of the key, shown here by the stored scope.
    await setKeys(request, owner, [{ ...dates, scope: 'node' }]);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.rangeKeys).toEqual([{ ...dates, scope: 'node' }]);
  });

  test('the 409 names the fields and no other record', async ({ request }) => {
    const owner = await collection(request);
    await setKeys(request, owner, [dates]);
    const first = await write(request, owner, { plan: 'secret-plan', startsOn: '2026-01-01', endsOn: '2026-12-31', startsAt: '2026-01-01T00:00:00Z' }, 201);
    const refused = await postRecord(request, tenantA, owner.name, { plan: 'secret-plan', startsOn: '2026-06-01', endsOn: '2026-07-01', startsAt: '2026-01-01T00:00:00Z' });
    const errors = errorsWith(refused, 409);
    expect(errors.map((e) => [e.code, e.source?.pointer, e.meta?.fields])).toEqual([
      ['RANGE_OVERLAP', '/data/attributes/startsOn', ['plan', 'startsOn', 'endsOn']],
      ['RANGE_OVERLAP', '/data/attributes/endsOn', ['plan', 'startsOn', 'endsOn']],
    ]);
    const text = JSON.stringify(refused.body);
    expect(text).not.toContain(String((first.body.data as { id: string }).id));
    expect(text).not.toContain('2026-12-31');
  });

  test('existing overlaps refuse the key and change nothing', async ({ request }) => {
    const owner = await collection(request);
    const row = { plan: 'o', startsOn: '2026-01-01', endsOn: '2026-12-31', startsAt: '2026-01-01T00:00:00Z' };
    await write(request, owner, row, 201);
    await write(request, owner, { ...row, startsOn: '2026-06-01', endsOn: '2027-06-01' }, 201);
    const refused = await patchCollection(request, tenantA, owner.id, { rangeKeys: [dates] });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/rangeKeys/0', 'rangeOverlap').code).toBe('rangeOverlap');
    expect((await collectionRow(request, tenantA, owner.id)).attributes.rangeKeys).toEqual([]);
    await write(request, owner, { ...row, startsOn: '2026-07-01', endsOn: '2026-08-01' }, 201);
  });
});
