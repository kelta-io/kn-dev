/**
 * Shared helpers of the acceptance/auth/ suite (Phase 5 identity, specs p5/01–p5/11). Not a test
 * file. Everything goes through the edge, as a browser or an API client does. This file imports
 * `@playwright/test` from this suite's own `node_modules`: a suite never imports another suite's
 * Playwright helpers, which would load a second copy of `@playwright/test`.
 *
 * Environment (README.md → Environment):
 *   OIDC_ISSUER, OIDC_CLIENT_ID, OIDC_REDIRECT_URI  tenant A's issuer and a public code-flow client
 *   API_BASE_URL, API_TOKEN       tenant A's API base and its admin's access token (MANAGE_USERS)
 *   PLATFORM_BASE_URL, PLATFORM_TOKEN  optional: the platform admin, for another tenant
 *   ALLOW_MUTATION=1              the cases create users and change tenant A's settings
 *   AUTH_INSECURE_TLS=1           optional: accept the stack's self-signed certificate
 */
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext, type APIResponse, type PlaywrightWorkerArgs } from '@playwright/test';
import { credentialRequest, credentialText } from '../../support/credential-results';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { decodeEntities } from './entities';

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value;
}

export function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

/** Read lazily, so a suite that skips never fails on a missing variable. */
export const env = {
  get issuer(): string {
    return trimBase(required('OIDC_ISSUER'));
  },
  get clientId(): string {
    return required('OIDC_CLIENT_ID');
  },
  get redirectUri(): string {
    return required('OIDC_REDIRECT_URI');
  },
};

/**
 * The app's origin, the `Origin` a browser sends with the token request. OIDC_CLIENT_ID may be a
 * refresh-cookie client (the shell's `kelta-platform`), whose token requests need a listed
 * Origin (kn-identity `oidc::token::checked_client`, spec p1/09b → Refresh cookie).
 */
export function appOrigin(redirectUri: string = env.redirectUri): string {
  return new URL(redirectUri).origin;
}

export const ALLOW_MUTATION = optional('ALLOW_MUTATION') === '1';
/** How long a change may take to reach every replica (rule 3). */
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
/** How long a helper retries a `503` with `Retry-After` from its first refusal. */
const CONVERGE_MS = 30_000;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function randomToken(bytes = 16): string {
  return randomBytes(bytes).toString('base64url');
}

/** A password that passes spec p1/09a's default rules and has every character class. */
export function newPassword(): string {
  // The personal-data rule refuses a password holding any 3+ character segment of the email's
  // local part or the display name; `createUser` makes `acc-…@example.com` "Acceptance User", so a
  // random tail with `acc` or `user` was refused (gate pair 45286621949, about 1 run in 5).
  let value: string;
  do {
    value = `Kq7!${randomToken(18)}`;
  } while (/acc|user/i.test(value));
  registerRunSecret(value);
  return value;
}

export function uniqueEmail(prefix = 'acc-p5'): string {
  return `${prefix}-${Date.now().toString(36)}-${randomToken(4).toLowerCase().replace(/[^a-z0-9]/g, 'x')}@example.com`;
}

