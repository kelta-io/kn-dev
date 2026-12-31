/**
 * P9.10 — custom hosts at the edge and in kn-identity: resolution without the slug, what a custom
 * host serves, TLS and SNI, the SPA's callback, the host node's brand and preferred assignment
 * (spec: kn-dev/specs/p9/10-custom-domains.md → Resolving a host, kn-identity: R6, R15, R19–R22,
 * R24, R25, R27–R31, C7–C10, C19). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts, support/sign-in.ts and support/domains.ts. Every case but one
 * needs DNS_STAND_IN_URL (an ACTIVE host needs its proof). EDGE_TLS_URL opens the TLS cases and
 * sends every custom-host request through the TLS listener; OIDC_* with OIDC_SPA_CLIENT_ID open
 * the sign-in cases; tenant B opens one case.
 */
import { expectNoCode } from '../../support/no-code';
import { test, expect, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  expectStatus,
  isRecord,
  ownRootNodeId,
  resourceOf,
  RUN,
  SETTLE_MS,
  shapeTypeNames,
  shapeTypes,
  tenantB,
} from '../support/org-tree';
import {
  activate,
  addDomain,
  CERT_BOUND_MS,
  clearProofs,
  deleteDomain,
  DNS_WAIT,
  dnsStandIn,
  dropDomains,
  edgeTlsUrl,
  edgeUrl,
  errorCodes,
  eventually,
  handshake,
  hostRequest,
  jsonOf,
  SPA_WAIT,
  spaClientId,
  testHost,
  TLS_WAIT,
} from '../support/domains';
import { BRAND_NAME, dropValues, setNodeValue } from '../support/branding';
import {
  assign,
  assignmentsOf,
  Browser,
  choose,
  claimId,
  claimsOf,
  follow,
  issuer,
  authorizeUrl,
  newPerson,
  oidcClient,
  pickerOf,
  profileIdOf,
  retire,
  signIn,
  SIGN_IN_WAIT,
  type OidcClient,
  type Person,
  type Stop,
  type Flow,
} from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

/** The slug of tenant A: the last path segment of API_BASE_URL ("<edge>/<slug>"). */
function slugOfA(): string {
  return new URL(admin.base).pathname.replace(/\/+$/, '').split('/').pop() ?? '';
}

/** The platform SPA, with its callback on `host`. */
function spaAt(host: string, scheme = 'https'): OidcClient {
  return { clientId: spaClientId as string, redirectUri: `${scheme}://${host}/auth/callback` };
}

/** The first page an unauthenticated authorization request of `client` stops on. */
async function firstStop(playwright: Parameters<Parameters<typeof test>[2]>[0]['playwright'], request: APIRequestContext, client: OidcClient, extra: Record<string, string> = {}): Promise<Stop> {
  const browser = await Browser.open(playwright);
  try {
    const { url } = await authorizeUrl(request, client, extra);
    return await follow(browser, url, client, null);
  } finally {
    await browser.dispose();
  }
}

interface HostTokens {
  readonly status: number;
  readonly json: Record<string, unknown>;
  /** The refresh cookie's `Set-Cookie` line, or null. */
  readonly cookie: string | null;
}

/** The refresh cookie's `Set-Cookie` line (spec p1/09b: `__Secure-kn_rt`, or `kn_rt` on http). */
function refreshCookieOf(headers: Record<string, string | string[] | undefined>): string | null {
  const lines = headers['set-cookie'];
  const all = Array.isArray(lines) ? lines : lines === undefined ? [] : [lines];
  return all.find((line) => /^(__Secure-)?kn_rt=/.test(line)) ?? null;
}

/**
 * A token request through the custom host's `refresh` route (spec R21, R28), as the SPA sends it:
 * its `Origin`, a form body. Never prints the answer's text: it holds tokens.
 */
