/**
 * P1.07 — the wizard API, `POST /api/collection-definitions` (spec Wizard API contract, C20; the
 * `collection-definitions` resource of spec p2/40 → Non-resource endpoints, which replaced
 * `POST /api/collections/_define`).
 *
 * Kelta Next suite. Status (2026-11-01): not yet run; every case
 * waits for 06 / 07 / 08 / 09a / 10 (gateOnCollectionSlices). Environment: see
 * ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import {
  AUDIT_FIELDS,
  eventually,
  call,
  createUserCollection,
  deleteCollection,
  errorAtPointer,
  errorsOf,
  fieldRows,
  gateOnCollectionSlices,
  includedOf,
  postRecord,
  relatedId,
  relationTo,
  resourceOf,
  resourcesOf,
  show,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/collections';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from '../support/slices';

function define(attributes: Record<string, unknown>): Record<string, unknown> {
  return { data: { type: 'collection-definitions', attributes } };
}

test.describe('P1.07 collection wizard API', () => {
  gateOnCollectionSlices();

  const made: string[] = [];
  const grants: string[] = [];
  const targets: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const id of grants.splice(0).reverse()) {
      await releaseOwnedRecordAccess((method, path, body) => call(request, tenantA, method, path, body), eventually, id);
    }
    for (const id of [...made].reverse()) {
      await deleteCollection(request, tenantA, id);
    }
    for (const target of targets) {
      await deleteCollection(request, tenantA, target);
    }
    made.length = 0;
    targets.length = 0;
  });

  async function noCollectionNamed(request: Parameters<typeof call>[0], name: string): Promise<void> {
    const found = await call(request, tenantA, 'GET', `/api/collections?filter[name][eq]=${name}`);
    expect(found.status, show(found)).toBe(200);
    expect(resourcesOf(found), `no collection '${name}' was left behind`).toHaveLength(0);
  }

  test('one call creates collection, fields and table', async ({ request }) => {
    const accounts = await createUserCollection(request, tenantA, [{ name: 'label', type: 'STRING' }], {}, {recordAccess: {canRead: true, canCreate: true}});
    targets.push(accounts);
    const name = uniqueName();
    let requestedPrefix = '';
    const created = await withCollectionPrefix(name, (idPrefix) => {
      requestedPrefix = idPrefix;
      return call(request, tenantA, 'POST', '/api/collection-definitions', define({
        name, idPrefix,
        displayName: 'Projects',
        displayField: 'title',
        fields: [
          { name: 'title', type: 'STRING', required: true, validation: { maxLength: 200 } },
          { name: 'budget', type: 'number' },
          { name: 'account', type: 'MASTER_DETAIL', reference: { collection: accounts.name, relationshipName: 'Account' } },
        ],
      }));
    });
    expect(created.status, show(created)).toBe(201);
    const definition = resourceOf(created);
    expect(definition.type).toBe('collection-definitions');
    expect(definition.id).toBe(name);
    const collectionId = relatedId(definition, 'collection');
    expect(collectionId, show(created)).not.toBeNull();
    made.push(String(collectionId));
    expect(created.headers.location ?? '').toMatch(new RegExp(`^/[^/]+/api/collection-definitions/${name}$`));

    // The collection and its field records are included by default (spec p2/40 → collection-definitions).
    const collection = includedOf(created).find((item) => item.type === 'collections' && item.id === collectionId);
    expect(collection, show(created)).toBeDefined();
    expect(collection?.attributes).toMatchObject({ name, displayName: 'Projects', currentVersion: 1, active: true, idPrefix: requestedPrefix });
    const fields = includedOf(created).filter((item) => item.type === 'fields');
    expect(fields.map((field) => field.attributes.name)).toEqual([...AUDIT_FIELDS, 'title', 'budget', 'account']);
    const linked = definition.relationships.fieldRecords;
    const linkedIds = Array.isArray((linked as { data?: unknown } | undefined)?.data)
      ? ((linked as { data: Array<{ id?: unknown }> }).data).map((item) => item.id)
      : [];
    expect(linkedIds, 'fieldRecords links every included field, in field order').toEqual(fields.map((field) => field.id));
    expect(fields.find((field) => field.attributes.name === 'budget')?.attributes.fieldType).toBe('DOUBLE');
    const title = fields.find((field) => field.attributes.name === 'title');
    expect(collection === undefined ? null : relatedId(collection, 'displayFieldId')).toBe(title?.id);

    // P1 retains adjacent HTTP writes. P2/14 requires explicit authorization after the
    // definition; this barrier does not prove HTTP adjacency. Native Core tests
    // create_collection_then_record / failed_ddl_rolls_back_the_definition /
    // failed_definition_write_rolls_back_the_ddl prove transaction/rollback atomicity.
    const grant = await grantOwnedRecordAccess((method, path, body) => call(request, tenantA, method, path, body),
      eventually, sliceBuilt('p2/14'), { id: String(collectionId), name }, { canRead: true, canCreate: true });
    if (grant !== undefined) grants.push(grant);
    const parent = await postRecord(request, tenantA, accounts.name, { label: 'parent' });
    expect(parent.status, show(parent)).toBe(201);
    const record = await postRecord(request, tenantA, name, { title: 'First', budget: 12.5 }, {
      account: relationTo(accounts.name, resourceOf(parent).id),
    });
    expect(record.status, show(record)).toBe(201);
    expect(resourceOf(record).attributes).toMatchObject({ title: 'First', budget: 12.5 });
  });

  test('an invalid field creates nothing', async ({ request }) => {
    const name = uniqueName();
    // Once slice p2/05 adds EMAIL, a key no slice adds is the invalid one (spec p2/05 §4).
    const invalid = sliceBuilt('p2/05') ? 'ENCRYPTED' : 'EMAIL';
    const refused = await call(request, tenantA, 'POST', '/api/collection-definitions', define({
      name,
      displayName: 'Broken',
      fields: [
        { name: 'one', type: 'STRING' },
        { name: 'two', type: 'TEXT' },
        { name: 'three', type: invalid },
      ],
    }));
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/fields/2/type', 'VALIDATION_FAILED').detail).toBe(
      `Invalid field type: '${invalid}'`,
    );
    await noCollectionNamed(request, name);
    const route = await call(request, tenantA, 'GET', `/api/${name}`);
    expect(route.status, show(route)).toBe(404);
  });

  test('every error is reported with its pointer', async ({ request }) => {
    // Spec: "It checks the whole document first and answers 400 with every error". The missing
    // reference target (fields/1) needs the database. kn-core#10 (the first build) reports it only
    // when the document has no other error, so this case fails there with 3 of the 4 errors.
    const refused = await call(request, tenantA, 'POST', '/api/collection-definitions', define({
      displayName: 'No name',
      fields: [
        { name: 'id', type: 'STRING' },
        { name: 'ref', type: 'LOOKUP', reference: { collection: 'no_such_collection_p107' } },
        { name: 'fooBar', type: 'STRING' },
        { name: 'foo_bar', type: 'STRING' },
      ],
    }));
    expect(refused.status, show(refused)).toBe(400);
    errorAtPointer(refused, '/data/attributes/name', 'VALIDATION_FAILED');
    errorAtPointer(refused, '/data/attributes/fields/0/name', 'VALIDATION_FAILED');
    errorAtPointer(refused, '/data/attributes/fields/1/reference/collection', 'VALIDATION_FAILED');
    errorAtPointer(refused, '/data/attributes/fields/3/name', 'COLUMN_NAME_CONFLICT');
    expect(errorsOf(refused)).toHaveLength(4);
  });

  test('package-only keys are refused', async ({ request }) => {
    const name = uniqueName();
    const refused = await call(request, tenantA, 'POST', '/api/collection-definitions', define({
      name,
      displayName: 'Package keys',
      table: 'somewhere',
      fields: [{ name: 'title', type: 'STRING', column: 'heading' }],
    }));
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAtPointer(refused, '/data/attributes/table', 'VALIDATION_FAILED').detail).toBe(
      "'table' cannot be set by a tenant",
    );
    expect(errorAtPointer(refused, '/data/attributes/fields/0/column', 'VALIDATION_FAILED').detail).toBe(
      "'column' cannot be set by a tenant",
    );
    await noCollectionNamed(request, name);
  });

  test('a taken name creates nothing', async ({ request }) => {
    const existing = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    targets.push(existing);
    const refused = await call(request, tenantA, 'POST', '/api/collection-definitions', define({
      name: existing.name,
      displayName: 'Again',
      fields: [{ name: 'title', type: 'STRING' }],
    }));
    expect(refused.status, show(refused)).toBe(400);
    errorAtPointer(refused, '/data/attributes/name', 'unique');
    const fields = await fieldRows(request, tenantA, existing.id);
    expect(fields.map((field) => field.attributes.name)).toEqual([...AUDIT_FIELDS]);
  });
});
