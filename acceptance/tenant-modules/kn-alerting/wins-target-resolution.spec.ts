/** P6/13 against the audited kn-alerting 0.3.0 image. The current gate remains on 0.2.3.
 * Activate only after the module release, pin and consent review have landed together.
 */
import type { APIRequestContext } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { wire } from '../../support/wire';
import { admin, anonymous, call, create, expectError, platformAdmin, resourceOf, show, tenantB, uniqueName, type ApiResult, type Client } from '../support/api';
import { ALERTS, TARGETS, WATCHES, MEMBER_GRANTS, READ, admitted, alertingUnavailable, callWithHeaders, deactivate, dropRow, install, listed, newTarget, newWatch, patchRecord, postTarget, postWatch, profileWith, proxyAlerting, putSettings, registerVersion, relatedId, uninstallQuietly, userOn, awaitActive, watchCap, type Caller } from '../support/alerting';
import { forSlice } from '../support/slices';
import { test, expect } from '../support/test';

const WINS = 'kn_alerting_wins';
const CATALOG = 'kn_alerting_target_catalog';
const PREFIX = '/modules/kn-alerting';
const WIN = 'KN_ALERTING__WIN';
const RESOLVE = 'KN_ALERTING__RESOLVE_TARGET';
const SOURCE = 'acc-p613';
const CLAIMED_AT = '2026-12-01T01:02:03Z';
const document = (type: string, attributes: Record<string, unknown>, relationships?: Record<string, unknown>) => ({ data: { type, attributes, ...(relationships === undefined ? {} : { relationships }) } });
const reference = (type: string, id: string) => ({ data: { type, id } });
const keyQuery = (source: string, externalId: string) => `source=${encodeURIComponent(source)}&externalId=${encodeURIComponent(externalId)}`;
const recordQuery = (source: string, externalId: string) => `filter[source]=${encodeURIComponent(source)}&filter[externalId]=${encodeURIComponent(externalId)}`;
const missingLike = (id: string) => id.includes('_') ? wire(id.split('_')[0], randomUUID()) : randomUUID();

function win(request: APIRequestContext, client: Client, attributes: Record<string, unknown>, relationships?: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', `${PREFIX}/wins`, document('wins', attributes, relationships));
}
function resolve(request: APIRequestContext, client: Client, source: string, externalId: string, extra: Record<string, unknown> = {}): Promise<ApiResult> {
  return call(request, client, 'POST', `${PREFIX}/target-resolutions`, document('target-resolutions', { source, externalId, ...extra }));
}
function publish(request: APIRequestContext, client: Client, id: string, isPublic: boolean, showFirstName = false, etag?: string): Promise<ApiResult> {
  const path = `${PREFIX}/wins/${id}/publications`;
  const body = document('wins', { isPublic, showFirstName });
  return etag === undefined ? call(request, client, 'PATCH', path, body) : callWithHeaders(request, client, 'PATCH', path, body, { 'If-Match': etag });
}
function publicItems(result: ApiResult): Record<string, unknown>[] {
  expect(result.status, show(result)).toBe(200);
  expect(result.headers['cache-control']).toContain('no-store');
  const resource = resourceOf(result);
  expect(resource.type).toBe('recent-wins');
  expect(resource.id).toBe('recent');
  expect(Object.keys(resource.attributes)).toEqual(['items']);
  expect(Array.isArray(resource.attributes.items)).toBe(true);
  return resource.attributes.items as Record<string, unknown>[];
}

