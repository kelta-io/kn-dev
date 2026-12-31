/**
 * P11.03 — the summary beside a report's figures (kn-dev spec specs/p11/03-ai.md §6, K5, R29–R37,
 * R47). The model is the stand-in of compose/llm-stand-in, which finds its answers by the
 * `[acc:<tag>]` of a report's own instructions. A portal user, an assistant and staff get none:
 * the DB tests `authz_it::report_ai`.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_jobs` title, region STRING, days INTEGER;
 * owner-scoped (createdBy): twelve by the admin (seven north, five south), six by the member (north).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, gateOnRecordSlices, memberA, resourceOf, show, tenantA, uniqueName, type ApiResult, type Client, type UserCollection } from '../../support/records';
import { AI, answers, calls, done, dropStandInModels, NO_MODEL, options, providerAdmin, read, remember, setTenantSetting, standInModel, summaryOf } from '../../support/report-ai';
import { definitionOf, listOf, table, type Json } from '../../support/reports';
import { postRun, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, platform, WAITS } from '../../support/tenancy';

/** A sentence over the first fact: the total. */
const TOTAL = { sentences: [{ text: 'There are {f1.value} jobs in this report.', claims: [] }] };

test.describe('P11.03 summary', forSlice('p11/03'), () => {
  gateOnRecordSlices();
  test.skip(providerAdmin === '', NO_MODEL);
  test.skip(platform === null, WAITS.platform);

  const p = uniqueName('acc_p1103s');
  const jobs = `${p}_jobs`;
  let made: UserCollection | undefined;
  let grant: string | undefined;
  let restore: ((request: APIRequestContext) => Promise<void>)[] = [];
  let turn = 0;

  const reader = (): Client => need(memberA, WAITS.member);
  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const definition = (tag: string, members: Json = {}): Json => ({
    ...definitionOf([{ key: 'jobs', title: 'Jobs', collection: jobs, rows: [{ key: 'region', field: 'region' }], values: [{ key: 'n', fn: 'count', label: 'Jobs' }], totals: ['rows'], ...members }]),
    summary: { enabled: true, instructions: `Keep it short. [acc:${tag}]` },
  });

  /** A report whose summaries the model answers with `outputs`. */
  async function summed(request: APIRequestContext, outputs: readonly unknown[], extra: Json = {}, members: Json = {}): Promise<[string, string]> {
    const tag = `${p}-${(turn += 1)}`;
    await answers(request, tag, outputs, extra);
    return [(await saveReport(request, tenantA, `${p} ${turn}`, definition(tag, members))).id, tag];
  }

  /** A run that asks for its summary, as the page does. */
  async function run(request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<ApiResult> {
    const reply = await postRun(request, client, report, { summary: true, ...attributes });
    expect(reply.status, show(reply)).toBe(201);
    return reply;
  }

  async function text(request: APIRequestContext, client: Client, ran: ApiResult): Promise<string> {
    const summary = await done(request, client, `/api/report-summaries/${summaryOf(ran)}`);
    expect(summary.attributes.status, JSON.stringify(summary.attributes)).toBe('completed');
    return read(summary.attributes.parts);
  }

  test.beforeAll(async ({ request }) => {
    test.setTimeout(300_000);
    const operator = need(platform, WAITS.platform);
    made = await createNamedCollection(request, tenantA, jobs, [
      { name: 'title', type: 'STRING' }, { name: 'region', type: 'STRING' }, { name: 'days', type: 'INTEGER' },
    ], true, { canRead: true, canCreate: true });
    const owned = await call(request, tenantA, 'PATCH', `/api/collections/${made.id}`, {
      body: { data: { type: 'collections', id: made.id, attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } } },
    });
    expect(owned.status, show(owned)).toBe(200);
    if (memberA !== null) {
      grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), made, { canRead: true, canCreate: true }, transport(request, memberA));
      for (let n = 0; n < 6; n += 1) await createRecord(request, memberA, jobs, { title: `Quillfeather ${n}`, region: 'north', days: n });
    }
    for (let n = 0; n < 12; n += 1) await createRecord(request, tenantA, jobs, { title: `Quillfeather ${n}`, region: n < 7 ? 'north' : 'south', days: n });
    restore = [await remember(request, operator, ['llm.enabled']), await remember(request, tenantA, Object.values(AI))];
    for (const key of Object.values(AI)) await setTenantSetting(request, tenantA, key, undefined);
    await setTenantSetting(request, operator, 'llm.enabled', true);
    await setTenantSetting(request, tenantA, AI.model, await standInModel(request));
    await setTenantSetting(request, tenantA, AI.summaries, true);
    await eventually('summaries are on', async () => (await options(request)).summaries === true);
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, [tenantA], p);
    for (const back of restore) await back(request);
    await dropStandInModels(request);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (made !== undefined) await deleteCollection(request, tenantA, made);
  });

  test('open, refresh, change a parameter', async ({ request }) => {
    const tag = `${p}-${(turn += 1)}`;
    await answers(request, tag, [TOTAL]);
    const narrowed = {
      ...definition(tag, { filter: { all: [{ field: 'region', op: 'eq', value: { param: 'region' } }] } }),
      parameters: [{ key: 'region', type: 'text', label: 'Region' }],
    };
    const report = (await saveReport(request, tenantA, `${p} Chosen`, narrowed)).id;
    const count = memberA === null ? 12 : 18;
    const first = await run(request, tenantA, report);
    expect(await text(request, tenantA, first)).toBe(`There are ["${count}"] jobs in this report.`);
    // The same figures again: the text that is there, and no second call.
    const again = await run(request, tenantA, report);
    expect(summaryOf(again)).toBe(summaryOf(first));
    expect(await calls(request, tag)).toHaveLength(1);
    // Other figures: another text.
    const south = await run(request, tenantA, report, { parameters: { region: 'south' } });
    expect(summaryOf(south)).not.toBe(summaryOf(first));
    expect(await text(request, tenantA, south)).toBe('There are ["5"] jobs in this report.');
    expect(await calls(request, tag)).toHaveLength(2);
    // Nobody asked for it: none is made.
    expect(summaryOf(await postRun(request, tenantA, report))).toBeUndefined();
    const part = await call(request, tenantA, 'GET', `/api/report-summaries/${summaryOf(south)}`);
    expect(part.headers['cache-control']).toContain('no-store');
    expect(resourceOf(part).relationships?.run).toEqual({ data: { type: 'report-runs', id: resourceOf(south).id } });
  });

  test('figures do not wait', async ({ request }) => {
    const [report] = await summed(request, [TOTAL], { delayMs: 6000 });
    const started = Date.now();
    const reply = await run(request, tenantA, report);
    expect(Date.now() - started, 'the model takes six seconds').toBeLessThan(5000);
    const result = listOf(reply.body.included).find((one) => one.type === 'report-results');
    expect(table(listOf((result?.attributes as Json).datasets)[0])).toContain('south | 5');
    const summary = await call(request, tenantA, 'GET', `/api/report-summaries/${summaryOf(reply)}`);
    expect(['queued', 'running'], show(summary)).toContain(resourceOf(summary).attributes.status);
    expect(resourceOf(summary).attributes.parts).toBeUndefined();
  });

  test('two readers get their own figures', async ({ request }) => {
    const [report] = await summed(request, [TOTAL]);
    await share(request, tenantA, report, { user: ['users', (await identityOf(request, reader())).userId] });
    const mine = await run(request, tenantA, report);
    const theirs = await run(request, reader(), report);
    expect(await text(request, tenantA, mine)).toBe('There are ["18"] jobs in this report.');
    expect(await text(request, reader(), theirs)).toBe('There are ["6"] jobs in this report.');
    for (const [client, ran] of [[reader(), mine], [tenantA, theirs]] as const) {
      expect((await call(request, client, 'GET', `/api/report-summaries/${summaryOf(ran)}`)).status).toBe(404);
    }
  });

  test('nothing private was sent', async ({ request }) => {
    const [report, tag] = await summed(request, [TOTAL]);
    await text(request, tenantA, await run(request, tenantA, report));
    const sent = JSON.stringify(await calls(request, tag));
    expect(sent, 'the figures of the page').toContain('Jobs');
    expect(sent, 'no record').not.toContain('Quillfeather');
    // Its groups are records: there is nothing to say, so nothing is sent.
    const [records, other] = await summed(request, [TOTAL], {}, { rows: [{ key: 'job', field: 'id' }], totals: undefined });
    expect(summaryOf(await run(request, tenantA, records))).toBeUndefined();
    expect(await calls(request, other)).toEqual([]);
  });

  test('an invented number is refused', async ({ request }) => {
    const wrong = { sentences: [{ text: 'There are 4000 jobs.', claims: [] }] };
    const [repaired, tag] = await summed(request, [wrong, TOTAL]);
    expect(await text(request, tenantA, await run(request, tenantA, repaired))).toContain('jobs in this report');
    expect(await calls(request, tag)).toHaveLength(2);
    // Twice wrong: the page has its figures and no text.
    const [never] = await summed(request, [wrong]);
    const ran = await run(request, tenantA, never);
    const summary = await done(request, tenantA, `/api/report-summaries/${summaryOf(ran)}`);
    expect(summary.attributes.status).toBe('none');
    expect(JSON.stringify(summary.attributes)).not.toContain('4000');
    // A claim the figures do not bear out.
    const [claimed] = await summed(request, [{ sentences: [{ text: 'The number of jobs rose to {f1.value}.', claims: [{ fact: 'f1', claim: 'rose' }] }] }]);
    const last = await done(request, tenantA, `/api/report-summaries/${summaryOf(await run(request, tenantA, claimed))}`);
    expect(last.attributes.status).toBe('none');
  });

  test('a run over the limit still answers', async ({ request }) => {
    const [report, tag] = await summed(request, [TOTAL]);
    await text(request, tenantA, await run(request, tenantA, report));
    await setTenantSetting(request, tenantA, AI.hourly, 1);
    const [next] = await summed(request, [TOTAL], {}, { title: 'Others' });
    await eventually('the limit holds', async () => summaryOf(await run(request, tenantA, next)) === undefined);
    // The one that is there costs nothing, so it is still named.
    expect(summaryOf(await run(request, tenantA, report))).toBeDefined();
    expect(await calls(request, tag)).toHaveLength(1);
    await setTenantSetting(request, tenantA, AI.hourly, undefined);
  });
});
