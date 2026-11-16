import { credentialText, credentialRequest } from '../../support/credential-results';
/**
 * P1.09b — shared helpers for the 09b specs in ../tests (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, reviewed 2026-11-01). Not a test file.
 *
 * It re-exports ./identity.ts (P1.09a's environment, slice gating, the OIDC browser driver, JWT
 * checks, and the API, claim-link and setting fixtures) and adds refresh, end-session,
 * revocation, refresh-cookie, edge and password-change helpers.
 *
 * Kelta Next only. The refresh and end-session cases that were `@contract` in kn-acceptance
 * (`api/tests/endpoints/oidc-sessions.spec.ts`) are ported into ../tests/refresh.spec.ts and
 * ../tests/sign-out.spec.ts (kn-dev spec ops/acceptance-in-kn-dev §4). Every 09b case needs slices 09a and 09b and skips with
 * "runs when 09b / 09a land" until KN_SLICES lists both (`gateOnIdentitySlices('09b')`). It runs
 * on P1.09a's test stack once 09b lands, and its edge checks join once slice 10 lands
 * (`edgeChecks()`: the test edge has no revocation view).
 *
 * Nothing install-specific is written in a test: client ids, slugs, hosts and accounts come from
 * the environment (agent guide rule 0).
 *
 * Environment, beyond ./identity.ts's:
 *   OIDC_SPA_CLIENT_ID, OIDC_SPA_REDIRECT_URI
 *                      the platform SPA client and a callback it accepts for the OIDC_ISSUER
 *                      tenant (as in P1.09a). (spec 11 review 2026-11-01) On Kelta Next it is a
 *                      refreshTokenCookie client (spec Refresh cookie, C19): the refresh-cookie
 *                      cases use it there.
 *   OIDC_REFRESH_CLIENT_ID, OIDC_REFRESH_REDIRECT_URI
 *                      (spec 11 review 2026-11-01) optional. A public client with refresh tokens in
 *                      the token answer's body, the `redirect-origin` post-logout rule and a
 *                      callback for the OIDC_ISSUER tenant. Default: OIDC_SPA_*, which is not
 *                      such a client on Kelta Next: set them to the test client the
 *                      stack's setup adds to identity.clients (public, refreshTokens true,
 *                      refreshTokenCookie false, the SPA's redirect rule, postLogoutRedirectRule
 *                      redirect-origin): acceptance/platform/identity-refresh-client.sh adds it and
 *                      prints both. Every refresh and end-session case needs it.
 *   OIDC_SPA_ORIGIN    optional. The origin the SPA's token requests send as `Origin`, listed in
 *                      identity.cors.allowed-origins. Default: the origin of OIDC_SPA_REDIRECT_URI.
 *   OIDC_POST_LOGOUT_REDIRECT_URI
 *                      optional. A post-logout URI the SPA client accepts. Default: the origin of
 *                      OIDC_SPA_REDIRECT_URI plus "/?logged_out=true" (today's UI shape,
 *                      kelta-ui AuthContext.tsx logout()).
 *   FOREIGN_POST_LOGOUT_URI
 *                      optional. A URI on an origin no client registers. Default
 *                      "https://post-logout.invalid/" (RFC 2606 reserved name).
 *   REVOCATION_BOUND_MS
 *                      optional, default 1500. How long a revoked access token may still pass the
 *                      edge: the spec's bound is 1 s p99 (§1 "Revocation reaches the edge"), plus
 *                      this driver's 100 ms poll and a request's own latency.
 *   FORCED_ISSUER, FORCED_USERNAME, FORCED_PASSWORD, FORCED_REDIRECT_URI
 *                      an account whose credential is flagged force_change, the issuer of its
 *                      tenant, and a callback of OIDC_CLIENT_ID for that tenant.
 *                      acceptance/platform/identity-sessions.sh makes one when FORCED_PASSWORD is set and
 *                      prints the other three. The forced-change case uses the account up.
 *   FORCED_LOCKOUT_ISSUER, FORCED_LOCKOUT_USERNAME, FORCED_LOCKOUT_REDIRECT_URI
 *                      (review 2026-11-01, finding 9) a second flagged account with the same
 *                      FORCED_PASSWORD, for the change form's lockout case, which locks it.
 *                      acceptance/platform/identity-sessions.sh prints them with the FORCED_* values.
 *   LOCKOUT_THRESHOLD  optional, default 5: the stack's platform value of
 *                      identity.password.lockout-threshold (P1.09a), for the forced accounts'
 *                      tenants, where the suite has no tenant admin to set it.
 *   TENANT_B_ISSUER    P1.09a's second tenant: the cross-tenant case presents this tenant's
 *                      tokens there.
 */
