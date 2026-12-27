/**
 * P5.01 C22–C28 — the install principal's token on an acting route (spec kn-dev
 * specs/p5/01-delegated-tokens.md).
 *
 * Each case installs a fixture module (acceptance/modules' module fixture) whose
 * `module-routes.json` declares a `principal` route, calls it through the edge, and reads the two
 * tokens the module received: the delegated token in `Kn-Access-Token` and the install principal's
 * token in `Kn-Principal-Token`. Every token is a run secret; no case prints one.
 *
 * Environment: support/api.ts.
 */
import { storedId } from '../../support/wire';
import type { APIRequestContext } from '@playwright/test';

import type { ModuleFixture } from '../../modules/support/module-fixture.mjs';

import { admin, bearer, call, expectError, isRecord, meId, relatedId, resourcesOf, show, until, type ApiResult, type Json, type Resource } from '../support/api';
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
  planOf,
  plainRoute,
  publish,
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
import { registerSecret } from '../../modules/support/run-secrets';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** The edge's revocation bound is 1 s (spec C14); this leaves room for the outbox relay. */
const REVOCATION_MS = 10_000;

const PAY = '/pay';
const ACT = '/act';
const PLAIN = '/plain';

/** A `principal` route (C22): acting, `http`, `required`, and a permission other than `API_ACCESS`. */
function principalRoute(key: string, path: string): ModuleRoute {
  return { ...actingRoute(key, path), permission: 'MANAGE_USERS', principal: true };
}

const ROUTES: readonly ModuleRoute[] = [principalRoute('pay', PAY), actingRoute('act', ACT), plainRoute('plain', PLAIN)];

/** The `Kn-Principal-Token` of a module call, registered as a run secret. */
function principalTokenOf(received: { headers: Record<string, string> }): string {
  const token = received.headers['kn-principal-token'];
  expect(typeof token, 'the module call carries Kn-Principal-Token').toBe('string');
  return registerSecret(token);
}

function installPrincipal(request: APIRequestContext, moduleFixture: ModuleFixture, label: string, scratch?: Scratch): Promise<Install> {
  const grants: Grants | undefined = scratch === undefined ? undefined : { objects: [{ collection: scratch.name, actions: ['read'] }] };
  return install(request, admin, moduleFixture, label, { routes: ROUTES, grants });
}

