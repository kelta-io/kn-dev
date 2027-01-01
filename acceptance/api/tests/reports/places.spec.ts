/**
 * P11.07 — reports on other pages, as the API has them (kn-dev spec specs/p11/07-everywhere.md §6:
 * R2, R5, R7, R26, R28). What the pages draw is acceptance/ui-runtime's `report-places.spec.ts`. Whose
 * kept figures are whose, in full, is the DB test `authz_it::reports::reuse`.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_sites` name; `<p>_jobs` title, site (to a site),
 * secret (to a site, HIDDEN from the member). The member reads both.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, gateOnRecordSlices, memberA, resourceOf, resourcesOf, show, targetOf, tenantA, uniqueName, type ApiResult, type Client, type Resource, type UserCollection } from '../../support/records';
import { remember, setTenantSetting } from '../../support/report-ai';
import { definitionOf, type Json } from '../../support/reports';
import { codeOf, opened, patchReport, postRun, removeReports, saveReport, share, transfer } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

const REUSE = 'reports.reuse.max-seconds';

test.describe('P11.07 reports in other places', forSlice('p11/07'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1107');
  const [sites, jobs] = [`${p}_sites`, `${p}_jobs`];
  const made: UserCollection[] = [];
  const grants: Awaited<ReturnType<typeof grantOwnedRecordAccess>>[] = [];
  const views: string[] = [];
  let hidden = '';
  let me = '';
  let restore: (request: APIRequestContext) => Promise<void> = async () => undefined;

  const reader = (): Client => need(memberA, WAITS.member);
  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const ofJobs = (by: string): Json => definitionOf(
    [{ key: 'd', title: 'Jobs', collection: jobs, values: [{ key: 'n', fn: 'count' }], filter: { all: [{ field: by, op: 'eq', value: { param: 'site' } }] } }],
    [{ key: 'site', label: 'Site', type: 'reference', collection: sites }],
  );
  const count = (): Json => definitionOf([{ key: 'd', title: 'Jobs', collection: jobs, values: [{ key: 'n', fn: 'count' }] }]);

  test.beforeAll(async ({ request }) => {
    if (memberA === null) return;
    test.setTimeout(300_000);
    const who = await identityOf(request, memberA);
    me = who.userId;
    restore = await remember(request, tenantA, [REUSE]);
    made.push(await createNamedCollection(request, tenantA, sites, [{ name: 'name', type: 'STRING' }], true, { canRead: true }));
    made.push(await createNamedCollection(request, tenantA, jobs, [
      { name: 'title', type: 'STRING' }, { name: 'site', type: 'LOOKUP', relationshipName: 'Site', relationships: targetOf(made[0]?.id ?? '') },
      { name: 'secret', type: 'LOOKUP', relationshipName: 'Secret', relationships: targetOf(made[0]?.id ?? '') },
    ], true, { canRead: true }));
    for (const collection of made) grants.push(await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), collection, { canRead: true }, transport(request, memberA)));
    const hide = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
      type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: who.profileId } }, fieldId: { data: { type: 'fields', id: made[1].fieldIds.secret } } },
    } } });
    expect(hide.status, show(hide)).toBe(201);
    hidden = resourceOf(hide).id;
    await createRecord(request, tenantA, jobs, { title: 'a' });
  });

  test.afterAll(async ({ request }) => {
    await restore(request);
    for (const id of views) await call(request, tenantA, 'DELETE', `/api/ui-views/${id}`);
    await removeReports(request, memberA === null ? [tenantA] : [tenantA, memberA], p);
    if (hidden !== '') await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
    for (const grant of grants) if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    for (const collection of made.reverse()) await deleteCollection(request, tenantA, collection);
  });

  const found = async (request: APIRequestContext, client: Client, query: string): Promise<Resource[]> => {
    const reply = await call(request, client, 'GET', `/api/reports?${query}&page[size]=100`);
    expect(reply.status, show(reply)).toBe(200);
    return resourcesOf(reply);
  };
  const workspace = async (request: APIRequestContext, name: string, definition: Json): Promise<Resource> => {
    const report = await saveReport(request, tenantA, `${p} ${name}`, definition);
    const published = await transfer(request, tenantA, report.id, 'workspace');
    expect(published.status, show(published)).toBe(201);
    return opened(request, tenantA, report.id);
  };
  const live = (request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<ApiResult> =>
    postRun(request, client, report, { maxAgeSeconds: 300, ...attributes });

  test('forCollection, a hidden field or collection does not count, the column is not served', async ({ request }) => {
    const about = await saveReport(request, tenantA, `${p} About a site`, ofJobs('site'));
    const secretive = await saveReport(request, tenantA, `${p} About a secret`, ofJobs('secret'));
    const plain = await saveReport(request, tenantA, `${p} Plain`, count());
    const user = { user: ['users', me] as const };
    for (const { id } of [about, secretive, plain]) await share(request, tenantA, id, user);
    const of = async (client: Client): Promise<string[]> =>
      (await found(request, client, `filter[forCollection]=${sites}`)).map(({ id }) => id).sort();
    expect(await of(tenantA)).toEqual([about.id, secretive.id].sort());
    expect(await of(reader()), 'one they can name no record for').toEqual([about.id]);
    const [row] = await found(request, tenantA, `filter[forCollection]=${sites}&filter[name][eq]=${String(about.attributes.name)}`);
    expect(row.attributes.forParameter).toBe('site');
    for (const attributes of [row.attributes, (await opened(request, tenantA, about.id)).attributes]) {
      expect(Object.keys(attributes).map((key) => key.toLowerCase()).filter((key) => key.includes('parametercollections'))).toEqual([]);
    }
    // A collection that is not there, or not theirs to read, answers alike.
    expect(await found(request, reader(), 'filter[forCollection]=no_such_thing')).toEqual([]);
    const both = await call(request, tenantA, 'GET', `/api/reports?sort=parameterCollections`);
    expect(both.status, show(both)).toBe(400);
  });

  test('q finds by title and description, whatever the case', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Quarterly`, count(), { description: 'All the Roofs we mended' });
    const named = async (client: Client, text: string): Promise<string[]> =>
      (await found(request, client, `filter[q]=${encodeURIComponent(text)}`)).map(({ id }) => id);
    expect(await named(tenantA, `${p} QUARTER`)).toEqual([report.id]);
    expect(await named(tenantA, 'the roofs WE')).toContain(report.id);
    expect(await named(tenantA, 'q'), 'too short to ask').toEqual([]);
    expect(await named(tenantA, '%_%'), 'no pattern of its own').toEqual([]);
    expect(await named(reader(), `${p} quarter`), "another person's private title").toEqual([]);
  });

  test('a private report is refused in a view, one in use cannot go, be renamed or be taken back', async ({ request }) => {
    const mine = await saveReport(request, tenantA, `${p} Private`, count());
    const ours = await workspace(request, 'Placed', ofJobs('site'));
    const view = (report: unknown, parameters: Json = {}): Json => ({
      schemaVersion: 1, state: {}, actions: {}, sources: {},
      nodes: [{ kind: 'component', id: 'jobs', type: 'kn.report', componentVersion: '1.0.0', props: { report, parameters }, slots: {}, events: {} }],
    });
    const save = (definition: Json, published = true): Promise<ApiResult> => call(request, tenantA, 'POST', '/api/ui-views', { body: { data: { type: 'ui-views', attributes: {
      name: `acc.${uniqueName('p1107-view').replace(/_/g, '-')}`, displayName: 'Acc report view', active: true, published, requiredPermission: null, definition,
    } } } });
    for (const [definition, code] of [
      [view(mine.attributes.name), 'VIEW_SOURCE_UNRESOLVED'],
      [view(ours.attributes.name, { nowhere: 1 }), 'VIEW_PROP_INVALID'],
    ] as const) {
      const refused = await save(definition);
      expect(refused.status, show(refused)).toBe(422);
      expect(refused.text).toContain(code);
    }
    // A draft may name what is not there yet.
    const draft = await save(view('not-made-yet'), false);
    expect(draft.status, show(draft)).toBe(201);
    views.push(resourceOf(draft).id);
    const placed = await save(view(ours.attributes.name, { site: { $route: 'id' } }));
    expect(placed.status, show(placed)).toBe(201);
    views.push(resourceOf(placed).id);

    await eventually('the page holds the report', async () => (await patchReport(request, tenantA, ours.id, { name: `${p.replace(/_/g, '-')}-other` })).status === 409);
    for (const reply of [
      await patchReport(request, tenantA, ours.id, { name: `${p.replace(/_/g, '-')}-other` }),
      await call(request, tenantA, 'DELETE', `/api/reports/${ours.id}`),
      await transfer(request, tenantA, ours.id, 'self'),
    ]) expect([reply.status, codeOf(reply)], show(reply)).toEqual([409, 'IN_USE']);
    // Its title is nobody's reference.
    expect((await patchReport(request, tenantA, ours.id, { displayName: `${p} Placed well` })).status).toBe(200);
  });

  test('reuse', async ({ request }) => {
    const report = await workspace(request, 'Reused', count());
    const first = await live(request, tenantA, report.id);
    expect(first.status, show(first)).toBe(201);
    const again = await live(request, tenantA, report.id);
    expect([again.status, resourceOf(again).id], show(again)).toEqual([200, resourceOf(first).id]);
    expect(again.body.included).toEqual(first.body.included);
    expect(again.headers['cache-control']).toBe('no-store');
    expect((await live(request, reader(), report.id)).status, 'figures are one person\'s').toBe(201);
    expect((await live(request, tenantA, report.id, { timeZone: 'Asia/Tokyo' })).status).toBe(201);
    expect((await postRun(request, tenantA, report.id)).status, 'who does not ask gets new ones').toBe(201);
    expect((await live(request, tenantA, report.id, { mode: 'background' })).status).toBe(400);
    // A change of the report is another report.
    expect((await patchReport(request, tenantA, report.id, { definition: definitionOf([{ key: 'd', title: 'All jobs', collection: jobs, values: [{ key: 'n', fn: 'count' }] }]) })).status).toBe(200);
    expect((await live(request, tenantA, report.id)).status).toBe(201);
  });

  test('a tenant lowers, never raises', async ({ request }) => {
    const report = await workspace(request, 'Lowered', count());
    await setTenantSetting(request, tenantA, REUSE, 0);
    await eventually('nothing is reused', async () => {
      await live(request, tenantA, report.id);
      return (await live(request, tenantA, report.id)).status === 201;
    });
    // The platform's fifteen minutes are the most.
    const raised = await call(request, tenantA, 'GET', `/api/admin/setting-values?filter[key]=${REUSE}&filter[scope]=tenant`);
    const row = resourcesOf(raised).find(({ attributes }) => attributes.key === REUSE);
    const refused = await call(request, tenantA, 'PATCH', `/api/admin/setting-values/${row?.id}`, { body: { data: { type: 'setting-values', id: row?.id, attributes: { value: 901 } } } });
    expect([refused.status, codeOf(refused)], show(refused)).toEqual([400, 'maxValue']);
  });

  test('usage, by permission', async ({ request }) => {
    const report = await workspace(request, 'Costly', count());
    for (const client of [tenantA, reader()]) expect((await postRun(request, client, report.id)).status).toBe(201);
    const path = '/api/admin/report-usage';
    const reply = await call(request, tenantA, 'GET', `${path}?filter[days]=30&page[size]=200`);
    expect(reply.status, show(reply)).toBe(200);
    const row = resourcesOf(reply).find(({ id }) => id === report.id);
    expect(row?.attributes, show(reply)).toMatchObject({ displayName: `${p} Costly`, runs: 2, people: null, failures: 0 });
    expect(Number(row?.attributes.longestMs)).toBeGreaterThanOrEqual(Number(row?.attributes.medianMs));
    expect(reply.text, 'nobody who ran one').not.toContain(me);
    expect((await call(request, reader(), 'GET', path)).status).toBe(403);
    expect((await call(request, tenantA, 'GET', `${path}?filter[days]=365`)).status).toBe(400);
  });
});