import { randomBytes } from 'node:crypto';
import { expect, type APIRequestContext, type APIResponse, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  Browser,
  authorizeUrl,
  call,
  claimUser,
  codeFlow,
  createUser,
  defaultParams,
  env,
  formWith,
  getDiscovery,
  isRecord,
  newVerifier,
  optional,
  reach,
  redeem,
  runAuthorize,
  signIn,
  slicesBuilt,
  tokenRequest,
  type ApiClient,
  type ApiResult,
  type AuthorizeResult,
  type CodeFlow,
  type Cookie,
  type Credentials,
  type Fetched,
  type Page,
  type Tokens,
} from './identity';

export * from './identity';

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

// ---------------------------------------------------------------------------------------------
// Clients and values
// ---------------------------------------------------------------------------------------------

export interface OidcClient {
  readonly clientId: string;
  readonly redirectUri: string;
}

function clientFrom(idVariable: string, redirectVariable: string): OidcClient | null {
  const clientId = optional(idVariable);
  const redirectUri = optional(redirectVariable);
  return clientId === null || redirectUri === null ? null : { clientId, redirectUri };
}

/**
 * The client the refresh and end-session cases use: refresh tokens in the body, post-logout rule
 * `redirect-origin` (spec Clients). OIDC_REFRESH_*, else OIDC_SPA_* (today's platform SPA).
 * (spec 11 review 2026-11-01) On Kelta Next the platform SPA is a cookie client, so OIDC_REFRESH_*
 * name a test client there.
 */
export const spa: OidcClient | null =
  clientFrom('OIDC_REFRESH_CLIENT_ID', 'OIDC_REFRESH_REDIRECT_URI') ?? clientFrom('OIDC_SPA_CLIENT_ID', 'OIDC_SPA_REDIRECT_URI');

/**
 * (spec 11 review 2026-11-01) The platform SPA (OIDC_SPA_*). On Kelta Next its refresh token is the
 * refresh cookie (spec Refresh cookie, C19).
 */
export const cookieClient: OidcClient | null = clientFrom('OIDC_SPA_CLIENT_ID', 'OIDC_SPA_REDIRECT_URI');

/** The `Origin` the SPA's requests send: OIDC_SPA_ORIGIN, else its callback's origin. */
export function cookieOrigin(client: OidcClient): string {
  return optional('OIDC_SPA_ORIGIN') ?? new URL(client.redirectUri).origin;
}

/** An origin no install lists (RFC 2606 reserved name). */
export const UNLISTED_ORIGIN = 'https://unlisted-origin.invalid';

/**
 * OIDC_CLIENT_ID: a client without refresh tokens and without a post-logout rule. From Phase 5 the
 * seeded CLI client has refresh tokens (spec p5/19 C11), so on a Phase 5 stack it is a copy of the
 * CLI client with `refreshTokens: false` (spec p5/19 C12: the gate's fixtures.sh step 4, or
 * ../platform/identity-refresh-client.sh with NO_REFRESH_CLIENT_ID); before Phase 5, the CLI client.
 */
export function cli(): OidcClient {
  return { clientId: env.clientId, redirectUri: env.redirectUri };
}

