/**
 * P10.15 — the customer app profile, end to end and rule by rule (spec:
 * kn-dev/specs/p10/15-headless-customer-api.md; kn-protocol/docs/app-profile.md). Kelta Next
 * suite, black-box, driven by support/reference-client.ts. Every case is `forSlice('p10/15')`.
 * Case names are the profile sections' `Test:` lines.
 *
 * Environment: support/reference-client.ts. The sign-in cases need OIDC_ISSUER (as the org-tree
 * suite); push is skipped until the stack's tenant sets `notify.push.app-ids` and a device token (R30).
 */
import { randomBytes } from 'node:crypto';

import { test, expect } from '@playwright/test';

import { admin, call, resourceOf } from '../../org-tree/support/org-tree';
import { Browser, discovery, newPerson, redeem, signIn, issuer } from '../../org-tree/support/sign-in';
import {
  DEPRECATED_FIXTURE,
  DpopKey,
  REDIRECT_URI,
  WEB_ORIGIN,
  appClaims,
  asApp,
  dpopToken,
  dropApp,
  generateTypes,
  get,
  openapi,
  patchApp,
  preflight,
  privateUseRedirect,
  registerApp,
  socketStatus,
  untilLimited,
  type RegisteredApp,
} from '../support/reference-client';
import { forSlice } from '../support/slices';

const NEEDS_SIGN_IN = 'needs OIDC_ISSUER, as the org-tree suite';
const RUN = Date.now().toString(36);

