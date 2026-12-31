/**
 * P11.02 — reports: save, find and put away (kn-dev spec specs/p11/02-reports-and-sharing.md §6, K1,
 * R1, R2, R5, R11, R19). Sharing is sharing.spec.ts, running runs.spec.ts and drill.spec.ts. The
 * reports of this file read the system collection `users` through none: their one collection is
 * `<p>_jobs` (title STRING, days INTEGER; three records), read by the admin and the member.
 */
import { expect, test } from '@playwright/test';

import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, memberA, metaOf, relatedIdOf, resourceOf, show, tenantA, uniqueName, type UserCollection } from '../../support/records';
import { definitionOf, type Json } from '../../support/reports';
import { codeOf, listed, openReport, patchReport, postReport, removeReports, saveReport } from '../../support/saved-reports';
import { forSlice } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

test.describe('P11.02 saved reports', forSlice('p11/02'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1102r');
  let jobs: UserCollection | undefined;
  const count = (): Json => definitionOf([{ key: 'jobs', collection: `${p}_jobs`, values: [{ key: 'n', fn: 'count' }] }]);

  test.beforeAll(async ({ request }) => {
    jobs = await createNamedCollection(request, tenantA, `${p}_jobs`, [{ name: 'title', type: 'STRING' }, { name: 'days', type: 'INTEGER' }], true, { canRead: true });
    await createRecord(request, tenantA, `${p}_jobs`, { title: 'one', days: 1 });
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, memberA === null ? [tenantA] : [tenantA, memberA], p);
    if (jobs !== undefined) await deleteCollection(request, tenantA, jobs);
  });

  test('create, rename, folder, delete', async ({ request }) => {
    const made = await saveReport(request, tenantA, `${p} Open jobs`, count(), { description: 'How many jobs are open' });
    expect(made.id).toMatch(/^rpt_/);
    expect(made.attributes).toMatchObject({ visibility: 'private', description: 'How many jobs are open' });
    expect(relatedIdOf(made, 'ownerId')).toBe((await identityOf(request, tenantA)).userId);
    const folder = await call(request, tenantA, 'POST', '/api/report-folders', { body: { data: { type: 'report-folders', attributes: { name: `${p}-operations`.replaceAll('_', '-'), displayName: `${p} Operations` } } } });
    expect(folder.status, show(folder)).toBe(201);
    const folderId = resourceOf(folder).id;
    const changed = await patchReport(request, tenantA, made.id, { displayName: `${p} All jobs` }, { folder: { data: { type: 'report-folders', id: folderId } } });
    expect(changed.status, show(changed)).toBe(200);
    expect(resourceOf(changed).attributes.displayName).toBe(`${p} All jobs`);
    expect(await listed(request, tenantA, p, `&filter[folder][eq]=${folderId}`)).toEqual([made.id]);
    // The folder goes and the report stays.
    expect((await call(request, tenantA, 'DELETE', `/api/report-folders/${folderId}`)).status).toBe(204);
    const after = resourceOf(await openReport(request, tenantA, made.id));
    expect(relatedIdOf(after, 'folder') ?? null).toBeNull();
    expect((await call(request, tenantA, 'DELETE', `/api/reports/${made.id}`)).status).toBe(204);
    expect((await openReport(request, tenantA, made.id)).status).toBe(404);
  });

  test('a report has the owner who made it', async ({ request }) => {
    const named = await call(request, tenantA, 'POST', '/api/reports', { body: { data: {
      type: 'reports', attributes: { displayName: `${p} Not mine`, definition: count() },
      relationships: { ownerId: { data: { type: 'users', id: (await identityOf(request, tenantA)).userId } } },
    } } });
    expect(named.status, show(named)).toBe(400);
    expect(JSON.stringify(errorsOf(named))).toContain('immutable');
  });

  test('names are unique per owner', async ({ request }) => {
    const member = need(memberA, WAITS.member);
    const first = await saveReport(request, tenantA, `${p} Same`, count(), { name: `${p}-same` });
    const taken = await postReport(request, tenantA, `${p} Same again`, count(), { name: `${p}-same` });
    expect(taken.status, show(taken)).toBe(409);
    // One made from the title is never taken, and another person's names are their own.
    const [second, third] = [await saveReport(request, tenantA, `${p} Titled`, count()), await saveReport(request, tenantA, `${p} Titled`, count())];
    expect(second.attributes.name).not.toBe(third.attributes.name);
    const theirs = await saveReport(request, member, `${p} Same`, count(), { name: `${p}-same` });
    expect(theirs.attributes.name).toBe(first.attributes.name);
  });

  test('an invalid definition is refused', async ({ request }) => {
    const wrong = definitionOf([{ key: 'jobs', collection: `${p}_jobs`, values: [{ key: 'n', fn: 'sum', field: 'title' }] }]);
    const refused = await postReport(request, tenantA, `${p} Wrong`, wrong);
    expect(refused.status, show(refused)).toBe(422);
    const [error] = errorsOf(refused);
    expect(error).toMatchObject({ code: 'REPORT_INVALID', meta: { problem: 'REPORT_FUNCTION_TYPE' } });
    expect(JSON.stringify(error)).toContain('/data/attributes/definition/datasets/0/values/0');
    // A name nobody has is a warning: a field can go after a report was saved, too.
    const loose = await postReport(request, tenantA, `${p} Loose`, definitionOf([
      { key: 'jobs', collection: `${p}_jobs`, rows: [{ key: 'x', field: 'nothing' }], values: [{ key: 'n', fn: 'count' }] },
    ]));
    expect(loose.status, show(loose)).toBe(201);
    expect(JSON.stringify(metaOf(loose).warnings)).toContain('REPORT_FIELD_UNAVAILABLE');
  });

  test('a folder grants nothing', async ({ request }) => {
    const member = need(memberA, WAITS.member);
    const folder = await call(request, tenantA, 'POST', '/api/report-folders', { body: { data: { type: 'report-folders', attributes: { name: `${p}-private-things`.replaceAll('_', '-'), displayName: `${p} Private things` } } } });
    expect(folder.status, show(folder)).toBe(201);
    const folderId = resourceOf(folder).id;
    const mine = await saveReport(request, tenantA, `${p} Put away`, count());
    expect((await patchReport(request, tenantA, mine.id, {}, { folder: { data: { type: 'report-folders', id: folderId } } })).status).toBe(200);
    expect((await call(request, member, 'GET', `/api/report-folders/${folderId}`)).status, 'every member reads folders').toBe(200);
    expect(await listed(request, member, p, `&filter[folder][eq]=${folderId}`)).toEqual([]);
    expect((await openReport(request, member, mine.id)).status).toBe(404);
    const theirs = await call(request, member, 'POST', '/api/report-folders', { body: { data: { type: 'report-folders', attributes: { displayName: `${p} Mine` } } } });
    expect(theirs.status, show(theirs)).toBe(403);
  });

  test('mine, shared, everyone', async ({ request }) => {
    const member = need(memberA, WAITS.member);
    const [admin, me] = [(await identityOf(request, tenantA)).userId, (await identityOf(request, member)).userId];
    const text = `${p} Tabs`;
    const mine = await saveReport(request, member, `${text} mine`, count());
    const shared = await saveReport(request, tenantA, `${text} shared`, count());
    const ours = await saveReport(request, tenantA, `${text} ours`, count());
    const post = (type: string, attributes: Json, relationships: Json) => call(request, tenantA, 'POST', `/api/${type}`, { body: { data: { type, attributes, relationships } } });
    const about = (id: string) => ({ report: { data: { type: 'reports', id } } });
    expect((await post('report-shares', {}, { ...about(shared.id), user: { data: { type: 'users', id: me } } })).status).toBe(201);
    expect((await post('report-transfers', { to: 'workspace' }, about(ours.id))).status).toBe(201);
    await saveReport(request, tenantA, `${text} hidden`, count());
    expect((await listed(request, member, text)).sort()).toEqual([mine.id, ours.id, shared.id].sort());
    expect(await listed(request, member, text, `&filter[ownerId][eq]=${me}`)).toEqual([mine.id]);
    expect(await listed(request, member, text, '&filter[ownerId][isnull]=true')).toEqual([ours.id]);
    expect(await listed(request, member, text, `&filter[ownerId][neq]=${me}`)).toEqual([shared.id]);
    // Naming someone finds only what is shared with the caller.
    expect(await listed(request, member, text, `&filter[ownerId][eq]=${admin}`)).toEqual([shared.id]);
    // A list never says what is in one, and cannot be asked.
    const one = await call(request, member, 'GET', `/api/reports?filter[displayName][contains]=${encodeURIComponent(text)}`);
    expect(one.text).not.toContain('schemaVersion');
    const guess = await call(request, member, 'GET', '/api/reports?filter[definition][contains]=salary');
    expect(guess.status, show(guess)).toBeGreaterThanOrEqual(400);
    expect(codeOf(guess)).not.toBeUndefined();
  });
});
