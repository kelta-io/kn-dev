/**
 * P2.05 — composite unique constraints as the collection attribute `uniqueConstraints` (spec R12–R16,
 * C10–C12, D5; the Unique constraints contract).
 *
 * Kelta Next suite (spec §6): the record answers to a duplicate key are
 * field-type-records.spec.ts's. Status (2026-11-02): run on a local p2/05 stack, every case passed
 * except the member case, which skipped (no MEMBER_TOKEN; ../README.md → slice p2/05). Every case
 * waits for p2/05 (`forSlice('p2/05')`, ../support/slices.ts). Environment: see ../support/collections.ts; MEMBER_TOKEN for the
 * permission case.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, test } from '@playwright/test';
import { grantOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import {
  call,
  collectionRow,
  createUserCollection,
  deleteCollection,
  errorAtPointer,
  eventually,
  postRecord,
  relatedId,
  resourceOf,
  show,
  tenantA,
  type ApiResult,
  type UserCollection,
} from '../support/collections';
import { errorsWith, patchCollection, setUniqueConstraints } from '../support/field-types';
import { forSlice, sliceBuilt } from '../support/slices';
import { member, token, WAITS } from '../support/tenancy';

test.describe('P2.05 unique constraints', forSlice('p2/05'), () => {
  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  async function collection(request: Parameters<typeof createUserCollection>[0], recordAccess?: RecordAccess): Promise<UserCollection> {
    const created = await createUserCollection(request, tenantA, [
      { name: 'qty', type: 'INTEGER' },
      { name: 'region', type: 'STRING' },
      { name: 'label', type: 'STRING' },
    ], {}, {recordAccess, deferRecordRouteUntilAuthorized: recordAccess === undefined});
    made.push(created);
    return created;
  }

  /** Creates a record, asserting `status`. */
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

  test('uniqueConstraints is an attribute of the collection, [] by default', async ({ request }) => {
    const owner = await collection(request);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.uniqueConstraints).toEqual([]);
    await setUniqueConstraints(request, tenantA, owner, [['region', 'qty']]);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.uniqueConstraints).toEqual([
      { fields: ['region', 'qty'] },
    ]);
    const versions = await call(request, tenantA, 'GET', `/api/collections/${owner.id}/_history`);
    expect(versions.status, `the change is a metadata version: ${show(versions)}`).toBe(200);
  });

  test('adding and removing a constraint changes what a record write accepts', async ({ request }) => {
    const owner = await collection(request, {canRead: true, canCreate: true});
    await write(request, owner, { qty: 1, region: 'EU' }, 201);
    await setUniqueConstraints(request, tenantA, owner, [['qty', 'region']]);
    const refused = await postRecord(request, tenantA, owner.name, { qty: 1, region: 'EU' });
    expect(errorsWith(refused, 409).map((e) => [e.code, e.source?.pointer, e.meta?.fields])).toEqual([
      ['UNIQUE_VIOLATION', '/data/attributes/qty', ['qty', 'region']],
      ['UNIQUE_VIOLATION', '/data/attributes/region', ['qty', 'region']],
    ]);
    await write(request, owner, { qty: 1, region: 'US' }, 201);
    await setUniqueConstraints(request, tenantA, owner, []);
    await write(request, owner, { qty: 1, region: 'EU' }, 201);
  });

  test('a one-field constraint answers 409 without meta.fields', async ({ request }) => {
    const owner = await collection(request, {canRead: true, canCreate: true});
    await setUniqueConstraints(request, tenantA, owner, [['label']]);
    await write(request, owner, { label: 'once' }, 201);
    const refused = await postRecord(request, tenantA, owner.name, { label: 'once' });
    const errors = errorsWith(refused, 409);
    expect(errors.map((e) => [e.code, e.source?.pointer, e.detail])).toEqual([
      [
        'UNIQUE_VIOLATION',
        '/data/attributes/label',
        `Unique constraint violation: field 'label' in collection '${owner.name}' already has value 'once'`,
      ],
    ]);
    expect(errors[0].meta?.fields, show(refused)).toBeUndefined();
  });

  test('existing duplicates refuse a constraint and change nothing', async ({ request }) => {
    const owner = await collection(request, {canRead: true, canCreate: true});
    await write(request, owner, { qty: 2, region: 'EU' }, 201);
    await write(request, owner, { qty: 2, region: 'EU' }, 201);
    const refused = await patchCollection(request, tenantA, owner.id, {
      uniqueConstraints: [{ fields: ['label'] }, { fields: ['qty', 'region'] }],
    });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/uniqueConstraints/1', 'unique').detail).toBe(
      "Fields 'qty', 'region' have duplicate values; remove them before making them unique",
    );
    expect((await collectionRow(request, tenantA, owner.id)).attributes.uniqueConstraints).toEqual([]);
    await write(request, owner, { qty: 2, region: 'EU' }, 201);
  });

  test('an unknown field, a repeated field or a repeated set is refused with every pointer', async ({ request }) => {
    const owner = await collection(request);
    const refused = await patchCollection(request, tenantA, owner.id, {
      uniqueConstraints: [{ fields: ['qty', 'nope'] }, { fields: ['label', 'label'] }, { fields: ['region', 'qty'] }, { fields: ['qty', 'region'] }],
    });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/uniqueConstraints/0/fields/1', 'VALIDATION_FAILED').detail).toBe(
      `Field 'nope' cannot be part of a unique constraint of '${owner.name}'`,
    );
    expect(errorAtPointer(refused, '/data/attributes/uniqueConstraints/1/fields/1', 'VALIDATION_FAILED').detail).toBe(
      "Field 'label' is listed twice",
    );
    expect(errorAtPointer(refused, '/data/attributes/uniqueConstraints/3', 'VALIDATION_FAILED').detail).toBe(
      'Unique constraint 3 repeats constraint 2',
    );
    expect((await collectionRow(request, tenantA, owner.id)).attributes.uniqueConstraints).toEqual([]);
  });

  test('a field a constraint names cannot be deleted', async ({ request }) => {
    const owner = await collection(request);
    await setUniqueConstraints(request, tenantA, owner, [['qty', 'region']]);
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.region}?confirmDestructive=true`);
    const [error] = errorsWith(refused, 409);
    // kn-dev spec p2/08 G2: the dependency graph is the one source of "in use" (spec 05 D8);
    // `fields[]` is an `x-kn-ref` to `fields` with `within: "self"`.
    expect([error.code, error.detail]).toEqual([
      'IN_USE',
      `fields '${owner.name}.region' is used by collections '${owner.name}'; change or delete them first`,
    ]);
    expect(error.meta?.dependants).toEqual([{ type: 'collections', key: owner.name, path: '/uniqueConstraints/0/fields/1' }]);
    expect(error.meta?.dependantCount).toBe(1);
    await setUniqueConstraints(request, tenantA, owner, []);
    const deleted = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.region}?confirmDestructive=true`);
    expect(deleted.status, show(deleted)).toBe(204);
  });

  test('a collection definition takes uniqueConstraints', async ({ request }) => {
    const name = `acc_p205_${token()}`;
    const created = await withCollectionPrefix(name, (idPrefix) => call(request, tenantA, 'POST', '/api/collection-definitions', {
      data: {
        type: 'collection-definitions',
        attributes: {
          name,
          idPrefix,
          displayName: 'Defined',
          fields: [
            { name: 'sku', type: 'STRING' },
            { name: 'warehouse', type: 'STRING' },
          ],
          uniqueConstraints: [{ fields: ['sku', 'warehouse'] }],
        },
      },
    }));
    expect(created.status, show(created)).toBe(201);
    const id = String(relatedId(resourceOf(created), 'collection'));
    const owner: UserCollection = { id, name, fieldIds: {} };
    made.push(owner);
    const recordAccessGrant = await grantOwnedRecordAccess(
      (method, path, body) => call(request, tenantA, method, path, body),
      eventually, sliceBuilt('p2/14'), owner, { canRead: true, canCreate: true },
    );
    if (recordAccessGrant !== undefined) made[made.length - 1] = { ...owner, recordAccessGrant };
    expect((await collectionRow(request, tenantA, id)).attributes.uniqueConstraints).toEqual([{ fields: ['sku', 'warehouse'] }]);
    await write(request, owner, { sku: 'a', warehouse: 'w1' }, 201);
    await write(request, owner, { sku: 'a', warehouse: 'w1' }, 409);
  });

  test('a system collection takes no unique constraint', async ({ request }) => {
    const users = await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=users');
    expect(users.status, show(users)).toBe(200);
    const id = String((users.body.data as { id: string }[])[0].id);
    const refused = await patchCollection(request, tenantA, id, { uniqueConstraints: [{ fields: ['email', 'status'] }] });
    expect(errorsWith(refused, 403)[0].code, show(refused)).toBe('FORBIDDEN');
  });

  test('a member without CUSTOMIZE_APPLICATION cannot change constraints', async ({ request }) => {
    test.skip(member === null, WAITS.member);
    const owner = await collection(request);
    const refused = await call(request, member!, 'PATCH', `/api/collections/${owner.id}`, {
      data: { type: 'collections', id: owner.id, attributes: { uniqueConstraints: [{ fields: ['qty'] }] } },
    });
    expect(refused.status, show(refused)).toBe(403);
    expect((await collectionRow(request, tenantA, owner.id)).attributes.uniqueConstraints).toEqual([]);
  });
});
