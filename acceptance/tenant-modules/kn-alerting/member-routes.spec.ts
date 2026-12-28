/**
 * kn-alerting 0.4.0 (specs/p6/13-alerting-wins-target-resolution.md §7 and
 * specs/p6/02-alerting-dispatch.md C4a): the member routes for a member who signed in through a
 * connected app, and the watched targets for a poller.
 *
 * The cases are declared only with `KN_ALERTING_MEMBER_ROUTES=1`, so the Phase 6 gate's case count
 * holds until the PR that pins kn-alerting 0.4.0 or later selects them.
 *
 * Callers: `viaApp`, a portal member with a token issued through a portal app; `other`, a second
 * portal member; `poller`, a machine app with `KN_ALERTING__INGEST` (and `KN_ALERTING__WIN`, so that
 * only the module's own check refuses it on a member route).
 */
import type { APIRequestContext } from '@playwright/test';

import {
  ALERTS, INGEST_PERMISSION, MEMBER_GRANTS, READ, TARGETS, WATCHES, admitted, alertsOf, awaitIngestReady, createPoller, deactivate,
  deletePoller, dispatchUnavailable, install, issuerA, listed, newTarget, newWatch, observation, observe, patchRecord, profileWith,
  proxyAlerting, putSettings, registerVersion, relatedId, runFanOut, setFanOutActive, slotKey, uninstallQuietly, userOn,
  type Caller, type Poller,
} from '../support/alerting';
import { admin, anonymous, call, expectError, platformAdmin, resourceOf, show, uniqueName, until, type ApiResult, type Client } from '../support/api';
import { portalApp, portalAppConfigured, signInThroughApp, type PortalApp } from '../support/portal-app';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

const WINS = 'kn_alerting_wins';
const PREFIX = '/modules/kn-alerting';
const WIN = 'KN_ALERTING__WIN';
const RESOLVE = 'KN_ALERTING__RESOLVE_TARGET';

type Links = Readonly<Record<string, readonly [type: string, id: string]>>;

function win(request: APIRequestContext, client: Client, attributes: Record<string, unknown>, links: Links = {}): Promise<ApiResult> {
  const relationships = Object.fromEntries(Object.entries(links).map(([name, [type, id]]) => [name, { data: { type, id } }]));
  return call(request, client, 'POST', `${PREFIX}/wins`, { data: { type: 'wins', attributes, relationships } });
}

function publish(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'PATCH', `${PREFIX}/wins/${id}/publications`, { data: { type: 'wins', attributes } });
}

function resolve(request: APIRequestContext, client: Client, source: string, externalId: string): Promise<ApiResult> {
  return call(request, client, 'POST', `${PREFIX}/target-resolutions`, { data: { type: 'target-resolutions', attributes: { source, externalId } } });
}