test.describe('P5.01 the install principal on an acting route', forSlice('p5/01'), () => {
  test('principal on a public, ws, sse, non-acting or oauthResource route is refused at fetch', async ({ request, moduleFixture }) => {
    // spec C22, §9 R3
    const acting = actingRoute('x', '/x');
    const invalid: readonly [string, Json][] = [
      ['a public route', { key: 'x', path: '/x', methods: ['POST'], auth: 'public', principal: true }],
      // A socket cannot act for its caller (C1), so its `actsFor` is refused first: a socket here has none.
      ['a socket', { ...plainRoute('x', '/x'), permission: 'MANAGE_USERS', kind: 'ws', principal: true }],
      ['an event stream', { ...acting, permission: 'MANAGE_USERS', kind: 'sse', principal: true }],
      ['a non-acting route', { ...plainRoute('x', '/x'), permission: 'MANAGE_USERS', principal: true }],
      ['an oauthResource route', { ...acting, permission: 'MANAGE_USERS', oauthResource: true, principal: true }],
      ['an API_ACCESS route', { ...acting, principal: true }],
    ];
    for (const [what, entry] of invalid) {
      const published = publish(moduleFixture, moduleFixture.space('p501p-invalid'), { routes: [entry] });
      const error = expectError(await fetchVersion(request, admin, published.url), 422, 'INVALID_PACKAGE');
      expect(error.meta, what).toMatchObject({ entry: ROUTES_FILE, problem: 'ROUTES' });
      expect(String(error.meta?.pointer), what).toBe('/routes/0/principal');
    }
  });

  test('the plan discloses a principal route and an upgrade that adds one widens consent', async ({ request, moduleFixture }) => {
    // spec C23
    let target: Install | null = null;
    let upgrade: string | null = null;
    let scratch: Scratch | null = null;
    try {
      scratch = await scratchCollection(request, admin, 'acc_p501p_plan');
      target = await install(request, admin, moduleFixture, 'p501p-widen', {
        routes: [{ ...actingRoute('pay', PAY), permission: 'MANAGE_USERS' }],
        grants: { objects: [{ collection: scratch.name, actions: ['read'] }] },
      });
      const v2 = publish(moduleFixture, target.space, {
        id: target.moduleId,
        version: '1.1.0',
        routes: [principalRoute('pay', PAY)],
        grants: { objects: [{ collection: scratch.name, actions: ['read'] }] },
      });
      upgrade = await storeVersion(request, admin, v2);
      const plan = await planOf(request, admin, { operation: 'upgrade', installId: target.installId, versionId: upgrade });
      expect(findingsOf(plan, 'blockers'), show(plan)).toEqual([]);
      const consent = consentOf(plan);
      const routes = (Array.isArray(consent.capabilities) ? consent.capabilities : []).filter(isRecord).filter((entry) => entry.kind === 'route');
      const pay = routes.find((entry) => entry.key === 'pay');
      expect(pay, show(plan)).toMatchObject({ actsFor: 'caller', principal: true });
      expect(String(pay?.disclosure)).toContain('uses its own access');
      expect(String(pay?.disclosure)).toContain('portal users included');
      const widened = consent.widened;
      expect(widened as Json[], show(plan)).toContainEqual(expect.objectContaining({ kind: 'capability', file: ROUTES_FILE, pointer: '/routes/0' }));
    } finally {
      await uninstall(request, admin, target);
      await dropVersion(request, admin, upgrade);
      await dropScratch(request, admin, scratch);
    }
  });

  test("a principal route's call carries the principal token beside the delegated token, bound by pth", async ({ request, moduleFixture }) => {
    // spec C24, C25 (1), (3)
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-carry');
      const callerId = await meId(request, admin);
      const received = await callRoute(request, admin, target, PAY);
      const delegated = accessTokenOf(received);
      const acting = principalTokenOf(received);
      expect(decodeJwt(delegated).claims).toMatchObject({ sub: storedId('usr', callerId), auth_method: 'delegated' });
      const claims = decodeJwt(acting).claims;
      expect(claims).toMatchObject({ sub: storedId('usr', target.principalId), auth_method: 'service' });
      // an ordinary principal token: nothing in it names the caller or the route
      expect(JSON.stringify(claims)).not.toContain(storedId('usr', callerId));
      expect(claims).not.toHaveProperty('act');
      const assertion = decodeJwt(assertionOf(received)).claims;
      expect(assertion.ath).toBe(athOf(delegated));
      expect(assertion.pth).toBe(athOf(acting));
      expect(isRecord(assertion.route) && assertion.route.actsFor).toBe('caller');
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('an acting route without principal, and a route without actsFor, carry no principal token', async ({ request, moduleFixture }) => {
    // spec C25 (4)
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-none');
      for (const rest of [ACT, PLAIN]) {
        const received = await callRoute(request, admin, target, rest);
        expect(received.headers['kn-principal-token'], rest).toBeUndefined();
        expect(decodeJwt(assertionOf(received)).claims, rest).not.toHaveProperty('pth');
      }
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('the principal token expires no later than the delegated token', async ({ request, moduleFixture }) => {
    // spec C24, C25 (1)
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-exp');
      for (let n = 0; n < 2; n += 1) {
        // the second call takes the cached pair
        const received = await callRoute(request, admin, target, PAY);
        const delegated = decodeJwt(accessTokenOf(received)).claims;
        const acting = decodeJwt(principalTokenOf(received)).claims;
        expect(Number(acting.exp)).toBeLessThanOrEqual(Number(delegated.exp));
        expect(Number(acting.exp) - Number(acting.iat)).toBeLessThanOrEqual(900 + 5);
      }
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test("a caller's Kn-Principal-Token header never reaches the module", async ({ request, moduleFixture }) => {
    // spec C25 (5)
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-reserved');
      const forged = 'acc-p501-forged-principal-token';
      for (const rest of [PAY, PLAIN]) {
        target.space.serve(`routes/${rest.replace(/^\//, '')}`, { status: 200, contentType: 'application/json', body: '{"ok":true}' });
        const status = await routeGet(request, admin, target.moduleId, rest, admin.token, 'application/json', { 'Kn-Principal-Token': forged });
        expect(status, rest).toBe(200);
        const calls = routeCallsOf(target.space, rest);
        expect(calls[calls.length - 1].headers['kn-principal-token'] ?? '', rest).not.toBe(forged);
      }
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('the principal token reaches the API as the install principal within its service grants only', async ({ request, moduleFixture }) => {
    // spec C26
    let target: Install | null = null;
    let granted: Scratch | null = null;
    let other: Scratch | null = null;
    try {
      granted = await scratchCollection(request, admin, 'acc_p501p_granted');
      other = await scratchCollection(request, admin, 'acc_p501p_other');
      target = await installPrincipal(request, moduleFixture, 'p501p-reach', granted);
      const received = await callRoute(request, admin, target, PAY);
      const principal = bearer('acting principal token', principalTokenOf(received));
      const delegated = bearer('delegated token', accessTokenOf(received));
      expect(await meId(request, principal)).toBe(target.principalId);
      // the principal's grant reaches what the delegated token (no delegated grants) is refused
      expect((await call(request, principal, 'GET', `/api/${granted.name}`)).status).toBe(200);
      expect((await call(request, delegated, 'GET', `/api/${granted.name}`)).status).toBe(403);
      expect((await call(request, principal, 'GET', `/api/${other.name}`)).status).toBe(403);
    } finally {
      await uninstall(request, admin, target);
      await dropScratch(request, admin, granted);
      await dropScratch(request, admin, other);
    }
  });

  test('disabling the install ends the principal token', async ({ request, moduleFixture }) => {
    // spec C26, A5
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-disable');
      const principal = bearer('acting principal token', principalTokenOf(await callRoute(request, admin, target, PAY)));
      expect((await call(request, principal, 'GET', '/api/me')).status).toBe(200);
      await setEnabled(request, admin, target, false);
      const last = await until(() => call(request, principal, 'GET', '/api/me'), (result) => result.status === 401, REVOCATION_MS);
      expect(last.status).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('uninstalling the install ends the principal token', async ({ request, moduleFixture }) => {
    // spec C26, A5
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-uninstall');
      const principal = bearer('acting principal token', principalTokenOf(await callRoute(request, admin, target, PAY)));
      await uninstall(request, admin, target);
      target = null;
      const last = await until(() => call(request, principal, 'GET', '/api/me'), (result) => result.status === 401, REVOCATION_MS);
      expect(last.status).toBe(401);
    } finally {
      await uninstall(request, admin, target);
    }
  });

  test('the issue is audited with the caller, the module and the route', async ({ request, moduleFixture }) => {
    // spec C28
    let target: Install | null = null;
    try {
      target = await installPrincipal(request, moduleFixture, 'p501p-audit');
      const callerId = await meId(request, admin);
      await callRoute(request, admin, target, PAY);
      const { installId, principalId } = target;
      // audit-event.v1: the actor and the principal acted through are `actor` and `actorVia`
      const ours = (event: Resource): boolean =>
        relatedId(event, 'actor') === callerId &&
        relatedId(event, 'actorVia') === principalId &&
        JSON.stringify(event.attributes.details ?? {}).includes(storedId('tmo', installId));
      const found = await until(
        () => call(request, admin, 'GET', '/api/audit-events?filter[eventType][eq]=acting-principal-token.issued&sort=-createdAt&page[size]=50'),
        (result: ApiResult) => result.status === 200 && resourcesOf(result).some(ours),
        30_000,
      );
      const event = resourcesOf(found).find(ours);
      expect(event, show(found)).toBeDefined();
      expect(event?.attributes.actorType).toBe('user');
      expect(event?.attributes.details).toMatchObject({ route: 'pay', tenantModule: storedId('tmo', installId) });
    } finally {
      await uninstall(request, admin, target);
    }
  });
});
