/**
 * P11.01 — the report engine: what a report says (kn-dev spec specs/p11/01-report-engine.md §6;
 * inventory row `core.query.reports`). What its reader may see is ./engine-access.spec.ts.
 *
 * Every describe takes `forSlice('p11/01')` (../../support/slices.ts): tagged `@p11-01`.
 *
 * Fixture (this file's own, prefix `<p>`), read as tenant A's admin:
 *   `<p>_accounts` name (display field), region PICKLIST north "North", south "South"
 *       Acme north, Birch south
 *   `<p>_budgets`  region PICKLIST, planned MONEY: north 120 EUR, south 80 EUR
 *   `<p>_deals`    title, stage PICKLIST open "Open", won "Won", lost "Lost" (in that order), amount
 *                  MONEY, days INTEGER, urgent BOOLEAN, closedOn DATE, seenAt DATETIME, account LOOKUP
 *     d1  won   100 EUR  days 10  urgent true   2026-01-10  seen 2026-01-31T23:30Z  Acme
 *     d2  won    50 EUR  days 20  urgent false  2026-01-20  seen 2026-01-15T10:00Z  Birch
 *     d3  open   30 EUR  days 30  urgent false  2026-03-05  seen 2026-03-10T10:00Z  Acme
 *     d4  lost   10 EUR  days 60                2026-03-06  seen 2026-03-11T10:00Z  Birch
 *     d5  won    40 EUR  days 5                 2025-01-15  seen 2025-01-15T10:00Z  Acme
 *     d6  won    20 USD                         2026-02-11  seen 2026-02-11T10:00Z  no account
 *
 * Environment: ../../support/records.ts's; ALLOW_MUTATION=1 and PLATFORM_TOKEN for the case that
 * lowers `reports.max-groups` for tenant A and removes the value after; ALLOW_MUTATION=1 and
 * MEMBER_TOKEN for the locale case, which adds a `ui-messages` row and sets the member's
 * `users.locale`, and restores both.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { eventually } from '../../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  errorsOf,
  gateOnRecordSlices,
  isRecord,
  memberA,
  resourceOf,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type Client,
  type FieldInput,
  type Resource,
  type UserCollection,
} from '../../support/records';
import { checked, columnNames, dataset, definitionOf, HALF, listOf, postPreview, ran, table, type Json } from '../../support/reports';
import { forSlice } from '../../support/slices';
import {
  admin,
  ALLOW_MUTATION,
  identityOf,
  need,
  ownTenantId,
  platform,
  removeTenantSettingValue,
  WAITS,
  writeTenantSettingValue,
} from '../../support/tenancy';

const COUNT = { key: 'n', fn: 'count' };
const SUM = { key: 'sum', fn: 'sum', field: 'amount.amount' };
const EUROS = { field: 'amount.currency', op: 'eq', value: 'EUR' };
const IN_HALF = { field: 'closedOn', op: 'within', value: HALF };

function picklist(name: string, values: Record<string, string>): FieldInput {
  const options = Object.entries(values).map(([value, label]) => ({ value, label, active: true }));
  return { name, type: 'PICKLIST', picklist: { values: options } };
}

test.describe('P11.01 report engine', forSlice('p11/01'), () => {
  gateOnRecordSlices();

  const prefix = uniqueName('acc_p1101');
  const made: UserCollection[] = [];
  const metrics: string[] = [];
  const seed: Record<string, Resource> = {};
  const accounts = `${prefix}_accounts`;
  const budgets = `${prefix}_budgets`;
  const deals = `${prefix}_deals`;

  async function collection(request: APIRequestContext, name: string, fields: readonly FieldInput[]): Promise<UserCollection> {
    const created = await createNamedCollection(request, tenantA, name, fields, true, { canRead: true, canCreate: true });
    made.push(created);
    return created;
  }

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(600_000);
    const request = await playwright.request.newContext();
    try {
      const region = picklist('region', { north: 'North', south: 'South' });
      const variable = { currency: { mode: 'variable' } };
      const account = await collection(request, accounts, [{ name: 'name', type: 'STRING' }, region]);
      await setDisplayField(request, tenantA, account, 'name');
      await collection(request, budgets, [region, { name: 'planned', type: 'MONEY', money: { currency: { mode: 'fixed', code: 'EUR' } } }]);
      await collection(request, deals, [
        { name: 'title', type: 'STRING' },
        picklist('stage', { open: 'Open', won: 'Won', lost: 'Lost' }),
        { name: 'amount', type: 'MONEY', money: variable },
        { name: 'days', type: 'INTEGER' },
        { name: 'urgent', type: 'BOOLEAN' },
        { name: 'closedOn', type: 'DATE' },
        { name: 'seenAt', type: 'DATETIME' },
        { name: 'account', type: 'LOOKUP', relationshipName: 'Account', relationships: targetOf(account.id) },
      ]);
      seed.acme = await createRecord(request, tenantA, accounts, { name: 'Acme', region: 'north' });
      seed.birch = await createRecord(request, tenantA, accounts, { name: 'Birch', region: 'south' });
      for (const [name, amount] of [['north', '120'], ['south', '80']]) {
        await createRecord(request, tenantA, budgets, { region: name, planned: { amount, currency: 'EUR' } });
      }
      const rows: ReadonlyArray<readonly [string, Json, 'acme' | 'birch' | null]> = [
        ['d1', { stage: 'won', amount: { amount: '100', currency: 'EUR' }, days: 10, urgent: true, closedOn: '2026-01-10', seenAt: '2026-01-31T23:30:00Z' }, 'acme'],
        ['d2', { stage: 'won', amount: { amount: '50', currency: 'EUR' }, days: 20, urgent: false, closedOn: '2026-01-20', seenAt: '2026-01-15T10:00:00Z' }, 'birch'],
        ['d3', { stage: 'open', amount: { amount: '30', currency: 'EUR' }, days: 30, urgent: false, closedOn: '2026-03-05', seenAt: '2026-03-10T10:00:00Z' }, 'acme'],
        ['d4', { stage: 'lost', amount: { amount: '10', currency: 'EUR' }, days: 60, closedOn: '2026-03-06', seenAt: '2026-03-11T10:00:00Z' }, 'birch'],
        ['d5', { stage: 'won', amount: { amount: '40', currency: 'EUR' }, days: 5, closedOn: '2025-01-15', seenAt: '2025-01-15T10:00:00Z' }, 'acme'],
        ['d6', { stage: 'won', amount: { amount: '20', currency: 'USD' }, closedOn: '2026-02-11', seenAt: '2026-02-11T10:00:00Z' }, null],
      ];
      for (const [title, attributes, to] of rows) {
        const relationships = to === null ? undefined : { account: { data: { type: accounts, id: seed[to].id } } };
        seed[title] = await createRecord(request, tenantA, deals, { title, ...attributes }, relationships);
      }
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      for (const id of metrics) await call(request, tenantA, 'DELETE', `/api/metrics/${id}`);
      for (const target of made.reverse()) await deleteCollection(request, tenantA, target);
    } finally {
      await request.dispose();
    }
  });

  /** A groups dataset over the deals. */
  function groups(members: Json): Json {
    return { key: 'd', collection: deals, values: [COUNT], ...members };
  }

  // -------------------------------------------------------------------------------------------
  // Keys and time
  // -------------------------------------------------------------------------------------------

  test('months fill and follow the time zone', async ({ request }) => {
    const seen = groups({
      rows: [{ key: 'month', field: 'seenAt', bucket: 'month' }],
      filter: { all: [{ field: 'seenAt', op: 'within', value: { from: '2026-01-01', to: '2026-05-01' } }] },
    });
    const utc = await ran(request, definitionOf([seen]), tenantA, { timeZone: 'UTC' });
    expect(utc.timeZone).toBe('UTC');
    expect(table(listOf(utc.datasets)[0]).map((line) => line.split(' | ')[1])).toEqual(['2', '1', '2', '0']);
    // d1 was seen at 23:30Z on 31 January: in Berlin that is February.
    const berlin = await ran(request, definitionOf([seen]), tenantA, { timeZone: 'Europe/Berlin' });
    expect(table(listOf(berlin.datasets)[0]).map((line) => line.split(' | ')[1])).toEqual(['1', '2', '2', '0']);
  });

  test('beside last year', async ({ request }) => {
    const served = await dataset(request, [groups({
      rows: [{ key: 'month', field: 'closedOn', bucket: 'month' }],
      values: [COUNT, SUM, { key: 'more', calc: { fn: 'change', value: 'n' } }],
      filter: { all: [EUROS, IN_HALF] },
      compare: 'previous-year',
      totals: ['rows'],
    })]);
    const lines = table(served).map((line) => line.split(' | ')[1]);
    expect(lines).toHaveLength(7);
    expect(lines[0]).toBe('2<1 150.00 EUR<40.00 EUR 1');
    expect(lines[2]).toBe('2<0 40.00 EUR 2');
    expect(lines[6]).toBe('4<1 190.00 EUR<40.00 EUR 3');
  });

  test('group by a field of the account', async ({ request }) => {
    const served = await dataset(request, [groups({ rows: [{ key: 'region', field: 'account.region' }], totals: ['rows'] })]);
    // Options in their own order, then the deals without an account.
    expect(table(served).map((line) => line.split(' | ')[1])).toEqual(['3', '2', '1', '6']);
    expect(table(served).slice(0, 2)).toEqual(['North | 3', 'South | 2']);
    expect(listOf(listOf(served.rows)[2].keys)[0].value).toBeNull();
    // A numeric field in ranges.
    const ranges = await dataset(request, [groups({ rows: [{ key: 'days', field: 'days', bucket: { edges: [10, 30] } }] })]);
    expect(table(ranges).map((line) => line.split(' | ')[1])).toEqual(['1', '2', '2', '1']);
  });

  // -------------------------------------------------------------------------------------------
  // Values
  // -------------------------------------------------------------------------------------------

  test('money needs a currency', async ({ request }) => {
    const open = await checked(request, definitionOf([groups({ values: [SUM] })]));
    expect(open.valid).toBe(false);
    expect(listOf(open.problems)[0]).toMatchObject({ code: 'REPORT_CURRENCY_OPEN', pointer: '/datasets/0/values/0/field' });
    // Closed by a filter, or by a split.
    const closed = await dataset(request, [groups({ values: [SUM], filter: { all: [EUROS] } })]);
    expect(table(closed)).toEqual(['total | 230.00 EUR']);
    const split = await dataset(request, [groups({ values: [SUM], rows: [{ key: 'currency', field: 'amount.currency' }] })]);
    expect(table(split).sort()).toEqual(['EUR | 230.00 EUR', 'USD | 20.00 USD']);
  });

  test('a value with its own filter', async ({ request }) => {
    const won = { key: 'won', fn: 'count', filter: { all: [{ field: 'stage', op: 'eq', value: 'won' }] } };
    const served = await dataset(request, [groups({
      rows: [{ key: 'account', field: 'account' }],
      values: [COUNT, won, { key: 'rate', calc: { expression: 'won / n' } }],
      filter: { all: [IN_HALF] },
      sort: [{ by: 'account' }],
    })]);
    expect(table(served).slice().sort()).toEqual(expect.arrayContaining(['Acme | 2 1 0.5', 'Birch | 2 1 0.5']));
  });

  test('each function', async ({ request }) => {
    const days = (key: string, fn: string, extra: Json = {}) => ({ key, fn, field: 'days', ...extra });
    const served = await dataset(request, [groups({
      values: [COUNT, { key: 'accounts', fn: 'countDistinct', field: 'account' }, days('sum', 'sum'), days('avg', 'avg'), days('min', 'min'),
        days('max', 'max'), days('median', 'median'), days('p90', 'percentile', { p: 90 })],
    })]);
    // days: 5, 10, 20, 30, 60 and one deal without.
    expect(table(served)).toEqual(['total | 6 2 125 25 5 60 20 60']);
  });

  test('a metric agrees with its results route', async ({ request }) => {
    const name = `${prefix}-won`.replace(/_/g, '-');
    const created = await call(request, tenantA, 'POST', '/api/metrics', { body: { data: { type: 'metrics', attributes: {
      name, displayName: 'Acc won deals', collection: deals, measure: { kind: 'count' }, filter: { stage: { eq: 'won' } },
      timeField: 'closedOn', dimensions: [{ field: 'account' }],
    } } } });
    expect(created.status, show(created)).toBe(201);
    metrics.push(resourceOf(created).id);
    const won = { key: 'won', metric: name };
    let served: Json = {};
    await eventually('the metric is served', async () => {
      served = await dataset(request, [groups({ values: [won], rows: [{ key: 'account', field: 'account' }], filter: { all: [IN_HALF] }, totals: ['rows'] })]);
      return listOf(served.values).length === 1;
    });
    const results = await call(request, tenantA, 'GET',
      `/api/metric-definitions/${name}/results?rangeFrom=${HALF.from}&rangeTo=${HALF.to}&groupBy=account`);
    expect(results.status, show(results)).toBe(200);
    const answer = resourceOf(results).attributes as Json;
    const reported = table(served);
    expect(reported.at(-1)).toBe(`total | ${String((answer.total as Json).value)}`);
    const byAccount = listOf(answer.groups).map((group) => `${String((group.label as Json).account)} | ${String(group.value)}`);
    for (const line of byAccount.filter((entry) => /^(Acme|Birch)/.test(entry))) expect(reported).toContain(line);
    // A field the metric does not declare splits it too, and the check says so.
    const notice = await checked(request, definitionOf([groups({ values: [won], rows: [{ key: 'region', field: 'account.region' }] })]));
    expect(notice.valid).toBe(true);
    expect(listOf(notice.problems).map((problem) => problem.code)).toContain('METRIC_DIMENSION_NOT_DECLARED');
  });

  // -------------------------------------------------------------------------------------------
  // Filters and parameters
  // -------------------------------------------------------------------------------------------

  test('either of two conditions', async ({ request }) => {
    const either = { any: [{ field: 'stage', op: 'eq', value: 'lost' }, { field: 'account.region', op: 'eq', value: 'north' }] };
    expect(table(await dataset(request, [groups({ filter: either })]))).toEqual(['total | 4']);
    expect(table(await dataset(request, [groups({ filter: { all: [either, IN_HALF] } })]))).toEqual(['total | 3']);
  });

  test('parameters: default, none, required', async ({ request }) => {
    const condition = { field: 'stage', op: 'eq', value: { param: 'stage' } };
    const parameter = { key: 'stage', type: 'choice', label: 'Stage', field: { collection: deals, field: 'stage' } };
    const body = (extra: Json) => definitionOf([groups({ filter: { all: [condition] } })], [{ ...parameter, ...extra }]);
    const total = async (definition: Json, parameters?: Json) =>
      table(listOf((await ran(request, definition, tenantA, parameters === undefined ? {} : { parameters })).datasets)[0]);
    expect(await total(body({ default: 'won' }))).toEqual(['total | 4']);
    expect(await total(body({ default: 'won' }), { stage: 'lost' })).toEqual(['total | 1']);
    // No value: the condition is left out.
    expect(await total(body({}))).toEqual(['total | 6']);
    const missing = await postPreview(request, body({ required: true }));
    expect(missing.status, show(missing)).toBe(400);
    expect(errorsOf(missing)[0]).toMatchObject({ code: 'REPORT_PARAMETER_REQUIRED', source: { pointer: '/data/attributes/parameters/stage' } });
  });

  // -------------------------------------------------------------------------------------------
  // Lists, blends and totals
  // -------------------------------------------------------------------------------------------

  test('a detail list and its limit', async ({ request }) => {
    const list = {
      key: 'list', kind: 'records', collection: deals, filter: { all: [IN_HALF] },
      fields: [{ key: 'title', field: 'title' }, { key: 'account', field: 'account' }, { key: 'region', field: 'account.region' }],
      sort: [{ by: 'title' }],
    };
    const all = await dataset(request, [list]);
    expect(all.status, JSON.stringify(all)).toBe('ok');
    expect(all.more).toBe(false);
    expect(listOf(all.rows).map((row) => row.id)).toEqual(['d1', 'd2', 'd3', 'd4', 'd6'].map((title) => seed[title].id));
    expect(JSON.stringify(listOf(all.rows)[0])).toContain('Acme');
    const two = await dataset(request, [{ ...list, limit: { rows: 2 } }]);
    expect(listOf(two.rows)).toHaveLength(2);
    expect(two.more).toBe(true);
  });

  test('budget beside actuals', async ({ request }) => {
    const plan = { key: 'plan', collection: budgets, rows: [{ key: 'region', field: 'region' }], values: [{ key: 'planned', fn: 'sum', field: 'planned.amount' }] };
    const real = groups({
      key: 'real', rows: [{ key: 'where', field: 'account.region' }], values: [SUM],
      filter: { all: [EUROS, IN_HALF, { field: 'stage', op: 'eq', value: 'won' }] },
    });
    const both = {
      key: 'both', kind: 'blend', of: ['plan', 'real'], on: [['region', 'where']],
      values: [{ key: 'planned', from: { dataset: 'plan', value: 'planned' } }, { key: 'booked', from: { dataset: 'real', value: 'sum' } },
        { key: 'gap', calc: { expression: 'booked - planned' } }],
    };
    const served = await dataset(request, [plan, real, both], tenantA, {}, 'both');
    expect(table(served)).toEqual(['North | 120.00 EUR 100.00 EUR -20.00 EUR', 'South | 80.00 EUR 50.00 EUR -30.00 EUR']);
  });

  test('subtotals', async ({ request }) => {
    const served = await dataset(request, [groups({
      rows: [{ key: 'region', field: 'account.region' }, { key: 'stage', field: 'stage' }],
      values: [COUNT, { key: 'median', fn: 'median', field: 'days' }],
      filter: { all: [{ field: 'account', op: 'isnull', value: false }] },
      totals: ['rows', 'subtotals'],
    })]);
    // North: 5, 10, 30; South: 20, 60. A median of medians would be wrong in both.
    expect(table(served)).toEqual([
      'North / Open | 1 30', 'North / Won | 2 7.5', 'North / subtotal | 3 10',
      'South / Won | 1 20', 'South / Lost | 1 60', 'South / subtotal | 2 40',
      'total | 5 20',
    ]);
  });

  test('top ten of many', async ({ request }) => {
    const byTitle = { rows: [{ key: 'title', field: 'title' }], values: [{ key: 'days', fn: 'sum', field: 'days' }], sort: [{ by: 'days', dir: 'desc' }] };
    const top = await dataset(request, [groups({ ...byTitle, limit: { rows: 2, other: true }, totals: ['rows'] })]);
    expect(table(top)).toEqual(['d4 | 60', 'd3 | 30', 'other | 35', 'total | 125']);
    const alone = await dataset(request, [groups({ ...byTitle, limit: { rows: 2 } })]);
    expect(table(alone)).toEqual(['d4 | 60', 'd3 | 30']);
  });

  test('too many groups is refused whole', async ({ request }) => {
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const byTitle = groups({ rows: [{ key: 'title', field: 'title' }] });
    const set = await writeTenantSettingValue(request, operator, tenantId, 'reports.max-groups', 3);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      await eventually('reports.max-groups = 3 is served', async () => (await dataset(request, [byTitle])).status === 'tooLarge');
      const served = listOf((await ran(request, definitionOf([byTitle, groups({ key: 'fits' })]))).datasets);
      expect(served[0].status).toBe('tooLarge');
      expect(served[0].meta).toMatchObject({ limit: 3 });
      expect(served[0].cells, 'no part of the table').toBeUndefined();
      expect(table(served[1]), 'the others are served').toEqual(['total | 6']);
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, 'reports.max-groups');
    }
  });

  // -------------------------------------------------------------------------------------------
  // The two answers
  // -------------------------------------------------------------------------------------------

  test('check answers with pointers', async ({ request }) => {
    const answer = await checked(request, definitionOf([
      groups({ rows: [{ key: 'x', field: 'nothing.here' }], values: [{ key: 'v', fn: 'sum', field: 'title' }, { key: 'c', calc: { expression: 'missing + 1' } }] }),
      groups({ key: 'fine' }),
    ]));
    expect(answer.valid).toBe(false);
    const problems = listOf(answer.problems);
    const at = (pointer: string) => problems.filter((problem) => String(problem.pointer).startsWith(pointer)).map((problem) => problem.code);
    expect(at('/datasets/0/values/0')).toContain('REPORT_FUNCTION_TYPE');
    expect(at('/datasets/0/rows/0').length, JSON.stringify(problems)).toBeGreaterThan(0);
    expect(at('/datasets/0/values/1').length, JSON.stringify(problems)).toBeGreaterThan(0);
    expect(at('/datasets/1')).toEqual([]);
    for (const problem of problems) expect(String(problem.detail)).not.toMatch(/SELECT|STRING|varchar/);
    // A sound one: nothing to say, and the shape of its table.
    const sound = await checked(request, definitionOf([groups({ rows: [{ key: 'region', field: 'account.region' }] })]));
    expect(sound).toMatchObject({ valid: true, problems: [] });
    expect(listOf(listOf(sound.datasets)[0].rowKeys)[0]).toMatchObject({ key: 'region', type: 'picklist' });
  });

  test('preview: runs, keeps nothing, invalid is 422', async ({ request }) => {
    const reply = await postPreview(request, definitionOf([groups({})]));
    expect(reply.status, show(reply)).toBe(201);
    expect(reply.headers['cache-control']).toBe('no-store');
    const id = resourceOf(reply).id;
    expect((await call(request, tenantA, 'GET', `/api/report-previews/${id}`)).status, 'nothing is kept').toBe(404);
    const invalid = await postPreview(request, definitionOf([groups({ values: [{ key: 'v', fn: 'sum', field: 'title' }] })]));
    expect(invalid.status, show(invalid)).toBe(422);
    expect(errorsOf(invalid)[0]).toMatchObject({
      code: 'REPORT_INVALID', source: { pointer: '/data/attributes/definition/datasets/0/values/0/field' }, meta: { problem: 'REPORT_FUNCTION_TYPE' },
    });
    // Only the datasets asked for.
    const some = await ran(request, definitionOf([groups({}), groups({ key: 'e' })]), tenantA, { datasets: ['e'] });
    expect(listOf(some.datasets).map((entry) => entry.key)).toEqual(['e']);
  });

  test("labels in the caller's language", async ({ request }) => {
    const byUrgent = groups({ rows: [{ key: 'urgent', field: 'urgent' }], filter: { all: [{ field: 'urgent', op: 'isnull', value: false }] } });
    const labels = async (client: Client) => table(await dataset(request, [byUrgent], client)).map((line) => line.split(' | ')[0]);
    expect((await labels(tenantA)).sort()).toEqual(['No', 'Yes']);
    expect(columnNames(await dataset(request, [groups({ columns: [{ key: 'stage', field: 'stage' }] })]))).toEqual(['Open', 'Won', 'Lost']);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const reader = need(memberA, WAITS.member);
    const standard = (await identityOf(request, reader)).profileId as string;
    const target = made.find((entry) => entry.name === deals) as UserCollection;
    const granted = await call(request, tenantA, 'POST', '/api/profile-object-permissions', { body: { data: {
      type: 'profile-object-permissions', attributes: { canRead: true, canCreate: false, canEdit: false, canDelete: false },
      relationships: { profileId: { data: { type: 'profiles', id: standard } }, collectionId: { data: { type: 'collections', id: target.id } } },
    } } });
    expect(granted.status, show(granted)).toBe(201);
    const marker = `Vrai ${Math.random().toString(36).slice(2, 8)}`;
    const message = await call(request, tenantA, 'POST', '/api/ui-messages', {
      body: { data: { type: 'ui-messages', attributes: { key: 'kn.value.true', locale: 'fr', area: 'app', text: marker } } },
    });
    expect(message.status, show(message)).toBe(201);
    const me = await identityOf(request, reader);
    const setLocale = (locale: unknown) => call(request, tenantA, 'PATCH', `/api/users/${me.userId}`, {
      body: { data: { type: 'users', id: me.userId, attributes: { locale } } },
    });
    try {
      expect((await setLocale('fr_FR')).status).toBe(200);
      await eventually('the member reads the French label', async () => {
        const reply = await postPreview(request, definitionOf([byUrgent]), reader);
        return reply.status === 201 && reply.text.includes(marker);
      });
      // `fr` has no text for false: the chain ends in `en`.
      expect((await labels(reader)).sort()).toEqual(['No', marker].sort());
      expect((await labels(tenantA)).sort()).toEqual(['No', 'Yes']);
    } finally {
      await setLocale(me.attributes.locale ?? null);
      await call(request, tenantA, 'DELETE', `/api/ui-messages/${resourceOf(message).id}`);
      await call(request, tenantA, 'DELETE', `/api/profile-object-permissions/${resourceOf(granted).id}`);
    }
    expect(isRecord(me.attributes)).toBe(true);
  });
});
