/**
 * P11.04 — the earlier versions of a report, and what the builder begins with (kn-dev spec
 * specs/p11/04-builder.md §6, R2, R6–R8). An app, an assistant or staff acting as a person is
 * kn-core's `authz_it::report_ai`; a caller at an org node is its `authz_it::reports::versions`.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_jobs` title STRING, days INTEGER, doneOn DATE; read
 * by the admin and the member.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { call, createNamedCollection, createRecord, deleteCollection, gateOnRecordSlices, memberA, metaOf, resourceOf, resourcesOf, show, tenantA, uniqueName, type Client, type Resource, type UserCollection } from '../../support/records';
import { checked, definitionOf, listOf, type Json } from '../../support/reports';
import { codeOf, opened, patchReport, removeReports, saveReport, share, transfer } from '../../support/saved-reports';
import { forSlice } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

test.describe('P11.04 report versions', forSlice('p11/04'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1104v');
  let jobs: UserCollection | undefined;
  const count = (title = 'Jobs'): Json => definitionOf([{ key: 'jobs', title, collection: `${p}_jobs`, values: [{ key: 'n', fn: 'count' }] }]);

  const list = (request: APIRequestContext, client: Client, report: string) => call(request, client, 'GET', `/api/report-versions?filter[report]=${report}`);

  async function versions(request: APIRequestContext, client: Client, report: string): Promise<Resource[]> {
    const reply = await list(request, client, report);
    expect(reply.status, show(reply)).toBe(200);
    return resourcesOf(reply);
  }

  async function change(request: APIRequestContext, report: string, attributes: Json, relationships?: Json): Promise<void> {
    const reply = await patchReport(request, tenantA, report, attributes, relationships);
    expect(reply.status, show(reply)).toBe(200);
  }

  test.beforeAll(async ({ request }) => {
    jobs = await createNamedCollection(request, tenantA, `${p}_jobs`, [{ name: 'title', type: 'STRING' }, { name: 'days', type: 'INTEGER' }, { name: 'doneOn', type: 'DATE' }], true, { canRead: true });
    await createRecord(request, tenantA, `${p}_jobs`, { title: 'one', days: 1, doneOn: '2026-01-15' });
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, memberA === null ? [tenantA] : [tenantA, memberA], p);
    if (jobs !== undefined) await deleteCollection(request, tenantA, jobs);
  });

  test('one per change, none for a move to a folder', async ({ request }) => {
    const { id } = await saveReport(request, tenantA, `${p} First`, count());
    await change(request, id, { displayName: `${p} Second` });
    await change(request, id, { definition: count('Jobs, counted') });
    await change(request, id, { displayName: `${p} Second` });
    const folder = await call(request, tenantA, 'POST', '/api/report-folders', { body: { data: { type: 'report-folders', attributes: { name: `${p}-put-away`.replaceAll('_', '-'), displayName: `${p} Put away` } } } });
    expect(folder.status, show(folder)).toBe(201);
    await change(request, id, {}, { folder: { data: { type: 'report-folders', id: resourceOf(folder).id } } });

    const kept = await versions(request, tenantA, id);
    expect(kept.map(({ attributes }) => [attributes.number, attributes.title, attributes.present])).toEqual([
      [3, `${p} Second`, true], [2, `${p} Second`, false], [1, `${p} First`, false],
    ]);
    // The list says who and when; what each said is read one at a time.
    expect(kept.every(({ attributes }) => attributes.definition === undefined && typeof attributes.savedAt === 'string')).toBe(true);
    const old = await call(request, tenantA, 'GET', `/api/report-versions/${kept.at(-1)?.id}`);
    expect(old.status, show(old)).toBe(200);
    expect(resourceOf(old).attributes).toMatchObject({ number: 1, title: `${p} First`, definition: count() });
    expect(metaOf(await list(request, tenantA, id))).toMatchObject({ page: { total: 3 } });
    // Whose versions has to be said, and nothing writes one.
    expect((await call(request, tenantA, 'GET', '/api/report-versions')).status).toBe(400);
    expect((await call(request, tenantA, 'POST', '/api/report-versions', { body: { data: { type: 'report-versions', attributes: {} } } })).status).toBe(405);
  });

  test("the owner's alone: an editor and an administrator get 404", async ({ request }) => {
    const member = need(memberA, WAITS.member);
    const own = await saveReport(request, tenantA, `${p} Shared`, count('Only for me'));
    await change(request, own.id, { definition: count() });
    await share(request, tenantA, own.id, { user: ['users', (await identityOf(request, member)).userId] }, { access: 'edit' });
    await opened(request, member, own.id);
    const old = (await versions(request, tenantA, own.id)).at(-1)?.id;
    const theirs = await saveReport(request, member, `${p} Theirs`, count());
    // The member may edit the one; the admin of the workspace manages the other.
    for (const [client, report] of [[member, own.id], [tenantA, theirs.id]] as const) {
      const refused = await list(request, client, report);
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([404, 'NOT_FOUND']);
      expect(show(refused)).not.toContain('Only for me');
    }
    const closed = await call(request, member, 'GET', `/api/report-versions/${old}`);
    expect(closed.status, show(closed)).toBe(404);
  });

  test('publishing leaves one', async ({ request }) => {
    const { id } = await saveReport(request, tenantA, `${p} For all`, count('Only for me'));
    await change(request, id, { definition: count() });
    for (const [dryRun, left] of [[true, 2], [false, 1]] as const) {
      const moved = await transfer(request, tenantA, id, 'workspace', { dryRun });
      expect(moved.status, show(moved)).toBe(201);
      expect(resourceOf(moved).attributes.removedVersions).toBe(1);
      const kept = await versions(request, tenantA, id);
      expect(kept).toHaveLength(left);
      expect(kept[0]?.attributes.present).toBe(true);
    }
  });

  test('what a new report begins with passes the check', async ({ request }) => {
    const all = await call(request, tenantA, 'GET', '/api/report-sources');
    expect(all.status, show(all)).toBe(200);
    const mine = resourcesOf(all).find(({ id }) => id === `${p}_jobs`);
    expect(mine?.attributes, show(all)).toMatchObject({ name: `${p}_jobs`, metrics: [] });
    const card = await call(request, tenantA, 'GET', `/api/report-sources/${p}_jobs`);
    const start = resourceOf(card).attributes.start as Json;
    expect(listOf(start.datasets)[0], show(card)).toMatchObject({ collection: `${p}_jobs`, values: [{ fn: 'count' }], rows: [{ field: 'doneOn', bucket: 'month' }] });
    const answer = await checked(request, start);
    expect(answer.valid, JSON.stringify(answer.problems)).toBe(true);
  });
});