/** Polls `check` until it is true or SETTLE_MS × 5 passes. */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + SETTLE_MS * 5;
  for (;;) {
    if (await check()) {
      return;
    }
    if (Date.now() > deadline) {
      throw new Error(`timed out waiting until ${what}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface Fetched {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
  readonly json: Record<string, unknown>;
}

async function fetched(response: APIResponse): Promise<Fetched> {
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

export interface ApiClient {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

function client(label: string, baseVar: string, tokenVar: string): ApiClient | null {
  const base = optional(baseVar);
  const token = optional(tokenVar);
  return base === null || token === null ? null : { label, base: trimBase(base), token };
}

export const admin: ApiClient | null = client('tenant admin', 'API_BASE_URL', 'API_TOKEN');
export const platform: ApiClient | null = client('platform admin', 'PLATFORM_BASE_URL', 'PLATFORM_TOKEN');

/** The tenant admin, for a case that creates users or changes tenant settings. */
export function adminForMutation(): ApiClient {
  test.skip(admin === null, 'needs API_BASE_URL and API_TOKEN (README.md → Environment)');
  test.skip(!ALLOW_MUTATION, 'changes tenant A: set ALLOW_MUTATION=1');
  return admin as ApiClient;
}

/** The platform admin, for a case that needs another tenant. */
export function platformForMutation(): ApiClient {
  test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (README.md → Environment)');
  test.skip(!ALLOW_MUTATION, 'creates a tenant: set ALLOW_MUTATION=1');
  return platform as ApiClient;
}

/** The same API base with another bearer token. */
export function as(api: ApiClient, token: string | null, label: string): ApiClient {
  return { label, base: api.base, token };
}

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

/** A JSON:API request; `url` is a path under the client's base, or an absolute URL. */
export async function call(
  request: APIRequestContext,
  api: ApiClient,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  url: string,
  body?: unknown,
): Promise<ApiResult> {
  const target = /^https?:\/\//.test(url) ? url : `${api.base}${url}`;
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (api.token !== null) {
    headers.Authorization = `Bearer ${api.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(target, () => request.fetch(target, {
    method,
    headers,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
    maxRedirects: 0,
  }), method);
  const result = await fetched(response);
  return { status: result.status, headers: result.headers, body: result.json };
}

export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body).slice(0, 600)}`;
}

/** The JSON:API `data` object of an answer, or `{}`. */
export function dataOf(result: ApiResult): Record<string, unknown> {
  return isRecord(result.body.data) ? result.body.data : {};
}

export function attributesOf(result: ApiResult): Record<string, unknown> {
  const data = dataOf(result);
  return isRecord(data.attributes) ? data.attributes : {};
}

/** Each error object's `code`. */
export function errorCodes(result: ApiResult): string[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? errors.filter(isRecord).map((e) => String(e.code)) : [];
}

/** Each error object's `detail`. */
export function errorDetails(result: ApiResult): string[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? errors.filter(isRecord).map((e) => String(e.detail ?? '')) : [];
}

// ---------------------------------------------------------------------------------------------
// Settings (spec p1/04, p2/40 → Settings)
// ---------------------------------------------------------------------------------------------

/** `GET /api/admin/settings/{key}`: the effective value and its definition. */
export async function readSetting(request: APIRequestContext, api: ApiClient, key: string): Promise<ApiResult> {
  return call(request, api, 'GET', `/api/admin/settings/${encodeURIComponent(key)}`);
}

/** The tenant's stored value row of `key`: its id and value, or null. */
async function tenantValue(request: APIRequestContext, api: ApiClient, key: string): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, api, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  const rows = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
  const row = rows.find((r) => isRecord(r.attributes) && r.attributes.key === key && r.attributes.scope === 'tenant');
  return row !== undefined && typeof row.id === 'string' && isRecord(row.attributes) ? { id: row.id, value: row.attributes.value } : null;
}

async function tenantValueId(request: APIRequestContext, api: ApiClient, key: string): Promise<string | null> {
  return (await tenantValue(request, api, key))?.id ?? null;
}

/** `POST /api/admin/setting-values` of a tenant value, with no lookup first. */
export async function createTenantSetting(request: APIRequestContext, api: ApiClient, key: string, value: unknown): Promise<ApiResult> {
  return call(request, api, 'POST', '/api/admin/setting-values', {
    data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
  });
}

/** Stores the tenant value of `key`: `200` on an update, `201` on a create; a refusal answers its error. */
export async function putTenantSetting(
  request: APIRequestContext,
  api: ApiClient,
  key: string,
  value: unknown,
): Promise<ApiResult> {
  const id = await tenantValueId(request, api, key);
  if (id !== null) {
    return call(request, api, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(id)}`, {
      data: { type: 'setting-values', id, attributes: { value } },
    });
  }
  return createTenantSetting(request, api, key, value);
}

