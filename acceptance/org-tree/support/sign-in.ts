/**
 * P9.02 — assignments, sign-in and the switch: shared helpers for ../tests/assignments.spec.ts,
 * sign-in.spec.ts, switch.spec.ts and revocation.spec.ts (spec:
 * kn-dev/specs/p9/02-assignments-and-tokens.md). Not a test file.
 *
 * Kelta Next only. Every case is `forSlice('p9/02')`. This file drives kn-identity's pages as a
 * browser does, with its own small driver: a suite never imports another suite's Playwright
 * runtime (acceptance/identity/support/auth-secret-capture.ts).
 *
 * Environment, beyond ./org-tree.ts's (API_BASE_URL and ADMIN_TOKEN are tenant A's):
 *   OIDC_ISSUER        tenant A's issuer, exactly as its tokens carry it ("<issuer base>/<slug>").
 *                      The sign-in, switch and revocation cases skip without it.
 *   AUTH_BASE_URL      optional. The origin the tests reach the issuer's host through, when it
 *                      differs from the issuer's own (a local stack).
 *   OIDC_CLIENT_ID     a public PKCE client of the stack, and a redirect URI it accepts for
 *   OIDC_REDIRECT_URI  tenant A. Required with OIDC_ISSUER.
 *   OIDC_SWITCH_CLIENT_ID, OIDC_SWITCH_REDIRECT_URI
 *                      optional. A first-party public client that answers refresh tokens in the
 *                      token answer's body, and a callback it accepts for tenant A: the seeded
 *                      CLI client (`kelta-cli`, spec p5/19 C11) and its loopback callback. The
 *                      switch is a refresh (spec R19), so the switch cases skip without them.
 *   OIDC_REFRESH_CLIENT_ID, OIDC_REFRESH_REDIRECT_URI
 *                      optional. A public client that answers refresh tokens in the body and is
 *                      not first-party (acceptance/platform/identity-refresh-client.sh adds one).
 *                      The third-party switch case skips without them.
 *   REVOCATION_BOUND_MS
 *                      optional, default 1500. How long a revoked access token may still pass the
 *                      edge (spec p1/09b: 1 s p99, plus a poll and a request's latency).
 *
 * Users made here are tenant A users with a generated password, set through a claim link the
 * admin mints. They are left INACTIVE at the end of each case, and their assignments deleted.
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { credentialRequest, credentialText, generatedPassword } from '../../support/credential-results';
import { storedId } from '../../support/wire';
import { admin, call, expectStatus, isRecord, resourceOf, resourcesOf, sleep, type ApiResult, type Client, type Resource } from './org-tree';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const ASSIGNMENTS = 'org-assignments';
export const REVOCATION_BOUND_MS = Number(optional('REVOCATION_BOUND_MS') ?? '1500');

export interface OidcClient {
  readonly clientId: string;
  readonly redirectUri: string;
}

const issuerValue = optional('OIDC_ISSUER');
export const issuer: string | null = issuerValue === null ? null : trimBase(issuerValue);

export const oidcClient: OidcClient | null =
  optional('OIDC_CLIENT_ID') === null || optional('OIDC_REDIRECT_URI') === null
    ? null
    : { clientId: optional('OIDC_CLIENT_ID') as string, redirectUri: optional('OIDC_REDIRECT_URI') as string };

export const refreshClient: OidcClient | null =
  optional('OIDC_REFRESH_CLIENT_ID') === null || optional('OIDC_REFRESH_REDIRECT_URI') === null
    ? null
    : { clientId: optional('OIDC_REFRESH_CLIENT_ID') as string, redirectUri: optional('OIDC_REFRESH_REDIRECT_URI') as string };

export const switchClient: OidcClient | null =
  optional('OIDC_SWITCH_CLIENT_ID') === null || optional('OIDC_SWITCH_REDIRECT_URI') === null
    ? null
    : { clientId: optional('OIDC_SWITCH_CLIENT_ID') as string, redirectUri: optional('OIDC_SWITCH_REDIRECT_URI') as string };

export const SWITCH_WAIT = 'needs OIDC_SWITCH_CLIENT_ID and OIDC_SWITCH_REDIRECT_URI, a first-party client with refresh tokens';

export const SIGN_IN_WAIT = 'needs OIDC_ISSUER, OIDC_CLIENT_ID and OIDC_REDIRECT_URI';

/** The URL the tests fetch for an issuer URL: its origin replaced by AUTH_BASE_URL when set. */
export function reach(url: string): string {
  const base = optional('AUTH_BASE_URL');
  if (base === null || issuer === null) {
    return url;
  }
  const from = new URL(issuer).origin;
  return url.startsWith(from) ? `${trimBase(base)}${url.slice(from.length)}` : url;
}

