/**
 * P1.07 — the `fields` rules of a user collection (spec R8–R13, R15, R18, R22, C2, C7–C9, C11,
 * C15, C17, C18, C23).
 *
 * Kelta Next suite. Status (2026-11-01): not yet run; every case
 * waits for 06 / 07 / 08 / 09a / 10 (gateOnCollectionSlices). Environment: see
 * ../support/collections.ts.
 *
 * Spec p2/40: a field's type is the attribute `fieldType`, `collectionId` and
 * `referenceCollectionId` are relationships only (D6), `links` is a reserved field name (D7, C17),
 * and a destructive delete is confirmed with `?confirmDestructive=true` (A25, C19).
 */
import { expect, test } from '@playwright/test';
import type { RecordAccess } from '../../support/owned-record-access';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorAt,
  errorWithCode,
  eventually,
  gateOnCollectionSlices,
  patch,
  postField,
  postRecord,
  relatedId,
  resourceOf,
  resourcesOf,
  show,
  targetOf,
  tenantA,
  waitForFields,
  WRITE_ROUNDS,
  type UserCollection,
} from '../support/collections';
import { forSlice, sliceBuilt } from '../support/slices';

/** Input type to the key it is stored as (spec R11, R12; spec 03 R24). */
const TYPES: ReadonlyArray<readonly [string, string]> = [
  ['STRING', 'STRING'],
  ['TEXT', 'TEXT'],
  ['INTEGER', 'INTEGER'],
  ['LONG', 'LONG'],
  ['DOUBLE', 'DOUBLE'],
  ['BOOLEAN', 'BOOLEAN'],
  ['DATE', 'DATE'],
  ['DATETIME', 'DATETIME'],
  ['JSON', 'JSON'],
  ['string', 'STRING'],
  ['text', 'TEXT'],
  ['number', 'DOUBLE'],
  ['boolean', 'BOOLEAN'],
  ['date', 'DATE'],
  ['datetime', 'DATETIME'],
  ['json', 'JSON'],
  ['object', 'JSON'],
  ['array', 'JSON'],
];

/** Reference input types to their keys; each needs a target. */
const REFERENCE_TYPES: ReadonlyArray<readonly [string, string]> = [
  ['LOOKUP', 'LOOKUP'],
  ['MASTER_DETAIL', 'MASTER_DETAIL'],
  ['lookup', 'LOOKUP'],
  ['master_detail', 'MASTER_DETAIL'],
  ['reference', 'MASTER_DETAIL'],
];

/** The id in a field row's `referenceCollectionId` relationship (spec p2/40 D6: never an attribute). */
function referenceCollectionIdOf(row: Parameters<typeof relatedId>[0]): string | null {
  expect(row.attributes.referenceCollectionId, 'a reference is a relationship only').toBeUndefined();
  return relatedId(row, 'referenceCollectionId');
}