/** Removes the tenant value of `key`, if any. */
export async function clearTenantSetting(request: APIRequestContext, api: ApiClient, key: string): Promise<void> {
  const id = await tenantValueId(request, api, key);
  if (id !== null) {
    const removed = await call(request, api, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
    expect(removed.status, show(removed)).toBe(204);
  }
}

/** Waits until core's effective value of `key` equals `value`, then for ConfigChanged to reach kn-identity. */
async function settled(request: APIRequestContext, api: ApiClient, key: string, value: unknown): Promise<void> {
  await eventually(`${key} is effective`, async () => {
    const read = await readSetting(request, api, key);
    return read.status === 200 && JSON.stringify(attributesOf(read).value) === JSON.stringify(value);
  });
}

/**
 * Sets tenant values for the length of `run`, then puts back what was stored before (or removes
 * the value when none was), whatever happened.
 */
export async function withTenantSettings(
  request: APIRequestContext,
  api: ApiClient,
  values: Record<string, unknown>,
  run: () => Promise<void>,
): Promise<void> {
  const before = new Map<string, { id: string; value: unknown } | null>();
  for (const key of Object.keys(values)) {
    before.set(key, await tenantValue(request, api, key));
  }
  try {
    for (const [key, value] of Object.entries(values)) {
      const stored = await putTenantSetting(request, api, key, value);
      expect([200, 201], `${key}: ${show(stored)}`).toContain(stored.status);
      await settled(request, api, key, value);
    }
    // kn-identity reads the policy from its own settings view, fed by ConfigChanged (rule 3):
    // core's effective value does not prove it arrived there, so give it the settle time too.
    await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
    await run();
  } finally {
    for (const [key, earlier] of before) {
      if (earlier === null) {
        await clearTenantSetting(request, api, key);
      } else {
        const restored = await putTenantSetting(request, api, key, earlier.value);
        expect([200, 201], `${key} restored: ${show(restored)}`).toContain(restored.status);
      }
    }
  }
}

// ---------------------------------------------------------------------------------------------
// Users
// ---------------------------------------------------------------------------------------------

export interface TestUser {
  readonly id: string;
  readonly email: string;
}

/** Creates an ACTIVE INTERNAL user of the admin's tenant with the profile `profile`. */
export async function createUser(request: APIRequestContext, api: ApiClient, profile = 'Standard User'): Promise<TestUser> {
  const profiles = await call(request, api, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(profile)}`);
  expect(profiles.status, show(profiles)).toBe(200);
  const rows = Array.isArray(profiles.body.data) ? profiles.body.data.filter(isRecord) : [];
  expect(rows.length, `one profile named ${profile}`).toBe(1);
  const email = uniqueEmail();
  const created = await call(request, api, 'POST', '/api/users', {
    data: {
      type: 'users',
      attributes: { email, firstName: 'Acceptance', lastName: 'User' },
      relationships: { profileId: { data: { type: 'profiles', id: String(rows[0].id) } } },
    },
  });
  expect(created.status, show(created)).toBe(201);
  return { id: String(dataOf(created).id), email };
}

/** Deactivates a user made by a case (Kelta Next has no user delete). */
export async function retireUser(request: APIRequestContext, api: ApiClient, id: string): Promise<void> {
  await call(request, api, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status: 'INACTIVE' } } });
}

/** The caller's user id and tenant id, from `GET /api/me`. */
export async function whoAmI(request: APIRequestContext, api: ApiClient): Promise<{ userId: string; tenantId: string }> {
  const me = await call(request, api, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const data = dataOf(me);
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const tenant = isRecord(relationships.tenant) && isRecord(relationships.tenant.data) ? relationships.tenant.data : {};
  return { userId: String(data.id), tenantId: String(tenant.id) };
}

// ---------------------------------------------------------------------------------------------
// The browser and the issuer
// ---------------------------------------------------------------------------------------------

export interface Page {
  readonly url: string;
  readonly status: number;
  readonly location: string | null;
  readonly text: string;
  /** The response headers, lower-case names. */
  readonly headers: Record<string, string>;
}

export interface Form {
  readonly action: string;
  readonly hidden: Record<string, string>;
}


function attr(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i'));
  return match === null ? null : decodeEntities(match[1] ?? match[2] ?? match[3] ?? '');
}

/** The first form of the page with an input named `field`, or null. */
export function formWith(page: Page, field: string): Form | null {
  for (const match of page.text.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const inputs = [...match[2].matchAll(/<input\b[^>]*>/gi)].map((m) => m[0]);
    const names = inputs.map((input) => attr(input, 'name'));
    if (!names.includes(field)) {
      continue;
    }
    const hidden: Record<string, string> = {};
    for (const input of inputs) {
      const name = attr(input, 'name');
      if (name !== null && (attr(input, 'type') ?? '').toLowerCase() === 'hidden') {
        hidden[name] = attr(input, 'value') ?? '';
      }
    }
    return { action: new URL(attr(` ${match[1]}`, 'action') ?? '', page.url).toString(), hidden };
  }
  return null;
}

/** An HTTP client with its own cookie jar, used as a browser. */
export class Browser {
  private constructor(readonly request: APIRequestContext) {}

  static async open(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    return new Browser(await playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' }));
  }

  private async page(url: string, response: APIResponse): Promise<Page> {
    const text = await credentialText(response);
    const location = response.headers().location;
    return {
      url, status: response.status(), location: location === undefined ? null : new URL(location, url).toString(), text,
      headers: response.headers(),
    };
  }

  async get(url: string): Promise<Page> {
    const response = await credentialRequest(url, () => this.request.get(url, {
      headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false,
    }), 'GET');
    return this.page(url, response);
  }

  async postForm(url: string, form: Record<string, string>): Promise<Page> {
    const send = () => credentialRequest(url, () => this.request.post(url, {
      form, headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false,
    }), 'POST');
    let response = await send();
    // spec p2/11: an attempt holds its address permit through the failure floor; wait Retry-After
    for (let waits = 0; waits < 5 && response.status() === 503 && response.headers()['retry-after']; waits += 1) {
      await new Promise((resolve) => setTimeout(resolve, Number(response.headers()['retry-after']) * 1000));
      response = await send();
    }
    return this.page(url, response);
  }

  dispose(): Promise<void> {
    return this.request.dispose();
  }
}

/** Runs `use` with a fresh browser and disposes of it. */
export async function withBrowser<T>(playwright: PlaywrightWorkerArgs['playwright'], use: (browser: Browser) => Promise<T>): Promise<T> {
  const browser = await Browser.open(playwright);
  try {
    return await use(browser);
  } finally {
    await browser.dispose();
  }
}

function s256(verifier: string): string {
  return createHash('sha256').update(verifier).digest('base64url');
}

export interface Attempt {
  /** The page the sign-in post answered (the form again, the change form or a redirect). */
  readonly posted: Page;
  /** The redirect to the client with a code, or null. */
  readonly callback: URL | null;
  readonly verifier: string;
}

/**
 * Opens the authorization endpoint of OIDC_ISSUER with a fresh PKCE pair, follows the redirects to
 * the sign-in form, and posts `username` and `password` once.
 */
export async function attemptSignIn(browser: Browser, username: string, password: string): Promise<Attempt> {
  const discovery = await browser.get(`${env.issuer}/.well-known/openid-configuration`);
  expect(discovery.status, discovery.text.slice(0, 200)).toBe(200);
  const endpoint = String((JSON.parse(discovery.text) as Record<string, unknown>).authorization_endpoint);
  const verifier = randomToken(32);
  const query = new URLSearchParams({
    response_type: 'code', client_id: env.clientId, redirect_uri: env.redirectUri, scope: 'openid profile email',
    state: randomToken(), nonce: randomToken(), code_challenge: s256(verifier), code_challenge_method: 'S256',
  });
  let page = await browser.get(`${endpoint}?${query.toString()}`);
  for (let hop = 0; hop < 8 && page.location !== null; hop += 1) {
    page = await browser.get(page.location);
  }
  const form = formWith(page, 'password');
  expect(form, `the sign-in form; got ${page.status}: ${page.text.slice(0, 200)}`).not.toBeNull();
  const posted = await browser.postForm((form as Form).action, { ...(form as Form).hidden, username, password });
  return { posted, callback: await follow(browser, posted), verifier };
}

/** Follows redirects on the issuer until one reaches the client's redirect URI; null if none does. */
export async function follow(browser: Browser, page: Page): Promise<URL | null> {
  let current = page;
  for (let hop = 0; hop < 8; hop += 1) {
    if (current.location === null) {
      return null;
    }
    const target = new URL(current.location);
    const expected = new URL(env.redirectUri);
    if (target.origin === expected.origin && target.pathname === expected.pathname) {
      return target.searchParams.get('code') === null ? null : target;
    }
    current = await browser.get(current.location);
  }
  return null;
}

/** Signs in and redeems the code; returns the access token. Fails the test on any error. */
export async function signIn(browser: Browser, username: string, password: string): Promise<string> {
  const attempt = await attemptSignIn(browser, username, password);
  expect(attempt.callback, `no code; the post answered ${attempt.posted.status}: ${attempt.posted.text.slice(0, 300)}`).not.toBeNull();
  const tokenUrl = `${env.issuer}/oauth2/token`;
  const response = await fetched(await credentialRequest(tokenUrl, () => browser.request.post(tokenUrl, {
    form: {
      grant_type: 'authorization_code', code: String((attempt.callback as URL).searchParams.get('code')),
      redirect_uri: env.redirectUri, client_id: env.clientId, code_verifier: attempt.verifier,
    },
    headers: { Accept: 'application/json', Origin: appOrigin() }, failOnStatusCode: false, maxRedirects: 0,
  }), 'POST'));
  expect(response.status, response.text.slice(0, 300)).toBe(200);
  return String(response.json.access_token);
}

/** The tenant issuer of an API client's tenant: OIDC_ISSUER's base plus the slug of its API base. */
export function issuerOf(api: ApiClient): string {
  const slug = new URL(api.base).pathname.split('/').filter(Boolean)[0];
  return `${env.issuer.replace(/\/[^/]+$/, '')}/${slug}`;
}

/** A JSON:API command on the caller's tenant issuer: `POST I/<type>` with `attributes`. */
export async function issuerCommand(
  request: APIRequestContext,
  api: ApiClient,
  type: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, api, 'POST', `${issuerOf(api)}/${type}`, { data: { type, attributes } });
}

/** Gives `user` a first password through a claim link the admin mints, and returns it. */
export async function claimPassword(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
  user: TestUser,
): Promise<string> {
  // A 503 with Retry-After is core's admission refusing while its authorization converges
  // ("core-authz database busy", gate run 44772572476): nothing was minted, so wait and ask again
  // until CONVERGE_MS from the first refusal, as the fixtures do (#433).
  let minted = await issuerCommand(request, api, 'claim-links', { userId: user.id });
  const deadline = Date.now() + CONVERGE_MS;
  while (minted.status === 503 && minted.headers['retry-after'] !== undefined && Date.now() < deadline) {
    const seconds = Number(minted.headers['retry-after']);
    await new Promise((resolve) => setTimeout(resolve, Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 250));
    minted = await issuerCommand(request, api, 'claim-links', { userId: user.id });
  }
  expect(minted.status, show(minted)).toBe(201);
  const url = new URL(String(attributesOf(minted).url));
  const token = url.hash.replace(/^#/, '');
  url.hash = '';
  const password = newPassword();
  await withBrowser(playwright, async (browser) => {
    const page = await browser.get(url.toString());
    expect(page.status, page.text.slice(0, 200)).toBe(200);
    const form = formWith(page, 'newPassword');
    expect(form, 'the claim page has a newPassword form').not.toBeNull();
    const done = await browser.postForm((form as Form).action, {
      ...(form as Form).hidden, token, newPassword: password, confirmPassword: password,
    });
    expect(done.status, done.text.slice(0, 300)).toBe(200);
  });
  return password;
}

/** A new user of the admin's tenant with a first password. */
export async function userWithPassword(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
): Promise<TestUser & { password: string }> {
  const user = await createUser(request, api);
  return { ...user, password: await claimPassword(playwright, request, api, user) };
}

/** `POST I/auth/password/change` with a bearer access token (spec p1/09b). */
export async function changePassword(
  request: APIRequestContext,
  accessToken: string,
  currentPassword: string,
  newPassword: string,
): Promise<ApiResult> {
  const send = () => call(request, { label: 'user', base: env.issuer, token: accessToken }, 'POST', `${env.issuer}/auth/password/change`, {
    data: { type: 'password-changes', attributes: { currentPassword, newPassword } },
  });
  let answer = await send();
  // spec p2/11: each attempt holds its address permit through the failure floor, so a test's
  // sign-in, change, sign-in, change in a few hundred ms can fill the address: a 503 with
  // Retry-After counted and changed nothing, so wait and send it again, as a client does.
  for (let waits = 0; waits < 5 && answer.status === 503 && answer.headers['retry-after'] !== undefined; waits += 1) {
    await new Promise((resolve) => setTimeout(resolve, Number(answer.headers['retry-after']) * 1000));
    answer = await send();
  }
  return answer;
}

// ---------------------------------------------------------------------------------------------
// The audit log (spec p2/11)
// ---------------------------------------------------------------------------------------------

/** The newest audit entry (the whole resource) named `name` about `userId`, waiting until it is readable. */
export async function auditEntry(
  request: APIRequestContext,
  api: ApiClient,
  name: string,
  userId: string,
): Promise<Record<string, unknown>> {
  let found: Record<string, unknown> | null = null;
  await eventually(`${name} for ${userId} is in the audit log`, async () => {
    const query = `filter[eventType][eq]=${encodeURIComponent(name)}&filter[user][eq]=${encodeURIComponent(userId)}&sort=-occurredAt&page[size]=10`;
    const result = await call(request, api, 'GET', `/api/audit-events?${query}`);
    expect(result.status, show(result)).toBe(200);
    const rows = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
    found = rows[0] ?? null;
    return found !== null;
  });
  return (found as Record<string, unknown> | null) ?? {};
}

/** The id of a to-one relationship of a resource, or null. */
export function relatedId(resource: Record<string, unknown>, name: string): string | null {
  const relationships = isRecord(resource.relationships) ? resource.relationships : {};
  const relationship = relationships[name];
  const data = isRecord(relationship) ? relationship.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

/** A random UUIDv4: no row has it. */
export function unknownId(): string {
  return randomUUID();
}
