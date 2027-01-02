/**
 * P11.03 — what changed: the groups that moved one figure of a report, as the caller (kn-dev spec
 * specs/p11/03-ai.md §6, R38, R39). No model is involved. The caller without CREATE_REPORTS, who may
 * not name the fields, is the DB test `core_reporting` and acceptance/org-tree's.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_deals` title, region, stage STRING, days INTEGER,
 * closedOn DATE, secret STRING (HIDDEN from the member); the metric `<p>-n` counts them by
 * closedOn, over region and stage:
 *   May 2026    north won 1, north lost 1, south won 1
 *   June 2026   north won 4, south won 1, south lost 1
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, memberA, resourceOf, show, tenantA, uniqueName, type ApiResult, type Client, type UserCollection } from '../../support/records';
import { definitionOf, listOf, ran, type Json } from '../../support/reports';
import { codeOf, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

const JUNE = { from: '2026-06-01', to: '2026-07-01' };

test.describe('P11.03 what changed', forSlice('p11/03'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1103c');
  const deals = `${p}_deals`;
  const metric = `${p}-n`.replace(/_/g, '-');
  let made: UserCollection | undefined;
  let hidden = '';
  let grant: string | undefined;
  let measured = '';

  const reader = (): Client => need(memberA, WAITS.member);
  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const definition = (members: Json = {}): Json => definitionOf([{
    key: 'deals', collection: deals, rows: [{ key: 'region', field: 'region' }],
    values: [{ key: 'n', fn: 'count' }, { key: 'm', metric }, { key: 'share', calc: { fn: 'shareOf', value: 'n', of: 'total' } }],
    filter: { all: [{ field: 'closedOn', op: 'within', value: JUNE }] }, compare: 'previous', ...members,
  }]);
  const ask = (request: APIRequestContext, client: Client, attributes: Json, report?: string): Promise<ApiResult> => call(request, client, 'POST', '/api/report-drivers', { body: { data: {
    type: 'report-drivers', attributes: { dataset: 'deals', value: 'n', ...attributes },
    ...(report === undefined ? {} : { relationships: { report: { data: { type: 'reports', id: report } } } }),
  } } });
  const answer = async (request: APIRequestContext, client: Client, attributes: Json, report?: string): Promise<Json> => {
    const reply = await ask(request, client, attributes, report);
    expect(reply.status, show(reply)).toBe(201);
    expect(reply.headers['cache-control']).toContain('no-store');
    return resourceOf(reply).attributes;
  };
  /** A field's groups as `north 4<2 +2`. */
  const lines = (drivers: Json, field: string): string[] => {
    const own = listOf(drivers.dimensions).find((one) => one.field === field);
    expect(own, `${field} in ${JSON.stringify(drivers)}`).toBeDefined();
    return listOf(own?.values).map(({ key, value, previous, delta }) => `${String((key as Json).label)} ${String(value)}<${String(previous)} ${String(delta)}`);
  };

  test.beforeAll(async ({ request }) => {
    test.setTimeout(300_000);
    made = await createNamedCollection(request, tenantA, deals, [
      { name: 'title', type: 'STRING' }, { name: 'region', type: 'STRING' }, { name: 'stage', type: 'STRING' }, { name: 'days', type: 'INTEGER' },
      { name: 'closedOn', type: 'DATE' }, { name: 'secret', type: 'STRING' },
    ], true, { canRead: true });
    const rows: [string, string, string, number][] = [
      ['2026-05-10', 'north', 'won', 1], ['2026-05-11', 'north', 'lost', 1], ['2026-05-12', 'south', 'won', 1],
      ['2026-06-10', 'north', 'won', 4], ['2026-06-11', 'south', 'won', 1], ['2026-06-12', 'south', 'lost', 1],
    ];
    for (const [closedOn, region, stage, count] of rows) {
      for (let n = 0; n < count; n += 1) await createRecord(request, tenantA, deals, { title: `${region} ${n}`, region, stage, closedOn, days: n, secret: 'x' });
    }
    const metricRow = await call(request, tenantA, 'POST', '/api/metrics', { body: { data: {
      type: 'metrics', attributes: { name: metric, displayName: 'Deals closed', collection: deals, measure: { kind: 'count' }, timeField: 'closedOn', dimensions: [{ field: 'region' }, { field: 'stage' }] },
    } } });
    expect(metricRow.status, show(metricRow)).toBe(201);
    measured = resourceOf(metricRow).id;
    if (memberA === null) return;
    grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), made, { canRead: true }, transport(request, memberA));
    const { profileId } = await identityOf(request, memberA);
    const hide = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
      type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: profileId } }, fieldId: { data: { type: 'fields', id: made.fieldIds.secret } } },
    } } });
    expect(hide.status, show(hide)).toBe(201);
    hidden = resourceOf(hide).id;
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, [tenantA], p);
    if (measured !== '') await call(request, tenantA, 'DELETE', `/api/metrics/${measured}`);
    if (hidden !== '') await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (made !== undefined) await deleteCollection(request, tenantA, made);
  });

  test('a metric moves as its records do', async ({ request }) => {
    // The metric's own breakdown gives each group's change (kn-dev spec p8/09 R11): the same figures.
    const range = new URLSearchParams({ rangeFrom: JUNE.from, rangeTo: JUNE.to, timeZone: 'UTC', compareTo: 'previous', groupBy: 'region' });
    let route: ApiResult | undefined;
    await eventually('the metric is served', async () => {
      route = await call(request, tenantA, 'GET', `/api/metric-definitions/${metric}/results?${range}`);
      if (![200, 404, 503].includes(route.status)) throw new Error(show(route));
      return route.status === 200;
    });
    const own = await answer(request, tenantA, { definition: definition(), value: 'm', by: ['region', 'stage'], timeZone: 'UTC' });
    expect(own.total).toMatchObject({ value: '6', previous: '3', delta: '3' });
    expect(lines(own, 'region')).toEqual(['north 4<2 2', 'south 2<1 1']);
    expect(listOf(own.dimensions).map((one) => one.field)).toEqual(['region', 'stage']);
    const deltas = (values: unknown): number[] => listOf(values).map((one) => Number(one.delta)).sort();
    const region = listOf(own.dimensions).find((one) => one.field === 'region');
    expect(deltas(region?.values)).toEqual(deltas(resourceOf(route as ApiResult).attributes.groups));
  });

  test('one cell', async ({ request }) => {
    const [result] = listOf((await ran(request, definition())).datasets);
    const north = listOf(result.rows).find((row) => listOf(row.keys)[0]?.label === 'north');
    const own = await answer(request, tenantA, { definition: definition(), row: north, by: ['stage'] });
    expect(own.total).toMatchObject({ value: '4', previous: '2', delta: '2', deltaRatio: '1' });
    expect(lines(own, 'stage')).toEqual(['won 4<1 3', 'lost 0<1 -1']);
    // A figure made of others has no records of its own.
    const calc = await ask(request, tenantA, { definition: definition(), value: 'share' });
    expect(calc.status, show(calc)).toBe(400);
    expect(String(errorsOf(calc)[0].meta?.hint)).toContain('n');
    for (const wrong of [{ value: 'nothing' }, { dataset: 'nothing' }, { row: { kind: 'group', keys: [{ value: 'a' }, { value: 'b' }] } }]) {
      const refused = await ask(request, tenantA, { definition: definition(), ...wrong });
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([400, 'reportCell']);
    }
    // With nothing to compare with it says so, and takes the period from the request.
    const bare = definition({ compare: undefined });
    expect((await ask(request, tenantA, { definition: bare })).status).toBe(400);
    expect((await answer(request, tenantA, { definition: bare, compare: 'previous' })).total).toMatchObject({ delta: '3' });
  });

  test('a hidden field is not offered', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Shared`, definition());
    await share(request, tenantA, report.id, { user: ['users', (await identityOf(request, reader())).userId] });
    await eventually('the field is hidden', async () => {
      const list = await call(request, reader(), 'GET', `/api/${deals}?page[size]=1`);
      return list.status === 200 && !list.text.includes('"secret"');
    });
    const chosen = await answer(request, reader(), {}, report.id);
    expect(listOf(chosen.dimensions).length).toBeGreaterThan(0);
    expect(JSON.stringify(chosen)).not.toContain('secret');
    const named = await ask(request, reader(), { by: ['secret'] }, report.id);
    expect(named.status, show(named)).toBe(400);
    expect(errorsOf(named)[0].source?.pointer).toBe('/data/attributes/by/0');
    // The same answer as for a field there is none of.
    const none = await ask(request, reader(), { by: ['nothing'] }, report.id);
    expect(errorsOf(none)[0].detail).toBe(errorsOf(named)[0].detail);
  });
});