// ---------------------------------------------------------------------------------------------
// A browser: a cookie jar and form posts, never following redirects on its own.
// ---------------------------------------------------------------------------------------------

export interface Page {
  readonly url: string;
  readonly status: number;
  readonly location: string | null;
  readonly text: string;
  readonly title: string | null;
}

export interface Form {
  readonly action: string;
  readonly hidden: Record<string, string>;
  /** Every input's name and value, radios included. */
  readonly inputs: ReadonlyArray<{ readonly name: string; readonly type: string; readonly value: string }>;
}

function attr(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`\\s${name}\\s*=\\s*("([^"]*)"|'([^']*)')`, 'i'));
  if (match === null) {
    return null;
  }
  return decodeEntities(match[2] ?? match[3] ?? '');
}

/** An HTML attribute's text. kn-identity's templates escape `/` too (`&#x2f;`): every numeric reference, then `&amp;` last. */
export function decodeEntities(text: string): string {
  return text
    .replace(/&#x([0-9a-f]+);/gi, (_, hex: string) => String.fromCodePoint(Number.parseInt(hex, 16)))
    .replace(/&#([0-9]+);/g, (_, dec: string) => String.fromCodePoint(Number.parseInt(dec, 10)))
    .replace(/&quot;/g, '"')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

/** The first form of `page` that has an input named `field`, or null. */
export function formWith(page: Page, field: string): Form | null {
  for (const match of page.text.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const inputs = [...match[2].matchAll(/<input\b[^>]*>/gi)].map((input) => ({
      name: attr(input[0], 'name') ?? '',
      type: (attr(input[0], 'type') ?? 'text').toLowerCase(),
      value: attr(input[0], 'value') ?? '',
    }));
    if (!inputs.some((input) => input.name === field)) {
      continue;
    }
    const hidden: Record<string, string> = {};
    for (const input of inputs) {
      if (input.type === 'hidden' && input.name !== '') {
        hidden[input.name] = input.value;
      }
    }
    return { action: new URL(attr(match[1], 'action') ?? page.url, page.url).toString(), hidden, inputs };
  }
  return null;
}

export class Browser {
  private constructor(readonly request: APIRequestContext) {}

  static async open(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    return new Browser(await playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' }));
  }

  private async page(url: string, response: Awaited<ReturnType<APIRequestContext['get']>>): Promise<Page> {
    const headers = response.headers();
    const text = await credentialText(response);
    return {
      url,
      status: response.status(),
      location: headers.location === undefined ? null : new URL(headers.location, url).toString(),
      text,
      title: text.match(/<title>([^<]*)<\/title>/i)?.[1]?.trim() ?? null,
    };
  }

  async get(url: string): Promise<Page> {
    const response = await credentialRequest(reach(url), () =>
      this.request.get(reach(url), { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }),
    'GET');
    return this.page(url, response);
  }

  async postForm(url: string, form: Record<string, string>): Promise<Page> {
    const response = await credentialRequest(reach(url), () =>
      // A browser's form post names the page's origin; the picker and consent refuse one without it.
      this.request.post(reach(url), {
        form,
        headers: { Accept: 'text/html', Origin: new URL(url).origin },
        maxRedirects: 0,
        failOnStatusCode: false,
      }),
    'POST');
    return this.page(url, response);
  }

  dispose(): Promise<void> {
    return this.request.dispose();
  }
}

// ---------------------------------------------------------------------------------------------
// OIDC: discovery, the code flow, the token endpoint.
// ---------------------------------------------------------------------------------------------

export interface Fetched {
  readonly status: number;
  readonly json: Record<string, unknown>;
}

async function fetchedOf(response: Awaited<ReturnType<APIRequestContext['get']>>): Promise<Fetched> {
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : {};
  } catch {
    json = {};
  }
  return { status: response.status(), json };
}

export async function discovery(request: APIRequestContext): Promise<Record<string, unknown>> {
  const url = `${issuer}/.well-known/openid-configuration`;
  const response = await credentialRequest(reach(url), () => request.get(reach(url), { failOnStatusCode: false }), 'GET');
  const answer = await fetchedOf(response);
  expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  return answer.json;
}

function randomToken(bytes = 16): string {
  return randomBytes(bytes).toString('base64url');
}

/**
 * The UUID that a token's claims, the picker and kn-identity's parameters (`org_assignment`,
 * `kn_org_node`) carry for a resource the API names by its wire id (spec p10/09 R40, C8). Any other
 * text stays as it is.
 */
export function claimId(id: string): string {
  return /^[a-z]{3}_/.test(id) ? storedId(id.slice(0, 3), id) : id;
}

export interface Flow {
  readonly client: OidcClient;
  readonly verifier: string;
  readonly state: string;
}

export async function authorizeUrl(request: APIRequestContext, client: OidcClient, extra: Record<string, string> = {}): Promise<{ url: string; flow: Flow }> {
  const document = await discovery(request);
  const verifier = randomToken(32);
  const state = randomToken();
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: client.clientId,
    redirect_uri: client.redirectUri,
    scope: 'openid profile email',
    state,
    nonce: randomToken(),
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
    code_challenge_method: 'S256',
    ...extra,
    ...(extra.kn_org_node === undefined ? {} : { kn_org_node: claimId(extra.kn_org_node) }),
  });
  return { url: `${String(document.authorization_endpoint)}?${query.toString()}`, flow: { client, verifier, state } };
}

function isRedirectTo(location: string, redirectUri: string): boolean {
  const target = new URL(location);
  const expected = new URL(redirectUri);
  return target.origin === expected.origin && target.pathname === expected.pathname;
}

export interface Person {
  readonly id: string;
  readonly email: string;
  readonly password: string;
}

/** Where an authorization ended: the client's callback, or the page it stopped on. */
export interface Stop {
  readonly callback: URL | null;
  readonly page: Page;
}

/**
 * Follows redirects on the auth host from `url`, as a browser does. Posts the password form once
 * when `person` is given. Stops at the client's callback or at any other page (the picker).
 */
export async function follow(browser: Browser, url: string, client: OidcClient, person: Person | null): Promise<Stop> {
  let next = url;
  let posted = false;
  for (let hop = 0; hop < 12; hop++) {
    const page = await browser.get(next);
    const answer = await afterPage(browser, page, client, person !== null && !posted ? person : null);
    if (answer.posted) {
      posted = true;
    }
    if (answer.stop !== null) {
      return answer.stop;
    }
    next = answer.next as string;
  }
  throw new Error(`more than 12 redirects from ${url}`);
}

async function afterPage(
  browser: Browser,
  page: Page,
  client: OidcClient,
  person: Person | null,
): Promise<{ stop: Stop | null; next: string | null; posted: boolean }> {
  if (page.location !== null) {
    return isRedirectTo(page.location, client.redirectUri)
      ? { stop: { callback: new URL(page.location), page }, next: null, posted: false }
      : { stop: null, next: page.location, posted: false };
  }
  const form = formWith(page, 'password');
  if (form === null || person === null) {
    return { stop: { callback: null, page }, next: null, posted: false };
  }
  const result = await browser.postForm(form.action, { ...form.hidden, username: person.email, password: person.password });
  if (result.location === null) {
    return { stop: { callback: null, page: result }, next: null, posted: true };
  }
  if (isRedirectTo(result.location, client.redirectUri)) {
    return { stop: { callback: new URL(result.location), page: result }, next: null, posted: true };
  }
  return { stop: null, next: result.location, posted: true };
}

/** Signs `person` in from a fresh authorization request; stops at the callback or the picker. */
export async function signIn(browser: Browser, client: OidcClient, person: Person | null, extra: Record<string, string> = {}): Promise<{ stop: Stop; flow: Flow }> {
  const { url, flow } = await authorizeUrl(browser.request, client, extra);
  return { stop: await follow(browser, url, client, person), flow };
}

/** The picker of spec R12: `form#assignment-picker`, one `org_assignment` radio per live assignment. */
export function pickerOf(page: Page): Form | null {
  if (!/<form\b[^>]*\bid\s*=\s*["']assignment-picker["']/i.test(page.text)) {
    return null;
  }
  return formWith(page, 'org_assignment');
}

export function pickerChoices(picker: Form): string[] {
  return picker.inputs.filter((input) => input.name === 'org_assignment').map((input) => input.value);
}

/** Posts the picker with `assignmentId` and follows to the callback. */
export async function choose(browser: Browser, page: Page, client: OidcClient, assignmentId: string): Promise<Stop> {
  const picker = pickerOf(page);
  expect(picker, `the picker: ${page.status} ${page.text.slice(0, 300)}`).not.toBeNull();
  const posted = await browser.postForm((picker as Form).action, { ...(picker as Form).hidden, org_assignment: claimId(assignmentId) });
  if (posted.location === null) {
    return { callback: null, page: posted };
  }
  if (isRedirectTo(posted.location, client.redirectUri)) {
    return { callback: new URL(posted.location), page: posted };
  }
  return follow(browser, posted.location, client, null);
}

export async function tokenRequest(request: APIRequestContext, form: Record<string, string>, headers: Record<string, string> = {}): Promise<Fetched> {
  const document = await discovery(request);
  const url = String(document.token_endpoint);
  const response = await credentialRequest(reach(url), () =>
    request.post(reach(url), { form, headers: { Accept: 'application/json', ...headers }, failOnStatusCode: false, maxRedirects: 0 }),
  'POST');
  return fetchedOf(response);
}

export interface Tokens {
  readonly accessToken: string;
  readonly refreshToken: string | null;
  readonly answer: Fetched;
}

/** Redeems the callback's code; asserts 200. */
export async function redeem(request: APIRequestContext, stop: Stop, flow: Flow): Promise<Tokens> {
  expect(stop.callback, `no callback; stopped on ${stop.page.status}: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
  const code = (stop.callback as URL).searchParams.get('code');
  expect(code, `callback without a code: ${(stop.callback as URL).search}`).not.toBeNull();
  const answer = await tokenRequest(request, {
    grant_type: 'authorization_code',
    code: code as string,
    redirect_uri: flow.client.redirectUri,
    client_id: flow.client.clientId,
    code_verifier: flow.verifier,
  });
  expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  return {
    accessToken: String(answer.json.access_token),
    refreshToken: typeof answer.json.refresh_token === 'string' ? answer.json.refresh_token : null,
    answer,
  };
}

/**
 * The switch (spec R19): the refresh grant with the extension parameter `org_assignment`. Spends
 * `refreshToken` on success, as any refresh does.
 */
export function switchTo(
  request: APIRequestContext,
  client: OidcClient,
  refreshToken: string,
  assignmentId: string,
): Promise<Fetched> {
  return tokenRequest(request, {
    grant_type: 'refresh_token',
    client_id: client.clientId,
    refresh_token: refreshToken,
    org_assignment: claimId(assignmentId),
  });
}

/** A plain refresh. */
export function refresh(request: APIRequestContext, client: OidcClient, refreshToken: string): Promise<Fetched> {
  return tokenRequest(request, { grant_type: 'refresh_token', client_id: client.clientId, refresh_token: refreshToken });
}

export function claimsOf(token: string): Record<string, unknown> {
  const parts = token.split('.');
  expect(parts.length, 'a compact JWS has three parts').toBe(3);
  const parsed: unknown = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'));
  return isRecord(parsed) ? parsed : {};
}

/** A bearer call on tenant A's API with `token`. */
export function asBearer(token: string, label = 'signed-in user'): Client {
  return { label, base: admin.base, token };
}

/** Polls until `check` holds or `boundMs` passes; returns whether it held. */
export async function within(check: () => Promise<boolean>, boundMs = REVOCATION_BOUND_MS): Promise<boolean> {
  const deadline = Date.now() + boundMs;
  for (;;) {
    if (await check()) {
      return true;
    }
    if (Date.now() >= deadline) {
      return false;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

// ---------------------------------------------------------------------------------------------
// Users, profiles and assignments (spec §2 → Assignments).
// ---------------------------------------------------------------------------------------------

export async function profileIdOf(request: APIRequestContext, name: string): Promise<string> {
  const result = await call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  expect(rows.length, `one profile named ${name}`).toBe(1);
  return rows[0].id;
}

function uniqueEmail(): string {
  return `acc-p902-${Date.now().toString(36)}-${randomToken(4).toLowerCase().replace(/[^a-z0-9]/g, '')}@example.com`;
}

/** Creates a tenant A user; `profile` null creates one without a profile (no root assignment). */
export async function createUser(
  request: APIRequestContext,
  profile: string | null,
  userType: 'INTERNAL' | 'PORTAL' = 'INTERNAL',
): Promise<{ id: string; email: string }> {
  const email = uniqueEmail();
  const relationships = profile === null ? {} : { profileId: { data: { type: 'profiles', id: await profileIdOf(request, profile) } } };
  const created = await call(request, admin, 'POST', '/api/users', {
    data: { type: 'users', attributes: { email, firstName: 'Acceptance', lastName: 'Org tree', userType }, relationships },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  return { id: resourceOf(created).id, email };
}

/** Sets a password through a claim link the admin mints (spec p1/09a → Claim links). */
export async function claim(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, userId: string): Promise<string> {
  // Digits only after the prefix: kn-identity refuses any 3-character segment of the email (`acc-…`).
  const password = generatedPassword();
  const mintUrl = `${issuer}/claim-links`;
  const minted = await credentialRequest(reach(mintUrl), () =>
    request.post(reach(mintUrl), {
      data: JSON.stringify({ data: { type: 'claim-links', attributes: { userId } } }),
      headers: { Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json', Authorization: `Bearer ${admin.token}` },
      failOnStatusCode: false,
      maxRedirects: 0,
    }),
  'POST');
  const body = (await fetchedOf(minted)).json;
  expect(minted.status(), JSON.stringify(body)).toBe(201);
  const data = isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};
  const link = new URL(String(data.url));
  const token = link.hash.replace(/^#/, '');
  link.hash = '';
  const browser = await Browser.open(playwright);
  try {
    const page = await browser.get(link.toString());
    expect(page.status, page.text.slice(0, 300)).toBe(200);
    const form = formWith(page, 'newPassword');
    expect(form, 'the claim page has a newPassword form').not.toBeNull();
    // A `503` "temporarily unavailable" page carries `Retry-After: 1` and redeems nothing (the link
    // stays open): kn-identity answers it for a moment after the tenant's metadata changed, so the
    // form is posted again, as a person would, for up to 15 s.
    const post = () => browser.postForm((form as Form).action, { ...(form as Form).hidden, token, newPassword: password, confirmPassword: password });
    let done = await post();
    for (let attempt = 0; attempt < 15 && done.status === 503; attempt += 1) {
      await sleep(1000);
      done = await post();
    }
    expect(done.status, done.text.slice(0, 300)).toBe(200);
  } finally {
    await browser.dispose();
  }
  return password;
}

/** A tenant A user with a password; `profile` is its root assignment's profile, or none. */
export async function newPerson(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  profile: string | null,
): Promise<Person> {
  const user = await createUser(request, profile);
  return { ...user, password: await claim(playwright, request, user.id) };
}

export function assignmentDocument(userId: string, nodeId: string, profileId: string, status?: string): unknown {
  return {
    data: {
      type: ASSIGNMENTS,
      attributes: status === undefined ? {} : { status },
      relationships: {
        user: { data: { type: 'users', id: userId } },
        orgNode: { data: { type: 'org-nodes', id: nodeId } },
        profile: { data: { type: 'profiles', id: profileId } },
      },
    },
  };
}

export function postAssignment(request: APIRequestContext, client: Client, userId: string, nodeId: string, profileId: string): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${ASSIGNMENTS}`, assignmentDocument(userId, nodeId, profileId));
}

/** Creates an assignment; asserts 201 and returns its id. */
export async function assign(request: APIRequestContext, userId: string, nodeId: string, profileId: string): Promise<string> {
  const result = await postAssignment(request, admin, userId, nodeId, profileId);
  expect(result.status, `assign ${userId} at ${nodeId}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export function relatedId(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return data === undefined || data === null ? null : data.id;
}

/** Every assignment of `userId`, as the admin lists them. */
export async function assignmentsOf(request: APIRequestContext, userId: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', `/api/${ASSIGNMENTS}?filter[user][eq]=${encodeURIComponent(userId)}`);
  expectStatus(result, 200);
  return resourcesOf(result);
}

export function patchAssignment(request: APIRequestContext, id: string, attributes: Record<string, unknown>, profileId?: string): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: ASSIGNMENTS, id, attributes };
  if (profileId !== undefined) {
    data.relationships = { profile: { data: { type: 'profiles', id: profileId } } };
  }
  return call(request, admin, 'PATCH', `/api/${ASSIGNMENTS}/${encodeURIComponent(id)}`, { data });
}

export function deleteAssignment(request: APIRequestContext, id: string): Promise<ApiResult> {
  return call(request, admin, 'DELETE', `/api/${ASSIGNMENTS}/${encodeURIComponent(id)}`);
}

/** Deletes every assignment of each user, then leaves the user INACTIVE. Best effort, checked. */
export async function retire(request: APIRequestContext, userIds: readonly string[]): Promise<void> {
  for (const id of userIds) {
    for (const row of await assignmentsOf(request, id)) {
      const result = await deleteAssignment(request, row.id);
      expect([204, 404], `clean up assignment ${row.id}: ${JSON.stringify(result.body)}`).toContain(result.status);
    }
    const result = await call(request, admin, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status: 'INACTIVE' } } });
    expect(result.status, `retire user ${id}: ${JSON.stringify(result.body)}`).toBe(200);
  }
}

/** Status of a bearer call, for the revocation cases. */
export async function statusOf(request: APIRequestContext, token: string, path: string): Promise<number> {
  return (await call(request, asBearer(token), 'GET', path)).status;
}

/** `GET` of the userinfo endpoint with `token`: its status. */
export async function userinfoStatus(request: APIRequestContext, url: string, token: string): Promise<number> {
  const response = await credentialRequest(reach(url), () =>
    request.get(reach(url), { headers: { Authorization: `Bearer ${token}`, Accept: 'application/json' }, failOnStatusCode: false, maxRedirects: 0 }),
  'GET');
  await credentialText(response);
  return response.status();
}

/** A call of `<issuer><path>` with `token` as the bearer: its status and its body's first error code. */
export async function issuerCall(
  request: APIRequestContext,
  method: 'GET' | 'POST',
  path: string,
  token: string,
  body?: unknown,
): Promise<{ status: number; code: string | null; data: unknown }> {
  const url = reach(`${issuer as string}${path}`);
  const headers: Record<string, string> = { Authorization: `Bearer ${token}`, Accept: 'application/vnd.api+json' };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(url, () =>
    request.fetch(url, { method, headers, data: body === undefined ? undefined : JSON.stringify(body), failOnStatusCode: false, maxRedirects: 0 }),
  method);
  const text = await credentialText(response);
  let code: string | null = null;
  let data: unknown;
  try {
    const parsed: unknown = JSON.parse(text);
    const errors = isRecord(parsed) && Array.isArray(parsed.errors) ? parsed.errors : [];
    code = isRecord(errors[0]) && typeof errors[0].code === 'string' ? errors[0].code : null;
    data = isRecord(parsed) ? parsed.data : undefined;
  } catch {
    code = null;
  }
  return { status: response.status(), code, data };
}