test.describe('kn-alerting: wins and target resolution (spec p6/13)', forSlice('p6/13'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(process.env.KN_ALERTING_P6_13 !== '1', 'enable with the reviewed 0.3.0 module pin and gate update');
  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let installId: string | null = null;
  let memberA: Caller;
  let memberB: Caller;
  let staff: Caller;
  let restricted: Caller;
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = alertingUnavailable(platformAdmin);
    // With explicit activation, absence of the expected fixtures is a failure, not a skip.
    expect(why, why ?? '').toBeNull();
    context = await playwright.request.newContext();
    versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
    const registered = await call(context, platformAdmin as Client, 'GET', `/api/admin/module-versions/${versionId}`);
    expect(registered.status, show(registered)).toBe(200);
    expect(resourceOf(registered).attributes.version).toBe('0.3.0');
    installId = await install(context, admin, versionId);
    const profile = await profileWith(context, { ...MEMBER_GRANTS, [WINS]: READ }, [WIN, RESOLVE]);
    const staffProfile = await profileWith(context, { [WINS]: READ }, ['VIEW_ALL_DATA']);
    const restrictedProfile = await profileWith(context, { [TARGETS]: READ });
    memberA = await userOn(context, profile, 'PORTAL', 'wins member A', 'Avery'); users.push(memberA.userId);
    memberB = await userOn(context, profile, 'PORTAL', 'wins member B', 'Rowan'); users.push(memberB.userId);
    staff = await userOn(context, staffProfile, 'INTERNAL', 'wins staff'); users.push(staff.userId);
    restricted = await userOn(context, restrictedProfile, 'PORTAL', 'no module permission'); users.push(restricted.userId);
    for (const user of [memberA, memberB, staff]) await admitted(context, user.client, `/api/${WINS}?page[size]=1`);
    await admitted(context, restricted.client, `/api/${TARGETS}?page[size]=1`);
  });
  test.afterAll(async () => {
    if (context === null) return;
    for (const id of users) await deactivate(context, id);
    await uninstallQuietly(context, admin, installId, true);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });
  async function settings(request: APIRequestContext, values: Record<string, unknown>) {
    expect(installId).not.toBeNull();
    await putSettings(request, installId as string, values);
  }
  async function makeWin(request: APIRequestContext, attributes: Record<string, unknown>, relationships?: Record<string, unknown>, caller = memberA.client): Promise<string> {
    const made = await win(request, caller, attributes, relationships);
    expect(made.status, show(made)).toBe(201);
    expect(resourceOf(made).type).toBe('wins');
    return resourceOf(made).id;
  }
  async function catalog(request: APIRequestContext, externalId: string, eligible: boolean, source = SOURCE) {
    const made = await create(request, admin, `/api/${CATALOG}`, CATALOG, { source, externalId, name: 'Trusted catalog label', category: 'acceptance', eligible });
    expect(made.status, show(made)).toBe(201);
    return resourceOf(made).id;
  }

  test('wins are owner-scoped, private by default, and restricted to module writes', async ({ request }) => {
    const id = await makeWin(request, { summary: '  Found it  ', quantity: 0, claimedAt: CLAIMED_AT });
    const other = await makeWin(request, { summary: 'Other member' }, undefined, memberB.client);
    const read = await call(request, memberA.client, 'GET', `/api/${WINS}/${id}`);
    expect(read.status, show(read)).toBe(200);
    const row = resourceOf(read);
    expect(relatedId(row, 'member')).toBe(memberA.userId);
    expect(row.attributes.summary).toBe('Found it');
    expect(row.attributes.quantity).toBe(0);
    expect(Date.parse(String(row.attributes.claimedAt))).toBe(Date.parse(CLAIMED_AT));
    expect(row.attributes.isPublic).toBe(false);
    expect(row.attributes.claimantLabel ?? null).toBeNull();
    expect((await listed(request, memberA.client, WINS)).map((r) => r.id)).toContain(id);
    expect((await listed(request, memberA.client, WINS)).map((r) => r.id)).not.toContain(other);
    expectError(await call(request, memberA.client, 'GET', `/api/${WINS}/${other}`), 404, 'NOT_FOUND');
    expect((await listed(request, staff.client, WINS)).map((r) => r.id)).toEqual(expect.arrayContaining([id, other]));
    expect([401, 403]).toContain((await call(request, anonymous, 'GET', `/api/${WINS}`)).status);
    expect((await call(request, restricted.client, 'GET', `/api/${WINS}`)).status).toBe(403);
    expect((await patchRecord(request, memberA.client, WINS, id, { isPublic: true })).status).toBe(403);
    expect((await create(request, memberA.client, `/api/${WINS}`, WINS, { summary: 'forged' })).status).toBe(403);
    expect((await call(request, memberA.client, 'DELETE', `/api/${WINS}/${id}`)).status).toBe(403);
  });

  test('forged owner, label and malformed win fields are rejected without writing', async ({ request }) => {
    const before = (await listed(request, memberA.client, WINS)).length;
    for (const attributes of [
      { summary: ' ' }, { summary: '界'.repeat(281) }, { summary: 'ok', quantity: -1 },
      { summary: 'ok', member: memberB.userId }, { summary: 'ok', claimantLabel: 'Forged' },
      { summary: 'ok', isPublic: false, showFirstName: true },
    ]) expect((await win(request, memberA.client, attributes)).status, JSON.stringify(attributes)).toBe(400);
    expect((await win(request, memberA.client, { summary: 'ok' }, { member: reference('users', memberB.userId) })).status).toBe(400);
    expect((await listed(request, memberA.client, WINS)).length).toBe(before);
    expect((await win(request, restricted.client, { summary: 'forbidden' })).status).toBe(403);
    expect([401, 403]).toContain((await win(request, anonymous, { summary: 'forbidden' })).status);
  });

  test('delegated reference reads admit owned watches and reject foreign or inconsistent references', async ({ request }) => {
    const target = await newTarget(request);
    const wrong = await newTarget(request);
    const mine = await newWatch(request, memberA.client, target.id);
    const theirs = await newWatch(request, memberB.client, target.id);
    const id = await makeWin(request, { summary: 'Own watch' }, { target: reference(TARGETS, target.id), watch: reference(WATCHES, mine.id) });
    const row = resourceOf(await call(request, memberA.client, 'GET', `/api/${WINS}/${id}`));
    expect(relatedId(row, 'target')).toBe(target.id);
    expect(relatedId(row, 'watch')).toBe(mine.id);
    for (const relationships of [
      { target: reference(TARGETS, wrong.id), watch: reference(WATCHES, mine.id) },
      { watch: reference(WATCHES, theirs.id) }, { target: reference(TARGETS, missingLike(target.id)) },
      { alert: reference(ALERTS, missingLike(mine.id)) },
    ]) expectError(await win(request, memberA.client, { summary: 'refused' }, relationships), 404, 'NOT_FOUND');
    // Optional lookup deletion preserves the historical win.
    const deleted = await call(request, memberA.client, 'DELETE', `/api/${WATCHES}/${mine.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    const preserved = await call(request, memberA.client, 'GET', `/api/${WINS}/${id}`);
    expect(preserved.status, show(preserved)).toBe(200);
    expect(relatedId(resourceOf(preserved), 'watch')).toBeNull();
  });

  test('public ticker defaults off; enabled ticker has a bounded exact projection and separate first-name consent', async ({ request }) => {
    expectError(await call(request, anonymous, 'GET', `${PREFIX}/recent-wins`), 404, 'NOT_FOUND');
    await settings(request, { 'wins.public-enabled': true });
    const privateSummary = uniqueName('private');
    const publicSummary = uniqueName('public');
    const namedSummary = uniqueName('named');
    await makeWin(request, { summary: privateSummary });
    await makeWin(request, { summary: publicSummary, isPublic: true, category: 'acceptance', quantity: 2, claimedAt: '2026-12-01T01:02:04Z' });
    await makeWin(request, { summary: namedSummary, isPublic: true, showFirstName: true, claimedAt: '2026-12-01T01:02:05Z' });
    const items = publicItems(await call(request, anonymous, 'GET', `${PREFIX}/recent-wins?limit=100`));
    expect(items.map((item) => item.summary)).not.toContain(privateSummary);
    const named = items.find((item) => item.summary === namedSummary);
    const unnamed = items.find((item) => item.summary === publicSummary);
    expect(named?.claimantLabel).toBe('Avery');
    expect(unnamed?.claimantLabel).toBeNull();
    expect(unnamed?.quantity).toBe(2);
    for (const item of items) expect(Object.keys(item).sort()).toEqual(['category', 'claimantLabel', 'claimedAt', 'quantity', 'summary']);
    expect(items.findIndex((item) => item.summary === namedSummary)).toBeLessThan(items.findIndex((item) => item.summary === publicSummary));
    expect(publicItems(await call(request, memberA.client, 'GET', `${PREFIX}/recent-wins?limit=1`))).toEqual(items.slice(0, 1));
    for (const suffix of ['?limit=0', '?limit=101', '?limit=abc', '?limit=1&limit=2', '?include=member']) {
      expect((await call(request, anonymous, 'GET', `${PREFIX}/recent-wins${suffix}`)).status).toBe(400);
    }
  });

  test('only the owner may change publication; withdrawal wins over stale writes', async ({ request }) => {
    const summary = uniqueName('withdraw');
    const id = await makeWin(request, { summary, isPublic: true, showFirstName: true });
    const read = await call(request, memberA.client, 'GET', `/api/${WINS}/${id}`);
    const etag = read.headers.etag;
    expect(etag).toBeTruthy();
    expectError(await publish(request, memberB.client, id, false), 404, 'NOT_FOUND');
    expect((await publish(request, memberA.client, id, false, false, etag)).status).toBe(200);
    expectError(await publish(request, memberA.client, id, true, true, etag), 409, 'STALE_WRITE');
    const stored = resourceOf(await call(request, memberA.client, 'GET', `/api/${WINS}/${id}`));
    expect(stored.attributes.isPublic).toBe(false);
    expect(stored.attributes.claimantLabel ?? null).toBeNull();
    expect(publicItems(await call(request, anonymous, 'GET', `${PREFIX}/recent-wins?limit=100`)).map((item) => item.summary)).not.toContain(summary);
  });

  test('public target statistics count only public wins, hiding private-only and inactive targets', async ({ request }) => {
    const target = await newTarget(request, { source: SOURCE });
    const path = `${PREFIX}/win-stats?${keyQuery(SOURCE, String(target.attributes.externalId))}`;
    await makeWin(request, { summary: 'Private target win' }, { target: reference(TARGETS, target.id) });
    expectError(await call(request, anonymous, 'GET', path), 404, 'NOT_FOUND');
    const id = await makeWin(request, { summary: 'Public target win', isPublic: true, claimedAt: CLAIMED_AT }, { target: reference(TARGETS, target.id) });
    const stats = await call(request, anonymous, 'GET', path);
    expect(stats.status, show(stats)).toBe(200);
    expect(stats.headers['cache-control']).toContain('no-store');
    expect(resourceOf(stats).type).toBe('win-stats');
    expect(Object.keys(resourceOf(stats).attributes).sort()).toEqual(['count', 'lastClaimedAt']);
    expect(resourceOf(stats).attributes.count).toBe(1);
    expect(Date.parse(String(resourceOf(stats).attributes.lastClaimedAt))).toBe(Date.parse(CLAIMED_AT));
    expect((await publish(request, memberA.client, id, false)).status).toBe(200);
    expectError(await call(request, anonymous, 'GET', path), 404, 'NOT_FOUND');
    await makeWin(request, { summary: 'Inactive target win', isPublic: true }, { target: reference(TARGETS, target.id) });
    expect((await patchRecord(request, admin, TARGETS, target.id, { active: false })).status).toBe(200);
    expectError(await call(request, anonymous, 'GET', path), 404, 'NOT_FOUND');
  });

  test('existing active targets resolve with promotion off; inactive and unauthorized requests fail closed', async ({ request }) => {
    await settings(request, { 'wins.public-enabled': true, 'target-resolution.sources': [] });
    const target = await newTarget(request, { source: SOURCE });
    const externalId = String(target.attributes.externalId);
    const answer = await resolve(request, memberA.client, SOURCE, externalId);
    expect(answer.status, show(answer)).toBe(200);
    expect(resourceOf(answer).id).toBe(target.id);
    expect((await resolve(request, restricted.client, SOURCE, externalId)).status).toBe(403);
    expect([401, 403]).toContain((await resolve(request, anonymous, SOURCE, externalId)).status);
    expect((await patchRecord(request, admin, TARGETS, target.id, { active: false })).status).toBe(200);
    expectError(await resolve(request, memberA.client, SOURCE, externalId), 409, 'TARGET_INACTIVE');
    const off = uniqueName('off'); await catalog(request, off, true);
    expectError(await resolve(request, memberA.client, SOURCE, off), 404, 'NOT_FOUND');
    expect(await listed(request, admin, TARGETS, recordQuery(SOURCE, off))).toEqual([]);
  });

  test('only eligible approved catalog rows can promote, and member-supplied metadata cannot override them', async ({ request }) => {
    await settings(request, { 'target-resolution.sources': [SOURCE] });
    const eligible = uniqueName('eligible'); const ineligible = uniqueName('ineligible'); const unknown = uniqueName('unknown');
    await catalog(request, eligible, true); const ineligibleId = await catalog(request, ineligible, false);
    const another = uniqueName('another'); await catalog(request, another, true, 'acc-p613-unapproved');
    for (const [source, externalId] of [[SOURCE, ineligible], [SOURCE, unknown], ['acc-p613-unapproved', another]]) {
      expectError(await resolve(request, memberA.client, source, externalId), 404, 'NOT_FOUND');
      expect(await listed(request, admin, TARGETS, recordQuery(source, externalId))).toEqual([]);
    }
    expect((await resolve(request, memberA.client, SOURCE, eligible, { name: 'Spoofed', category: 'spoofed', active: true })).status).toBe(400);
    expect((await create(request, memberA.client, `/api/${CATALOG}`, CATALOG, { source: SOURCE, externalId: unknown, name: 'Forged', eligible: true })).status).toBe(403);
    expect((await call(request, memberA.client, 'GET', `/api/${CATALOG}`)).status).toBe(403);
    const answer = await resolve(request, memberA.client, SOURCE, eligible);
    expect(answer.status, show(answer)).toBe(201);
    const target = resourceOf(await call(request, memberA.client, 'GET', `/api/${TARGETS}/${resourceOf(answer).id}`));
    expect(target.attributes.name).toBe('Trusted catalog label');
    expect(target.attributes.category).toBe('acceptance');
    expect(target.attributes.active).toBe(true);
    expect((await patchRecord(request, memberA.client, TARGETS, target.id, { name: 'Spoofed' })).status).toBe(403);
    // The tenant sync may later make an approved item eligible.
    expect((await patchRecord(request, admin, CATALOG, ineligibleId, { eligible: true })).status).toBe(200);
    const afterSync = await resolve(request, memberA.client, SOURCE, ineligible);
    expect(afterSync.status, show(afterSync)).toBe(201);
  });

  test('concurrent resolution converges on one target and creates no watches or demand', async ({ request }) => {
    const externalId = uniqueName('concurrent'); await catalog(request, externalId, true);
    const replies = await Promise.all(Array.from({ length: 5 }, (_, index) => resolve(request, index % 2 === 0 ? memberA.client : memberB.client, SOURCE, externalId)));
    expect(replies.filter((r) => r.status === 201)).toHaveLength(1);
    for (const reply of replies) expect([200, 201], show(reply)).toContain(reply.status);
    const ids = new Set(replies.map((r) => resourceOf(r).id)); expect(ids.size).toBe(1);
    const targets = await listed(request, admin, TARGETS, recordQuery(SOURCE, externalId));
    expect(targets.map((r) => r.id)).toEqual([...ids]);
    expect(await listed(request, admin, WATCHES, `filter[target]=${encodeURIComponent(targets[0].id)}`)).toEqual([]);
  });

  test('a quota-rejected watch creates no watch on the resolved catalog target', async ({ request }) => {
    const profile = await profileWith(request, { ...MEMBER_GRANTS, [WINS]: READ }, [WIN, RESOLVE]);
    const member = await userOn(request, profile, 'PORTAL', 'resolution quota'); users.push(member.userId);
    await admitted(request, member.client, `/api/${WATCHES}?page[size]=1`);
    const first = await newTarget(request);
    const externalId = uniqueName('quota'); await catalog(request, externalId, true);
    const cap = await watchCap(request, 1);
    try {
      await newWatch(request, member.client, first.id);
      const resolved = await resolve(request, member.client, SOURCE, externalId);
      expect(resolved.status, show(resolved)).toBe(201);
      const target = resourceOf(resolved).id;
      expectError(await postWatch(request, member.client, { target }), 409, 'QUOTA_EXCEEDED');
      expect(await listed(request, admin, WATCHES, `filter[target]=${encodeURIComponent(target)}`)).toEqual([]);
      expect((await listed(request, member.client, WATCHES)).map((row) => relatedId(row, 'target'))).toEqual([first.id]);
    } finally { await dropRow(request, admin, 'member-quotas', cap); }
  });

  test('tenant B catalog and target references cannot be used in tenant A', async ({ request }) => {
    expect(tenantB, 'tenant B fixture is required for isolation').not.toBeNull();
    const other = tenantB as Client;
    let otherInstall: string | null = null;
    try {
      otherInstall = await install(request, other, versionId as string);
      const externalId = uniqueName('tenant-b');
      const target = await postTarget(request, other, { source: SOURCE, externalId, name: 'Other tenant' });
      expect(target.status, show(target)).toBe(201);
      const item = await create(request, other, `/api/${CATALOG}`, CATALOG, { source: SOURCE, externalId, name: 'Other tenant', eligible: true });
      expect(item.status, show(item)).toBe(201);
      expectError(await resolve(request, memberA.client, SOURCE, externalId), 404, 'NOT_FOUND');
      expectError(await win(request, memberA.client, { summary: 'Foreign target' }, { target: reference(TARGETS, resourceOf(target).id) }), 404, 'NOT_FOUND');
      const anonymousB = { ...anonymous, base: other.base };
      expectError(await call(request, anonymousB, 'GET', `${PREFIX}/recent-wins`), 404, 'NOT_FOUND');
      const patched = await call(request, other, 'PATCH', `/api/tenant-modules/${otherInstall}`, { data: { type: 'tenant-modules', id: otherInstall, attributes: { settings: { 'wins.public-enabled': true } } } });
      expect(patched.status, show(patched)).toBe(200);
      await awaitActive(request, other, otherInstall);
      expect(publicItems(await call(request, anonymousB, 'GET', `${PREFIX}/recent-wins?limit=100`))).toEqual([]);
    } finally { await uninstallQuietly(request, other, otherInstall, true); }
  });
});