function watched(request: APIRequestContext, client: Client, query: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${PREFIX}/watched-targets${query}`);
}

/** The external ids of a `200`, which holds nothing else. */
function externalIds(answer: ApiResult, source: string): string[] {
  expect(answer.status, show(answer)).toBe(200);
  expect(answer.headers['cache-control']).toContain('no-store');
  const ids = resourceOf(answer).attributes.externalIds as string[];
  expect(answer.body).toEqual({ data: { type: 'watched-targets', id: source, attributes: { externalIds: ids } } });
  return ids;
}

/** A source no other case or run uses. */
function freshSource(): string {
  return uniqueName('acc-mr').toLowerCase().replace(/[^a-z0-9.-]/g, '-').slice(0, 50);
}

if (process.env.KN_ALERTING_MEMBER_ROUTES === '1') {
  test.describe('kn-alerting: member routes and watched targets (specs p6/13 §7, p6/02 C4a)', forSlice('p6/13'), () => {
    test.describe.configure({ mode: 'serial' });

    let context: APIRequestContext;
    let versionId: string | null = null;
    let installId: string | null = null;
    let portal: PortalApp | null = null;
    let poller: Poller | null = null;
    let member: Caller;
    let other: Caller;
    let viaApp: Client;
    const users: string[] = [];

    test.beforeAll(async ({ playwright, moduleFixture }) => {
      test.setTimeout(240_000);
      // Selected on purpose: a missing fixture is a failure, not a skip.
      expect(dispatchUnavailable(platformAdmin)).toBeNull();
      expect(portalAppConfigured(), 'needs MAILPIT_URL').toBe(true);
      context = await playwright.request.newContext();
      versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
      installId = await install(context, admin, versionId);
      await putSettings(context, installId, { 'wins.public-enabled': true });
      await setFanOutActive(context, false);
      const profile = await profileWith(context, { ...MEMBER_GRANTS, [WINS]: READ }, [WIN, RESOLVE, INGEST_PERMISSION]);
      member = await userOn(context, profile, 'PORTAL', 'member', 'Avery');
      other = await userOn(context, profile, 'PORTAL', 'other member', 'Rowan');
      users.push(member.userId, other.userId);
      for (const { client } of [member, other]) await admitted(context, client, `/api/${WINS}?page[size]=1`);
      poller = await createPoller(context, admin, issuerA as string, [INGEST_PERMISSION, WIN]);
      await awaitIngestReady(context, poller.client);
      portal = await portalApp(context);
      viaApp = await signInThroughApp(context, portal, member);
      await admitted(context, viaApp, `/api/${WINS}?page[size]=1`);
    });

    test.afterAll(async () => {
      if (context === undefined) return;
      await portal?.remove(context);
      await deletePoller(context, admin, poller);
      for (const user of users) await deactivate(context, user);
      await uninstallQuietly(context, admin, installId, true);
      if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
      await context.dispose();
    });

    const machine = (): Client => (poller as Poller).client;

    test('a member signed in through a connected app records, publishes and withdraws a win and resolves a target', async ({ request }) => {
      const target = await newTarget(request, { source: freshSource() });
      const watch = await newWatch(request, viaApp, target.id);
      const summary = uniqueName('app win');
      const made = await win(request, viaApp, { summary }, { target: [TARGETS, target.id], watch: [WATCHES, watch.id] });
      expect(made.status, show(made)).toBe(201);
      const id = resourceOf(made).id;
      const row = resourceOf(await call(request, viaApp, 'GET', `/api/${WINS}/${id}`));
      expect(relatedId(row, 'member')).toBe(member.userId);
      expect(relatedId(row, 'watch')).toBe(watch.id);
      expect(row.attributes.isPublic).toBe(false);

      const ticker = async () => (resourceOf(await call(request, anonymous, 'GET', `${PREFIX}/recent-wins?limit=100`)).attributes.items as Record<string, unknown>[])
        .find((item) => item.summary === summary);
      expect((await publish(request, viaApp, id, { isPublic: true, showFirstName: true })).status).toBe(200);
      expect((await ticker())?.claimantLabel).toBe('Avery');
      expect((await publish(request, viaApp, id, { isPublic: false })).status).toBe(200);
      expect(await ticker()).toBeUndefined();

      const source = String(target.attributes.source);
      const externalId = String(target.attributes.externalId);
      const resolved = await resolve(request, viaApp, source, externalId);
      expect(resolved.status, show(resolved)).toBe(200);
      expect(resourceOf(resolved).id).toBe(target.id);
      expect((await patchRecord(request, admin, TARGETS, target.id, { active: false })).status).toBe(200);
      expectError(await resolve(request, viaApp, source, externalId), 409, 'TARGET_INACTIVE');
      expectError(await resolve(request, viaApp, source, 'unknown'), 404, 'NOT_FOUND');
    });

    test("another member's watch, alert and win answer 404 and write nothing", async ({ request }) => {
      const target = await newTarget(request, { source: freshSource() });
      const theirs = await newWatch(request, other.client, target.id);
      expect((await observe(request, machine(), observation(target, slotKey('foreign')))).outcome).toBe('opened');
      await runFanOut(request);
      const alerts = await until(() => alertsOf(request, theirs.id), (rows) => rows.length > 0, 60_000);
      expect(alerts, 'the other member was alerted').toHaveLength(1);
      const before = (await listed(request, admin, WINS)).length;
      const foreign: Links[] = [
        { watch: [WATCHES, theirs.id] }, { alert: [ALERTS, alerts[0].id] }, { target: [TARGETS, target.id], alert: [ALERTS, alerts[0].id] },
      ];
      for (const links of foreign) expectError(await win(request, viaApp, { summary: 'refused' }, links), 404, 'NOT_FOUND');
      expect((await listed(request, admin, WINS)).length).toBe(before);

      const own = await win(request, other.client, { summary: 'theirs', isPublic: true }, { alert: [ALERTS, alerts[0].id] });
      expect(own.status, show(own)).toBe(201);
      expectError(await publish(request, viaApp, resourceOf(own).id, { isPublic: false }), 404, 'NOT_FOUND');
      expect(resourceOf(await call(request, admin, 'GET', `/api/${WINS}/${resourceOf(own).id}`)).attributes.isPublic).toBe(true);
    });

    test('a machine token on a member route is 403 MEMBER_REQUIRED', async ({ request }) => {
      expectError(await win(request, machine(), { summary: 'machine' }), 403, 'MEMBER_REQUIRED');
    });

    test('watched-targets lists only active targets of the source with an active, unexpired watch', async ({ request }) => {
      const source = freshSource();
      const target = (externalId: string, extra: Record<string, unknown> = {}) => newTarget(request, { source, externalId, ...extra });
      const [live, dated, paused, expiring, inactive] = [
        await target('live'), await target('dated'), await target('paused'), await target('expiring'), await target('inactive'),
      ];
      await target('unwatched');
      const elsewhere = await newTarget(request, { source: freshSource() });
      const pausedWatch = await newWatch(request, member.client, paused.id);
      await newWatch(request, member.client, live.id);
      await newWatch(request, other.client, live.id);
      await newWatch(request, other.client, dated.id, { expiresAt: new Date(Date.now() + 3_600_000).toISOString() });
      const soon = await newWatch(request, member.client, expiring.id);
      await newWatch(request, member.client, inactive.id);
      await newWatch(request, member.client, elsewhere.id);
      const ask = async () => externalIds(await watched(request, machine(), `?source=${source}`), source);
      expect(await ask()).toEqual(['dated', 'expiring', 'inactive', 'live', 'paused']);

      expect((await patchRecord(request, member.client, WATCHES, pausedWatch.id, { status: 'paused' })).status).toBe(200);
      expect((await patchRecord(request, member.client, WATCHES, soon.id, { expiresAt: new Date(Date.now() - 60_000).toISOString() })).status).toBe(200);
      expect((await patchRecord(request, admin, TARGETS, inactive.id, { active: false })).status).toBe(200);
      expect(await ask()).toEqual(['dated', 'live']);
      const nobody = freshSource();
      expect(externalIds(await watched(request, machine(), `?source=${nobody}`), nobody)).toEqual([]);
      for (const query of ['', '?source=', '?source=Upper', `?source=${source}&source=${source}`, `?source=${source}&page[size]=1`]) {
        expect((await watched(request, machine(), query)).status, query).toBe(400);
      }
    });

    test('a member is refused the watched targets', async ({ request }) => {
      // The profile holds the route's permission: only the module's own check refuses them.
      for (const client of [viaApp, member.client]) {
        expectError(await watched(request, client, '?source=parks'), 403, 'ALERTING_MACHINE_ONLY');
      }
      expect((await watched(request, anonymous, '?source=parks')).status).toBe(401);
    });

    test('a machine token without KN_ALERTING__INGEST is 403', async ({ request }) => {
      const bare = await createPoller(request, admin, issuerA as string, [], 'app without the permission');
      try {
        await admitted(request, bare.client, '/api/me');
        expect((await watched(request, bare.client, '?source=parks')).status).toBe(403);
      } finally {
        await deletePoller(request, admin, bare);
      }
    });

    test('watched targets are complete over several pages', async ({ request }) => {
      const source = freshSource();
      const wanted = Array.from({ length: 405 }, (_, n) => `t${String(n).padStart(3, '0')}`);
      for (let start = 0; start < wanted.length; start += 15) {
        await Promise.all(wanted.slice(start, start + 15).map(async (externalId) => {
          const target = await newTarget(request, { source, externalId });
          await newWatch(request, member.client, target.id);
        }));
      }
      expect(externalIds(await watched(request, machine(), `?source=${source}`), source)).toEqual(wanted);
    });
  });
}
