/**
 * P10.11 dynamic fields (spec: kn-dev/specs/p10/11-dynamic-fields.md). Black-box through
 * `/api/field-definition-sets`, `/api/field-definitions` and a record route of a scratch collection
 * with a `DEFINED_VALUES` field. Environment: ../../automation/support/api.ts.
 *
 * Built so far: R1-R7 (the definition collections: draft, items, publish, the seal, the period
 * constraint, the item types) and R9 (the field's config). The per-key gates, resolution on write,
 * the route and the re-validation job are listed as `test.fixme` below with their spec rule.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, dropScratch, expectError, resourceOf, scratchCollection, show, update, type Scratch } from '../../automation/support/api';
import { forSlice } from '../../support/slices';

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

  for (const rule of [
    'R11 the set is resolved by selector and date; the default is the fallback; none is 400 definedNoSet',
    'R13 the client cannot choose the pin (400 definedSetMismatch)',
    'R14 an update validates against the pinned set after a newer one is published',
    'R15 changing the country re-pins and refuses keys the new set lacks',
    'R17 each value is validated as its type; one entry per failing key with its pointer',
    'R24 a key read and write permissions omit and refuse; an update by a caller who cannot see a key keeps it',
    'R34 filter and sort on a declared key; an undeclared key is 400',
    'R35 the resolution route answers the set an author sees',
    'R39 a dry run counts; a real run re-pins passes and logs failures',
  ]) {
    test.fixme(rule, async () => {});
  }
});
