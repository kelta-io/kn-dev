/**
 * P8.14 icons, value formats and display rules (specs/p8/14-icons-value-display.md). Runs on Kelta
 * Next only. The icon cases (PR 1, R1–R13) wait for `forSlice('p8/14')`; the format and display cases
 * (PR 2, R14–R31) for `forSlice('p8/14b')` (spec §9).
 *
 * Fixture (per case): `<p>` with `amount` CURRENCY, `share` PERCENT, `count` INTEGER, `due` DATE,
 * `country` STRING, `state` PICKLIST and `note` STRING, record access to read, create and edit.
 */
import { expect, test } from '@playwright/test';
import { createUserCollection, definitionOf, deleteCollection, postField, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { call, errorsOf, resourceOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };
const STATES = [{ value: 'open', label: 'Open', tone: 'info' }, { value: 'late', label: 'Late', tone: 'danger' }];

function fields() {
  return [
    { name: 'amount', type: 'CURRENCY' },
    { name: 'share', type: 'PERCENT' },
    { name: 'count', type: 'INTEGER' },
    { name: 'due', type: 'DATE' },
    { name: 'country', type: 'STRING' },
    { name: 'state', type: 'PICKLIST', picklist: { values: STATES } },
    { name: 'note', type: 'STRING' },
  ];
}

function refused(reply: ApiResult, code: string, pointer: string) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(400);
  expect(errorsOf(reply)).toEqual(expect.arrayContaining([expect.objectContaining({
    code, source: expect.objectContaining({ pointer }),
  })]));
}

function patchField(request: Request, collection: UserCollection, name: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  const id = collection.fieldIds[name];
  return call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes } });
}

function patchCollection(request: Request, collection: UserCollection, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, tenantA, 'PATCH', `/api/collections/${collection.id}`, { data: { type: 'collections', id: collection.id, attributes } });
}

async function servedFields(request: Request, collection: UserCollection): Promise<Array<Record<string, unknown>>> {
  const definition = definitionOf(await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`));
  return definition.fields as Array<Record<string, unknown>>;
}

test.describe('P8.14 icons', forSlice('p8/14'), () => {
  let collection: UserCollection;
  const cleanup: string[] = [];
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, fields(), { name: uniqueName('acc_p814') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    for (const path of cleanup.splice(0)) await call(request, tenantA, 'DELETE', path);
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('an unknown icon is refused at its pointer', async ({ request }) => {
    // R3, R4, C1
    refused(await patchCollection(request, collection, { icon: 'no-such-icon' }), 'iconUnknown', '/data/attributes/icon');
    refused(await patchCollection(request, collection, { icon: 'Briefcase' }), 'iconUnknown', '/data/attributes/icon');
    refused(await patchCollection(request, collection, { icon: 'flag:zz' }), 'iconUnknown', '/data/attributes/icon');
    const values = [{ value: 'open', label: 'Open', icon: 'circle-dot' }, { value: 'late', label: 'Late', icon: 'not-an-icon' }];
    refused(await patchField(request, collection, 'state', { picklist: { values } }), 'iconUnknown', '/data/attributes/picklist/values/1/icon');
  });

  test('an alias and a flag are accepted', async ({ request }) => {
    // R2, R3: `home` is the set's alias of Lucide's `house` (today's `@kn/ui` name); `flag:de` a listed code.
    for (const icon of ['briefcase', 'home', 'flag:de']) {
      const reply = await patchCollection(request, collection, { icon });
      expect(reply.status, `${icon}: ${JSON.stringify(reply.body)}`).toBe(200);
    }
  });

  test('a collection\'s icon is served', async ({ request }) => {
    // R10
    expect((await patchCollection(request, collection, { icon: 'briefcase' })).status).toBe(200);
    const definition = definitionOf(await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`));
    expect(definition.icon).toBe('briefcase');
  });

  test('a picklist value\'s icon is checked and served', async ({ request }) => {
    // R11
    const values = [{ value: 'open', label: 'Open', tone: 'info', icon: 'circle-dot' }, { value: 'late', label: 'Late', tone: 'danger', icon: 'clock-alert' }];
    expect((await patchField(request, collection, 'state', { picklist: { values } })).status).toBe(200);
    const state = (await servedFields(request, collection)).find((f) => f.name === 'state');
    expect(state?.picklist).toMatchObject({ values: [{ value: 'open', icon: 'circle-dot' }, { value: 'late', icon: 'clock-alert' }] });

    const name = uniqueName('acc_p814_countries');
    const global = await call(request, tenantA, 'POST', '/api/global-picklists', {
      data: { type: 'global-picklists', attributes: { name, displayName: 'Countries', restricted: true,
        values: [{ value: 'DE', label: 'Germany', icon: 'flag:de' }, { value: 'FR', label: 'France', icon: 'flag:fr' }] } },
    });
    expect(global.status, JSON.stringify(global.body)).toBe(201);
    cleanup.push(`/api/global-picklists/${resourceOf(global).id}`);
    const bad = await call(request, tenantA, 'POST', '/api/global-picklists', {
      data: { type: 'global-picklists', attributes: { name: uniqueName('acc_p814_bad'), displayName: 'Bad', restricted: true,
        values: [{ value: 'XX', label: 'Nowhere', icon: 'flag:xx' }] } },
    });
    refused(bad, 'iconUnknown', '/data/attributes/values/0/icon');
  });
});

