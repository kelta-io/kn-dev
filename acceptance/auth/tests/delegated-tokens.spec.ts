/**
 * P5.01 — delegated tokens: a module acts for the calling user (spec kn-dev
 * specs/p5/01-delegated-tokens.md).
 *
 * Each case installs a fixture module (acceptance/modules' module fixture) whose
 * `module-routes.json` declares routes, some with `actsFor: "caller"`, and calls them through the
 * edge. The case reads the token the module received in `Kn-Access-Token` and uses it as the module
 * would, within its lifetime. Every token is a run secret; no case prints one.
 *
 * Environment: support/api.ts. The member case needs MEMBER_TOKEN; the userinfo check needs
 * OIDC_ISSUER; the session and deactivation case needs SESSION_TOKEN, SESSION_CLIENT_ID and
 * OIDC_ISSUER. Each skips without them.
 */
import { storedId } from '../../support/wire';
import type { APIRequestContext } from '@playwright/test';

import type { ModuleFixture } from '../../modules/support/module-fixture.mjs';

import {
  admin,
  bearer,
  call,
  create,
  expectError,
  isRecord,
  meId,
  member,
  need,
  oidcIssuer,
  relatedId,
  resourceOf,
  resourcesOf,
  session,
  show,
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Json,
  type Resource,
} from '../support/api';
import {
  ROUTES_FILE,
  accessTokenOf,
  actingRoute,
  assertionOf,
  athOf,
  callRoute,
  consentOf,
  decodeJwt,
  dropScratch,
  dropVersion,
  fetchVersion,
  findingsOf,
  install,
  plainRoute,
  planOf,
  publish,
  realtimeHandshake,
  routeCallsOf,
  routeGet,
  scratchCollection,
  setEnabled,
  storeVersion,
  uninstall,
  type Grants,
  type Install,
  type ModuleRoute,
  type Scratch,
} from '../support/delegation';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** The edge's revocation bound is 1 s (spec C14); this leaves room for the outbox relay. */
const REVOCATION_MS = 10_000;

const ACT = '/act';
const PLAIN = '/plain';
const ROUTES: readonly ModuleRoute[] = [actingRoute('act', ACT), plainRoute('plain', PLAIN)];

function inDays(days: number): string {
  return new Date(Date.now() + days * 86_400_000).toISOString();
}

/** Installs a module with ROUTES and `delegated`; returns it. */
function installActing(
  request: APIRequestContext,
  moduleFixture: ModuleFixture,
  label: string,
  delegated?: Grants,
  grants?: Grants,
): Promise<Install> {
  return install(request, admin, moduleFixture, label, { routes: ROUTES, delegated, grants });
}

/** Calls the acting route as `caller`; returns the token the module received and a client with it. */
async function delegatedFor(request: APIRequestContext, caller: Client, target: Install): Promise<{ token: string; client: Client }> {
  const received = await callRoute(request, caller, target, ACT);
  const token = accessTokenOf(received);
  return { token, client: bearer(`delegated token of ${caller.label}`, token) };
}

/** Waits until `client`'s `GET /api/me` answers `status`; returns the last status. */
async function meStatus(request: APIRequestContext, client: Client, status: number, timeoutMs = REVOCATION_MS): Promise<number> {
  const last = await until(() => call(request, client, 'GET', '/api/me'), (result) => result.status === status, timeoutMs);
  return last.status;
}

/** A PAT of `owner` (spec p1/09b); returns its id and a client with it. */
async function patOf(request: APIRequestContext, owner: Client): Promise<{ id: string; client: Client }> {
  const minted = await create(request, owner, '/api/me/tokens', 'personal-access-tokens', { name: uniqueName('acc_p501_pat'), expiresAt: inDays(1) });
  expect(minted.status, show(minted)).toBe(201);
  const resource = resourceOf(minted);
  const token = resource.attributes.token;
  expect(typeof token, 'the mint answers the token once').toBe('string');
  return { id: resource.id, client: bearer(`PAT of ${owner.label}`, token as string) };
}

