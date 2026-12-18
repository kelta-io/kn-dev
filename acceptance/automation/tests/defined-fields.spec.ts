/**
 * P10.11 dynamic fields (spec: kn-dev/specs/p10/11-dynamic-fields.md). Black-box through
 * `/api/field-definition-sets`, `/api/field-definitions` and a record route of a scratch collection
 * with a `DEFINED_VALUES` field. Environment: support/api.ts.
 *
 * Covers R1-R7, R9, the write stage (R11, R13-R15, R17, R18), the routes (R6, R35), filter and sort
 * (R34), search (R33), per-key gates (R24, with MEMBER_TOKEN), pin dependants (R16, R41) and field-wide encryption (R37), and
 * revalidation (R39, R40).
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, dropScratch, expectError, member, resourceOf, scratchCollection, show, until, update, type Client, type Scratch } from '../support/api';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { forSlice } from '../support/slices';
import { removeTenantSetting, writeTenantSetting } from '../support/retention';

const SETS = '/api/field-definition-sets';
const ITEMS = '/api/field-definitions';
const ACCESS = { canCreate: true, canRead: true, canEdit: true, canDelete: true };

type Api = Parameters<typeof call>[0];

async function definedField(api: Api): Promise<{ scratch: Scratch; fieldId: string }> {
  const scratch = await scratchCollection(api, admin, [
    { name: 'country', type: 'STRING' },
    { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' } } },
  ], ACCESS);
  const fields = await call(api, admin, 'GET', `/api/fields?filter[collectionId][eq]=${scratch.id}&filter[name][eq]=details`);
  return { scratch, fieldId: (fields.body as { data: Array<{ id: string }> }).data[0].id };
}

function set(api: Api, fieldId: string, attributes: Record<string, unknown>) {
  return create(api, admin, SETS, 'field-definition-sets', { effectiveFrom: '2026-01-01', ...attributes }, { field: { data: { type: 'fields', id: fieldId } } });
}

function item(api: Api, setId: string, attributes: Record<string, unknown>) {
  return create(api, admin, ITEMS, 'field-definitions', { label: 'x', ...attributes }, { set: { data: { type: 'field-definition-sets', id: setId } } });
}

test.describe('P10.11 definition sets', forSlice('p10/11'), () => {
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request: api }) => {
    for (const s of scratches.splice(0)) await dropScratch(api, admin, s);
  });

  test('a set and its items are checked on save: types, keys', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const made = await set(api, fieldId, { selector: { country: 'DE' } });
    expect(made.status, show(made)).toBe(201);
    const id = resourceOf(made).id;
    expectError(await item(api, id, { key: 'tax', itemType: 'LOOKUP' }), 400, 'definedItemType', '/data/attributes/itemType');
    expectError(await item(api, id, { key: 'Bad-Key', itemType: 'STRING' }), 400, 'pattern');
    expect((await item(api, id, { key: 'tax', itemType: 'STRING', required: true })).status).toBe(201);
  });

  test('publish assigns the next version and refuses an empty set; a published set is sealed', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const empty = resourceOf(await set(api, fieldId, { selector: { country: 'DE' } })).id;
    expectError(await update(api, admin, `${SETS}/${empty}`, 'field-definition-sets', empty, { status: 'published' }), 409, 'definedSetEmpty');

    const first = resourceOf(await set(api, fieldId, { selector: { country: 'FR' }, effectiveTo: '2026-12-31' })).id;
    await item(api, first, { key: 'tax', itemType: 'STRING' });
    const published = await update(api, admin, `${SETS}/${first}`, 'field-definition-sets', first, { status: 'published' });
    expect(published.status, show(published)).toBe(200);
    expect(resourceOf(published).attributes.version).toBe(1);
    // Sealed: items, the selector, the start; the end date moves once, retirement is the other change.
    expectError(await item(api, first, { key: 'more', itemType: 'STRING' }), 409, 'RECORD_SEALED');
    expectError(await update(api, admin, `${SETS}/${first}`, 'field-definition-sets', first, { effectiveFrom: '2026-02-01' }), 409, 'RECORD_SEALED');
    expect((await update(api, admin, `${SETS}/${first}`, 'field-definition-sets', first, { status: 'retired' })).status).toBe(200);
    expectError(await update(api, admin, `${SETS}/${first}`, 'field-definition-sets', first, { status: 'published' }), 409, 'RECORD_SEALED');

    // The next set of the same key takes version 2, once it does not overlap the first period.
    const second = resourceOf(await set(api, fieldId, { selector: { country: 'FR' }, effectiveFrom: '2027-01-01' })).id;
    await item(api, second, { key: 'tax', itemType: 'STRING' });
    const again = await update(api, admin, `${SETS}/${second}`, 'field-definition-sets', second, { status: 'published' });
    expect(resourceOf(again).attributes.version).toBe(2);
  });

  test('two published sets of one key cannot overlap in time', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const publish = async (attributes: Record<string, unknown>) => {
      const id = resourceOf(await set(api, fieldId, { selector: { country: 'IT' }, ...attributes })).id;
      await item(api, id, { key: 'tax', itemType: 'STRING' });
      return update(api, admin, `${SETS}/${id}`, 'field-definition-sets', id, { status: 'published' });
    };
    expect((await publish({ effectiveFrom: '2026-01-01', effectiveTo: '2026-12-31' })).status).toBe(200);
    expectError(await publish({ effectiveFrom: '2026-06-01' }), 409, 'RANGE_OVERLAP');
    expect((await publish({ effectiveFrom: '2027-01-01' })).status).toBe(200);
  });

  test('the field config is checked on save', async ({ request: api }) => {
    const collection = await scratchCollection(api, admin, [{ name: 'country', type: 'STRING' }]);
    scratches.push(collection);
    const bad = await create(api, admin, '/api/fields', 'fields', { name: 'details', displayName: 'details', fieldType: 'DEFINED_VALUES', fieldTypeConfig: { select: {} } }, { collectionId: { data: { type: 'collections', id: collection.id } } });
    expect(bad.status, show(bad)).toBe(400);
  });

  async function published(api: Api, fieldId: string, selector: Record<string, string>, items: Array<Record<string, unknown>>, attributes: Record<string, unknown> = {}) {
    const id = resourceOf(await set(api, fieldId, { selector, ...attributes })).id;
    for (const i of items) expect((await item(api, id, i)).status).toBe(201);
    const done = await call(api, admin, 'POST', `${SETS}/${id}/_publish`, {});
    expect(done.status, show(done)).toBe(200);
    return id;
  }

  function record(api: Api, scratch: Scratch, attributes: Record<string, unknown>) {
    return create(api, admin, `/api/${scratch.name}`, scratch.name, attributes);
  }

  test('R11 R13 R17 R18 the set is resolved by selector, the default is the fallback, the pin is the server\'s, one error per failing key', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const de = await published(api, fieldId, { country: 'DE' }, [
      { key: 'taxId', itemType: 'STRING', required: true },
      { key: 'age', itemType: 'INTEGER' },
    ]);
    const any = await published(api, fieldId, {}, [{ key: 'note', itemType: 'STRING' }]);

    const made = await record(api, scratch, { country: 'DE', details: { values: { taxId: 'X1', age: '41' } } });
    expect(made.status, show(made)).toBe(201);
    expect(resourceOf(made).attributes.details).toEqual({ set: de, values: { taxId: 'X1', age: 41 } });
    const fallback = await record(api, scratch, { country: 'FR', details: { values: { note: 'hi' } } });
    expect((resourceOf(fallback).attributes.details as { set: string }).set).toBe(any);

    const bad = await record(api, scratch, { country: 'DE', details: { values: { age: 'old', extra: 1 } } });
    expect(bad.status).toBe(400);
    const pointers = (bad.body as { errors: Array<{ source: { pointer: string } }> }).errors.map((e) => e.source.pointer).sort();
    expect(pointers).toEqual(['/data/attributes/details/values/age', '/data/attributes/details/values/extra', '/data/attributes/details/values/taxId']);
    expectError(await record(api, scratch, { country: 'DE', details: { set: any, values: { taxId: 'X' } } }), 400, 'definedSetMismatch');
  });

  test('R11 no set and no default is 400 definedNoSet', async ({ request: api }) => {
    const scratch = await scratchCollection(api, admin, [
      { name: 'country', type: 'STRING' },
      { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' }, fallback: 'none' } },
    ]);
    scratches.push(scratch);
    expectError(await record(api, scratch, { country: 'DE', details: { values: { taxId: 'X' } } }), 400, 'definedNoSet');
  });

  test('R14 R15 an update keeps the pin; a changed country re-pins and refuses keys the new set lacks', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const de = await published(api, fieldId, { country: 'DE' }, [{ key: 'taxId', itemType: 'STRING', required: true }], { effectiveTo: '2026-12-31' });
    const fr = await published(api, fieldId, { country: 'FR' }, [{ key: 'siret', itemType: 'STRING', required: true }]);
    const made = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { taxId: 'X1' } }, }));
    const path = `/api/${scratch.name}/${made.id}`;
    // R14: a newer set of the same key is published later; the record keeps validating against its pin.
    await published(api, fieldId, { country: 'DE' }, [{ key: 'taxId', itemType: 'STRING' }, { key: 'extra', itemType: 'STRING' }], { effectiveFrom: '2027-01-01' });
    const pinnedSet = (made.attributes.details as { set: string }).set;
    expect(pinnedSet).toBe(de);
    const pin = await call(api, admin, 'GET', `${SETS}/${pinnedSet}?include=items`);
    expect(pin.status, show(pin)).toBe(200);
    expect(resourceOf(pin).id).toBe(de);
    expect(pin.body.included).toEqual([expect.objectContaining({
      type: 'field-definitions', attributes: expect.objectContaining({ key: 'taxId' }),
    })]);
    const kept = await update(api, admin, path, scratch.name, made.id, { details: { values: { taxId: 'X2' } } });
    expect(kept.status, show(kept)).toBe(200);
    expect((resourceOf(kept).attributes.details as { set: string }).set).toBe(de);
    // R15: a new country re-pins and every value is validated against the new set.
    expect((await update(api, admin, path, scratch.name, made.id, { country: 'FR', details: { values: { taxId: 'X2' } } })).status).toBe(400);
    const moved = await update(api, admin, path, scratch.name, made.id, { country: 'FR', details: { values: { siret: 'S' } } });
    expect(moved.status, show(moved)).toBe(200);
    expect((resourceOf(moved).attributes.details as { set: string }).set).toBe(fr);
  });

  test('R5 a published set or its item is never deleted', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const id = await published(api, fieldId, { country: 'ES' }, [{ key: 'taxId', itemType: 'STRING' }]);
    expectError(await call(api, admin, 'DELETE', `${SETS}/${id}`), 409, 'RECORD_SEALED');
  });

  test('R32 history keeps the pin, lists changed keys and reverts to a retired set', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const tracking = await update(api, admin, `/api/collections/${scratch.id}`, 'collections', scratch.id, { trackHistory: true });
    expect(tracking.status, show(tracking)).toBe(200);
    const old = await published(api, fieldId, { country: 'DE' }, [
      { key: 'open', itemType: 'STRING' },
      { key: 'gated', itemType: 'STRING', readPermission: 'MODIFY_ALL_DATA' },
    ]);
    const next = await published(api, fieldId, { country: 'FR' }, [
      { key: 'open', itemType: 'STRING' }, { key: 'newKey', itemType: 'STRING' },
    ]);
    const saved = { set: old, values: { open: 'original', gated: 'restricted' } };
    const made = await record(api, scratch, { country: 'DE', details: { values: saved.values } });
    expect(made.status, show(made)).toBe(201);
    const id = resourceOf(made).id;
    const path = `/api/${scratch.name}/${id}`;
    const changed = await update(api, admin, path, scratch.name, id, {
      country: 'FR', details: { values: { open: 'revised', newKey: 'added' } },
    });
    expect(changed.status, show(changed)).toBe(200);
    expect(resourceOf(changed).attributes.details).toMatchObject({ set: next });
    const retired = await update(api, admin, `${SETS}/${old}`, 'field-definition-sets', old, { status: 'retired' });
    expect(retired.status, show(retired)).toBe(200);

    const history = await call(api, admin, 'GET', `${path}/_history/1`);
    expect(history.status, show(history)).toBe(200);
    expect(resourceOf(history).attributes).toMatchObject({ snapshot: { details: saved }, changedFields: expect.arrayContaining(['details']) });
    const diffPath = `${path}/_diff?fromVersion=1&toVersion=current`;
    const diff = await call(api, admin, 'GET', diffPath);
    expect(diff.status, show(diff)).toBe(200);
    expect(resourceOf(diff).attributes.changes).toContainEqual(expect.objectContaining({
      field: 'details', from: saved, meta: { keys: ['gated', 'newKey', 'open'] },
    }));
    const revertBody = { data: { type: 'metadata-reverts', attributes: { version: 1 } } };
    if (member !== null) {
      const asMember = member;
      const ownerCall: Parameters<typeof grantOwnedRecordAccess>[0] = (method, p, body) => call(api, admin, method, p, body);
      const memberCall: Parameters<typeof grantOwnedRecordAccess>[0] = (method, p, body) => call(api, asMember, method, p, body);
      const settle: Parameters<typeof grantOwnedRecordAccess>[1] = async (what, check) => {
        await expect.poll(check, { message: what, timeout: 60_000 }).toBe(true);
      };
      const grant = await grantOwnedRecordAccess(ownerCall, settle, true, scratch, { canRead: true, canEdit: true }, memberCall);
      try {
        const visible = await call(api, asMember, 'GET', diffPath);
        expect(visible.status, show(visible)).toBe(200);
        expect(resourceOf(visible).attributes.changes).toContainEqual(expect.objectContaining({
          field: 'details', from: { set: old, values: { open: 'original' } }, meta: { keys: ['newKey', 'open'] },
        }));
        expectError(await call(api, asMember, 'POST', `${path}/_revert`, revertBody), 403, 'FORBIDDEN');
      } finally {
        if (grant) await releaseOwnedRecordAccess(ownerCall, settle, grant);
      }
    }
    const reverted = await call(api, admin, 'POST', `${path}/_revert`, revertBody);
    expect(reverted.status, show(reverted)).toBe(201);
    const row = await call(api, admin, 'GET', path);
    expect(resourceOf(row).attributes).toMatchObject({ country: 'DE', details: saved });
  });

  async function fieldWith(api: Api, config: Record<string, unknown>, extra: Record<string, unknown> = {}) {
    const scratch = await scratchCollection(api, admin, [
      { name: 'country', type: 'STRING' },
      { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' }, ...config }, ...extra },
    ], ACCESS);
    scratches.push(scratch);
    const fields = await call(api, admin, 'GET', `/api/fields?filter[collectionId][eq]=${scratch.id}&filter[name][eq]=details`);
    return { scratch, fieldId: (fields.body as { data: Array<{ id: string }> }).data[0].id };
  }

  test('R6 the publish action versions the set and refuses an empty one', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    scratches.push(scratch);
    const empty = resourceOf(await set(api, fieldId, { selector: { country: 'NL' } })).id;
    expectError(await call(api, admin, 'POST', `${SETS}/${empty}/_publish`, {}), 409, 'definedSetEmpty');
    const ready = resourceOf(await set(api, fieldId, { selector: { country: 'NL' } })).id;
    await item(api, ready, { key: 'tax', itemType: 'STRING' });
    const done = await call(api, admin, 'POST', `${SETS}/${ready}/_publish`, {});
    expect(done.status, show(done)).toBe(200);
    expect(resourceOf(done).attributes).toMatchObject({ status: 'published', version: 1 });
  });

  test('R35 the resolution route answers the set an author sees; none is 404', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, { fallback: 'none' });
    const de = await published(api, fieldId, { country: 'DE' }, [
      { key: 'taxId', itemType: 'STRING', required: true, label: 'Tax id', order: 1 },
      { key: 'age', itemType: 'INTEGER', order: 2 },
    ]);
    const resolve = (query: string) => until(
      () => call(api, admin, 'GET', `/api/${scratch.name}/_defined-fields/details?${query}`),
      (reply) => reply.status !== 503 || reply.headers['retry-after'] === undefined,
      15_000,
    );
    const ok = await resolve('select[country]=DE');
    expect(ok.status, show(ok)).toBe(200);
    expect(resourceOf(ok).id).toBe(de);
    const included = (ok.body as { included: Array<{ attributes: { key: string } }> }).included;
    expect(included.map((i) => i.attributes.key)).toEqual(['taxId', 'age']);
    const none = await resolve('select[country]=ZZ');
    expectError(none, 404, 'definedNoSet');
    expectError(await resolve('select[planet]=X'), 400, 'INVALID_QUERY');
  });

  test('R34 filter and sort on a declared key; an undeclared key is 400', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, { filterKeys: [{ key: 'age', type: 'INTEGER' }, { key: 'taxId', type: 'STRING' }] });
    await published(api, fieldId, {}, [
      { key: 'age', itemType: 'INTEGER' },
      { key: 'taxId', itemType: 'STRING' },
      { key: 'note', itemType: 'STRING' },
    ]);
    for (const [taxId, age] of [['a', 20], ['b', 41], ['c', 35]] as const) {
      expect((await record(api, scratch, { country: 'DE', details: { values: { taxId, age, note: 'n' } } })).status).toBe(201);
    }
    const older = await call(api, admin, 'GET', `/api/${scratch.name}?filter[details.age][gte]=30&sort=-details.age`);
    expect(older.status, show(older)).toBe(200);
    const ages = (older.body as { data: Array<{ attributes: { details: { values: { age: number } } } }> }).data.map((r) => r.attributes.details.values.age);
    expect(ages).toEqual([41, 35]);
    expectError(await call(api, admin, 'GET', `/api/${scratch.name}?filter[details.note]=n`), 400, 'INVALID_QUERY');
    expectError(await call(api, admin, 'GET', `/api/${scratch.name}?sort=details.note`), 400, 'INVALID_QUERY');
  });

  test('R16 R41 a pinned set reports its dependants on delete; a defined field cannot be deleted while used', async ({ request: api }) => {
    const { scratch, fieldId } = await definedField(api);
    const id = await published(api, fieldId, { country: 'ES' }, [{ key: 'taxId', itemType: 'STRING' }]);
    const made = resourceOf(await record(api, scratch, { country: 'ES', details: { values: { taxId: 'T' } } }));
    const refused = expectError(await call(api, admin, 'DELETE', `${SETS}/${id}`), 409, 'IN_USE');
    expect(JSON.stringify(refused)).toContain(made.id);
    expectError(await call(api, admin, 'DELETE', `/api/fields/${fieldId}?confirmDestructive=true`), 409, 'IN_USE');
    scratches.push(scratch);
  });

  test('R37 an item cannot declare its own encryption', async ({ request: api }) => {
    const { fieldId } = await fieldWith(api, {});
    const draft = resourceOf(await set(api, fieldId, { selector: {} }));
    const encrypted = await item(api, draft.id, { key: 'personal', itemType: 'STRING', encrypted: true });
    expect(encrypted.status, show(encrypted)).toBe(400);
    const plain = await item(api, draft.id, { key: 'personal', itemType: 'STRING' });
    expect(plain.status, show(plain)).toBe(201);
  });

  test('R37 an encrypted defined field cannot be filtered or sorted', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, {}, { encrypted: true });
    const pinned = await published(api, fieldId, {}, [{ key: 'personal', itemType: 'STRING', required: true }]);
    expectError(await record(api, scratch, { country: 'DE', details: { values: {} } }), 400, 'nullable', '/data/attributes/details/values/personal');
    const made = await record(api, scratch, { country: 'DE', details: { values: { personal: 'private' } } });
    expect(made.status, show(made)).toBe(201);
    expect(resourceOf(made).attributes.details).toEqual({ set: pinned, values: { personal: 'private' } });
    const id = resourceOf(made).id;
    const path = `/api/${scratch.name}/${id}`;
    const changed = await update(api, admin, path, scratch.name, id, { details: { values: { personal: 'updated' } } });
    expect(changed.status, show(changed)).toBe(200);
    const read = await call(api, admin, 'GET', path);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.details).toEqual({ set: pinned, values: { personal: 'updated' } });
    for (const query of ['filter[details.personal][eq]=private', 'sort=details.personal']) {
      const refused = await call(api, admin, 'GET', `/api/${scratch.name}?${query}`);
      expect([400, 403], show(refused)).toContain(refused.status);
    }
  });

  test('R33 a searchable defined key is found by search; one gated by a read permission is not indexed', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, {}, { searchable: true });
    await published(api, fieldId, {}, [
      { key: 'memo', itemType: 'STRING', searchable: true },
      { key: 'secretNote', itemType: 'STRING', searchable: true, readPermission: 'MODIFY_ALL_DATA' },
    ]);
    const word = `zq${Date.now().toString(36)}`;
    const hidden = `hq${Date.now().toString(36)}`;
    const made = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { memo: word, secretNote: hidden } } }));
    const found = await until(
      () => call(api, admin, 'GET', `/api/_search?filter[text]=${word}&page[size]=100`),
      (r) => JSON.stringify(r.body).includes(made.id),
      60_000,
    );
    expect(JSON.stringify(found.body)).toContain(made.id);
    const gated = await call(api, admin, 'GET', `/api/_search?filter[text]=${hidden}&page[size]=100`);
    expect(JSON.stringify(gated.body)).not.toContain(made.id);
  });

  for (const encrypted of [false, true]) {
    test(`R24 a member's write preserves hidden keys on a ${encrypted ? 'protected' : 'plain'} field`, async ({ request: api }) => {
      test.skip(member === null, 'needs MEMBER_TOKEN');
      const { scratch, fieldId } = await fieldWith(api, {}, encrypted ? { encrypted: true } : {});
      await published(api, fieldId, {}, [
        { key: 'open', itemType: 'STRING' },
        { key: 'gated', itemType: 'STRING', readPermission: 'MODIFY_ALL_DATA', writePermission: 'MODIFY_ALL_DATA' },
      ]);
      const made = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { open: 'o', gated: 'g' } } }));
      const asAdmin = await show_one(api, admin, scratch, made.id);
      expect(asAdmin.values).toEqual({ open: 'o', gated: 'g' });
      const ownerCall: Parameters<typeof grantOwnedRecordAccess>[0] =
        (method, path, body) => call(api, admin, method, path, body);
      const memberCall: Parameters<typeof grantOwnedRecordAccess>[0] =
        (method, path, body) => call(api, member as Client, method, path, body);
      const settle: Parameters<typeof grantOwnedRecordAccess>[1] = async (what, check) => {
        await expect.poll(check, { message: what, timeout: 60_000 }).toBe(true);
      };
      const grant = await grantOwnedRecordAccess(
        ownerCall, settle, true, scratch, { canRead: true, canEdit: true }, memberCall,
      );
      try {
        const path = `/api/${scratch.name}/${made.id}`;
        const asMember = await call(api, member as Client, 'GET', path);
        expect(asMember.status, show(asMember)).toBe(200);
        expect(resourceOf(asMember).attributes.details).toEqual({ set: asAdmin.set, values: { open: 'o' } });
        const refused = await update(api, member as Client, path, scratch.name, made.id, { details: { values: { open: 'p', gated: 'x' } } });
        expect([400, 403], show(refused)).toContain(refused.status);
        const kept = await update(api, member as Client, path, scratch.name, made.id, { details: { values: { open: 'p' } } });
        expect(kept.status, show(kept)).toBe(200);
        expect((await show_one(api, admin, scratch, made.id)).values).toEqual({ open: 'p', gated: 'g' });
      } finally {
        if (grant) await releaseOwnedRecordAccess(ownerCall, settle, grant);
      }
    });
  }

  test('R21 a rule compares the whole defined object with only the caller’s readable keys', async ({ request: api }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const asMember = member as Client;
    const { scratch, fieldId } = await fieldWith(api, {});
    await published(api, fieldId, {}, [
      { key: 'open', itemType: 'STRING' },
      { key: 'blind', itemType: 'STRING', readPermission: 'MODIFY_ALL_DATA' },
    ]);
    const made = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { open: 'one' } } }));
    const policy = await create(api, admin, '/api/validation-rules', 'validation-rules', {
      name: 'details-fixed', errorConditionFormula: 'ISCHANGED(details)', errorMessage: 'Visible details cannot change',
    }, { collectionId: { data: { type: 'collections', id: scratch.id } } });
    expect(policy.status, show(policy)).toBe(201);
    const ownerCall: Parameters<typeof grantOwnedRecordAccess>[0] = (method, path, body) => call(api, admin, method, path, body);
    const memberCall: Parameters<typeof grantOwnedRecordAccess>[0] = (method, path, body) => call(api, asMember, method, path, body);
    const settle: Parameters<typeof grantOwnedRecordAccess>[1] = async (what, check) => {
      await expect.poll(check, { message: what, timeout: 60_000 }).toBe(true);
    };
    const grant = await grantOwnedRecordAccess(ownerCall, settle, true, scratch, { canRead: true, canEdit: true }, memberCall);
    try {
      const path = `/api/${scratch.name}/${made.id}`;
      const hidden = await update(api, asMember, path, scratch.name, made.id, { details: { values: { open: 'one', blind: 'added' } } });
      expect(hidden.status, show(hidden)).toBe(200);
      expect((await show_one(api, admin, scratch, made.id)).values).toEqual({ open: 'one', blind: 'added' });
      expectError(await update(api, asMember, path, scratch.name, made.id, { details: { values: { open: 'two' } } }), 422, 'VALIDATION_RULE_FAILED');
    } finally {
      if (grant) await releaseOwnedRecordAccess(ownerCall, settle, grant);
    }
  });

  async function show_one(api: Api, client: Client, scratch: Scratch, id: string) {
    const got = await call(api, client, 'GET', `/api/${scratch.name}/${id}`);
    return resourceOf(got).attributes.details as { set: string; values: Record<string, unknown> };
  }

  async function revalidate(api: Api, scratch: Scratch, dryRun: boolean, selector?: Record<string, string>) {
    return create(api, admin, '/api/defined-value-revalidations', 'defined-value-revalidations', { collection: scratch.name, field: 'details', dryRun, selector });
  }

  async function revalidationResult(api: Api, submitted: Awaited<ReturnType<typeof revalidate>>) {
    expect(submitted.status, show(submitted)).toBe(202);
    const queued = resourceOf(submitted);
    expect(queued.attributes.status).toBe('QUEUED');
    expect(queued.id).toMatch(/^dvj_[0-9A-Za-z]{22}$/);
    const result = await until(
      () => call(api, admin, 'GET', `/api/defined-value-revalidations/${queued.id}`),
      (answer) => answer.status === 200 && ['SUCCEEDED', 'FAILED'].includes(String(resourceOf(answer).attributes.status)),
      30_000,
    );
    expect(result.status, show(result)).toBe(200);
    expect(resourceOf(result).attributes.status, JSON.stringify(result.body)).toBe('SUCCEEDED');
    return result;
  }

  async function endAndSucceed(api: Api, fieldId: string, older: string, items: Array<Record<string, unknown>>) {
    const ended = await update(api, admin, `${SETS}/${older}`, 'field-definition-sets', older, { effectiveTo: '2022-01-01' });
    expect(ended.status, show(ended)).toBe(200);
    return published(api, fieldId, {}, items, { effectiveFrom: '2022-01-02' });
  }

  test('R39 a dry run counts; a real run re-pins passes and reports failures', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, {});
    const v1 = await published(api, fieldId, {}, [{ key: 'a', itemType: 'STRING', required: true }, { key: 'b', itemType: 'STRING' }], { effectiveFrom: '2020-01-01' });
    const ok = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { a: 'x', b: 'y' } } }));
    const bad = resourceOf(await record(api, scratch, { country: 'FR', details: { values: { a: 'x' } } }));
    const v2 = await endAndSucceed(api, fieldId, v1, [{ key: 'a', itemType: 'STRING', required: true }, { key: 'b', itemType: 'STRING', required: true }]);
    const scoped = await revalidationResult(api, await revalidate(api, scratch, true, { country: 'DE' }));
    expect(scoped.body.meta).toMatchObject({ pass: 1, fail: 0 });
    const invalid = await revalidate(api, scratch, true, { missing: 'DE' });
    expectError(invalid, 400, 'INVALID_BODY');
    const dry = await revalidationResult(api, await revalidate(api, scratch, true));
    const failure = { record: bad.id, fromSet: v1, toSet: v2 };
    expect(dry.body.meta).toMatchObject({ pass: 1, fail: 1, failures: [failure] });
    expect((await show_one(api, admin, scratch, ok.id)).set).toBe(v1);
    const real = await revalidationResult(api, await revalidate(api, scratch, false));
    expect(real.body.meta).toMatchObject({ pass: 1, fail: 1, failures: [failure] });
    expect((await show_one(api, admin, scratch, ok.id)).set).toBe(v2);
    expect((await show_one(api, admin, scratch, bad.id)).set).toBe(v1);
    // The real run stored the failure; the dry run stored none; the API only reads the log.
    const run = resourceOf(real).id;
    const log = await call(api, admin, 'GET', `/api/defined-value-revalidation-results?filter[run][eq]=${run}`);
    const rows = (log.body as { data: Array<{ attributes: Record<string, unknown> }> }).data
      .filter((row) => row.attributes.run === run);
    expect(rows.map((r) => r.attributes.record)).toEqual([bad.id]);
    expect(rows[0]?.attributes).toMatchObject(failure);
    const written = await create(api, admin, '/api/defined-value-revalidation-results', 'defined-value-revalidation-results', { run: 'x' });
    expect(written.status, show(written)).toBe(403);
  });

  test('R39 a failure without an applicable set has no candidate', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, { fallback: 'none' });
    const old = await published(api, fieldId, { country: 'DE' }, [{ key: 'a', itemType: 'STRING' }], { effectiveFrom: '2020-01-01' });
    const saved = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { a: 'kept' } } }));
    const retired = await update(api, admin, `${SETS}/${old}`, 'field-definition-sets', old, { status: 'retired' });
    expect(retired.status, show(retired)).toBe(200);
    const result = await revalidationResult(api, await revalidate(api, scratch, false));
    const failure = { record: saved.id, fromSet: old, toSet: null };
    expect(result.body.meta).toMatchObject({ pass: 0, fail: 1, failures: [failure] });
    const log = await call(api, admin, 'GET', `/api/defined-value-revalidation-results?filter[run][eq]=${resourceOf(result).id}`);
    expect(log.status, show(log)).toBe(200);
    expect(log.body.data).toMatchObject([{ attributes: failure }]);
    expect(await show_one(api, admin, scratch, saved.id)).toEqual({ set: old, values: { a: 'kept' } });
  });

  test('R39 a queued job re-pins an encrypted field and preserves its values', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, {}, { encrypted: true });
    const items = [{ key: 'a', itemType: 'STRING', required: true }];
    const older = await published(api, fieldId, {}, items, { effectiveFrom: '2020-01-01' });
    const saved = resourceOf(await record(api, scratch, { country: 'FR', details: { values: { a: 'kept' } } }));
    const later = await endAndSucceed(api, fieldId, older, items);
    const preview = await revalidationResult(api, await revalidate(api, scratch, true));
    expect(preview.body.meta).toMatchObject({ pass: 1, unchanged: 0, fail: 0 });
    expect(await show_one(api, admin, scratch, saved.id)).toEqual({ set: older, values: { a: 'kept' } });
    const applied = await revalidationResult(api, await revalidate(api, scratch, false));
    expect(applied.body.meta).toMatchObject({ pass: 1, unchanged: 0, fail: 0 });
    expect(await show_one(api, admin, scratch, saved.id)).toEqual({ set: later, values: { a: 'kept' } });
  });

  test('R39 a queued job visits multiple pages without counting a row twice', async ({ request: api }) => {
    const setting = 'defined-fields.revalidate.batch';
    const changed = await writeTenantSetting(api, admin, setting, 1);
    expect([200, 201], show(changed)).toContain(changed.status);
    try {
      const { scratch, fieldId } = await fieldWith(api, {});
      const items = [{ key: 'a', itemType: 'STRING', required: true }];
      const older = await published(api, fieldId, {}, items, { effectiveFrom: '2020-01-01' });
      const records = [];
      for (const country of ['DE', 'FR', 'ES']) {
        records.push(resourceOf(await record(api, scratch, { country, details: { values: { a: country } } })));
      }
      const later = await endAndSucceed(api, fieldId, older, items);
      const real = await revalidationResult(api, await revalidate(api, scratch, false));
      expect(real.body.meta).toMatchObject({ pass: 3, unchanged: 0, fail: 0 });
      for (const row of records) expect((await show_one(api, admin, scratch, row.id)).set).toBe(later);
    } finally {
      await removeTenantSetting(api, admin, setting);
    }
  });

  test('R40 revalidate onPublish re-pins after the publish', async ({ request: api }) => {
    const { scratch, fieldId } = await fieldWith(api, { revalidate: 'onPublish' });
    const v1 = await published(api, fieldId, {}, [{ key: 'a', itemType: 'STRING' }], { effectiveFrom: '2020-01-01' });
    const made = resourceOf(await record(api, scratch, { country: 'DE', details: { values: { a: 'x' } } }));
    const v2 = await endAndSucceed(api, fieldId, v1, [{ key: 'a', itemType: 'STRING' }]);
    await expect.poll(async () => (await show_one(api, admin, scratch, made.id)).set, { timeout: 30_000 }).toBe(v2);
  });
});