export const REVOCATION_BOUND_MS = Number(optional('REVOCATION_BOUND_MS') ?? '1500');

/** The stack's platform identity.password.lockout-threshold (P1.09a; seeded 5). */
export const LOCKOUT_THRESHOLD = Number(optional('LOCKOUT_THRESHOLD') ?? '5');

/**
 * True when the stack's edge has the revocation view: API_BASE_URL is set and slice 10 is built.
 * (P1.09a's test edge, retired with slice 10, had no view: a revoked token passed it.)
 */
export function edgeChecks(): boolean {
  return env.apiBase !== null && slicesBuilt('10');
}

/** A post-logout URI the SPA client accepts. */
export function postLogoutUri(client: OidcClient): string {
  return optional('OIDC_POST_LOGOUT_REDIRECT_URI') ?? `${new URL(client.redirectUri).origin}/?logged_out=true`;
}

export function foreignPostLogoutUri(): string {
  return optional('FOREIGN_POST_LOGOUT_URI') ?? 'https://post-logout.invalid/';
}

/** Skip reasons of this folder, worded like P1.09a's WAITS. */
export const WAITS_09B = {
  spa: 'needs OIDC_REFRESH_CLIENT_ID and OIDC_REFRESH_REDIRECT_URI (or OIDC_SPA_* on today\'s Kelta): a public client with refresh tokens in the body',
  cookie: 'needs OIDC_SPA_CLIENT_ID and OIDC_SPA_REDIRECT_URI: the platform SPA (refresh cookie)',
  edge: "needs API_BASE_URL and slice 10: the edge's revocation view",
  forced: 'needs FORCED_ISSUER, FORCED_USERNAME, FORCED_PASSWORD and FORCED_REDIRECT_URI (acceptance/platform/identity-sessions.sh)',
  forcedLockout:
    'needs FORCED_LOCKOUT_ISSUER, FORCED_LOCKOUT_USERNAME, FORCED_LOCKOUT_REDIRECT_URI and FORCED_PASSWORD (acceptance/platform/identity-sessions.sh)',
} as const;

/** A random value that is not a token kn-identity issued (43 base64url characters, like one). */
export function fakeRefreshToken(): string {
  return randomBytes(32).toString('base64url');
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

async function toFetched(response: APIResponse): Promise<Fetched> {
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : { value: parsed };
  } catch {
    json = {};
  }
  return { status: response.status(), headers: response.headers(), text, json };
}

/** The `error` member of an RFC 6749 error body, or null. */
export function oauthError(answer: Fetched): string | null {
  return typeof answer.json.error === 'string' ? answer.json.error : null;
}

// ---------------------------------------------------------------------------------------------
// Signing in, refreshing
// ---------------------------------------------------------------------------------------------

export interface Signed extends Tokens {
  readonly flow: CodeFlow;
  /** The refresh token of the code redemption, or null when the client gets none. */
  readonly refreshToken: string | null;
}

/** Signs in with a client and redeems the code; fails the test on any error. */
export async function signInWith(browser: Browser, client: OidcClient, credentials?: Credentials): Promise<Signed> {
  const tokens = await signIn(browser, { clientId: client.clientId, redirectUri: client.redirectUri }, credentials);
  const refreshToken = tokens.response.json.refresh_token;
  return { ...tokens, refreshToken: typeof refreshToken === 'string' ? refreshToken : null };
}

/**
 * `grant_type=refresh_token` as a public client. `clientId` null leaves `client_id` out; `extra`
 * adds or replaces form fields (`scope`).
 */
export async function refresh(
  request: APIRequestContext,
  clientId: string | null,
  refreshToken: string,
  extra: Record<string, string> = {},
  issuer = env.issuer,
): Promise<Fetched> {
  const form: Record<string, string> = { grant_type: 'refresh_token', refresh_token: refreshToken, ...extra };
  if (clientId !== null) {
    form.client_id = clientId;
  }
  return tokenRequest(request, form, issuer);
}