test.describe('P8.14 value formats and display', forSlice('p8/14b'), () => {
  let collection: UserCollection;
  const cleanup: string[] = [];
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, fields(), { name: uniqueName('acc_p814') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    for (const path of cleanup.splice(0)) await call(request, tenantA, 'DELETE', path);
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('a field\'s display is served', async ({ request }) => {
    // R17; a display's icon is checked as every icon member is (R4).
    refused(await patchField(request, collection, 'note', { display: { icon: 'nope' } }), 'iconUnknown', '/data/attributes/display/icon');
    const display = {
      format: { kind: 'currency', currency: 'EUR', accounting: true, notation: 'compact' },
      rules: [{ when: 'amount < 0', icon: 'arrow-down', tone: 'danger' }, { when: 'amount > 1000000', tone: 'success' }],
      align: 'end',
    };
    const reply = await patchField(request, collection, 'amount', { display });
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    const country = await patchField(request, collection, 'country', { display: { valueIcon: 'flag' } });
    expect(country.status, JSON.stringify(country.body)).toBe(200);
    const served = await servedFields(request, collection);
    expect(served.find((f) => f.name === 'amount')?.display).toEqual(display);
    expect(served.find((f) => f.name === 'country')?.display).toEqual({ valueIcon: 'flag' });
    expect(served.find((f) => f.name === 'note')?.display ?? null).toBeNull();
  });

  test('a format the type does not take is refused', async ({ request }) => {
    // R18
    refused(await patchField(request, collection, 'note', { display: { format: { kind: 'currency' } } }), 'formatMismatch', '/data/attributes/display/format/kind');
    refused(await patchField(request, collection, 'due', { display: { format: { kind: 'number' } } }), 'formatMismatch', '/data/attributes/display/format/kind');
    refused(await patchField(request, collection, 'note', { display: { valueIcon: 'flag', format: { kind: 'integer' } } }), 'formatMismatch', '/data/attributes/display/format/kind');
    refused(await patchField(request, collection, 'count', { display: { valueIcon: 'flag' } }), 'formatMismatch', '/data/attributes/display/valueIcon');
    const ok = await patchField(request, collection, 'due', { display: { format: { kind: 'date', dateForm: 'monthDay', age: false } } });
    expect(ok.status, JSON.stringify(ok.body)).toBe(200);
  });

  test('a format member that does not fit its kind is refused', async ({ request }) => {
    // R14, R16
    refused(await patchField(request, collection, 'count', { display: { format: { kind: 'integer', currencyDisplay: 'code' } } }), 'formatMismatch', '/data/attributes/display/format/currencyDisplay');
    refused(await patchField(request, collection, 'share', { display: { format: { kind: 'percent', digits: 1, minDigits: 2 } } }), 'formatMismatch', '/data/attributes/display/format/minDigits');
    refused(await patchField(request, collection, 'amount', { display: { format: { kind: 'currency', dateForm: 'full' } } }), 'formatMismatch', '/data/attributes/display/format/dateForm');
    const unit = await patchField(request, collection, 'count', { display: { format: { kind: 'unit', unit: 'kilogram', unitDisplay: 'short' } } });
    expect(unit.status, JSON.stringify(unit.body)).toBe(200);
    const badUnit = await patchField(request, collection, 'count', { display: { format: { kind: 'unit', unit: 'furlong' } } });
    expect(badUnit.status, JSON.stringify(badUnit.body)).toBe(400);
  });

  test('a rule that does not check is refused at its pointer', async ({ request }) => {
    // R22
    const rules = (when: string) => ({ display: { rules: [{ when: 'amount < 0', tone: 'danger' }, { when, icon: 'clock-alert' }] } });
    for (const [when, diagnostic] of [['due <', 'SYNTAX'], ['missing = 1', 'UNKNOWN_FIELD'], ['amount', 'RETURN_TYPE']] as const) {
      const reply = await patchField(request, collection, 'amount', rules(when));
      refused(reply, 'FORMULA_INVALID', '/data/attributes/display/rules/1/when');
      expect(JSON.stringify(errorsOf(reply)[0]?.meta), when).toContain(diagnostic);
    }
    const empty = await patchField(request, collection, 'amount', { display: { rules: [{ when: 'amount < 0' }] } });
    expect(empty.status, 'a rule with neither icon nor tone').toBe(400);
    const ok = await patchField(request, collection, 'due', { display: { rules: [{ when: 'due < TODAY()', icon: 'clock-alert', tone: 'warning' }] } });
    expect(ok.status, JSON.stringify(ok.body)).toBe(200);
  });

  test('a column display must name a column', async ({ request }) => {
    // R24
    const view = (columnDisplay: Record<string, unknown>) => ({
      data: { type: 'list-views', attributes: { name: uniqueName('acc_p814_view'), displayName: 'Money', columns: ['amount', 'state'], columnDisplay },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
    });
    refused(await call(request, tenantA, 'POST', '/api/list-views', view({ note: { icon: 'pencil' } })), 'columnUnknown', '/data/attributes/columnDisplay/note');
    refused(await call(request, tenantA, 'POST', '/api/list-views', view({ amount: { format: { kind: 'date' } } })), 'formatMismatch', '/data/attributes/columnDisplay/amount/format/kind');
    const made = await call(request, tenantA, 'POST', '/api/list-views', view({ amount: { format: { kind: 'currency', notation: 'compact' } } }));
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    cleanup.push(`/api/list-views/${resourceOf(made).id}`);
    expect(resourceOf(made).attributes).toMatchObject({ columnDisplay: { amount: { format: { kind: 'currency', notation: 'compact' } } } });
  });

  test('a field added with a display keeps it', async ({ request }) => {
    // R17: the POST path checks as the PATCH path does.
    const added = await postField(request, tenantA, collection.id, { name: 'origin', type: 'STRING', display: { valueIcon: 'flag', icon: 'globe' } });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    const refusedAdd = await postField(request, tenantA, collection.id, { name: 'weight', type: 'DOUBLE', display: { icon: 'scale-unknown' } });
    refused(refusedAdd, 'iconUnknown', '/data/attributes/display/icon');
  });
});
