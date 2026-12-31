/**
 * P11.02 — running a saved report, now or in the background (kn-dev spec
 * specs/p11/02-reports-and-sharing.md §6, R7, R26–R28). What ends a kept result is the DB test
 * `authz_it::reports::runs`.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_jobs` title, days INTEGER: one 1, two 2, three 3.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, idsOf, memberA, resourceOf, show, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { definitionOf, listOf, table, type Json } from '../../support/reports';
import { codeOf, postRun, ranLive, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

test.describe('P11.02 report runs', forSlice('p11/02'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1102n');
  const jobs = `${p}_jobs`;
  let made: UserCollection | undefined;
  let report = '';
  const definition: Json = definitionOf(
    [
      { key: 'some', collection: jobs, filter: { all: [{ field: 'days', op: 'gte', value: { param: 'least' } }] }, values: [{ key: 'n', fn: 'count' }] },
      { key: 'all', collection: jobs, values: [{ key: 'n', fn: 'count' }] },
    ],
    [{ key: 'least', type: 'number', label: 'At least', default: 2 }],
  );

  test.beforeAll(async ({ request }) => {
    made = await createNamedCollection(request, tenantA, jobs, [{ name: 'title', type: 'STRING' }, { name: 'days', type: 'INTEGER' }], true, { canRead: true });
    for (const [title, days] of [['one', 1], ['two', 2], ['three', 3]] as const) await createRecord(request, tenantA, jobs, { title, days });
    report = (await saveReport(request, tenantA, `${p} Runs`, definition)).id;
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, [tenantA], p);
    if (made !== undefined) await deleteCollection(request, tenantA, made);
  });

  async function ended(request: APIRequestContext, client: Client, id: string): Promise<Json> {
    let last: Json = {};
    await eventually(`the run ${id} ends`, async () => {
      const reply = await call(request, client, 'GET', `/api/report-runs/${id}`);
      expect(reply.status, show(reply)).toBe(200);
      last = resourceOf(reply).attributes;
      return !['queued', 'running'].includes(String(last.status));
    });
    return last;
  }

  test('run with parameters', async ({ request }) => {
    const [some, all] = await ranLive(request, tenantA, report);
    expect([table(some), table(all)]).toEqual([['total | 2'], ['total | 3']]);
    const chosen = await ranLive(request, tenantA, report, { parameters: { least: 3 }, datasets: ['some'] });
    expect(chosen).toHaveLength(1);
    expect(table(chosen[0])).toEqual(['total | 1']);
    const wrong = await postRun(request, tenantA, report, { parameters: { least: 'many' } });
    expect(wrong.status, show(wrong)).toBe(400);
    expect(JSON.stringify(errorsOf(wrong))).toContain('/data/attributes/parameters/least');
    const reply = await postRun(request, tenantA, report);
    expect(resourceOf(reply).attributes).toMatchObject({ mode: 'live', status: 'completed' });
  });

  test('my runs only', async ({ request }) => {
    const member = need(memberA, WAITS.member);
    await share(request, tenantA, report, { user: ['users', (await identityOf(request, member)).userId] });
    const mine = resourceOf(await postRun(request, tenantA, report));
    const theirs = resourceOf(await postRun(request, member, report));
    const runs = async (client: Client): Promise<string[]> => idsOf(await call(request, client, 'GET', `/api/report-runs?filter[report][eq]=${report}&page[size]=200`));
    expect(await runs(tenantA)).toContain(mine.id);
    expect(await runs(tenantA)).not.toContain(theirs.id);
    expect(await runs(member)).toEqual([theirs.id]);
    expect((await call(request, tenantA, 'GET', `/api/report-runs/${theirs.id}`)).status).toBe(404);
  });

  test('background and cancel', async ({ request }) => {
    const queued = await postRun(request, tenantA, report, { mode: 'background', parameters: { least: 3 } });
    expect(queued.status, show(queued)).toBe(202);
    const { id, attributes } = resourceOf(queued);
    expect(attributes.status).toBe('queued');
    expect(queued.headers.location).toContain(`/api/report-runs/${id}`);
    expect(await ended(request, tenantA, id)).toMatchObject({ status: 'completed' });
    const kept = await call(request, tenantA, 'GET', `/api/report-runs/${id}/result`);
    expect(kept.status, show(kept)).toBe(200);
    expect(kept.headers['cache-control']).toContain('no-store');
    expect(table(listOf(resourceOf(kept).attributes.datasets)[0])).toEqual(['total | 1']);
    // One that has ended cannot be stopped; one stopped while it waits says so, if it still waited.
    const stop = (run: string) => call(request, tenantA, 'PATCH', `/api/report-runs/${run}`, { body: { data: { type: 'report-runs', id: run, attributes: { status: 'cancelled' } } } });
    const late = await stop(id);
    expect([late.status, codeOf(late)], show(late)).toEqual([409, 'REPORT_RUN_ENDED']);
    const second = resourceOf(await postRun(request, tenantA, report, { mode: 'background' })).id;
    const stopped = await stop(second);
    if (stopped.status === 200) {
      expect(resourceOf(stopped).attributes.status).toBe('cancelled');
      expect((await call(request, tenantA, 'GET', `/api/report-runs/${second}/result`)).status).toBe(404);
    } else {
      expect(codeOf(stopped), 'the run was faster').toBe('REPORT_RUN_ENDED');
    }
  });

  test('a report that changed ends what was kept', async ({ request }) => {
    const own = await saveReport(request, tenantA, `${p} Changed`, definition);
    const run = resourceOf(await postRun(request, tenantA, own.id, { mode: 'background' })).id;
    expect(await ended(request, tenantA, run)).toMatchObject({ status: 'completed' });
    const other = definitionOf([{ key: 'all', collection: jobs, values: [{ key: 'n', fn: 'count' }] }]);
    const changed = await call(request, tenantA, 'PATCH', `/api/reports/${own.id}`, { body: { data: { type: 'reports', id: own.id, attributes: { definition: other } } } });
    expect(changed.status, show(changed)).toBe(200);
    const kept = await call(request, tenantA, 'GET', `/api/report-runs/${run}/result`);
    expect([kept.status, codeOf(kept)], show(kept)).toEqual([409, 'REPORT_RESULT_OUTDATED']);
  });
});