/** A refresh that must succeed; returns the new tokens. */
export async function refreshOk(
  request: APIRequestContext,
  clientId: string,
  refreshToken: string,
  extra: Record<string, string> = {},
  issuer = env.issuer,
): Promise<{ accessToken: string; refreshToken: string; idToken: string | null; answer: Fetched }> {
  const answer = await refresh(request, clientId, refreshToken, extra, issuer);
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  const idToken = answer.json.id_token;
  return {
    accessToken: String(answer.json.access_token),
    refreshToken: String(answer.json.refresh_token),
    idToken: typeof idToken === 'string' ? idToken : null,
    answer,
  };
}

/** Expects `400` `invalid_grant`, the answer a client treats as "this refresh token is dead" (R4). */
export function expectInvalidGrant(answer: Fetched): void {
  expect(answer.status, answer.text.slice(0, 300)).toBe(400);
  expect(oauthError(answer), answer.text.slice(0, 300)).toBe('invalid_grant');
}

// ---------------------------------------------------------------------------------------------
// The refresh cookie (spec 11 review 2026-11-01; spec Refresh cookie, C19)
// ---------------------------------------------------------------------------------------------

/** `__Secure-kn_rt` on an https issuer; `kn_rt`, without `Secure`, on an http loopback issuer. */
export function refreshCookieName(issuer = env.issuer): string {
  return new URL(issuer).protocol === 'https:' ? '__Secure-kn_rt' : 'kn_rt';
}

/** The `Path` of the tenant's refresh cookie: the issuer's path plus `/oauth2/`. */
export function refreshCookiePath(issuer = env.issuer): string {
  return `${trimBase(new URL(issuer).pathname)}/oauth2/`;
}

/** This browser's refresh cookie for its issuer, or null. */
export async function refreshCookie(browser: Browser): Promise<Cookie | null> {
  const name = refreshCookieName(browser.issuer);
  return (await browser.cookies()).find((c) => c.name === name) ?? null;
}

/** True when an answer's `Set-Cookie` removes the refresh cookie (`Max-Age=0` or a past expiry). */
export function clearsRefreshCookie(answer: { headers: Record<string, string> }, issuer = env.issuer): boolean {
  const name = refreshCookieName(issuer);
  return (answer.headers['set-cookie'] ?? '')
    .split('\n')
    .some((line) => line.startsWith(`${name}=`) && /;\s*max-age=0(?:;|$)/i.test(line));
}

/** `Origin` (when not null) and, when given, a `Cookie` header carrying a refresh token by hand. */
function cookieHeaders(origin: string | null, cookieValue: string | null, issuer: string): Record<string, string> {
  const headers: Record<string, string> = {};
  if (origin !== null) {
    headers.Origin = origin;
  }
  if (cookieValue !== null) {
    headers.Cookie = `${refreshCookieName(issuer)}=${cookieValue}`;
  }
  return headers;
}

/**
 * Signs in with the cookie client in this browser and redeems the code from `origin` with the
 * browser's own cookie jar, which keeps the refresh cookie. Returns the answer unchecked.
 */
export async function cookieSignIn(browser: Browser, client: OidcClient, origin: string | null): Promise<{ flow: CodeFlow; answer: Fetched }> {
  const flow = await codeFlow(browser, { clientId: client.clientId, redirectUri: client.redirectUri });
  return { flow, answer: await cookieRedeem(browser, flow, origin) };
}

/** Redeems a code of the cookie client from `origin` (none when null), in this browser. */
export async function cookieRedeem(browser: Browser, flow: CodeFlow, origin: string | null): Promise<Fetched> {
  const form = {
    grant_type: 'authorization_code',
    code: flow.code,
    redirect_uri: flow.params.redirectUri,
    client_id: flow.params.clientId,
    code_verifier: flow.verifier,
  };
  return tokenRequest(browser.request, form, browser.issuer, cookieHeaders(origin, null, browser.issuer));
}

