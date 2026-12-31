/**
 * P11.02 — who may open, change and give away a report (kn-dev spec
 * specs/p11/02-reports-and-sharing.md §6, K2, R4, R6, R9, R11–R18, R25). Sharing never shares data.
 * The owner is the admin and the reader MEMBER_TOKEN, a Standard User, or the other way round. The
 * whole matrix, org nodes and portal users included, is the DB test `authz_it::reports`; the callers
 * at an org node are acceptance/org-tree/tests/reports.spec.ts.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_deals` title, days INTEGER, secret INTEGER (HIDDEN from
 * the member); owner-scoped (createdBy): two by the admin (days 10 and 20), one by the member (30).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, gateOnRecordSlices, memberA, relatedIdOf, resourceOf, resourcesOf, show, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { definitionOf, table, type Json } from '../../support/reports';
import { codeOf, listed, opened, openReport, patchReport, postShare, ranLive, removeReports, saveReport, share, transfer, type Named } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

test.describe('P11.02 report sharing', forSlice('p11/02'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1102s');
  const deals = `${p}_deals`;
  let made: UserCollection | undefined;
  let grant: string | undefined;
  let hidden = '';
  let me = '';
  let myProfile = '';

  const reader = (): Client => need(memberA, WAITS.member);
  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const total = (members: Json = {}): Json => definitionOf([{ key: 'd', collection: deals, values: [{ key: 'n', fn: 'count' }, { key: 'days', fn: 'sum', field: 'days' }], ...members }]);
  const user = (id: string): Named => ({ user: ['users', id] });

  test.beforeAll(async ({ request }) => {
    if (memberA === null) return;
    test.setTimeout(300_000);
    const who = await identityOf(request, memberA);
    [me, myProfile] = [who.userId, who.profileId as string];
    made = await createNamedCollection(request, tenantA, deals, [
      { name: 'title', type: 'STRING' }, { name: 'days', type: 'INTEGER' }, { name: 'secret', type: 'INTEGER' },
    ], true, { canRead: true, canCreate: true });
    const owned = await call(request, tenantA, 'PATCH', `/api/collections/${made.id}`, {
      body: { data: { type: 'collections', id: made.id, attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } } },
    });
    expect(owned.status, show(owned)).toBe(200);
    grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), made, { canRead: true, canCreate: true }, transport(request, memberA));
    const hide = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
      type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: myProfile } }, fieldId: { data: { type: 'fields', id: made.fieldIds.secret } } },
    } } });
    expect(hide.status, show(hide)).toBe(201);
    hidden = resourceOf(hide).id;
    await createRecord(request, tenantA, deals, { title: 'a', days: 10, secret: 1 });
    await createRecord(request, tenantA, deals, { title: 'b', days: 20, secret: 2 });
    await createRecord(request, memberA, deals, { title: 'c', days: 30 });
    await eventually('the member no longer reads the hidden field', async () => {
      const list = await call(request, reader(), 'GET', `/api/${deals}?page[size]=1`);
      return list.status === 200 && !list.text.includes('"secret"');
    });
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, memberA === null ? [tenantA] : [tenantA, memberA], p);
    if (hidden !== '') await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (made !== undefined) await deleteCollection(request, tenantA, made);
  });

  test('two readers get their own totals', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Totals`, total());
    await share(request, tenantA, report.id, user(me));
    expect(table((await ranLive(request, tenantA, report.id))[0])).toEqual(['total | 3 60']);
    expect(table((await ranLive(request, reader(), report.id))[0]), 'only the records they can open').toEqual(['total | 1 30']);
  });

  test('visibility follows owner and shares', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Visibility`, total());
    const visibility = async (client: Client): Promise<unknown> => (await opened(request, client, report.id)).attributes.visibility;
    expect(await visibility(tenantA)).toBe('private');
    const row = await share(request, tenantA, report.id, user(me));
    expect([await visibility(tenantA), await visibility(reader())]).toEqual(['shared', 'shared']);
    expect((await call(request, tenantA, 'DELETE', `/api/report-shares/${row}`)).status).toBe(204);
    expect(await visibility(tenantA)).toBe('private');
    expect((await openReport(request, reader(), report.id)).status).toBe(404);
    expect((await transfer(request, tenantA, report.id, 'workspace')).status).toBe(201);
    expect([await visibility(tenantA), await visibility(reader())]).toEqual(['workspace', 'workspace']);
  });

  test('only the owner shares and sees shares', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Shares`, total());
    const editable = await share(request, tenantA, report.id, user(me), { access: 'edit' });
    const path = `/api/report-shares?filter[report][eq]=${report.id}`;
    const own = await call(request, tenantA, 'GET', path);
    expect(own.status, show(own)).toBe(200);
    const [row] = resourcesOf(own);
    expect(row.attributes).toMatchObject({ access: 'edit', includeBelow: false });
    expect(String(row.attributes.granteeEmail)).toContain('@');
    // The one it is shared with, who may even change it, sees no list and adds nobody.
    expect(resourcesOf(await call(request, reader(), 'GET', path))).toEqual([]);
    expect((await call(request, reader(), 'GET', `/api/report-shares/${editable}`)).status).toBe(404);
    const onward = await postShare(request, reader(), report.id, { profile: ['profiles', myProfile] });
    expect(onward.status, show(onward)).toBe(403);
    // One share for each person; `open` in place of `edit` is a change of it.
    expect((await postShare(request, tenantA, report.id, user(me))).status).toBe(409);
    const lowered = await call(request, tenantA, 'PATCH', `/api/report-shares/${editable}`, { body: { data: { type: 'report-shares', id: editable, attributes: { access: 'open' } } } });
    expect(lowered.status, show(lowered)).toBe(200);
    expect((await patchReport(request, reader(), report.id, { displayName: `${p} Taken` })).status).toBe(403);
    expect((await postShare(request, tenantA, report.id, {})).status, 'somebody must be named').toBe(400);
  });

  test('an editor changes it, and cannot delete it', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Edited`, total());
    await share(request, tenantA, report.id, user(me), { access: 'edit' });
    const changed = await patchReport(request, reader(), report.id, { displayName: `${p} Edited well`, definition: total({ title: 'All' }) });
    expect(changed.status, show(changed)).toBe(200);
    expect((await opened(request, tenantA, report.id)).attributes.displayName).toBe(`${p} Edited well`);
    expect((await patchReport(request, reader(), report.id, { name: `${p}-mine-now` })).status, 'its name is its owner\'s').toBe(403);
    expect((await call(request, reader(), 'DELETE', `/api/reports/${report.id}`)).status).toBe(403);
  });

  test('an editor cannot touch what they cannot see', async ({ request }) => {
    const definition = total({ filter: { all: [{ field: 'secret', op: 'gt', value: 1 }] } });
    const report = await saveReport(request, tenantA, `${p} Secretive`, definition);
    await share(request, tenantA, report.id, user(me), { access: 'edit' });
    const refused = await patchReport(request, reader(), report.id, { definition: total() });
    expect([refused.status, codeOf(refused)], show(refused)).toEqual([409, 'REPORT_USES_HIDDEN_FIELDS']);
    expect(refused.text).not.toContain('secret');
    const renamed = await patchReport(request, reader(), report.id, { description: 'Still mine to describe' });
    expect(renamed.status, show(renamed)).toBe(200);
  });

  test('a hidden field withholds the definition', async ({ request }) => {
    const plain = await saveReport(request, tenantA, `${p} Plain`, total());
    const secretive = await saveReport(request, tenantA, `${p} Hidden`, definitionOf([
      { key: 'd', title: 'Deals', collection: deals, values: [{ key: 'n', fn: 'count' }, { key: 'secrets', label: 'Secret days', fn: 'sum', field: 'secret' }] },
    ]));
    for (const { id } of [plain, secretive]) await share(request, tenantA, id, user(me));
    expect((await opened(request, reader(), plain.id)).attributes.definition).toMatchObject({ schemaVersion: 1 });
    const reply = await openReport(request, reader(), secretive.id);
    const { attributes } = resourceOf(reply);
    expect(attributes.definition).toBeNull();
    expect((reply.body.data as Json).meta).toMatchObject({ definitionWithheld: true });
    expect(attributes.page, 'the page says what they can see').toBeTruthy();
    expect(reply.text).not.toContain('secret');
    expect(reply.text).not.toContain('Secret days');
    // Its owner always has it.
    expect(JSON.stringify((await opened(request, tenantA, secretive.id)).attributes.definition)).toContain('secret');
  });

  test('an admin does not see private reports', async ({ request }) => {
    const theirs = await saveReport(request, reader(), `${p} Their own`, definitionOf([{ key: 'd', collection: deals, values: [{ key: 'n', fn: 'count' }] }]));
    expect((await openReport(request, tenantA, theirs.id)).status).toBe(404);
    expect(await listed(request, tenantA, `${p} Their own`)).toEqual([]);
    expect((await call(request, tenantA, 'DELETE', `/api/reports/${theirs.id}`)).status).toBe(404);
    const versions = await call(request, tenantA, 'GET', `/api/reports/${theirs.id}/_history`);
    expect(versions.text).not.toContain('Their own');
  });

  test('registrations have no definition', async ({ request }) => {
    const theirs = await saveReport(request, reader(), `${p} Registered`, total(), { description: 'nobody else reads this' });
    const found: Json[] = [];
    for (let page = 1; page <= 50 && found.length === 0; page += 1) {
      const reply = await call(request, tenantA, 'GET', `/api/admin/report-registrations?page[number]=${page}&page[size]=200`);
      expect(reply.status, show(reply)).toBe(200);
      expect(reply.text).not.toContain('schemaVersion');
      expect(reply.text).not.toContain('nobody else reads this');
      const rows = resourcesOf(reply);
      found.push(...rows.filter((row) => row.id === theirs.id).map((row) => row.attributes));
      if (rows.length === 0) break;
    }
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ visibility: 'private' });
    expect((await call(request, reader(), 'GET', '/api/admin/report-registrations')).status).toBe(403);
  });

  test('the root node is refused', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Rooted`, total());
    // The admin works at the root node.
    const root = relatedIdOf(resourceOf(await call(request, tenantA, 'GET', '/api/me')), 'orgNode') as string;
    for (const includeBelow of [false, true]) {
      const reply = await postShare(request, tenantA, report.id, { orgNode: ['org-nodes', root] }, { includeBelow });
      expect([reply.status, codeOf(reply)], show(reply)).toEqual([400, 'reportShareEveryone']);
    }
  });

  test('publish, take back, hand over', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Handed`, total());
    await share(request, tenantA, report.id, user(me));
    const dry = await transfer(request, tenantA, report.id, 'workspace', { dryRun: true });
    expect(dry.status, show(dry)).toBe(201);
    expect(resourceOf(dry).attributes).toMatchObject({ dryRun: true, removedShares: 1 });
    expect((await opened(request, tenantA, report.id)).attributes.visibility, 'it changed nothing').toBe('shared');
    // The member may not publish, nor take what is not theirs.
    expect((await transfer(request, reader(), report.id, 'workspace')).status).toBe(403);
    expect((await transfer(request, reader(), report.id, 'self')).status).toBe(403);
    expect((await transfer(request, tenantA, report.id, 'workspace')).status).toBe(201);
    expect((await opened(request, reader(), report.id)).attributes.ownerName ?? null).toBeNull();
    expect((await patchReport(request, reader(), report.id, { displayName: 'x' })).status).toBe(403);
    const none = await postShare(request, tenantA, report.id, user(me));
    expect([none.status, codeOf(none)], show(none)).toEqual([409, 'REPORT_IS_WORKSPACE']);
    // Out of the workspace again, and to a colleague.
    expect((await transfer(request, tenantA, report.id, 'self')).status).toBe(201);
    expect((await openReport(request, reader(), report.id)).status).toBe(404);
    const over = await transfer(request, tenantA, report.id, 'user', {}, user(me));
    expect(over.status, show(over)).toBe(201);
    expect((await openReport(request, tenantA, report.id)).status, 'it is the member\'s now').toBe(404);
    expect((await patchReport(request, reader(), report.id, { displayName: `${p} Received` })).status).toBe(200);
  });

  test('a workspace report exports with no user id', async ({ request }) => {
    const [mine, ours] = [await saveReport(request, tenantA, `${p} Export mine`, total()), await saveReport(request, tenantA, `${p} Export ours`, total())];
    expect((await transfer(request, tenantA, ours.id, 'workspace')).status).toBe(201);
    const exported = await call(request, tenantA, 'POST', '/api/admin/config/exports', { body: { data: { type: 'config-exports', attributes: {} } } });
    expect(exported.status, show(exported)).toBe(200);
    const files = (resourceOf(exported).attributes as { files: Array<{ path: string; content: string }> }).files;
    const reports = files.filter((file) => file.path.includes('report'));
    expect(reports.filter((file) => file.content.includes(`${p} Export mine`)), 'an owned report is not configuration').toEqual([]);
    const [file] = reports.filter((entry) => entry.content.includes(`${p} Export ours`));
    expect(file, 'a workspace report is').toBeDefined();
    expect(file.content).not.toContain(resourceOf(await call(request, tenantA, 'GET', '/api/me')).id);
    expect(file.content).not.toMatch(/owner|usr_/i);
    expect((await call(request, tenantA, 'DELETE', `/api/reports/${mine.id}`)).status).toBe(204);
  });

  test('find people', async ({ request }) => {
    const { email } = resourceOf(await call(request, reader(), 'GET', '/api/me')).attributes as { email: string };
    const found = await call(request, tenantA, 'GET', `/api/report-grantees?filter[q]=${encodeURIComponent(email)}`);
    expect(found.status, show(found)).toBe(200);
    expect(resourcesOf(found).map((row) => row.id)).toContain(me);
    expect(resourcesOf(found).length).toBeLessThanOrEqual(20);
    expect((await call(request, tenantA, 'GET', '/api/report-grantees?filter[q]=a')).status).toBe(400);
    // The member finds a colleague here, and still has no list of users.
    expect((await call(request, reader(), 'GET', `/api/report-grantees?filter[q]=${encodeURIComponent(email.slice(0, 2))}`)).status).toBe(200);
  });
});
