/**
 * P10.11 dynamic fields (spec: kn-dev/specs/p10/11-dynamic-fields.md). Black-box through
 * `/api/field-definition-sets`, `/api/field-definitions` and a record route of a scratch collection
 * with a `DEFINED_VALUES` field. Environment: support/api.ts.
 *
 * Built: R1-R7 (the definition collections), R9, and the write stage (R11, R13-R15, R17, R18).
 * The rest (per-key gates by a member token, filter and sort, the resolution route, the
 * re-validation job) are `test.fixme` below with their spec rule.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, dropScratch, expectError, resourceOf, scratchCollection, show, update, type Scratch } from '../support/api';
import { forSlice } from '../support/slices';

const SETS = '/api/field-definition-sets';
const ITEMS = '/api/field-definitions';

type Api = Parameters<typeof call>[0];

async function definedField(api: Api): Promise<{ scratch: Scratch; fieldId: string }> {
  const scratch = await scratchCollection(api, admin, [
    { name: 'country', type: 'STRING' },
    { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' } } },
  ]);
  const fields = await call(api, admin, 'GET', `/api/fields?filter[collectionId]=${scratch.id}&filter[name]=details`);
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
    const done = await update(api, admin, `${SETS}/${id}`, 'field-definition-sets', id, { status: 'published' });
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

  for (const rule of [
    'R24 a key read and write permissions omit and refuse; an update by a caller who cannot see a key keeps it',
    'R34 filter and sort on a declared key; an undeclared key is 400',
    'R35 the resolution route answers the set an author sees',
    'R39 a dry run counts; a real run re-pins passes and logs failures',
  ]) {
    test.fixme(rule, async () => {});
  }
});