/**
 * `grant_type=refresh_token` for the cookie client from `origin`. The browser's jar sends its
 * cookie; `cookieValue` sends one by hand instead (use a fresh browser for that). `extra` adds
 * form fields.
 */
export async function cookieRefresh(
  browser: Browser,
  client: OidcClient,
  origin: string | null,
  extra: Record<string, string> = {},
  cookieValue: string | null = null,
): Promise<Fetched> {
  const form = { grant_type: 'refresh_token', client_id: client.clientId, ...extra };
  return tokenRequest(browser.request, form, browser.issuer, cookieHeaders(origin, cookieValue, browser.issuer));
}

/** `POST <revocation_endpoint>` for the cookie client from `origin`, in this browser. */
export async function cookieRevoke(
  browser: Browser,
  client: OidcClient,
  origin: string | null,
  extra: Record<string, string> = {},
): Promise<Fetched> {
  return revoke(browser.request, { client_id: client.clientId, ...extra }, browser.issuer, cookieHeaders(origin, null, browser.issuer));
}

/**
 * (review 2026-11-01, finding 1) A code from this browser's session, not redeemed: the code an
 * attacker with a copy of the session cookie keeps in hand. Fails the test when SSO gives none.
 */
export async function unredeemedCode(browser: Browser, client: OidcClient): Promise<CodeFlow> {
  const flow = await codeFlow(browser, { clientId: client.clientId, redirectUri: client.redirectUri });
  expect(flow.sawForm, 'the code comes from the session (SSO), not a new sign-in').toBe(false);
  return flow;
}

/** Redeems a code taken with `unredeemedCode`, from any client context. */
export async function redeemLater(request: APIRequestContext, flow: CodeFlow, issuer = env.issuer): Promise<Fetched> {
  return redeem(request, flow, {}, issuer);
}

/** One authorization request in this browser, without signing in: SSO answers a code, else the form. */
export async function authorizeOnce(browser: Browser, client: OidcClient): Promise<AuthorizeResult> {
  const { document } = await getDiscovery(browser.request, browser.issuer);
  const params = defaultParams(newVerifier(), { clientId: client.clientId, redirectUri: client.redirectUri });
  return runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, null);
}

/** True when an authorization request in this browser gets a code without the password form (SSO). */
export async function silentCode(browser: Browser, client: OidcClient): Promise<boolean> {
  const result = await authorizeOnce(browser, client);
  return result.callback !== null && result.callback.searchParams.get('code') !== null;
}

/** True when an authorization request in this browser shows the password form. */
export async function showsForm(browser: Browser, client: OidcClient): Promise<boolean> {
  const result = await authorizeOnce(browser, client);
  return result.callback === null && formWith(result.last, 'password') !== null;
}

// ---------------------------------------------------------------------------------------------
// End-session and revocation
// ---------------------------------------------------------------------------------------------

/** The end-session endpoint from discovery. */
export async function endSessionEndpoint(request: APIRequestContext, issuer = env.issuer): Promise<string> {
  const { document } = await getDiscovery(request, issuer);
  expect(typeof document.end_session_endpoint, 'discovery has end_session_endpoint').toBe('string');
  return String(document.end_session_endpoint);
}

/**
 * Calls end-session in this browser (its cookies go along). GET sends the parameters in the
 * query, in order (a repeated name is sent twice); POST sends them as a form.
 */
export async function endSession(
  browser: Browser,
  params: ReadonlyArray<readonly [string, string]>,
  method: 'GET' | 'POST' = 'GET',
): Promise<Page> {
  const endpoint = await endSessionEndpoint(browser.request, browser.issuer);
  if (method === 'POST') {
    return browser.postForm(endpoint, Object.fromEntries(params));
  }
  const query = new URLSearchParams();
  for (const [name, value] of params) {
    query.append(name, value);
  }
  return browser.get(`${endpoint}?${query.toString()}`);
}