test.describe('P1.07 fields', () => {
  gateOnCollectionSlices();

  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  async function collection(request: Parameters<typeof createUserCollection>[0], fields: Parameters<typeof createUserCollection>[2] = [], recordAccess?: RecordAccess): Promise<UserCollection> {
    const created = await createUserCollection(request, tenantA, fields, {}, {recordAccess, deferRecordRouteUntilAuthorized: recordAccess === undefined});
    made.push(created);
    return created;
  }

  test('name is required, reserved and patterned', async ({ request }) => {
    const owner = await collection(request);
    const missing = await postField(request, tenantA, owner.id, { name: '', type: 'STRING' });
    expect(missing.status, show(missing)).toBe(400);
    expect(errorAt(missing, 'name', 'VALIDATION_FAILED').detail).toBe('Field name is required');

    for (const name of ['id', 'createdAt', 'updatedAt', 'createdBy', 'updatedBy', 'tenantId', 'type', 'attributes', 'relationships']) {
      const reserved = await postField(request, tenantA, owner.id, { name, type: 'STRING' });
      expect(reserved.status, `${name}: ${show(reserved)}`).toBe(400);
      expect(errorAt(reserved, 'name', 'VALIDATION_FAILED').detail).toBe(`Field name '${name}' is reserved and cannot be used`);
    }

    for (const name of ['1st', '_x', 'with-dash', 'with space']) {
      const bad = await postField(request, tenantA, owner.id, { name, type: 'STRING' });
      expect(bad.status, `${name}: ${show(bad)}`).toBe(400);
      expect(errorAt(bad, 'name', 'VALIDATION_FAILED').detail).toBe(
        'Field name must start with a letter and contain only letters, numbers, and underscores',
      );
    }
  });

  test('basic types and aliases are stored canonical', async ({ request }) => {
    const target = await collection(request);
    const owner = await collection(request);
    let n = 0;
    for (const [input, key] of TYPES) {
      n += 1;
      const added = await postField(request, tenantA, owner.id, { name: `f${n}`, type: input });
      expect(added.status, `${input}: ${show(added)}`).toBe(201);
      const row = resourceOf(added);
      expect(row.attributes.fieldType, input).toBe(key);
      expect(row.attributes.active, input).toBe(true);
    }
    for (const [input, key] of REFERENCE_TYPES) {
      n += 1;
      const added = await postField(request, tenantA, owner.id, { name: `f${n}`, type: input, relationships: targetOf(target.id) });
      expect(added.status, `${input}: ${show(added)}`).toBe(201);
      expect(resourceOf(added).attributes.fieldType, input).toBe(key);
    }
  });

  test('a Phase 2 type is refused', async ({ request }) => {
    const owner = await collection(request);
    // Once slice p2/05 adds the extended types, only a key no slice adds is refused (spec p2/05 §4).
    const refused = sliceBuilt('p2/05')
      ? ['ENCRYPTED', 'encrypted', 'no_such_type']
      : ['email', 'PICKLIST', 'currency', 'RICH_TEXT', 'no_such_type'];
    for (const type of refused) {
      const refused = await postField(request, tenantA, owner.id, { name: 'x', type });
      expect(refused.status, `${type}: ${show(refused)}`).toBe(400);
      expect(errorAt(refused, 'fieldType', 'VALIDATION_FAILED').detail).toBe(`Invalid field type: '${type}'`);
    }
  });

  test('links and relationships are reserved names', forSlice('p2/40'), async ({ request }) => {
    // Spec p2/40 D7, C17: a JSON:API member name inside data. Fields refuse both; so do collections.
    const owner = await collection(request);
    for (const name of ['links', 'relationships']) {
      const field = await postField(request, tenantA, owner.id, { name, type: 'STRING' });
      expect(field.status, `${name}: ${show(field)}`).toBe(400);
      expect(errorAt(field, 'name', 'VALIDATION_FAILED').detail).toBe(`Field name '${name}' is reserved and cannot be used`);
      const named = await call(request, tenantA, 'POST', '/api/collections', {
        data: { type: 'collections', attributes: { name, displayName: `Acc ${name}` } },
      });
      expect(named.status, `collection ${name}: ${show(named)}`).toBe(400);
      errorAt(named, 'name', 'VALIDATION_FAILED');
    }
  });

  test('a column clash is refused', async ({ request }) => {
    const owner = await collection(request, [{ name: 'fooBar', type: 'STRING' }]);
    const clash = await postField(request, tenantA, owner.id, { name: 'foo_bar', type: 'STRING' });
    expect(clash.status, show(clash)).toBe(400);
    expect(errorAt(clash, 'name', 'COLUMN_NAME_CONFLICT').detail).toBe(
      "Field 'foo_bar' would use column 'foo_bar', which field 'fooBar' already uses; choose another name",
    );
    const system = await postField(request, tenantA, owner.id, { name: 'tenant_id', type: 'STRING' });
    expect(system.status, show(system)).toBe(400);
    expect(errorAt(system, 'name', 'COLUMN_NAME_CONFLICT').detail).toBe(
      "Field 'tenant_id' would use column 'tenant_id', which the platform already uses; choose another name",
    );
  });

  test('a column over 63 bytes is refused', async ({ request }) => {
    const owner = await collection(request);
    const name = `f${'x'.repeat(63)}`;
    const refused = await postField(request, tenantA, owner.id, { name, type: 'STRING' });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'name', 'VALIDATION_FAILED').detail).toBe(
      `Field name '${name}' is too long: its column '${name}' exceeds 63 bytes`,
    );
  });

  test('name, type and reference target cannot change', async ({ request }) => {
    const first = await collection(request);
    const second = await collection(request);
    const owner = await collection(request, [
      { name: 'title', type: 'STRING' },
      { name: 'ref', type: 'LOOKUP', relationships: targetOf(first.id) },
    ]);
    const renamed = await patch(request, tenantA, 'fields', owner.fieldIds.title, { name: 'heading' });
    expect(renamed.status, show(renamed)).toBe(400);
    expect(errorAt(renamed, 'name', 'immutable').detail).toBe("Field name cannot be changed after creation (it is 'title')");

    const retyped = await patch(request, tenantA, 'fields', owner.fieldIds.title, { fieldType: 'TEXT' });
    expect(retyped.status, show(retyped)).toBe(400);
    expect(errorAt(retyped, 'fieldType', 'immutable').detail).toBe("Field type cannot be changed after creation (it is 'STRING')");

    const retargeted = await patch(request, tenantA, 'fields', owner.fieldIds.ref, { referenceTarget: second.name });
    expect(retargeted.status, show(retargeted)).toBe(400);
    errorAt(retargeted, 'referenceTarget', 'immutable');

    const same = await patch(request, tenantA, 'fields', owner.fieldIds.title, { name: 'title', fieldType: 'STRING', displayName: 'Title' });
    expect(same.status, `re-sending the stored values is accepted: ${show(same)}`).toBe(200);
  });

  test('a field on a system collection is refused', async ({ request }) => {
    const users = await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=users');
    expect(users.status, show(users)).toBe(200);
    const row = resourcesOf(users).find((item) => item.attributes.systemCollection === true);
    expect(row, show(users)).toBeDefined();
    const refused = await postField(request, tenantA, String(row?.id), { name: 'nickname', type: 'STRING' });
    expect(refused.status, show(refused)).toBe(403);
    expect(errorWithCode(refused, 'FORBIDDEN').detail).toBe(
      "Collection 'users' is a system collection; its fields come from its package",
    );
  });

  test('a reference target by name or by id fills the other', async ({ request }) => {
    const target = await collection(request);
    const owner = await collection(request);

    const byName = await postField(request, tenantA, owner.id, { name: 'byName', type: 'LOOKUP', referenceTarget: target.name });
    expect(byName.status, show(byName)).toBe(201);
    expect(referenceCollectionIdOf(resourceOf(byName))).toBe(target.id);

    const byId = await postField(request, tenantA, owner.id, { name: 'byId', type: 'MASTER_DETAIL', relationships: targetOf(target.id) });
    expect(byId.status, show(byId)).toBe(201);
    expect(resourceOf(byId).attributes.referenceTarget).toBe(target.name);

    const other = await collection(request);
    const disagree = await postField(request, tenantA, owner.id, {
      name: 'disagree',
      type: 'LOOKUP',
      referenceTarget: other.name,
      relationships: targetOf(target.id),
    });
    expect(disagree.status, show(disagree)).toBe(400);
    errorAt(disagree, 'referenceTarget', 'VALIDATION_FAILED');
  });

  test('derived reference attributes', async ({ request }) => {
    const target = await collection(request);
    const owner = await collection(request);
    const lookup = await postField(request, tenantA, owner.id, { name: 'lk', type: 'LOOKUP', relationships: targetOf(target.id) });
    expect(lookup.status, show(lookup)).toBe(201);
    expect(resourceOf(lookup).attributes).toMatchObject({ relationshipType: 'LOOKUP', cascadeDelete: false, indexed: true });

    const detail = await postField(request, tenantA, owner.id, { name: 'md', type: 'MASTER_DETAIL', relationships: targetOf(target.id) });
    expect(detail.status, show(detail)).toBe(201);
    expect(resourceOf(detail).attributes).toMatchObject({ relationshipType: 'MASTER_DETAIL', cascadeDelete: true, indexed: true });

    const plain = await postField(request, tenantA, owner.id, { name: 'plain', type: 'STRING' });
    expect(resourceOf(plain).attributes.indexed).toBe(false);
    const unique = await postField(request, tenantA, owner.id, { name: 'code', type: 'STRING', uniqueConstraint: true });
    expect(resourceOf(unique).attributes.indexed).toBe(true);

    const contradicts = await postField(request, tenantA, owner.id, {
      name: 'wrong',
      type: 'LOOKUP',
      relationshipType: 'MASTER_DETAIL',
      relationships: targetOf(target.id),
    });
    expect(contradicts.status, show(contradicts)).toBe(400);
    errorAt(contradicts, 'relationshipType', 'systemMaintained');
  });

  test('a reference target must be an active collection', async ({ request }) => {
    const owner = await collection(request);
    const inactive = await collection(request);
    const off = await patch(request, tenantA, 'collections', inactive.id, { active: false });
    expect(off.status, show(off)).toBe(200);
    for (const name of ['no_such_collection_p107', inactive.name, 'tenants']) {
      const refused = await postField(request, tenantA, owner.id, { name: 'ref', type: 'LOOKUP', referenceTarget: name });
      expect(refused.status, `${name}: ${show(refused)}`).toBe(400);
      expect(errorAt(refused, 'referenceTarget', 'VALIDATION_FAILED').detail).toBe(
        `Reference target '${name}' is not an active collection`,
      );
    }
  });

  test('deleting a field with values needs confirmation', async ({ request }) => {
    const owner = await collection(request, [{ name: 'note', type: 'STRING' }], {canRead: true, canCreate: true});
    const record = await postRecord(request, tenantA, owner.name, { note: 'old value' });
    expect(record.status, show(record)).toBe(201);
    const recordPath = `/api/${owner.name}/${resourceOf(record).id}`;

    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.note}`);
    expect(refused.status, show(refused)).toBe(409);
    const error = errorWithCode(refused, 'CONFIRMATION_REQUIRED');
    expect(error.meta?.records).toBe(1);
    expect(error.detail).toBe(
      "Deleting field 'note' would permanently destroy its values in 1 records. Retry with ?confirmDestructive=true to confirm.",
    );

    const forced = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.note}?confirmDestructive=true`);
    expect(forced.status, show(forced)).toBe(204);

    // A new field with the same name starts empty: the old column is gone (spec C11).
    const again = await postField(request, tenantA, owner.id, { name: 'note', type: 'STRING' });
    expect(again.status, show(again)).toBe(201);
    await waitForFields(request, tenantA, owner.name, ['note']);
    const read = await call(request, tenantA, 'GET', recordPath);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.note ?? null).toBeNull();
  });

  test('deleting an empty field drops its column', async ({ request }) => {
    const owner = await collection(request, [{ name: 'title', type: 'STRING' }, { name: 'unused', type: 'STRING' }], {canRead: true, canCreate: true});
    const record = await postRecord(request, tenantA, owner.name, { title: 'has a title only' });
    expect(record.status, show(record)).toBe(201);
    const deleted = await call(request, tenantA, 'DELETE', `/api/fields/${owner.fieldIds.unused}`);
    expect(deleted.status, show(deleted)).toBe(204);
  });

  test('an inactive field is not served and keeps its values', async ({ request }) => {
    const owner = await collection(request, [{ name: 'note', type: 'STRING' }], {canRead: true, canCreate: true});
    const record = await postRecord(request, tenantA, owner.name, { note: 'kept' });
    expect(record.status, show(record)).toBe(201);
    const recordPath = `/api/${owner.name}/${resourceOf(record).id}`;

    const off = await patch(request, tenantA, 'fields', owner.fieldIds.note, { active: false });
    expect(off.status, show(off)).toBe(200);
    await eventually('the inactive field is not served', async () => {
      const read = await call(request, tenantA, 'GET', recordPath);
      return read.status === 200 && !('note' in resourceOf(read).attributes);
    });

    const on = await patch(request, tenantA, 'fields', owner.fieldIds.note, { active: true });
    expect(on.status, show(on)).toBe(200);
    await eventually('the field is served again with its value', async () => {
      const read = await call(request, tenantA, 'GET', recordPath);
      return read.status === 200 && resourceOf(read).attributes.note === 'kept';
    });
  });

  test('turning unique on with duplicates is refused', async ({ request }) => {
    const owner = await collection(request, [{ name: 'code', type: 'STRING' }], {canRead: true, canCreate: true, canEdit: true});
    const first = await postRecord(request, tenantA, owner.name, { code: 'same' });
    const second = await postRecord(request, tenantA, owner.name, { code: 'same' });
    expect([first.status, second.status], `${show(first)} ${show(second)}`).toEqual([201, 201]);

    const refused = await patch(request, tenantA, 'fields', owner.fieldIds.code, { uniqueConstraint: true });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'uniqueConstraint', 'unique').detail).toBe(
      "Field 'code' has duplicate values; remove them before making it unique",
    );

    const fixed = await patch(request, tenantA, owner.name, resourceOf(second).id, { code: 'other' });
    expect(fixed.status, show(fixed)).toBe(200);
    const accepted = await patch(request, tenantA, 'fields', owner.fieldIds.code, { uniqueConstraint: true });
    expect(accepted.status, show(accepted)).toBe(200);
    await eventually('a duplicate is now refused', async () => {
      const duplicate = await postRecord(request, tenantA, owner.name, { code: 'same' });
      return duplicate.status === 400;
    });
  });

  test('a new field is writable at once', async ({ request }) => {
    // Through the edge, each call may land on any replica; none may drop the new value (spec
    // R15, C2; storage contract item 10; Q10). No wait between the field add and the write.
    const owner = await collection(request, [], {canRead: true, canCreate: true});
    for (let round = 1; round <= WRITE_ROUNDS; round += 1) {
      const name = `f${round}`;
      const added = await postField(request, tenantA, owner.id, { name, type: 'STRING' });
      expect(added.status, `${name}: ${show(added)}`).toBe(201);
      const written = await postRecord(request, tenantA, owner.name, { [name]: `value ${round}` });
      expect(written.status, `${name}: ${show(written)}`).toBe(201);
      expect(resourceOf(written).attributes[name], `round ${round}: the write kept the new attribute`).toBe(`value ${round}`);
    }
  });
});