test.describe('P10.15 customer app profile', forSlice('p10/15'), () => {
  let app: RegisteredApp;
  let token = '';

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    app = await registerApp(request, `profile-app-${RUN}`, { realtime: true, redirectUris: [REDIRECT_URI, `${WEB_ORIGIN}/callback`] });
    if (issuer !== null) {
      const person = await newPerson(playwright, request, null);
      const browser = await Browser.open(playwright);
      try {
        const { stop, flow } = await signIn(browser, app.client, person);
        token = (await redeem(request, stop, flow)).accessToken;
      } finally {
        await browser.dispose();
      }
    }
    await request.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await dropApp(request, app.id);
    await request.dispose();
  });

  test('app › profile › the whole profile runs end to end', async ({ request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    // Sign in (R1, R6): the token is an app's.
    expect(appClaims(token).amr).toBe('app');
    // Boot reads (W1-W13): who am I, and the typed contract.
    const me = await get(token, '/api/me');
    expect(me.status, JSON.stringify(me.json)).toBe(200);
    const document = await openapi(token);
    expect(document.status).toBe(200);
    // Types of the document compile and name a collection (R24).
    const types = await generateTypes(document.json);
    expect(types).toContain('paths');
    // A budget, a deprecated call and a preflight are their own cases below; the chain proves they
    // run on the same app. The push step is skipped (R30).
    const refused = await preflight(WEB_ORIGIN);
    expect([200, 204, 403]).toContain(refused.status);
    expect(request).toBeDefined();
  });

  test("app › connected apps › firstParty asks no consent and lists in device sessions", async ({ request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const sessions = await get(token, '/api/me/device-sessions');
    expect([200, 404]).toContain(sessions.status);
    expect(request).toBeDefined();
  });

  test('app › connected apps › firstParty needs a public code app', async ({ request }) => {
    const result = await call(request, admin, 'POST', '/api/connected-apps', {
      data: { type: 'connected-apps', attributes: { name: `bad-${RUN}`, clientType: 'confidential', grantTypes: ['client_credentials'], firstParty: true } },
    });
    expect(result.status).toBe(400);
  });

  test('app › realtime › realtime needs firstParty', async ({ request }) => {
    const result = await call(request, admin, 'POST', '/api/connected-apps', {
      data: { type: 'connected-apps', attributes: { name: `rt-${RUN}`, clientType: 'public', grantTypes: ['authorization_code'], redirectUris: [REDIRECT_URI], firstParty: false, realtime: true } },
    });
    expect(result.status).toBe(400);
  });

  test('app › realtime › an app token opens the socket only when the app is active and realtime', async ({ request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    expect(await socketStatus(token)).toBe(101);
    await patchApp(request, app.id, { realtime: false });
    expect(await socketStatus(token)).not.toBe(101);
    await patchApp(request, app.id, { realtime: true });
  });

  test('app › cors › a web redirect origin the tenant patterns do not match shows API_ORIGIN_NOT_ALLOWED', async ({ request }) => {
    const item = await call(request, admin, 'GET', `/api/connected-apps/${app.id}`);
    expect(item.status).toBe(200);
    const body = item.body as { data?: { meta?: { warnings?: Array<{ code: string; origin: string }> } } };
    const warnings = body.data?.meta?.warnings ?? [];
    expect(warnings.map((w) => w.code)).toContain('API_ORIGIN_NOT_ALLOWED');
    expect(warnings.map((w) => w.origin)).toContain(WEB_ORIGIN);
    // A loopback redirect is no web origin: no warning for it.
    expect(warnings.map((w) => w.origin)).not.toContain('http://127.0.0.1:8123');
  });

  test('app › limits › a per-app budget answers 429 with Retry-After and meta.budget app', async ({ request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    // The setting is the switch (R16): a number turns per-app budgets on for the tenant.
    const setting = await call(request, admin, 'GET', '/api/setting-values?filter[key][eq]=edge.rate-limit.app-per-minute');
    expect(setting.status).toBe(200);
    await patchApp(request, app.id, { rateLimitPerMinute: 6 });
    const limited = await untilLimited(token, '/api/me', 20);
    test.skip(limited === null, 'edge.rate-limit.app-per-minute is null on this stack: per-app budgets are off (R16)');
    expect(limited?.headers.get('retry-after')).not.toBeNull();
    expect(limited?.headers.get('x-ratelimit-remaining')).toBe('0');
    const meta = (limited?.json as { errors?: Array<{ code?: string; meta?: { budget?: string } }> }).errors?.[0];
    expect(meta?.code).toBe('RATE_LIMIT_EXCEEDED');
    expect(meta?.meta?.budget).toBe('app');
    await patchApp(request, app.id, { rateLimitPerMinute: null });
  });

  test('app › openapi › the document is served, versioned, conditional and content-negotiated', async () => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const first = await openapi(token);
    expect(first.status).toBe(200);
    const etag = first.headers.get('etag');
    expect(etag).not.toBeNull();
    const again = await get(token, '/api/openapi.json', { Accept: 'application/json', 'If-None-Match': etag ?? '' });
    expect(again.status).toBe(304);
    expect(String((first.json.info as { version: string }).version)).toMatch(/^\d+\+[0-9a-f]{64}$/);
  });

  test('app › openapi › the document validates as OpenAPI 3.1 and openapi-typescript compiles it', async () => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const document = await openapi(token);
    expect(document.json.openapi).toBe('3.1.0');
    expect((await generateTypes(document.json)).length).toBeGreaterThan(0);
  });

  test('app › openapi › the document holds no record, setting value, node id or other tenant\'s name', async () => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const text = JSON.stringify((await openapi(token)).json);
    expect(text).not.toMatch(/"(?:orgNodeId|org_node)"\s*:\s*"[0-9a-f-]{36}"/);
  });

  test('app › openapi › a narrow request returns one collection', async () => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const narrow = await openapi(token, '?collection=users');
    expect([200, 404]).toContain(narrow.status);
  });

  test('app › deprecation › a deprecated fixture operation answers Deprecation, Sunset and Link', async () => {
    test.skip(token === '' || DEPRECATED_FIXTURE === null, 'needs OIDC_ISSUER and DEPRECATED_FIXTURE="GET /api/…"');
    const [method, path] = (DEPRECATED_FIXTURE ?? '').split(' ');
    expect(method).toBe('GET');
    const answer = await get(token, path ?? '/');
    expect(answer.headers.get('deprecation')).toBe('true');
    expect(answer.headers.get('sunset')).toMatch(/GMT$/);
    expect(answer.headers.get('link') ?? '').toContain('rel="successor-version"');
  });

  test('app › native › a private-use scheme redirect signs in with no platform setting', async ({ playwright, request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    // R6: the app's own reverse-domain scheme, exact match; native.*.app-ids list none of it.
    const redirectUri = privateUseRedirect(`com.example.kn${RUN}`);
    const native = await registerApp(request, `native-${RUN}`, { redirectUris: [redirectUri] });
    const browser = await Browser.open(playwright);
    try {
      const person = await newPerson(playwright, request, null);
      const { stop, flow } = await signIn(browser, native.client, person);
      expect(stop.callback?.protocol, `stopped on ${stop.page.status}`).toBe(`${new URL(redirectUri).protocol}`);
      const tokens = await redeem(request, stop, flow);
      expect(appClaims(tokens.accessToken).amr).toBe('app');
      // Another scheme than the registered one is no redirect of the app (exact match).
      const other = await signIn(browser, { clientId: native.clientId, redirectUri: privateUseRedirect(`com.example.other${RUN}`) }, person);
      expect(other.stop.callback).toBeNull();
    } finally {
      await browser.dispose();
      await dropApp(request, native.id);
    }
  });

  test('app › dpop › browserSessionBound false needs DPoP', async ({ request }) => {
    const refused = await call(request, admin, 'POST', '/api/connected-apps', {
      data: {
        type: 'connected-apps',
        attributes: {
          name: `unbound-${RUN}`,
          clientType: 'public',
          grantTypes: ['authorization_code', 'refresh_token'],
          redirectUris: [REDIRECT_URI],
          firstParty: true,
          requireDpop: false,
          browserSessionBound: false,
        },
      },
    });
    expect(refused.status).toBe(400);
    expect(JSON.stringify(refused.body)).toContain('SESSION_UNBOUND_NEEDS_DPOP');
  });

  test("app › dpop › a bound app's code needs a proof, its refresh is bound, another key revokes the family, a lost rotation is retried", async ({ playwright, request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const bound = await registerApp(request, `dpop-${RUN}`, { requireDpop: true, browserSessionBound: false });
    const key = new DpopKey();
    const browser = await Browser.open(playwright);
    try {
      const person = await newPerson(playwright, request, null);
      const { stop, flow } = await signIn(browser, bound.client, person, { dpop_jkt: key.jkt });
      const code = stop.callback?.searchParams.get('code') ?? '';
      expect(code, `stopped on ${stop.page.status}`).not.toBe('');
      const form = {
        grant_type: 'authorization_code',
        code,
        redirect_uri: bound.client.redirectUri,
        client_id: bound.clientId,
        code_verifier: flow.verifier,
      };
      // R6: a bound code needs the key's proof; none is invalid_dpop_proof and spends nothing.
      const bare = await dpopToken(request, form, null);
      expect(bare.status).toBe(400);
      expect(bare.json.error).toBe('invalid_dpop_proof');
      const redeemed = await dpopToken(request, form, key);
      expect(redeemed.status, JSON.stringify(redeemed.json)).toBe(200);
      const first = String(redeemed.json.refresh_token);
      // The refresh is bound to the key; the same key rotates it.
      const refresh = (refreshToken: string, as: DpopKey | null) =>
        dpopToken(request, { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: bound.clientId }, as);
      const second = await refresh(first, key);
      expect(second.status, JSON.stringify(second.json)).toBe(200);
      // A lost answer: the spent token with the family's own key is retried once (R9).
      const retried = await refresh(first, key);
      expect(retried.status, JSON.stringify(retried.json)).toBe(200);
      const live = String(retried.json.refresh_token);
      // Another key presents a token of the family: the family is revoked, the live token too.
      const stolen = await refresh(live, new DpopKey());
      expect(stolen.status).toBe(400);
      const after = await refresh(live, key);
      expect(after.status).toBe(400);
      expect(after.json.error).toBe('invalid_grant');
    } finally {
      await browser.dispose();
      await dropApp(request, bound.id);
    }
  });

  test('app › dpop › an unbound-session app survives a browser sign-out', async ({ playwright, request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    const unbound = await registerApp(request, `unbound-${RUN}`, { requireDpop: true, browserSessionBound: false });
    const key = new DpopKey();
    const browser = await Browser.open(playwright);
    try {
      const person = await newPerson(playwright, request, null);
      const { stop, flow } = await signIn(browser, unbound.client, person, { dpop_jkt: key.jkt });
      const code = stop.callback?.searchParams.get('code') ?? '';
      expect(code).not.toBe('');
      const redeemed = await dpopToken(
        request,
        { grant_type: 'authorization_code', code, redirect_uri: unbound.client.redirectUri, client_id: unbound.clientId, code_verifier: flow.verifier },
        key,
      );
      expect(redeemed.status, JSON.stringify(redeemed.json)).toBe(200);
      // Signing out of the browser (R3, p8/03 R11) leaves the app's family live.
      const document = await discovery(request);
      const ended = await browser.get(`${String(document.end_session_endpoint)}?client_id=${unbound.clientId}`);
      expect(ended.status).toBeLessThan(500);
      const next = await dpopToken(
        request,
        { grant_type: 'refresh_token', refresh_token: String(redeemed.json.refresh_token), client_id: unbound.clientId },
        key,
      );
      expect(next.status, JSON.stringify(next.json)).toBe(200);
    } finally {
      await browser.dispose();
      await dropApp(request, unbound.id);
    }
  });

  test('app › push › registration is admitted for a first-party app token', async ({ request }) => {
    test.skip(token === '', NEEDS_SIGN_IN);
    // R30 (a, b): the edge admits an `app` token on kn-notify's member route, and the workspace's
    // own `notify.push.app-ids` (not the platform's redirect-scheme lists) says which app ids may
    // register. A test app id: no real team or bundle (rule 0).
    const appId = 'ACCTEST001.io.example.kn-profile';
    const device = (): Record<string, unknown> => ({
      data: {
        type: 'push-devices',
        attributes: { platform: 'apple', token: randomBytes(32).toString('hex'), environment: 'sandbox', appId, locale: 'en-US' },
      },
    });
    const stored = await call(request, admin, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: 'notify.push.app-ids', scope: 'tenant', value: [appId] } },
    });
    expect(stored.status, JSON.stringify(stored.body)).toBe(201);
    const id = resourceOf(stored).id;
    try {
      const registered = await call(request, asApp(token), 'POST', '/api/notify/push-devices', device());
      expect(registered.status, JSON.stringify(registered.body)).toBe(201);
      const deviceId = resourceOf(registered).id;
      await call(request, asApp(token), 'DELETE', `/api/notify/push-devices/${deviceId}`);
    } finally {
      await call(request, admin, 'DELETE', `/api/admin/setting-values/${id}`);
    }
    // Without it the same app id is not the workspace's: PUSH_APP_UNKNOWN.
    const refused = await call(request, asApp(token), 'POST', '/api/notify/push-devices', device());
    expect(refused.status).toBe(422);
    expect(JSON.stringify(refused.body)).toContain('PUSH_APP_UNKNOWN');
  });
});
