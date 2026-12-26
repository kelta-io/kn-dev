/**
 * P1.07 — the `collections` rules of a user collection (spec R1–R6, R20–R22, C8, C10, C12–C14,
 * C16, C19, C22).
 *
 * Kelta Next suite. Status (2026-11-01): not yet run; every case
 * waits for 06 / 07 / 08 / 09a / 10 (gateOnCollectionSlices). Environment: see
 * ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import {
  AUDIT_FIELDS,
  call,
  collectionRow,
  createUserCollection,
  deleteCollection,
  errorAt,
  errorAtPointer,
  errorWithCode,
  eventually,
  fieldRows,
  gateOnCollectionSlices,
  patch,
  postCollection,
  postField,
  postRecord,
  resourceOf,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/collections';

test.describe('P1.07 collections', () => {
  gateOnCollectionSlices();

  const made: UserCollection[] = [];
  const madeIds: string[] = [];

  test.afterEach(async ({ request }) => {
    for (const id of [...made, ...madeIds].reverse()) {
      await deleteCollection(request, tenantA, id);
    }
    made.length = 0;
    madeIds.length = 0;
  });

  test('create fills the platform values', async ({ request }) => {
    const name = uniqueName();
    let requestedPrefix = '';
    const created = await withCollectionPrefix(name, (idPrefix) => {
      requestedPrefix = idPrefix;
      return postCollection(request, tenantA, { name, displayName: 'Acc', idPrefix });
    });
    expect(created.status, show(created)).toBe(201);
    const row = resourceOf(created);
    madeIds.push(row.id);
    expect(row.attributes.currentVersion).toBe(1);
    expect(row.attributes.active).toBe(true);
    expect(row.attributes.path).toBe(`/api/${name}`);
    expect(row.attributes.systemCollection).toBe(false);
    expect(row.attributes.idPrefix).toBe(requestedPrefix);
  });

  test('name is required', async ({ request }) => {
    const refused = await postCollection(request, tenantA, { displayName: 'Acc' });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'name', 'VALIDATION_FAILED').detail).toBe('Collection name is required');
  });

  test('name must match the pattern', async ({ request }) => {
    for (const name of ['Acc_upper', '1acc', 'acc space', 'acc.dot', '_acc']) {
      const refused = await postCollection(request, tenantA, { name, displayName: 'Acc' });
      expect(refused.status, `${name}: ${show(refused)}`).toBe(400);
      expect(errorAt(refused, 'name', 'VALIDATION_FAILED').detail).toBe(
        'Collection name must start with a lowercase letter and contain only lowercase letters, numbers, underscores, and hyphens',
      );
    }
    const kebabName = `${uniqueName()}-kebab`;
    const kebab = await withCollectionPrefix(kebabName, (idPrefix) =>
      postCollection(request, tenantA, { name: kebabName, displayName: 'Acc', idPrefix }),
    );
    expect(kebab.status, show(kebab)).toBe(201);
    madeIds.push(resourceOf(kebab).id);
  });

  test('a name over 63 characters is refused', async ({ request }) => {
    const name = `acc_${'x'.repeat(60)}`;
    const refused = await postCollection(request, tenantA, { name, displayName: 'Acc' });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'name', 'VALIDATION_FAILED').detail).toBe('Collection name must be at most 63 characters');
  });

  test('a duplicate name is refused', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const refused = await postCollection(request, tenantA, { name: collection.name, displayName: 'Again' });
    expect(refused.status, show(refused)).toBe(400);
    errorAt(refused, 'name', 'unique');
  });

  test('a collection cannot be renamed', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const refused = await patch(request, tenantA, 'collections', collection.id, { name: uniqueName() });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'name', 'immutable').detail).toBe(
      `Collection name cannot be changed after creation (it is '${collection.name}'); change the display name instead`,
    );
    const renamed = await patch(request, tenantA, 'collections', collection.id, { displayName: 'Renamed' });
    expect(renamed.status, show(renamed)).toBe(200);
  });

  test('a route segment is a reserved name', async ({ request }) => {
    // `/api/me` is a kn-core route (slice 06), not a collection (spec C14); 06 is in the file's gate.
    const refused = await postCollection(request, tenantA, { name: 'me', displayName: 'Me' });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'name', 'RESERVED_COLLECTION_NAME').detail).toBe(
      "Collection name 'me' is reserved by the platform API (/api/me); choose another name",
    );
  });

  test('path and currentVersion are platform-set', async ({ request }) => {
    const name = uniqueName();
    const refused = await postCollection(request, tenantA, { name, displayName: 'Acc', path: '/api/elsewhere' });
    expect(refused.status, show(refused)).toBe(400);
    errorAt(refused, 'path', 'systemMaintained');

    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const bumped = await patch(request, tenantA, 'collections', collection.id, { currentVersion: 99 });
    expect(bumped.status, show(bumped)).toBe(400);
    errorAt(bumped, 'currentVersion', 'systemMaintained');
  });

  test('a new collection has the four audit fields first', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const rows = await fieldRows(request, tenantA, collection.id);
    expect(rows.map((row) => row.attributes.name)).toEqual([...AUDIT_FIELDS, 'title']);
    for (const row of rows.slice(0, 4)) {
      expect(row.attributes.systemMaintained, String(row.attributes.name)).toBe(true);
    }
    expect(rows.slice(0, 4).map((row) => row.attributes.fieldType)).toEqual(['DATETIME', 'LOOKUP', 'DATETIME', 'LOOKUP']);
  });

  test('audit fields refuse API writes', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const createdAt = (await fieldRows(request, tenantA, collection.id)).find((row) => row.attributes.name === 'createdAt');
    expect(createdAt).toBeDefined();
    const id = String(createdAt?.id);

    const patched = await patch(request, tenantA, 'fields', id, { displayName: 'Made' });
    expect(patched.status, show(patched)).toBe(403);
    expect(errorWithCode(patched, 'FORBIDDEN').detail).toBe(
      `Field 'createdAt' on collection '${collection.name}' is a system field and cannot be written through the API`,
    );
    const deleted = await call(request, tenantA, 'DELETE', `/api/fields/${id}`);
    expect(deleted.status, show(deleted)).toBe(403);
  });

  test('every definition change increases currentVersion', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const version = async (): Promise<number> => Number((await collectionRow(request, tenantA, collection.id)).attributes.currentVersion);
    expect(await version()).toBe(1);

    const added = await postField(request, tenantA, collection.id, { name: 'note', type: 'STRING' });
    expect(added.status, show(added)).toBe(201);
    const v2 = await version();
    expect(v2).toBeGreaterThan(1);

    const fieldId = resourceOf(added).id;
    const relabelled = await patch(request, tenantA, 'fields', fieldId, { displayName: 'Note' });
    expect(relabelled.status, show(relabelled)).toBe(200);
    const v3 = await version();
    expect(v3).toBeGreaterThan(v2);

    const deleted = await call(request, tenantA, 'DELETE', `/api/fields/${fieldId}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect(await version()).toBeGreaterThan(v3);
  });

  test('the display field must belong to the collection', async ({ request }) => {
    const own = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(own);
    const other = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(other);

    const refused = await patch(request, tenantA, 'collections', own.id, {}, {
      displayFieldId: { data: { type: 'fields', id: other.fieldIds.title } },
    });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/relationships/displayFieldId', 'VALIDATION_FAILED').detail).toBe(
      'Display field must be a field of this collection',
    );

    const accepted = await patch(request, tenantA, 'collections', own.id, {}, {
      displayFieldId: { data: { type: 'fields', id: own.fieldIds.title } },
    });
    expect(accepted.status, show(accepted)).toBe(200);
  });

  test('an empty collection deletes without confirmation', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {deferRecordRouteUntilAuthorized: true});
    const deleted = await call(request, tenantA, 'DELETE', `/api/collections/${collection.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    const gone = await call(request, tenantA, 'GET', `/api/collections/${collection.id}`);
    expect(gone.status, show(gone)).toBe(404);
    const fields = await call(request, tenantA, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}`);
    expect(fields.status, show(fields)).toBe(200);
    expect(fields.body.data).toEqual([]);
  });

  test('a collection with records needs confirmation', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {recordAccess: {canRead: true, canCreate: true}});
    made.push(collection);
    const record = await postRecord(request, tenantA, collection.name, { title: 'keep me' });
    expect(record.status, show(record)).toBe(201);

    const refused = await call(request, tenantA, 'DELETE', `/api/collections/${collection.id}`);
    expect(refused.status, show(refused)).toBe(409);
    const error = errorWithCode(refused, 'CONFIRMATION_REQUIRED');
    expect(error.meta?.records).toBe(1);
    expect(error.detail).toBe(
      'Deleting this collection would permanently destroy 1 records. Retry with ?confirmDestructive=true to confirm.',
    );
    const still = await call(request, tenantA, 'GET', `/api/${collection.name}/${resourceOf(record).id}`);
    expect(still.status, show(still)).toBe(200);

    const forced = await call(request, tenantA, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
    expect(forced.status, show(forced)).toBe(204);
    made.length = 0;
    await eventually(`/api/${collection.name} is gone`, async () => {
      return (await call(request, tenantA, 'GET', `/api/${collection.name}`)).status === 404;
    });
  });

  test('a referenced collection cannot be deleted', async ({ request }) => {
    const target = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(target);
    const source = await createUserCollection(request, tenantA, [
      { name: 'ref', type: 'LOOKUP', relationships: targetOf(target.id) },
    ], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(source);

    const refused = await call(request, tenantA, 'DELETE', `/api/collections/${target.id}?confirmDestructive=true`);
    expect(refused.status, show(refused)).toBe(409);
    // kn-dev spec p2/08 G2, C5: the dependency graph's generic guard replaces COLLECTION_REFERENCED.
    const error = errorWithCode(refused, 'IN_USE');
    expect(error.meta?.dependants).toEqual([{ type: 'fields', key: `${source.name}.ref`, path: '/referenceCollectionId' }]);
    expect(error.meta?.dependantCount).toBe(1);
    expect(error.detail).toBe(`collections '${target.name}' is used by fields '${source.name}.ref'; change or delete them first`);
  });

  test('an inactive collection is not served and keeps its records', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, {recordAccess: {canRead: true, canCreate: true}});
    made.push(collection);
    const record = await postRecord(request, tenantA, collection.name, { title: 'kept' });
    expect(record.status, show(record)).toBe(201);
    const recordPath = `/api/${collection.name}/${resourceOf(record).id}`;

    const off = await patch(request, tenantA, 'collections', collection.id, { active: false });
    expect(off.status, show(off)).toBe(200);
    await eventually(`${recordPath} is not served`, async () => {
      return (await call(request, tenantA, 'GET', recordPath)).status === 404;
    });

    const on = await patch(request, tenantA, 'collections', collection.id, { active: true });
    expect(on.status, show(on)).toBe(200);
    await eventually(`${recordPath} is served again`, async () => {
      const read = await call(request, tenantA, 'GET', recordPath);
      return read.status === 200 && resourceOf(read).attributes.title === 'kept';
    });
  });
});
