/**
 * P1.07 — `GET /api/collection-definitions/{name}` (spec Schema endpoint contract, R22, R23, C16;
 * the `collection-definitions` resource of spec p2/40, which replaced `GET /api/collections/{name}/schema`).
 *
 * Kelta Next suite. Status (2026-11-01): not yet run; every case
 * waits for 06 / 07 / 08 / 09a / 10 (gateOnCollectionSlices). Environment: see
 * ../support/collections.ts.
 *
 * The schema's members are the resource's attributes (collection-schema.v1); the audit fields at the
 * head of a user collection's list are new (C16).
 */
import { expect, test } from '@playwright/test';
import {
  AUDIT_FIELDS,
  call,
  createUserCollection,
  definitionOf,
  deleteCollection,
  eventually,
  gateOnCollectionSlices,
  isRecord,
  patch,
  show,
  targetOf,
  tenantA,
  type UserCollection,
} from '../support/collections';

test.describe('P1.07 collection schema', () => {
  gateOnCollectionSlices();

  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  test('the schema lists active fields in order', async ({ request }) => {
    const target = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(target);
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING', required: true, description: 'The title' },
      { name: 'ref', type: 'LOOKUP', relationships: targetOf(target.id), relationshipName: 'Target' },
      { name: 'hidden', type: 'STRING' },
    ], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const off = await patch(request, tenantA, 'fields', collection.fieldIds.hidden, { active: false });
    expect(off.status, show(off)).toBe(200);

    await eventually('the schema drops the inactive field', async () => {
      const schema = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
      const listed = definitionOf(schema).fields;
      const fields = Array.isArray(listed) ? listed : [];
      return schema.status === 200 && !fields.some((field) => isRecord(field) && field.name === 'hidden');
    });

    const schema = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
    expect(schema.status, show(schema)).toBe(200);
    expect(schema.body.data).toMatchObject({ type: 'collection-definitions', id: collection.name });
    expect(schema.body.included, 'no included unless include asks').toBeUndefined();
    const definition = definitionOf(schema);
    expect(definition).toMatchObject({ name: collection.name, systemCollection: false });
    const fields = (definition.fields as unknown[]).filter(isRecord);
    expect(fields.map((field) => field.name)).toEqual([...AUDIT_FIELDS, 'title', 'ref']);
    expect(fields[0]).toMatchObject({ name: 'createdAt', type: 'DATETIME', systemMaintained: true });
    expect(fields[4]).toMatchObject({
      name: 'title',
      type: 'STRING',
      required: true,
      isRelationship: false,
      description: 'The title',
      systemMaintained: false,
    });
    expect(fields[5]).toMatchObject({
      name: 'ref',
      type: 'LOOKUP',
      isRelationship: true,
      reference: { target: target.name, relationshipType: 'LOOKUP', relationshipName: 'Target' },
    });
  });

  test('an unknown or inactive collection is 404', async ({ request }) => {
    const unknown = await call(request, tenantA, 'GET', '/api/collection-definitions/no_such_collection_p107');
    expect(unknown.status, show(unknown)).toBe(404);
    expect(JSON.stringify(unknown.body)).toContain('COLLECTION_NOT_FOUND');

    const collection = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    made.push(collection);
    const off = await patch(request, tenantA, 'collections', collection.id, { active: false });
    expect(off.status, show(off)).toBe(200);
    await eventually('the inactive collection has no schema', async () => {
      return (await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`)).status === 404;
    });
  });
});