test.describe('P5.01 delegated tokens', forSlice('p5/01'), () => {
  test('actsFor on a public or ws route is refused at fetch', async ({ request, moduleFixture }) => {
    // spec C1
    const invalid: readonly [string, Json][] = [
      ['a public route', { key: 'hook', path: '/hook', methods: ['POST'], auth: 'public', actsFor: 'caller' }],
      ['a socket', { key: 'live', path: '/live', methods: ['GET'], auth: 'required', permission: 'API_ACCESS', kind: 'ws', actsFor: 'caller' }],
    ];
    for (const [what, entry] of invalid) {
      const space = moduleFixture.space('p501-invalid');
      const published = publish(moduleFixture, space, { routes: [entry] });
      const error = expectError(await fetchVersion(request, admin, published.url), 422, 'INVALID_PACKAGE');
      expect(error.meta, what).toMatchObject({ entry: ROUTES_FILE, problem: 'ROUTES' });
      expect(String(error.meta?.pointer), what).toBe('/routes/0/actsFor');
    }
    // the same route without the member, and an acting sse route, are accepted
    let accepted: string | null = null;
    try {
      const space = moduleFixture.space('p501-valid');
      accepted = await storeVersion(
        request,
        admin,
        publish(moduleFixture, space, { routes: [actingRoute('read', '/read'), { ...actingRoute('feed', '/feed'), kind: 'sse' }] }),
      );
    } finally {
      await dropVersion(request, admin, accepted);
    }
  });

  test('the plan shows the delegated grants and each acting route with its disclosure', async ({ request, moduleFixture }) => {
    // spec C2, C3, C4
    let scratch: Scratch | null = null;
    const versions: string[] = [];
    try {
      scratch = await scratchCollection(request, admin, 'acc_p501_plan');
      const delegated: Grants = { system: ['CUSTOMIZE_APPLICATION'], objects: [{ collection: scratch.name, actions: ['read'] }] };
      const space = moduleFixture.space('p501-plan');
      const published = publish(moduleFixture, space, { routes: ROUTES, delegated });
      versions.push(await storeVersion(request, admin, published));
      const plan = await planOf(request, admin, { operation: 'install', versionId: versions[0] });
      expect(findingsOf(plan, 'blockers'), show(plan)).toEqual([]);
      const consent = consentOf(plan);

      // C3: the delegated grants, flagged, apart from the principal's own
      const listed = JSON.stringify(consent.delegated);
      expect(listed, show(plan)).toContain('CUSTOMIZE_APPLICATION');
      expect(listed).toContain(scratch.name);
      expect(listed).toContain('setupGrade');
      expect(JSON.stringify(consent.grants)).not.toContain('CUSTOMIZE_APPLICATION');

      const routes = (Array.isArray(consent.capabilities) ? consent.capabilities : []).filter(isRecord).filter((entry) => entry.kind === 'route');
      const byKey = new Map(routes.map((entry) => [entry.key, entry]));
      expect(byKey.get('act'), show(plan)).toMatchObject({ actsFor: 'caller', auth: 'required', permission: 'API_ACCESS' });
      expect(String(byKey.get('act')?.disclosure)).toContain('acts for each signed-in caller');
      expect(byKey.get('plain')?.actsFor ?? null).toBeNull();

      // C4 (the digest covers both) is core_modules::plan::tests::digest_covers_delegated_and_acts_for

      // C2: delegated grants with no acting route warn
      const unused = publish(moduleFixture, moduleFixture.space('p501-plan-unused'), { routes: [plainRoute('plain', PLAIN)], delegated });
      versions.push(await storeVersion(request, admin, unused));
      const unusedPlan = await planOf(request, admin, { operation: 'install', versionId: versions[1] });
      expect(findingsOf(unusedPlan, 'warnings').map((finding) => finding.code), show(unusedPlan)).toContain('DELEGATED_UNUSED');
    } finally {
      for (const id of versions) await dropVersion(request, admin, id);
      await dropScratch(request, admin, scratch);
    }
  });

  test('a platform-only or non-delegation-grantable permission blocks the plan', async ({ request, moduleFixture }) => {
    // spec C2 (Q3): platform permissions and those that create standing authority are never
    // delegated. The consent bound (the admin holds each delegated grant) is the unit test's:
    // API_TOKEN holds every tenant permission.
    let versionId: string | null = null;
    try {
      const published = publish(moduleFixture, moduleFixture.space('p501-refused'), {
        routes: ROUTES,
        delegated: { system: ['MANAGE_TENANTS', 'MANAGE_USERS', 'CUSTOMIZE_APPLICATION'] },
      });
      versionId = await storeVersion(request, admin, published);
      const blockers = findingsOf(await planOf(request, admin, { operation: 'install', versionId }), 'blockers');
      for (const pointer of ['/permissions/delegated/system/0', '/permissions/delegated/system/1']) {
        expect(blockers, `${pointer} in ${JSON.stringify(blockers)}`).toContainEqual(
          expect.objectContaining({ code: 'PERMISSION_NOT_GRANTABLE', pointer, meta: expect.objectContaining({ reason: 'delegated' }) }),
        );
      }
      expect(blockers.some((finding) => finding.pointer === '/permissions/delegated/system/2'), JSON.stringify(blockers)).toBe(false);
    } finally {
      await dropVersion(request, admin, versionId);
    }
  });

  test('an upgrade that adds actsFor or a delegated grant widens consent', async ({ request, moduleFixture }) => {
    // spec C5
    let target: Install | null = null;
    let scratch: Scratch | null = null;
    let upgrade: string | null = null;
    try {
      scratch = await scratchCollection(request, admin, 'acc_p501_widen');
      target = await install(request, admin, moduleFixture, 'p501-widen', { routes: [plainRoute('act', ACT)] });
      const v2 = publish(moduleFixture, target.space, {
        id: target.moduleId,
        version: '1.1.0',
        routes: [actingRoute('act', ACT)],
        delegated: { objects: [{ collection: scratch.name, actions: ['read'] }] },
      });
      upgrade = await storeVersion(request, admin, v2);
      const plan = await planOf(request, admin, { operation: 'upgrade', installId: target.installId, versionId: upgrade });
      const widened = consentOf(plan).widened;
      expect(Array.isArray(widened), show(plan)).toBe(true);
      expect(widened as Json[]).toContainEqual(expect.objectContaining({ kind: 'capability', file: ROUTES_FILE, pointer: '/routes/0' }));
      expect(JSON.stringify(widened)).toContain(scratch.name);

      // until the upgrade applies, the route carries the principal token
      const received = await callRoute(request, admin, target, ACT);
      expect(decodeJwt(accessTokenOf(received)).claims.auth_method).toBe('service');
    } finally {
      await uninstall(request, admin, target);
      await dropVersion(request, admin, upgrade);
      await dropScratch(request, admin, scratch);
    }
  });

  test('an acting route call carries a delegated token for the caller in place of the principal token', async ({ request, moduleFixture }) => {
    // spec C7, C9, C10, C13; R3: the caller's own token never reaches the module
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-carry');
      const callerId = await meId(request, admin);
      const received = await callRoute(request, admin, target, ACT);
      const token = accessTokenOf(received);
      const { header, claims } = decodeJwt(token);

      expect(header.typ).toBe('at+jwt');
      expect(claims).toMatchObject({ sub: storedId('usr', callerId), act: { sub: storedId('usr', target.principalId) }, auth_method: 'delegated', client_id: 'kn-module-host' });
      expect(Object.keys(claims.act as Json)).toEqual(['sub']);
      expect(claims).not.toHaveProperty('email');
      expect(claims).not.toHaveProperty('preferred_username');
      expect(isRecord(claims.source) && claims.source.type, JSON.stringify(Object.keys(claims))).toBe('access-token');
      const lifetime = Number(claims.exp) - Number(claims.iat);
      expect(lifetime).toBeGreaterThan(0);
      expect(lifetime).toBeLessThanOrEqual(900);

      const assertion = decodeJwt(assertionOf(received)).claims;
      expect(assertion.ath).toBe(athOf(token));
      // spec p4/02 C8: `caller` is `{sub, user_type, source}`
      expect(isRecord(assertion.caller) && assertion.caller.sub).toBe(storedId('usr', callerId));
      expect(isRecord(assertion.route) && assertion.route.actsFor).toBe('caller');

      const own = admin.token ?? '';
      const leaked = Object.values(received.headers).some((value) => own !== '' && value.includes(own));
      expect(leaked, "the caller's own token reaches the module").toBe(false);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('a route without actsFor still carries the principal token', async ({ request, moduleFixture }) => {
    // spec C10
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-plain');
      const received = await callRoute(request, admin, target, PLAIN);
      const { claims } = decodeJwt(accessTokenOf(received));
      expect(claims).toMatchObject({ sub: storedId('usr', target.principalId), auth_method: 'service' });
      expect(claims).not.toHaveProperty('act');
      const route = decodeJwt(assertionOf(received)).claims.route;
      expect(isRecord(route) ? (route.actsFor ?? null) : null).toBeNull();
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('the delegated token reaches the API as the caller', async ({ request, moduleFixture }) => {
    // spec R1, C9, C14
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-me');
      const { client } = await delegatedFor(request, admin, target);
      expect(await meId(request, client)).toBe(await meId(request, admin));
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('the delegated token reaches only what the delegated grants allow', async ({ request, moduleFixture }) => {
    // spec C11: the install's side of the decision
    let target: Install | null = null;
    let granted: Scratch | null = null;
    let other: Scratch | null = null;
    try {
      granted = await scratchCollection(request, admin, 'acc_p501_granted');
      other = await scratchCollection(request, admin, 'acc_p501_other');
      target = await installActing(request, moduleFixture, 'p501-side', { objects: [{ collection: granted.name, actions: ['read'] }] });
      const { client } = await delegatedFor(request, admin, target);

      expect((await call(request, client, 'GET', `/api/${granted.name}`)).status).toBe(200);
      expect((await call(request, client, 'GET', `/api/${other.name}`)).status).toBe(403);
      const write = await create(request, client, `/api/${granted.name}`, granted.name, { label: 'refused' });
      expect(write.status, show(write)).toBe(403);
      // the admin alone may do all three
      expect((await call(request, admin, 'GET', `/api/${other.name}`)).status).toBe(200);
    } finally {
      await uninstall(request, admin, target);
      await dropScratch(request, admin, granted);
      await dropScratch(request, admin, other);
    }
  });

  test('the delegated token reaches only what the caller may do', async ({ request, moduleFixture }) => {
    // spec C11: the caller's side of the decision
    const standard = need(member, 'needs MEMBER_TOKEN');
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-caller', { system: ['VIEW_SETUP'] });
      const forAdmin = await delegatedFor(request, admin, target);
      const forMember = await delegatedFor(request, standard, target);
      expect((await call(request, forAdmin.client, 'GET', '/api/tenant-module-applies')).status).toBe(200);
      expect((await call(request, forMember.client, 'GET', '/api/tenant-module-applies')).status).toBe(403);
      expect(await meId(request, forMember.client)).toBe(await meId(request, standard));
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test("a delegated write is the caller's and its history names the module", async ({ request, moduleFixture }) => {
    // spec R5, C17
    let target: Install | null = null;
    let scratch: Scratch | null = null;
    try {
      scratch = await scratchCollection(request, admin, 'acc_p501_write', true, { canRead: true, canCreate: true });
      target = await installActing(request, moduleFixture, 'p501-write', { objects: [{ collection: scratch.name, actions: ['read', 'create'] }] });
      const callerId = await meId(request, admin);
      const { client } = await delegatedFor(request, admin, target);

      const written = await create(request, client, `/api/${scratch.name}`, scratch.name, { label: 'through a module' });
      expect(written.status, show(written)).toBe(201);
      const record = resourceOf(written);
      // createdBy is a relationship (spec p2/40 C6)
      expect(relatedId(record, 'createdBy'), show(written)).toBe(callerId);

      const history = await until(
        () => call(request, admin, 'GET', `/api/${scratch?.name}/${record.id}/_history`),
        (result) => result.status === 200 && resourcesOf(result).length > 0,
        30_000,
      );
      const versions = resourcesOf(history);
      expect(versions.length, show(history)).toBeGreaterThan(0);
      // record-version.v1: changedBy and changedVia are relationships
      expect(versions[0].attributes).toMatchObject({ changeSource: 'API' });
      expect(relatedId(versions[0], 'changedBy')).toBe(callerId);
      expect(relatedId(versions[0], 'changedVia')).toBe(target.principalId);

      // a write the admin makes alone names no module
      const own = await create(request, admin, `/api/${scratch.name}`, scratch.name, { label: 'directly' });
      expect(own.status, show(own)).toBe(201);
      const direct = await until(
        () => call(request, admin, 'GET', `/api/${scratch?.name}/${resourceOf(own).id}/_history`),
        (result) => result.status === 200 && resourcesOf(result).length > 0,
        30_000,
      );
      const first = resourcesOf(direct)[0];
      expect(first === undefined ? null : relatedId(first, 'changedVia')).toBeNull();
    } finally {
      await uninstall(request, admin, target);
      await dropScratch(request, admin, scratch);
    }
  });

  test('the issue is audited with the caller and the module', async ({ request, moduleFixture }) => {
    // spec C18
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-audit');
      const callerId = await meId(request, admin);
      const { token } = await delegatedFor(request, admin, target);
      const principalId = target.principalId;
      const installId = target.installId;
      // audit-event.v1: the actor and the principal acted through are the relationships `actor`
      // and `actorVia` (spec p2/40 C6 carries p5/01 C18's `actor.via` there)
      const throughModule = (event: Resource): boolean => relatedId(event, 'actorVia') === principalId;
      const ours = (result: ApiResult): boolean =>
        result.status === 200 &&
        resourcesOf(result).some((event) => relatedId(event, 'actor') === callerId && throughModule(event));
      const events = await until(
        () => call(request, admin, 'GET', `/api/audit-events?filter[eventType][eq]=delegated-token.issued&sort=-createdAt&page[size]=50`),
        ours,
        30_000,
      );
      expect(ours(events), show(events)).toBe(true);
      const event = resourcesOf(events).find(throughModule);
      expect(event?.attributes.actorType).toBe('user');
      expect(event === undefined ? null : relatedId(event, 'actor')).toBe(callerId);
      expect(JSON.stringify(event?.attributes.details ?? {})).toContain(storedId('tmo', installId));
      // no entry holds the token
      expect(JSON.stringify(events.body).includes(token)).toBe(false);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('a delegated token cannot mint a PAT, reach a module route, open the realtime socket or read userinfo', async ({
    request,
    moduleFixture,
  }) => {
    // spec C12. No tenant route is session-only, so that rule is kn-edge's unit test.
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-limits', { system: ['VIEW_SETUP'] });
      const { token, client } = await delegatedFor(request, admin, target);

      // the admin's own session token mints one (the control); the delegated token cannot
      const control = await patOf(request, admin);
      expect((await call(request, admin, 'DELETE', `/api/me/tokens/${control.id}`)).status).toBe(204);
      const pat = await create(request, client, '/api/me/tokens', 'personal-access-tokens', { name: uniqueName('acc_p501'), expiresAt: inDays(1) });
      expect(pat.status, show(pat)).toBe(403);
      // the module's own route, called with the token it was handed; the admin reaches it
      target.space.serve(`routes/${PLAIN.replace(/^\//, '')}`, { status: 200, contentType: 'application/json', body: '{"ok":true}' });
      expect(await routeGet(request, admin, target.moduleId, PLAIN)).toBe(200);
      expect(await routeGet(request, admin, target.moduleId, PLAIN, token)).toBe(403);
      expect(await realtimeHandshake(admin.base, token)).toBe(403);

      const issuer = need(oidcIssuer, 'the userinfo check needs OIDC_ISSUER');
      const userinfo = await request.get(`${issuer}/userinfo`, { headers: { Authorization: `Bearer ${token}` }, failOnStatusCode: false });
      expect(userinfo.status()).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('an acting sse route takes a PAT and carries a delegated token minted from it', async ({ request, moduleFixture }) => {
    // spec C13: an acting sse route admits a PAT (amends p4/06 C10, p2/02 E10)
    let target: Install | null = null;
    let patId: string | null = null;
    try {
      target = await install(request, admin, moduleFixture, 'p501-sse', { routes: [{ ...actingRoute('feed', '/feed'), kind: 'sse' }] });
      target.space.serve('routes/feed', { contentType: 'text/event-stream', body: 'data: ok\n\n' });
      const pat = await patOf(request, admin);
      patId = pat.id;
      expect(await routeGet(request, pat.client, target.moduleId, '/feed', undefined, 'text/event-stream')).toBe(200);
      const calls = routeCallsOf(target.space, '/feed');
      expect(calls.length).toBeGreaterThan(0);
      const { claims } = decodeJwt(accessTokenOf(calls[calls.length - 1]));
      expect(claims).toMatchObject({ auth_method: 'delegated', act: { sub: storedId('usr', target.principalId) }, source: { type: 'pat', id: storedId('pat', pat.id) } });
    } finally {
      if (patId !== null) await call(request, admin, 'DELETE', `/api/me/tokens/${patId}`);
      await uninstall(request, admin, target);
    }
  });

  test("revoking the caller's PAT ends the delegated tokens minted from it", async ({ request, moduleFixture }) => {
    // spec R4, C14, C15
    let target: Install | null = null;
    let patId: string | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-pat');
      const pat = await patOf(request, admin);
      patId = pat.id;
      const { token, client } = await delegatedFor(request, pat.client, target);
      const source = decodeJwt(token).claims.source;
      expect(source).toMatchObject({ type: 'pat', id: storedId('pat', pat.id) });
      expect(await meStatus(request, client, 200, 0)).toBe(200);

      const revoked = await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
      expect(revoked.status, show(revoked)).toBe(204);
      patId = null;
      expect(await meStatus(request, client, 401)).toBe(401);
      // the PAT itself is refused, so no new delegated token is minted from it
      expect(await routeGet(request, pat.client, target.moduleId, ACT)).toBe(401);
    } finally {
      if (patId !== null) await call(request, admin, 'DELETE', `/api/me/tokens/${patId}`);
      await uninstall(request, admin, target);
    }
  });

  test("ending the caller's session ends only its delegated tokens, and deactivating the caller ends the rest", async ({
    request,
    moduleFixture,
  }) => {
    // spec R4, C14, C16. The disposable user's session is revoked and the user deactivated.
    const disposable = need(session, 'needs SESSION_TOKEN and SESSION_CLIENT_ID');
    const issuer = need(oidcIssuer, 'needs OIDC_ISSUER');
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-session');
      const userId = await meId(request, disposable.client);
      const fromSession = await delegatedFor(request, disposable.client, target);
      expect(decodeJwt(fromSession.token).claims.source).toMatchObject({ type: 'access-token' });
      const pat = await patOf(request, disposable.client);
      const fromPat = await delegatedFor(request, pat.client, target);
      expect(decodeJwt(fromPat.token).claims.source).toMatchObject({ type: 'pat', id: storedId('pat', pat.id) });

      // RFC 7009: revoking the session's access token revokes its grant
      const revoked = await request.post(`${issuer}/oauth2/revoke`, {
        form: { token: disposable.client.token ?? '', client_id: disposable.clientId },
        failOnStatusCode: false,
      });
      expect(revoked.status()).toBe(200);
      expect(await meStatus(request, fromSession.client, 401)).toBe(401);
      expect(await meStatus(request, fromPat.client, 200, 0)).toBe(200);

      const deactivated = await call(request, admin, 'PATCH', `/api/users/${userId}`, {
        data: { type: 'users', id: userId, attributes: { status: 'INACTIVE' } },
      });
      expect(deactivated.status, show(deactivated)).toBe(200);
      expect(await meStatus(request, fromPat.client, 401)).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('disabling the install ends its delegated tokens', async ({ request, moduleFixture }) => {
    // spec C14, C16: the actor is no longer an active service principal
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-disable');
      const { client } = await delegatedFor(request, admin, target);
      expect(await meStatus(request, client, 200, 0)).toBe(200);
      await setEnabled(request, admin, target, false);
      expect(await meStatus(request, client, 401)).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('uninstalling the install ends its delegated tokens', async ({ request, moduleFixture }) => {
    // spec C14, C16: the actor is retired
    let target: Install | null = null;
    try {
      target = await installActing(request, moduleFixture, 'p501-uninstall');
      const { client } = await delegatedFor(request, admin, target);
      expect(await meStatus(request, client, 200, 0)).toBe(200);
      await uninstall(request, admin, target);
      target = null;
      expect(await meStatus(request, client, 401)).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });
});
