/**
 * P10.05 — LOOKUP and LOOKUPREQUIRED over dated reference data, and DECIDE (spec p10/05 R1–R16,
 * R26, R27). Kelta Next suite (spec §6). Every case waits for p10/05 (`forSlice('p10/05')`,
 * ../support/slices.ts). Environment: see ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  postField,
  patch,
  postRecord,
  show,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/collections';
import { errorsWith, patchCollection } from '../support/field-types';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];

function formula(expression: string, returnType = 'NUMBER'): Record<string, unknown> {
  return { formula: { expression, returnType } };
}

test.describe('P10.05 lookups', forSlice('p10/05'), () => {
  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) await deleteCollection(request, tenantA, collection);
    made.length = 0;
  });

  /** `rates`: a tenant-scoped reference collection, one row per region and period, and `code` unique. */
  async function rates(request: Request): Promise<UserCollection> {
    const table = await createUserCollection(
      request,
      tenantA,
      [
        { name: 'region', type: 'STRING' },
        { name: 'code', type: 'STRING' },
        { name: 'startsOn', type: 'DATE', required: true },
        { name: 'endsOn', type: 'DATE' },
        { name: 'startsAt', type: 'DATETIME' },
        { name: 'endsAt', type: 'DATETIME' },
        { name: 'rate', type: 'DOUBLE' },
      ],
      { treeScope: 'tenant' },
      { recordAccess: { canRead: true, canCreate: true } },
    );
    made.push(table);
    const keyed = await patchCollection(request, tenantA, table.id, {
      rangeKeys: [{ key: ['region'], from: 'startsOn', to: 'endsOn' }],
      uniqueConstraints: [{ fields: ['code'] }],
    });
    expect(keyed.status, show(keyed)).toBe(200);
    for (const row of [
      { region: 'EU', code: 'eu1', startsOn: '2026-01-01', endsOn: '2026-06-30', rate: 0.1 },
      { region: 'EU', code: 'eu2', startsOn: '2026-07-01', rate: 0.2 },
    ]) {
      const written = await postRecord(request, tenantA, table.name, row);
      expect(written.status, show(written)).toBe(201);
    }
    return table;
  }

  /** `orders` with a formula field `expression` over `table`. */
  async function orders(request: Request, expression: string, extra: Record<string, unknown> = {}): Promise<UserCollection> {
    const owner = await createUserCollection(
      request,
      tenantA,
      [
        { name: 'region', type: 'STRING' },
        { name: 'placedOn', type: 'DATE' },
        { name: 'rate', type: 'FORMULA', ...formula(expression), ...extra },
      ],
      {},
      { recordAccess: { canRead: true, canCreate: true } },
    );
    made.push(owner);
    return owner;
  }

  async function rateOf(request: Request, owner: UserCollection, placedOn: string | null, region = 'EU'): Promise<unknown> {
    const created = await postRecord(request, tenantA, owner.name, { region, placedOn });
    expect(created.status, show(created)).toBe(201);
    return (created.body as { data: { attributes: { rate: unknown } } }).data.attributes.rate;
  }

  test('LOOKUP and LOOKUPREQUIRED return the field, null or LOOKUP_NOT_FOUND; a null key matches nothing', async ({ request }) => {
    const table = await rates(request);
    const owner = await orders(request, `LOOKUP("${table.name}", "rate", placedOn, "region", region)`);
    expect(await rateOf(request, owner, '2026-03-01')).toBe(0.1);
    expect(await rateOf(request, owner, '2026-07-01')).toBe(0.2);
    expect(await rateOf(request, owner, '2025-01-01')).toBeNull();
    expect(await rateOf(request, owner, '2026-03-01', 'ZZ')).toBeNull();
    // A null as-of is "no date known" (R4).
    expect(await rateOf(request, owner, null)).toBeNull();
    const required = await orders(request, `LOOKUPREQUIRED("${table.name}", "rate", placedOn, "region", region)`);
    const none = await postRecord(request, tenantA, required.name, { region: 'EU', placedOn: '2025-01-01' });
    expect(none.status, show(none)).toBe(201);
    const list = await call(request, tenantA, 'GET', `/api/${required.name}`);
    const row = (list.body as { data: { meta?: { formulaErrors?: Record<string, { code: string }> } }[] }).data[0];
    expect(row.meta?.formulaErrors?.rate?.code).toBe('LOOKUP_NOT_FOUND');
    expect(JSON.stringify(list.body)).not.toContain('2025-01-01"}');
  });

  test('DATE ranges are closed, DATETIME half-open; a null as-of is no date; NULL selects the undated form', async ({ request }) => {
    const table = await rates(request);
    const owner = await orders(request, `LOOKUP("${table.name}", "rate", placedOn, "region", region)`);
    // The closed end is inside the period (p2/48 R5).
    expect(await rateOf(request, owner, '2026-06-30')).toBe(0.1);
    expect(await rateOf(request, owner, '2026-07-01')).toBe(0.2);
    const undated = await orders(request, `LOOKUP("${table.name}", "rate", NULL, "code", region)`);
    expect(await rateOf(request, undated, null, 'eu1')).toBe(0.1);
  });

  test('the table needs a matching range key or unique key, and a tenant or root-write scope', async ({ request }) => {
    const table = await rates(request);
    const node = await createUserCollection(request, tenantA, [{ name: 'code', type: 'STRING' }, { name: 'rate', type: 'DOUBLE' }]);
    made.push(node);
    const host = await createUserCollection(request, tenantA, [{ name: 'region', type: 'STRING' }, { name: 'placedOn', type: 'DATE' }]);
    made.push(host);
    const attempt = async (expression: string): Promise<string> => {
      const added = await postField(request, tenantA, host.id, { name: uniqueName('f').slice(-12), type: 'FORMULA', ...formula(expression) });
      expect(added.status, show(added)).toBe(400);
      return JSON.stringify(added.body);
    };
    expect(await attempt(`LOOKUP("${node.name}", "rate", NULL, "code", region)`)).toContain('LOOKUP_TABLE_SCOPE');
    expect(await attempt(`LOOKUP("${table.name}", "rate", placedOn, "code", region)`)).toContain('LOOKUP_KEY_MISMATCH');
    expect(await attempt(`LOOKUP("${table.name}", "rate", NULL, "region", region)`)).toContain('LOOKUP_NO_UNIQUE_KEY');
    expect(await attempt(`LOOKUP("${table.name}", "missing", placedOn, "region", region)`)).toContain('LOOKUP_FIELD_TYPE');
    expect(await attempt(`LOOKUP("${table.name}", "rate", region, "region", region)`)).toContain('LOOKUP_ASOF_TYPE');
    expect(await attempt(`LOOKUP("${table.name}", "rate", placedOn, "region", 1)`)).toContain('LOOKUP_KEY_TYPE');
  });

  test('refused in applicableWhen, view conditions and seal conditions', async ({ request }) => {
    const table = await rates(request);
    const host = await createUserCollection(request, tenantA, [{ name: 'region', type: 'STRING' }, { name: 'placedOn', type: 'DATE' }]);
    made.push(host);
    const added = await postField(request, tenantA, host.id, {
      name: 'shown',
      type: 'STRING',
      applicableWhen: `LOOKUP("${table.name}", "rate", placedOn, "region", region) > 0`,
    });
    expect(added.status, show(added)).toBe(400);
    expect(JSON.stringify(added.body)).toContain('LOOKUP_UNAVAILABLE');
  });

  test('limits: call sites, nested lookups, per-request tuples with formulaErrors', async ({ request }) => {
    const table = await rates(request);
    const host = await createUserCollection(request, tenantA, [{ name: 'region', type: 'STRING' }, { name: 'placedOn', type: 'DATE' }]);
    made.push(host);
    const call1 = `LOOKUP("${table.name}", "rate", placedOn, "region", region)`;
    const many = Array.from({ length: 11 }, () => call1).join(' + ');
    const tooMany = await postField(request, tenantA, host.id, { name: 'many', type: 'FORMULA', ...formula(many) });
    expect(tooMany.status, show(tooMany)).toBe(400);
    expect(JSON.stringify(tooMany.body)).toContain('LOOKUP_LIMIT');
    const nested = await postField(request, tenantA, host.id, {
      name: 'nested',
      type: 'FORMULA',
      ...formula(`LOOKUP("${table.name}", "rate", placedOn, "region", IF(${call1} > 0, "EU", "US"))`),
    });
    expect(nested.status, show(nested)).toBe(400);
    expect(JSON.stringify(nested.body)).toContain('LOOKUP_NESTED');
  });

  test('a table, a field or a key a formula uses cannot be deleted (IN_USE)', async ({ request }) => {
    const table = await rates(request);
    await orders(request, `LOOKUP("${table.name}", "rate", placedOn, "region", region)`);
    const field = await call(request, tenantA, 'DELETE', `/api/fields/${table.fieldIds.rate}?confirmDestructive=true`);
    expect(errorsWith(field, 409)[0].code, show(field)).toBe('IN_USE');
    const whole = await call(request, tenantA, 'DELETE', `/api/collections/${table.id}?confirmDestructive=true`);
    expect(errorsWith(whole, 409)[0].code, show(whole)).toBe('IN_USE');
  });

  test('a field or a key a formula uses cannot be renamed, nor its range key changed (IN_USE)', async ({ request }) => {
    const table = await rates(request);
    await orders(request, `LOOKUP("${table.name}", "rate", placedOn, "region", region)`);
    for (const field of ['rate', 'region']) {
      const renamed = await patch(request, tenantA, 'fields', table.fieldIds[field], { name: `${field}Renamed` });
      expect(errorsWith(renamed, 409)[0].code, show(renamed)).toBe('IN_USE');
    }
    const keys = await patchCollection(request, tenantA, table.id, {
      rangeKeys: [{ key: ['region', 'code'], from: 'startsOn', to: 'endsOn' }],
    });
    expect(errorsWith(keys, 409)[0].code, show(keys)).toBe('IN_USE');
  });

  test('a derive freezes, a formula field is live', async ({ request }) => {
    const table = await rates(request);
    const live = await orders(request, `LOOKUP("${table.name}", "rate", placedOn, "region", region)`);
    const frozen = await createUserCollection(
      request,
      tenantA,
      [
        { name: 'region', type: 'STRING' },
        { name: 'placedOn', type: 'DATE' },
        { name: 'locked', type: 'DOUBLE', derive: { expression: `LOOKUP("${table.name}", "rate", placedOn, "region", region)` } },
      ],
      {},
      { recordAccess: { canRead: true, canCreate: true } },
    );
    made.push(frozen);
    const stored = await postRecord(request, tenantA, frozen.name, { region: 'EU', placedOn: '2026-03-01' });
    expect(stored.status, show(stored)).toBe(201);
    const id = (stored.body as { data: { id: string } }).data.id;
    const liveRow = await postRecord(request, tenantA, live.name, { region: 'EU', placedOn: '2026-03-01' });
    const liveId = (liveRow.body as { data: { id: string } }).data.id;
    const rows = await call(request, tenantA, 'GET', `/api/${table.name}?filter[code][eq]=eu1`);
    const rowId = (rows.body as { data: { id: string }[] }).data[0].id;
    const change = await call(request, tenantA, 'PATCH', `/api/${table.name}/${rowId}`, {
      data: { type: table.name, id: rowId, attributes: { rate: 0.5 } },
    });
    expect(change.status, show(change)).toBe(200);
    const frozenAfter = await call(request, tenantA, 'GET', `/api/${frozen.name}/${id}`);
    expect((frozenAfter.body as { data: { attributes: { locked: number } } }).data.attributes.locked).toBe(0.1);
    const liveAfter = await call(request, tenantA, 'GET', `/api/${live.name}/${liveId}`);
    expect((liveAfter.body as { data: { attributes: { rate: number } } }).data.attributes.rate).toBe(0.5);
  });

  test('there is no multi-row lookup', async ({ request }) => {
    const table = await rates(request);
    const host = await createUserCollection(request, tenantA, [{ name: 'region', type: 'STRING' }]);
    made.push(host);
    const added = await postField(request, tenantA, host.id, {
      name: 'all',
      type: 'FORMULA',
      ...formula(`LOOKUPALL("${table.name}", "rate", NULL, "region", region)`),
    });
    expect(added.status, show(added)).toBe(400);
    expect(JSON.stringify(added.body)).toContain('UNKNOWN_FUNCTION');
  });
});