/** True when `location` goes to `target` (same origin and path). */
export function goesTo(location: string | null, target: string): boolean {
  if (location === null) {
    return false;
  }
  const got = new URL(location);
  const want = new URL(target);
  return got.origin === want.origin && got.pathname === want.pathname;
}

/** `POST <revocation_endpoint>` with a form (RFC 7009). */
export async function revoke(
  request: APIRequestContext,
  form: Record<string, string>,
  issuer = env.issuer,
  headers: Record<string, string> = {},
): Promise<Fetched> {
  const { document } = await getDiscovery(request, issuer);
  expect(typeof document.revocation_endpoint, 'discovery has revocation_endpoint').toBe('string');
  return toFetched(
    await credentialRequest(reach(String(document.revocation_endpoint), issuer), () => request.post(reach(String(document.revocation_endpoint), issuer), {
      form,
      headers: { Accept: 'application/json', ...headers },
      failOnStatusCode: false,
      maxRedirects: 0,
    }), "POST"),
  );
}

// ---------------------------------------------------------------------------------------------
// The edge
// ---------------------------------------------------------------------------------------------

/**
 * API_BASE_URL with its last path segment (the tenant slug) replaced: the edge base of another
 * tenant (review 2026-11-01, finding 9).
 */
export function edgeBaseFor(slug: string): string {
  const base = env.apiBase;
  if (base === null) {
    throw new Error('API_BASE_URL is required for edge checks');
  }
  return base.replace(/\/[^/]+$/, `/${slug}`);
}

/** The status of `GET /api/me` with a bearer token on API_BASE_URL, or on `base`. */
export async function edgeStatus(request: APIRequestContext, accessToken: string, base = env.apiBase): Promise<number> {
  if (base === null) {
    throw new Error('API_BASE_URL is required for edge checks');
  }
  const response = await credentialRequest(`${base}/api/me`, () => request.get(`${base}/api/me`, {
    headers: { Authorization: `Bearer ${accessToken}`, Accept: 'application/vnd.api+json' },
    failOnStatusCode: false,
    maxRedirects: 0,
  }), "GET");
  return response.status();
}

/**
 * Polls `check` every 100 ms until it returns true; fails when that takes longer than `boundMs`.
 * Returns the time it took, for the report.
 */
export async function within(what: string, check: () => Promise<boolean>, boundMs = REVOCATION_BOUND_MS): Promise<number> {
  const started = Date.now();
  while (!(await check())) {
    if (Date.now() - started > boundMs) {
      throw new Error(`${what}: not within ${boundMs} ms`);
    }
    await sleep(100);
  }
  return Date.now() - started;
}

/** Waits until the edge refuses `accessToken` with 401, within the revocation bound. */
export async function refusedAtEdge(request: APIRequestContext, accessToken: string): Promise<number> {
  return within('the edge refuses the revoked access token', async () => (await edgeStatus(request, accessToken)) === 401);
}

// ---------------------------------------------------------------------------------------------
// Users, tenants, password change
// ---------------------------------------------------------------------------------------------

export interface TestUser {
  readonly id: string;
  readonly email: string;
  readonly password: string;
}

/** A new ACTIVE user of the admin's tenant with a password (09a claim link). */
export async function newUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
): Promise<TestUser> {
  const user = await createUser(request, api);
  const password = await claimUser(playwright, request, api, user.id);
  return { ...user, password };
}

/**
 * `POST I/auth/password/change` with a bearer token, through the edge's public issuer route;
 * kn-identity verifies the token itself, as at userinfo (spec "Password change", Q14).
 */
