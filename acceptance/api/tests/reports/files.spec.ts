/**
 * P11.05 — a report as a file (kn-dev spec specs/p11/05-paper-and-files.md §6, K1–K3, R8, R14–R19,
 * R30). What a page looks like is the renderer's tests; every cell of a workbook is core-report-files'.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_jobs` title, region STRING, code STRING unique,
 * days INTEGER: two north (1, 2 days), one south (3 days).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, memberA, resourceOf, show, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { AI, answers, dropStandInModels, NO_MODEL, providerAdmin, remember, setTenantSetting, standInModel, options } from '../../support/report-ai';
import { bytesOf, download, ended, linesOf, made, postFile, readFile, workbook } from '../../support/report-files';
import { definitionOf, type Json } from '../../support/reports';
import { codeOf, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, platform, WAITS } from '../../support/tenancy';

const HOURLY = 'reports.files.max-per-user-per-hour';
const PAGES = 'reports.files.max-pages';
const SUMMARY = 'reports.files.summary-seconds';
const LEFT_OUT = 'A list of records was left out. You need permission to export records.';

test.describe('P11.05 report files', forSlice('p11/05'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1105f');
  const jobs = `${p}_jobs`;
  let collection: UserCollection | undefined;
  let hidden = '';
  let grant: Awaited<ReturnType<typeof grantOwnedRecordAccess>> | undefined;
  let restore: (request: APIRequestContext) => Promise<void> = async () => undefined;

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const reader = (): Client => need(memberA, WAITS.member);
  const byRegion: Json = {
    key: 'regions', title: 'Regions', collection: jobs, filter: { all: [{ field: 'days', op: 'gte', value: { param: 'least' } }] },
    rows: [{ key: 'region', field: 'region', label: 'Region' }], values: [{ key: 'days', fn: 'sum', field: 'days', label: 'Days' }],
  };
  const list: Json = { key: 'list', title: 'All jobs', collection: jobs, kind: 'records', fields: [{ key: 'title', field: 'title' }, { key: 'days', field: 'days' }] };
  const parameters: Json[] = [{ key: 'least', type: 'number', label: 'At least', default: 1 }];

  async function report(request: APIRequestContext, name: string, datasets: Json[], extra: Json = {}): Promise<string> {
    return (await saveReport(request, tenantA, `${p} ${name}`, { ...definitionOf(datasets, parameters), ...extra })).id;
  }

  /** The member may open `id`. */
  async function shared(request: APIRequestContext, id: string): Promise<string> {
    await share(request, tenantA, id, { user: ['users', (await identityOf(request, reader())).userId] });
    return id;
  }

  async function hide(request: APIRequestContext, field: string): Promise<void> {
    const profile = (await identityOf(request, reader())).profileId as string;
    const reply = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
      type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: profile } }, fieldId: { data: { type: 'fields', id: field } } },
    } } });
    expect(reply.status, show(reply)).toBe(201);
    hidden = resourceOf(reply).id;
  }

  async function unhide(request: APIRequestContext): Promise<void> {
    if (hidden === '') return;
    const gone = await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
    expect(gone.status, show(gone)).toBe(204);
    hidden = '';
  }

  test.beforeAll(async ({ request }) => {
    test.setTimeout(180_000);
    collection = await createNamedCollection(request, tenantA, jobs, [
      { name: 'title', type: 'STRING' }, { name: 'region', type: 'STRING' }, { name: 'code', type: 'STRING', uniqueConstraint: true }, { name: 'days', type: 'INTEGER' },
    ], true, { canRead: true });
    for (const [title, region, days] of [['one', 'North', 1], ['two', 'North', 2], ['three', 'South', 3]] as const) {
      await createRecord(request, tenantA, jobs, { title, region, code: `c-${title}`, days });
    }
    if (memberA !== null) {
      grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), collection, { canRead: true }, transport(request, memberA));
    }
    restore = await remember(request, tenantA, [HOURLY, PAGES, SUMMARY]);
  });

  test.afterAll(async ({ request }) => {
    await unhide(request);
    await restore(request);
    await removeReports(request, [tenantA], p);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (collection !== undefined) await deleteCollection(request, tenantA, collection);
  });

  test('three formats, chosen values, live and background, csv needs a data set', async ({ request }) => {
    const id = await report(request, 'Formats', [byRegion, list]);
    const asked = await postFile(request, tenantA, id, { format: 'pdf' });
    expect(asked.status, show(asked)).toBe(202);
    expect(asked.headers.location).toContain(`/api/report-files/${resourceOf(asked).id}`);
    expect(resourceOf(asked).attributes).toMatchObject({ format: 'pdf', emailMe: false, mailed: false });
    const pdf = await bytesOf(request, tenantA, await ended(request, tenantA, resourceOf(asked).id));
    expect(pdf.toString('latin1', 0, 5)).toBe('%PDF-');

    const book = workbook(await bytesOf(request, tenantA, await made(request, tenantA, id, { format: 'xlsx', parameters: { least: 2 } })));
    expect(book.map(([name]) => name)).toEqual(['Regions', 'All jobs', 'About']);
    expect(book[0][1]).toEqual([['Region', 'Days'], ['South', '3'], ['North', '2']]);
    expect(book[1][1]).toHaveLength(4);
    expect(JSON.stringify(book[2][1]), 'what was chosen').toContain('"At least","2"');

    const csv = linesOf(await bytesOf(request, tenantA, await made(request, tenantA, id, { format: 'csv', dataset: 'regions' })));
    expect(csv).toHaveLength(3);
    expect(csv[1]).toBe('"North","3"');
    const unnamed = await postFile(request, tenantA, id, { format: 'csv' });
    expect([unnamed.status, codeOf(unnamed)], show(unnamed)).toEqual([400, 'reportDataset']);
    const wrong = await postFile(request, tenantA, id, { format: 'pdf', parameters: { least: 'many' } });
    expect(wrong.status, show(wrong)).toBe(400);
    expect(JSON.stringify(errorsOf(wrong))).toContain('/data/attributes/parameters/least');
  });

  test('mine only, an administrator gets 404, outdated after a field is hidden', async ({ request }) => {
    const id = await shared(request, await report(request, 'Mine', [byRegion]));
    const theirs = await made(request, reader(), id, { format: 'csv' });
    await bytesOf(request, reader(), theirs);
    expect((await readFile(request, tenantA, theirs.id)).status).toBe(404);
    expect((await download(request, tenantA, theirs.id)).status).toBe(404);
    expect((await call(request, tenantA, 'DELETE', `/api/report-files/${theirs.id}`)).status).toBe(404);

    await hide(request, collection?.fieldIds.region as string);
    try {
      await eventually('the file is outdated', async () => (await download(request, reader(), theirs.id)).status === 409);
      const reply = await readFile(request, reader(), theirs.id);
      expect([reply.status, codeOf(reply)], show(reply)).toEqual([409, 'REPORT_RESULT_OUTDATED']);
    } finally {
      await unhide(request);
    }
    expect((await call(request, reader(), 'DELETE', `/api/report-files/${theirs.id}`)).status).toBe(204);
    expect((await readFile(request, reader(), theirs.id)).status).toBe(404);
  });

  test('record rows left out, nothing else is 403, a unique key counts as records', async ({ request }) => {
    const member = reader();
    const mixed = await shared(request, await report(request, 'Mixed', [byRegion, list]));
    const book = workbook(await bytesOf(request, member, await made(request, member, mixed, { format: 'xlsx' })));
    expect(book.map(([name]) => name)).toEqual(['Regions', 'About']);
    expect(JSON.stringify(book)).toContain(LEFT_OUT);
    expect(JSON.stringify(book), 'no record').not.toContain('three');
    const byCode: Json = { key: 'codes', collection: jobs, rows: [{ key: 'code', field: 'code' }], values: [{ key: 'days', fn: 'sum', field: 'days' }] };
    for (const [name, dataset] of [['List', list], ['Codes', byCode]] as const) {
      const only = await shared(request, await report(request, name, [dataset]));
      for (const format of ['pdf', 'xlsx', 'csv']) {
        const reply = await postFile(request, member, only, { format });
        expect([reply.status, codeOf(reply)], `${name} as ${format}: ${show(reply)}`).toEqual([403, 'REPORT_RECORDS_NOT_EXPORTABLE']);
      }
      // The administrator may export records.
      expect((await made(request, tenantA, only, { format: 'csv' })).attributes.status).toBe('completed');
    }
  });

  test('too long is refused', async ({ request }) => {
    const id = await report(request, 'Long', [byRegion, { ...byRegion, key: 'again', title: 'Again' }], {
      paper: { breakBefore: ['second'] },
      layout: { nodes: [
        { kind: 'component', id: 'first', type: 'kn.pivot', componentVersion: '1.0.0', props: { source: 'regions' } },
        { kind: 'component', id: 'second', type: 'kn.pivot', componentVersion: '1.0.0', props: { source: 'again' } },
      ] },
    });
    await setTenantSetting(request, tenantA, PAGES, 1);
    try {
      await eventually('the limit holds', async () => {
        const { status, problem } = (await made(request, tenantA, id, { format: 'pdf' })).attributes;
        if (status === 'completed') return false;
        expect(problem).toEqual({ code: 'REPORT_FILE_TOO_LARGE', of: 'pages', limit: 1 });
        return true;
      });
      expect((await made(request, tenantA, id, { format: 'xlsx' })).attributes.status).toBe('completed');
    } finally {
      await setTenantSetting(request, tenantA, PAGES, undefined);
    }
  });

  test('name and headers', async ({ request }) => {
    const id = await report(request, 'Größe / "Nord"', [byRegion]);
    for (const [format, type] of [
      ['pdf', 'application/pdf'], ['xlsx', 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet'], ['csv', 'text/csv'],
    ] as const) {
      const file = await made(request, tenantA, id, { format });
      expect(file.attributes.name).toMatch(new RegExp(`^${p} Größe .*Nord.* \\d{4}-\\d{2}-\\d{2}\\.${format}$`));
      expect(file.attributes.name).not.toMatch(/[/"]/);
      const { headers } = await download(request, tenantA, file.id);
      expect(headers['content-type']).toContain(type);
      expect(headers['x-content-type-options']).toBe('nosniff');
      expect(headers['cache-control']).toContain('no-store');
      expect(headers['content-disposition']).toMatch(/^attachment;/);
      expect(headers['content-disposition']).toContain("filename*=UTF-8''");
      expect(headers['content-disposition']).toContain(encodeURIComponent('Größe'));
    }
  });

  test('hourly limit', async ({ request }) => {
    const id = await report(request, 'Limit', [byRegion]);
    const file = await made(request, tenantA, id, { format: 'csv' });
    await setTenantSetting(request, tenantA, HOURLY, 1);
    try {
      let refused = await postFile(request, tenantA, id, { format: 'csv' });
      await eventually('the limit holds', async () => {
        if (refused.status === 202) refused = await postFile(request, tenantA, id, { format: 'csv' });
        return refused.status !== 202;
      });
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([429, 'REPORT_FILE_LIMIT']);
      expect(Number(refused.headers['retry-after'])).toBeGreaterThan(0);
      // A deleted one still counts.
      expect((await call(request, tenantA, 'DELETE', `/api/report-files/${file.id}`)).status).toBe(204);
      expect((await postFile(request, tenantA, id, { format: 'csv' })).status).toBe(429);
    } finally {
      await setTenantSetting(request, tenantA, HOURLY, undefined);
    }
    await eventually('files are made again', async () => (await postFile(request, tenantA, id, { format: 'csv' })).status === 202);
  });

  test('with a summary, without one in time', async ({ request }) => {
    test.skip(providerAdmin === '', NO_MODEL);
    test.skip(platform === null, WAITS.platform);
    const operator = need(platform, WAITS.platform);
    const undo = [await remember(request, operator, ['llm.enabled']), await remember(request, tenantA, Object.values(AI))];
    const said = { sentences: [{ text: 'The regions have {f1.value} days in all.', claims: [] }] };
    const summed = async (tag: string, more: Json): Promise<string> => {
      await answers(request, `${p}-${tag}`, [said], more);
      return report(request, `Summed ${tag}`, [{ ...byRegion, totals: ['rows'] }], { summary: { enabled: true, instructions: `[acc:${p}-${tag}]` } });
    };
    const about = async (id: string): Promise<string> =>
      JSON.stringify(workbook(await bytesOf(request, tenantA, await made(request, tenantA, id, { format: 'xlsx' }))).at(-1));
    // A summary speaks of five records at least.
    for (const title of ['four', 'five', 'six']) await createRecord(request, tenantA, jobs, { title, region: 'North', code: `c-${title}`, days: 1 });
    try {
      await setTenantSetting(request, operator, 'llm.enabled', true);
      await setTenantSetting(request, tenantA, AI.model, await standInModel(request));
      await setTenantSetting(request, tenantA, AI.summaries, true);
      await eventually('summaries are on', async () => (await options(request)).summaries === true);
      expect(await about(await summed('quick', {}))).toContain('The regions have');
      // The model takes longer than the file waits: the figures go without the text.
      await setTenantSetting(request, tenantA, SUMMARY, 1);
      expect(await about(await summed('slow', { delayMs: 8000 }))).not.toContain('The regions have');
    } finally {
      await setTenantSetting(request, tenantA, SUMMARY, undefined);
      for (const back of undo) await back(request);
      await dropStandInModels(request);
    }
  });
});
