/**
 * P1.03 — write-pipeline stages and the type alias, over HTTP
 * (spec: kn-dev/specs/p1/03-kernel-metadata.md, R6, R7, R24, C8).
 *
 * Draft for kn-acceptance `kn/api/`: a Kelta Next suite, run on Kelta Next only. Black-box: HTTP
 * only. Status: not yet run; first runs at the Phase 1 gate (slices 06, 07, 08, 09a and 10).
 * See README.md in this folder. The record validator's `@contract` cases are in
 * `../../api/validation.spec.ts`.
 *
 * Fixtures (support.ts): a user collection `subject` with
 *   title     STRING                                         (R7)
 * a user collection `aliased` whose fields are created with input aliases (R24):
 *   ratio "number", data "object", list "array", label "string", flag "boolean";
 * and, made by the R6 and C8 cases themselves, a user collection each with one tenant field
 * that carries the flag under test:
 *   managed   STRING, systemMaintained                       (R6)
 *   fixed     STRING, immutable (field-level)                (C8)
 * A tenant may set both flags on its own fields, and slice 07's field API accepts them (spec
 * kernel contract), so those two cases run when slice 07 lands.
 */
import { test, expect } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorAt,
  postRecord,
  resourceOf,
  schemaTypes,
  tenantA,
  type UserCollection,
} from '../../support';

let subject: UserCollection | undefined;
let aliased: UserCollection | undefined;
let spare: UserCollection | undefined;

test.beforeAll(async ({ request }) => {
  test.setTimeout(180_000);
  subject = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }]);
  aliased = await createUserCollection(request, tenantA, [
    { name: 'ratio', type: 'number' },
    { name: 'data', type: 'object' },
    { name: 'list', type: 'array' },
    { name: 'label', type: 'string' },
    { name: 'flag', type: 'boolean' },
  ]);
  spare = await createUserCollection(request, tenantA);
});

test.afterAll(async ({ request }) => {
  for (const collection of [subject, aliased, spare]) {
    if (collection !== undefined) await deleteCollection(request, tenantA, collection.id);
  }
});

test.describe('P1.03 write pipeline (Kelta Next)', () => {
  test('system-maintained field refuses an API value', async ({ request }) => {
    const own = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'managed', type: 'STRING', systemMaintained: true },
    ]);
    try {
      const { name } = own;
      const refused = await postRecord(request, tenantA, name, { title: 'a', managed: 'x' });
      expect(refused.status, JSON.stringify(refused.body)).toBe(400);
      expect(errorAt(refused, 'managed', 'systemMaintained').detail).toBe(
        `Field 'managed' on collection '${name}' is system-maintained and cannot be written through the API`,
      );

      // Re-sending the stored value (null here) is accepted and not rewritten.
      const created = await postRecord(request, tenantA, name, { title: 'a' });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const id = resourceOf(created).id;
      const same = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
        data: { type: name, id, attributes: { title: 'b', managed: null } },
      });
      expect(same.status, JSON.stringify(same.body)).toBe(200);
      expect(resourceOf(same).attributes.managed ?? null).toBeNull();

      const changed = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
        data: { type: name, id, attributes: { managed: 'x' } },
      });
      expect(changed.status, JSON.stringify(changed.body)).toBe(400);
      errorAt(changed, 'managed', 'systemMaintained');
    } finally {
      await deleteCollection(request, tenantA, own.id);
    }
  });

  test('fields.collectionId is immutable', async ({ request }) => {
    const { id: collectionId, fieldIds } = subject as UserCollection;
    const fieldId = fieldIds.title;
    const moved = await call(request, tenantA, 'PATCH', `/api/fields/${fieldId}`, {
      data: { type: 'fields', id: fieldId, attributes: { collectionId: (spare as UserCollection).id } },
    });
    expect(moved.status, JSON.stringify(moved.body)).toBe(400);
    expect(errorAt(moved, 'collectionId', 'immutable').detail).toBe('Field is immutable and cannot be updated');

    const same = await call(request, tenantA, 'PATCH', `/api/fields/${fieldId}`, {
      data: { type: 'fields', id: fieldId, attributes: { collectionId } },
    });
    expect(same.status, JSON.stringify(same.body)).toBe(200);
  });

  test('the number alias is stored as DOUBLE', async ({ request }) => {
    const { name, fieldIds } = aliased as UserCollection;
    const types = await schemaTypes(request, tenantA, name);
    expect(types.get('ratio')).toBe('DOUBLE');
    expect(types.get('data')).toBe('JSON');
    expect(types.get('list')).toBe('JSON');
    expect(types.get('label')).toBe('STRING');
    expect(types.get('flag')).toBe('BOOLEAN');
    // The field row stores the catalog key, not the alias (C5).
    const row = await call(request, tenantA, 'GET', `/api/fields/${fieldIds.ratio}`);
    expect(row.status, JSON.stringify(row.body)).toBe(200);
    expect(resourceOf(row).attributes.type).toBe('DOUBLE');
  });

  test('a field-level immutable field accepts its stored value', async ({ request }) => {
    // C8: one immutability rule. Only a real change is refused; a same or blank value is
    // accepted and not rewritten.
    const own = await createUserCollection(request, tenantA, [{ name: 'fixed', type: 'STRING', immutable: true }]);
    try {
      const { name } = own;
      const created = await postRecord(request, tenantA, name, { fixed: 'a' });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const id = resourceOf(created).id;

      const same = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
        data: { type: name, id, attributes: { fixed: 'a' } },
      });
      expect(same.status, JSON.stringify(same.body)).toBe(200);
      expect(resourceOf(same).attributes.fixed).toBe('a');

      const blank = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
        data: { type: name, id, attributes: { fixed: null } },
      });
      expect(blank.status, JSON.stringify(blank.body)).toBe(200);
      expect(resourceOf(blank).attributes.fixed).toBe('a');

      const changed = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
        data: { type: name, id, attributes: { fixed: 'b' } },
      });
      expect(changed.status, JSON.stringify(changed.body)).toBe(400);
      expect(errorAt(changed, 'fixed', 'immutable').detail).toBe('Field is immutable and cannot be updated');
    } finally {
      await deleteCollection(request, tenantA, own.id);
    }
  });
});