export async function changePassword(
  request: APIRequestContext,
  accessToken: string | null,
  attributes: Record<string, string>,
  issuer = env.issuer,
): Promise<ApiResult> {
  const headers: Record<string, string> = {
    Accept: 'application/vnd.api+json',
    'Content-Type': 'application/vnd.api+json',
  };
  if (accessToken !== null) {
    headers.Authorization = `Bearer ${accessToken}`;
  }
  const response = await credentialRequest(reach(`${trimBase(issuer)}/auth/password/change`, issuer), () => request.post(reach(`${trimBase(issuer)}/auth/password/change`, issuer), {
    data: JSON.stringify({ data: { type: 'password-changes', attributes } }),
    headers,
    failOnStatusCode: false,
    maxRedirects: 0,
  }), "POST");
  const answer = await toFetched(response);
  return { status: answer.status, headers: answer.headers, body: answer.json };
}

/**
 * A successful password change (spec p2/40 A22, C16): `201` with the `password-changes` resource
 * (`id`, attribute `changedAt`), no `Location` (it has no read URL) and `Cache-Control: no-store`.
 */
export function expectPasswordChanged(answer: ApiResult): void {
  const shown = JSON.stringify(answer.body);
  expect(answer.status, shown).toBe(201);
  const data = isRecord(answer.body.data) ? answer.body.data : {};
  expect(data.type, shown).toBe('password-changes');
  expect(typeof data.id, shown).toBe('string');
  expect(typeof (isRecord(data.attributes) ? data.attributes.changedAt : undefined), shown).toBe('string');
  expect(answer.headers.location, shown).toBeUndefined();
  expect(answer.headers['cache-control'] ?? '', shown).toContain('no-store');
}

/** The `source.pointer` of each error in a JSON:API error document. */
export function errorPointers(result: ApiResult): string[] {
  const errors = result.body.errors;
  if (!Array.isArray(errors)) {
    return [];
  }
  return errors
    .filter(isRecord)
    .map((e) => (isRecord(e.source) && typeof e.source.pointer === 'string' ? e.source.pointer : ''));
}

export interface CreatedTenant {
  readonly id: string;
  readonly slug: string;
  readonly adminUserId: string;
  readonly adminEmail: string;
  readonly adminIdentityWorkId?: string;
  readonly adminIdentityWorkGeneration?: string;
}

/** Creates a tenant through the platform tenant API (spec 06), as ../../api/support/tenancy.ts does. */
export async function createTenant(request: APIRequestContext, api: ApiClient): Promise<CreatedTenant> {
  const slug = `acc-p109b-${Date.now().toString(36)}${randomBytes(2).toString('hex')}`;
  const adminEmail = `${slug}@example.com`;
  const result = await call(request, api, 'POST', '/api/admin/tenants', {
    data: { type: 'tenants', attributes: { slug, name: `Acceptance ${slug}`, adminEmail } },
  });
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  const data = isRecord(result.body.data) ? result.body.data : {};
  const meta = isRecord(result.body.meta) ? result.body.meta : {};
  expect(typeof meta.adminUserId, JSON.stringify(result.body)).toBe('string');
  const work = isRecord(meta.adminIdentityWork) ? meta.adminIdentityWork : {};
  return { id: String(data.id), slug, adminUserId: String(meta.adminUserId), adminEmail,
    adminIdentityWorkId: typeof work.id === 'string' ? work.id : undefined,
    adminIdentityWorkGeneration: typeof work.subjectGeneration === 'string' ? work.subjectGeneration : undefined };
}

export async function setTenantStatus(request: APIRequestContext, api: ApiClient, id: string, status: string): Promise<ApiResult> {
  return call(request, api, 'PATCH', `/api/admin/tenants/${id}`, { data: { type: 'tenants', id, attributes: { status } } });
}

/** The SPA client for another tenant: same client, callback path `/<slug>/auth/callback` on its origin. */
export function spaFor(client: OidcClient, slug: string): OidcClient {
  return { clientId: client.clientId, redirectUri: `${new URL(client.redirectUri).origin}/${slug}/auth/callback` };
}