async function hostToken(host: string, form: Record<string, string>, cookie?: string): Promise<HostTokens> {
  const answer = await hostRequest({
    host,
    path: '/oauth2/token',
    method: 'POST',
    headers: {
      'Content-Type': 'application/x-www-form-urlencoded',
      Accept: 'application/json',
      Origin: `https://${host}`,
      ...(cookie === undefined ? {} : { Cookie: cookie }),
    },
    body: new URLSearchParams(form).toString(),
  });
  return { status: answer.status, json: jsonOf(answer), cookie: refreshCookieOf(answer.headers) };
}

/** Redeems the SPA's code through the custom host's token path (spec R26, R28). */
async function redeemOnHost(host: string, stop: Stop, flow: Flow): Promise<HostTokens> {
  expect(stop.callback, `no callback; stopped on ${stop.page.status}: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
  const answer = await hostToken(host, {
    grant_type: 'authorization_code',
    code: (stop.callback as URL).searchParams.get('code') ?? '',
    redirect_uri: flow.client.redirectUri,
    client_id: flow.client.clientId,
    code_verifier: flow.verifier,
  });
  expect(answer.status, `redeem through ${host}: ${String(answer.json.error ?? '')}`).toBe(200);
  return answer;
}

/** Signs `person` in through the SPA with its callback on `host`, picking `assignmentId` if asked. */
async function signInOnHost(
  playwright: Parameters<Parameters<typeof test>[2]>[0]['playwright'],
  request: APIRequestContext,
  host: string,
  person: Person,
): Promise<{ stop: Stop; flow: Flow }> {
  const browser = await Browser.open(playwright);
  try {
    const spa = spaAt(host);
    const { url, flow } = await authorizeUrl(request, spa);
    return { stop: await follow(browser, url, spa, person), flow };
  } finally {
    await browser.dispose();
  }
}

test.describe('P9.10 custom hosts', forSlice('p9/10'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('a pending host is not a custom host', async ({ request }) => {
    // R19, C14: a PENDING row changes nothing at the edge; host.json is 404 for it, as on any platform host
    test.skip(edgeUrl === null, 'needs API_BASE_URL or EDGE_URL');
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const host = testHost('h1');
      await addDomain(request, host, root, owned);
      const answer = await hostRequest({ host, path: '/ui/shell/host.json', via: 'plain' });
      expect(answer.status, answer.text.slice(0, 200)).toBe(404);
      const platformHost = new URL(edgeUrl as string).host;
      expect((await hostRequest({ host: platformHost, path: '/ui/shell/host.json', via: 'plain' })).status, 'a platform host').toBe(404);
    } finally {
      await dropDomains(request, owned);
    }
  });

  test.describe('with an active host', () => {
    test.skip(dnsStandIn === null, DNS_WAIT);
    // Above the suite's 300 s: activating a host waits for its checks and, with TLS, its certificate.
    test.describe.configure({ timeout: 300_000 + CERT_BOUND_MS });

    test('an active host serves its tenant without the slug', async ({ request }) => {
      // R20, R21, R25, C9, C10, C19: /api/me on the host is tenant A's, with a token minted on the platform host,
      // with or without the holder's slug
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h2');
        await activate(request, host, root, owned, proofs);
        const me = await call(request, admin, 'GET', '/api/me');
        expectStatus(me, 200);
        const onHost = await eventually(
          () => hostRequest({ host, path: '/api/me', token: admin.token }),
          (answer) => answer.status === 200,
          SETTLE_MS,
        );
        expect(onHost.status, onHost.text.slice(0, 300)).toBe(200);
        const data = jsonOf(onHost).data;
        expect(isRecord(data) ? data.id : null, "the same caller, in tenant A").toBe(resourceOf(me).id);
        // C19: the holder's own slug may stay in the path, so JSON:API links (/{slug}/api/…) work on the host
        const withSlug = await hostRequest({ host, path: `/${slugOfA()}/api/me`, token: admin.token });
        expect(withSlug.status, withSlug.text.slice(0, 300)).toBe(200);
        const linked = jsonOf(withSlug).data;
        expect(isRecord(linked) ? linked.id : null).toBe(resourceOf(me).id);
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test("the shell's files and host.json are shared", async ({ request }) => {
      // R21, R24: host.json names the slug, no-store; the shell's config.json answers on the host
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h3');
        await activate(request, host, root, owned, proofs);
        const hostJson = await eventually(
          () => hostRequest({ host, path: '/ui/shell/host.json', headers: { Accept: 'application/json' } }),
          (answer) => answer.status === 200,
          SETTLE_MS,
        );
        expect(hostJson.status, hostJson.text.slice(0, 200)).toBe(200);
        expect(jsonOf(hostJson)).toEqual({ slug: slugOfA() });
        expect(String(hostJson.headers['cache-control'])).toContain('no-store');
        const config = await hostRequest({ host, path: '/ui/shell/config.json', headers: { Accept: 'application/json' } });
        expect(config.status, 'the shell is served on the host').toBe(200);
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test('only the refresh path of the issuer answers on the host', async ({ request }) => {
      // R21, C8: /oauth2/token reaches kn-identity (an OAuth error, not the edge's 404); authorize, discovery
      // and kn-identity's pages never reach kn-identity: like any unknown path they reach the shell's page
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h4');
        await activate(request, host, root, owned, proofs);
        const token = await eventually(
          () =>
            hostRequest({
              host,
              path: '/oauth2/token',
              method: 'POST',
              headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' },
              body: 'grant_type=not-a-grant',
            }),
          (answer) => answer.status !== 404,
          SETTLE_MS,
        );
        expect(token.status, token.text.slice(0, 200)).toBe(400);
        expect(typeof jsonOf(token).error, "kn-identity's OAuth error").toBe('string');
        for (const path of ['/oauth2/authorize?client_id=x', '/.well-known/openid-configuration', '/login']) {
          const answer = await hostRequest({ host, path, headers: { Accept: 'text/html' } });
          expect(answer.headers.location, `${path} does not redirect to a sign-in`).toBeUndefined();
          expect(jsonOf(answer).issuer, `${path} is not kn-identity's discovery`).toBeUndefined();
          expect(answer.text, `${path} is not kn-identity's sign-in form`).not.toMatch(/name=["']password["']/);
        }
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test("another tenant's credential is refused on the host", async ({ request }) => {
      // R20, R35: tenant B's token on tenant A's host is 401, as on tenant A's slug
      test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
      const other = tenantB as NonNullable<typeof tenantB>;
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h5');
        await activate(request, host, root, owned, proofs);
        await eventually(() => hostRequest({ host, path: '/api/me', token: admin.token }), (answer) => answer.status === 200, SETTLE_MS);
        const refused = await hostRequest({ host, path: '/api/me', token: other.token });
        expect(refused.status, refused.text.slice(0, 200)).toBe(401);
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test('a removed host stops routing', async ({ request }) => {
      // R6, R19, R22: after the delete, the host is a platform host (plain) or has no certificate (TLS)
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h6');
        const row = await activate(request, host, root, owned, proofs);
        await eventually(() => hostRequest({ host, path: '/ui/shell/host.json' }), (answer) => answer.status === 200, SETTLE_MS);
        expectStatus(await deleteDomain(request, row.id), 204);
        if (edgeTlsUrl !== null) {
          const gone = await eventually(() => handshake(host), (ended) => ended === 'refused', SETTLE_MS);
          expect(gone, 'no certificate is presented for a removed host').toBe('refused');
        } else {
          const after = await eventually(() => hostRequest({ host, path: '/ui/shell/host.json' }), (answer) => answer.status === 404, SETTLE_MS);
          expect(after.status).toBe(404);
        }
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test('the host gets a certificate from the CA', async ({ request }) => {
      // R15, R22, C5, C6: the TLS listener presents a certificate for exactly the host, chained to the test CA
      test.skip(edgeTlsUrl === null, TLS_WAIT);
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h7');
        await activate(request, host, root, owned, proofs);
        const answer = await eventually(() => hostRequest({ host, path: '/ui/shell/host.json' }), (a) => a.status === 200, SETTLE_MS);
        expect(answer.altNames ?? '', 'the leaf names the host').toContain(`DNS:${host}`);
        if (process.env.CUSTOM_HOST_CA_FILE !== undefined && process.env.CUSTOM_HOST_CA_FILE !== '') {
          expect(answer.authorized, 'the chain verifies against the test CA').toBe(true);
        }
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test('SNI must match Host', async ({ request }) => {
      // R22: Host ≠ SNI is 421; the plain listener misdirects a custom host; an unknown SNI fails the handshake
      test.skip(edgeTlsUrl === null, TLS_WAIT);
      const root = await ownRootNodeId(request, admin);
      const owned: string[] = [];
      const proofs: string[] = [];
      try {
        const host = testHost('h8');
        await activate(request, host, root, owned, proofs);
        await eventually(() => hostRequest({ host, path: '/ui/shell/host.json' }), (a) => a.status === 200, SETTLE_MS);
        const crossed = await hostRequest({ host: testHost('h8-other'), servername: host, path: '/ui/shell/host.json', via: 'tls' });
        expect(crossed.status).toBe(421);
        expect(errorCodes(crossed)).toContain('MISDIRECTED_REQUEST');
        const plain = await hostRequest({ host, path: '/ui/shell/host.json', via: 'plain' });
        expect(plain.status, 'a custom host on the plain listener').toBe(421);
        expect(await handshake(testHost('h8-unknown')), 'no default certificate: a TLS alert').toBe('refused');
      } finally {
        await dropDomains(request, owned);
        await clearProofs(proofs);
      }
    });

    test.describe('sign-in', () => {
      test.skip(issuer === null || oidcClient === null || spaClientId === null, `${SIGN_IN_WAIT}; ${SPA_WAIT}`);

      test('the SPA accepts its callback on an active host only', async ({ playwright, request }) => {
        // R27: https://<active host>/auth/callback reaches the sign-in page; a pending host, http and another path do not
        const root = await ownRootNodeId(request, admin);
        const owned: string[] = [];
        const proofs: string[] = [];
        try {
          const host = testHost('h9');
          await activate(request, host, root, owned, proofs);
          const accepted = await eventually(
            () => firstStop(playwright, request, spaAt(host)),
            (stop) => stop.page.status === 200,
            SETTLE_MS,
          );
          expect(accepted.page.status, accepted.page.text.slice(0, 300)).toBe(200);
          expect(accepted.page.text, 'the sign-in form').toMatch(/name=["']password["']/);
          const pending = testHost('h9-pending');
          await addDomain(request, pending, root, owned);
          const refusals: Array<[string, OidcClient]> = [
            ['a pending host', spaAt(pending)],
            ['http', spaAt(host, 'http')],
            ['another path', { clientId: spaClientId as string, redirectUri: `https://${host}/auth/other` }],
          ];
          for (const [label, client] of refusals) {
            const stop = await firstStop(playwright, request, client);
            expectNoCode(stop.callback, `${label}: no redirect to the client`);
            expect(stop.page.status, `${label}: ${stop.page.text.slice(0, 200)}`).toBe(400);
          }
        } finally {
          await dropDomains(request, owned);
          await clearProofs(proofs);
        }
      });

      test("the sign-in page wears the host node's brand", async ({ playwright, request }) => {
        // R29, R30, C12: a host at customer A shows A's inherited brand with no hint; a sibling's hint is ignored
        test.skip(!sliceBuilt('p9/08'), 'needs p9/08 (node branding) built');
        const types = shapeTypes('h10');
        await createShapeTypes(request, admin, types);
        const root = await ownRootNodeId(request, admin);
        const resellerA = await createNode(request, admin, `reseller h10a ${RUN}`, types.reseller, root);
        const customerA = await createNode(request, admin, `customer h10a ${RUN}`, types.customer, resellerA);
        const resellerB = await createNode(request, admin, `reseller h10b ${RUN}`, types.reseller, root);
        const owned: string[] = [];
        const proofs: string[] = [];
        const values: string[] = [];
        try {
          const brand = `Brand h10 ${RUN}`;
          values.push(await setNodeValue(request, BRAND_NAME, resellerA, brand));
          const host = testHost('h10');
          await activate(request, host, customerA, owned, proofs);
          const page = await eventually(
            () => firstStop(playwright, request, spaAt(host)),
            (stop) => (stop.page.title ?? '').includes(brand),
            SETTLE_MS,
          );
          expect(page.page.title ?? '', "the host node's inherited brand").toContain(brand);
          const hinted = await firstStop(playwright, request, spaAt(host), { kn_org_node: resellerB });
          expect(hinted.page.title ?? '', "a sibling's hint never brands the customer's host").toContain(brand);
        } finally {
          await dropDomains(request, owned);
          await clearProofs(proofs);
          await dropValues(request, values);
          await cleanUp(request, admin, [customerA, resellerA, resellerB], shapeTypeNames(types));
        }
      });

      test('the host node prefers its own assignment', async ({ playwright, request }) => {
        // R31: last used at the root, signing in through the customer's host binds the customer assignment, with no picker
        const types = shapeTypes('h11');
        await createShapeTypes(request, admin, types);
        const root = await ownRootNodeId(request, admin);
        const reseller = await createNode(request, admin, `reseller h11 ${RUN}`, types.reseller, root);
        const owned: string[] = [];
        const proofs: string[] = [];
        const users: string[] = [];
        try {
          const person = await newPerson(playwright, request, 'Standard User');
          users.push(person.id);
          const [rootRow] = await assignmentsOf(request, person.id);
          const atNode = await assign(request, person.id, reseller, await profileIdOf(request, 'Standard User'));
          const host = testHost('h11');
          await activate(request, host, reseller, owned, proofs);
          const browser = await Browser.open(playwright);
          try {
            const first = await signIn(browser, oidcClient as OidcClient, person, { prompt: 'select_account' });
            await choose(browser, first.stop.page, oidcClient as OidcClient, rootRow.id);
          } finally {
            await browser.dispose();
          }
          const { stop, flow } = await signInOnHost(playwright, request, host, person);
          expect(pickerOf(stop.page), 'no picker: one live assignment at or below the host node').toBeNull();
          const answer = await redeemOnHost(host, stop, flow);
          expect(claimsOf(String(answer.json.access_token)).org_assignment).toBe(claimId(atNode));
        } finally {
          await retire(request, users);
          await dropDomains(request, owned);
          await clearProofs(proofs);
          await cleanUp(request, admin, [reseller], shapeTypeNames(types));
        }
      });

      test('the refresh cookie lives on the host', async ({ playwright, request }) => {
        // R28, C7, C8: redeemed and refreshed through the host; the cookie's Path is /oauth2/ there,
        // and the tokens' iss is still the tenant's issuer
        const root = await ownRootNodeId(request, admin);
        const owned: string[] = [];
        const proofs: string[] = [];
        const users: string[] = [];
        try {
          const person = await newPerson(playwright, request, 'Standard User');
          users.push(person.id);
          const host = testHost('h12');
          await activate(request, host, root, owned, proofs);
          const { stop, flow } = await signInOnHost(playwright, request, host, person);
          const redeemed = await redeemOnHost(host, stop, flow);
          expect(redeemed.json.refresh_token, 'the SPA gets its refresh token as a cookie only').toBeUndefined();
          expect(redeemed.cookie, 'the refresh cookie is set').not.toBeNull();
          expect(redeemed.cookie as string).toMatch(/;\s*Path=\/oauth2\/(;|$)/i);
          expect(redeemed.cookie as string).not.toMatch(/;\s*Domain=/i);
          expect(claimsOf(String(redeemed.json.access_token)).iss, 'one issuer per tenant (C7)').toBe(issuer);
          const pair = (redeemed.cookie as string).split(';')[0];
          const refreshed = await hostToken(host, { grant_type: 'refresh_token', client_id: spaClientId as string }, pair);
          expect(refreshed.status, `refresh through ${host}: ${String(refreshed.json.error ?? '')}`).toBe(200);
          expect(claimsOf(String(refreshed.json.access_token)).iss).toBe(issuer);
          expect(refreshed.cookie, 'the refresh rotates the cookie').not.toBeNull();
        } finally {
          await retire(request, users);
          await dropDomains(request, owned);
          await clearProofs(proofs);
        }
      });
    });
  });
});
