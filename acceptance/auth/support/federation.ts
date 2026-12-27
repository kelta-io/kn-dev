/**
 * Helpers of slice p5/06, OIDC federation (specs/p5/06-oidc-federation.md). Not a test file.
 * Draft: the routes and pages these helpers read are built by the slice; no case is evidence of
 * anything until it lands (`forSlice('p5/06')`).
 *
 * Keycloak is the external IdP (spec §1 → The test IdP). It runs in the Phase 5 test overlays with
 * the fixed hostname `https://keycloak:8443`, so every URL it issues names that origin. The suite
 * reaches it at KEYCLOAK_URL instead and accepts its test-only certificate on those requests only.
 *
 * Environment (README.md → Environment):
 *   KEYCLOAK_URL             where the suite reaches Keycloak (default https://localhost:8443)
 *   KEYCLOAK_ISSUER_ORIGIN   the origin Keycloak issues (default https://keycloak:8443)
 *   KEYCLOAK_ADMIN, KEYCLOAK_ADMIN_PASSWORD  Keycloak's master-realm admin (local-only literals)
 * plus the suite's OIDC_*, API_*, TENANT_B_* and ALLOW_MUTATION.
 */
import { storedId } from '../../support/wire';
import { createHash, randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { appOrigin, formWith, type Browser, type Form, type Page } from './auth';
import {
  admin, api, attrs, createRow, dropRow, env, isRecord, optional, redirectUriFor, rowBy, rows, show, unique, Undo, type Client, type Json,
} from './sign-in';
import { decodeEntities } from './entities';

const trim = (value: string) => value.replace(/\/+$/, '');

export const keycloak = {
  get url(): string { return trim(optional('KEYCLOAK_URL') ?? 'https://localhost:8443'); },
  get issuerOrigin(): string { return trim(optional('KEYCLOAK_ISSUER_ORIGIN') ?? 'https://keycloak:8443'); },
  get admin(): string | null { return optional('KEYCLOAK_ADMIN'); },
  get adminPassword(): string | null { return optional('KEYCLOAK_ADMIN_PASSWORD'); },
};

/** Skips the case unless Keycloak's admin and ALLOW_MUTATION are set. */
export function needsKeycloak(): void {
  test.skip(process.env.ALLOW_MUTATION !== '1', 'the cases change tenant A\'s providers, methods and users: set ALLOW_MUTATION=1');
  test.skip(keycloak.admin === null || keycloak.adminPassword === null, 'needs KEYCLOAK_ADMIN and KEYCLOAK_ADMIN_PASSWORD (README.md → Environment)');
}

/** A URL Keycloak issued, rewritten to where the suite reaches it. */
export function toKeycloak(url: string): string {
  return url.startsWith(keycloak.issuerOrigin) ? `${keycloak.url}${url.slice(keycloak.issuerOrigin.length)}` : url;
}

export function secret(bytes = 24): string {
  const value = randomBytes(bytes).toString('base64url');
  registerRunSecret(value);
  return value;
}

// ---------------------------------------------------------------------------------------------
// Keycloak's admin API
// ---------------------------------------------------------------------------------------------

export interface IdpUser {
  readonly id: string;
  readonly username: string;
  readonly email: string;
  readonly password: string;
}

export interface Realm {
  readonly name: string;
  /** The issuer Kelta's provider row names: `https://keycloak:8443/realms/<name>`. */
  readonly issuer: string;
  readonly clientId: string;
  readonly clientSecret: string;
}

/** Keycloak's admin REST API over its own request context (its certificate is accepted here only). */
export class Keycloak {
  private constructor(
    readonly request: APIRequestContext,
    private readonly playwright: PlaywrightWorkerArgs['playwright'],
    private token: string,
  ) {}

  static async open(playwright: PlaywrightWorkerArgs['playwright']): Promise<Keycloak> {
    const request = await playwright.request.newContext({ ignoreHTTPSErrors: true });
    const kc = new Keycloak(request, playwright, '');
    await kc.login();
    return kc;
  }

  private async login(): Promise<void> {
    const answer = await this.request.post(`${keycloak.url}/realms/master/protocol/openid-connect/token`, {
      form: { grant_type: 'password', client_id: 'admin-cli', username: String(keycloak.admin), password: String(keycloak.adminPassword) },
      failOnStatusCode: false,
    });
    expect(answer.status(), `Keycloak's admin token: ${(await answer.text()).slice(0, 200)}`).toBe(200);
    this.token = String(((await answer.json()) as Json).access_token);
  }

  async call(method: 'GET' | 'POST' | 'PUT' | 'DELETE', path: string, body?: unknown): Promise<{ status: number; location: string | null; json: unknown }> {
    const send = () => this.request.fetch(`${keycloak.url}/admin${path}`, {
      method,
      headers: { Authorization: `Bearer ${this.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      data: body === undefined ? undefined : JSON.stringify(body),
      failOnStatusCode: false,
    });
    let answer = await send();
    if (answer.status() === 401) { await this.login(); answer = await send(); }
    const text = await answer.text();
    let json: unknown = null;
    try { json = text === '' ? null : JSON.parse(text); } catch { json = null; }
    return { status: answer.status(), location: answer.headers().location ?? null, json };
  }

  /**
   * A new realm with one confidential client whose redirect URIs match `redirectUri` (a
   * `…/federation/callback/*` pattern: each provider has its own, spec §1). The realm allows
   * duplicate emails, so a case can make two IdP accounts with one address.
   */
  async realm(redirectUri: string): Promise<Realm> {
    const name = unique('acc-p506');
    const made = await this.call('POST', '/realms', { realm: name, enabled: true, duplicateEmailsAllowed: true, sslRequired: 'external' });
    expect(made.status, `create realm ${name}`).toBe(201);
    const clientId = 'kelta';
    const clientSecret = secret();
    const client = await this.call('POST', `/realms/${name}/clients`, {
      clientId, secret: clientSecret, publicClient: false, standardFlowEnabled: true, directAccessGrantsEnabled: false,
      redirectUris: [redirectUri], attributes: { 'pkce.code.challenge.method': 'S256' },
    });
    expect(client.status, 'create the client').toBe(201);
    return { name, issuer: `${keycloak.issuerOrigin}/realms/${name}`, clientId, clientSecret };
  }

  async dropRealm(realm: Realm): Promise<void> {
    const gone = await this.call('DELETE', `/realms/${realm.name}`);
    expect([204, 404]).toContain(gone.status);
  }

  /** A user of `realm` with a password; `emailVerified` as given. */
  async user(realm: Realm, email: string, emailVerified: boolean): Promise<IdpUser> {
    const username = unique('idp').toLowerCase();
    const password = secret();
    const made = await this.call('POST', `/realms/${realm.name}/users`, {
      username, email, emailVerified, enabled: true, firstName: 'Acceptance', lastName: 'Federated', requiredActions: [],
      credentials: [{ type: 'password', value: password, temporary: false }],
    });
    expect(made.status, `create IdP user ${username}`).toBe(201);
    return { id: String(made.location?.split('/').pop()), username, email, password };
  }

  async changeEmail(realm: Realm, user: IdpUser, email: string): Promise<void> {
    const changed = await this.call('PUT', `/realms/${realm.name}/users/${user.id}`, { email, emailVerified: true });
    expect(changed.status).toBe(204);
  }

  /**
   * A fresh cookie jar for one login at Keycloak: Keycloak's SSO cookies from an earlier login would
   * answer the next authorization without a form, and sign in the earlier account.
   */
  loginContext(): Promise<APIRequestContext> {
    return this.playwright.request.newContext({ ignoreHTTPSErrors: true });
  }

  dispose(): Promise<void> { return this.request.dispose(); }
}

// ---------------------------------------------------------------------------------------------
// Kelta's side: the credential, the provider and the method
// ---------------------------------------------------------------------------------------------

export interface Provider {
  readonly id: string;
  readonly name: string;
  readonly credentialId: string;
  readonly credential: string;
  readonly method: string;
  readonly methodId: string;
}

/** A provider's redirect URI: `I/federation/callback/<provider name>`; `*` for Keycloak's pattern. */
export function callbackUri(provider: string, issuer: string = env.issuer): string {
  return `${issuer}/federation/callback/${provider}`;
}

/** Waits until the provider's discovery wrote an outcome other than `pending`; returns its attributes. */
export async function discovered(request: APIRequestContext, id: string, client: Client = admin()): Promise<Json> {
  let last: Json = {};
  await expect.poll(async () => {
    const read = await api(request, 'GET', `/api/oidc-providers/${id}`, undefined, client);
    last = isRecord(read.body.data) ? attrs(read.body.data) : {};
    return last.discoveryStatus;
  }, { timeout: 30_000 }).not.toBe('pending');
  return last;
}

/** A tenant credential of type `oidc-client` bound to `issuer` and `clientId`. */
export async function oidcCredential(
  request: APIRequestContext, undo: Undo, issuer: string, clientId: string, clientSecret: string, client: Client = admin(),
): Promise<{ id: string; name: string }> {
  const name = unique('acc-oidc');
  const id = await createRow(request, 'credentials', {
    name, credentialType: 'oidc-client', description: 'p5/06 acceptance', properties: { issuer, clientId }, secret: { clientSecret },
  }, client);
  undo.add(() => dropRow(request, 'credentials', id, client));
  return { id, name };
}

export interface ProviderOptions {
  readonly linkRule?: 'verified-email' | 'confirm-password' | 'never';
  readonly emailTrust?: 'claim' | 'asserted';
  readonly method?: Json;
  /** Leave the method out (a provider no method offers). */
  readonly noMethod?: boolean;
  /** More provider attributes (spec p5/07: `provisioning`). */
  readonly attributes?: Json;
}

/**
 * A credential, a provider on `realm` and an enabled `oidc` method naming it, removed by `undo`
 * in reverse. Waits for the provider to be discovered.
 */
export async function provider(request: APIRequestContext, undo: Undo, realm: Realm, options: ProviderOptions = {}, client: Client = admin()): Promise<Provider> {
  const credential = await oidcCredential(request, undo, realm.issuer, realm.clientId, realm.clientSecret, client);
  const name = unique('acc-idp');
  const id = await createRow(request, 'oidc-providers', {
    name, displayName: `Acceptance ${realm.name}`, issuer: realm.issuer, clientId: realm.clientId, credential: credential.name,
    linkRule: options.linkRule ?? 'verified-email', emailTrust: options.emailTrust ?? 'claim', ...(options.attributes ?? {}),
  }, client);
  undo.add(() => dropRow(request, 'oidc-providers', id, client));
  const state = await discovered(request, id, client);
  expect(state.discoveryStatus, `discovery of ${realm.issuer}: ${String(state.discoveryError)}`).toBe('discovered');
  if (options.noMethod === true) return { id, name, credentialId: credential.id, credential: credential.name, method: '', methodId: '' };
  const method = unique('acc-sso');
  const methodId = await createRow(request, 'auth-methods', {
    name: method, kind: 'oidc', provider: name, position: 50, enabled: true, userTypes: ['INTERNAL'], ...(options.method ?? {}),
  }, client);
  undo.add(() => dropRow(request, 'auth-methods', methodId, client));
  return { id, name, credentialId: credential.id, credential: credential.name, method, methodId };
}

// ---------------------------------------------------------------------------------------------
// The flow: a Kelta browser, Keycloak's leg, the client's code
// ---------------------------------------------------------------------------------------------

function b64url(bytes: Buffer): string {
  return bytes.toString('base64url');
}

export interface Authorization {
  readonly url: string;
  readonly verifier: string;
}

/** A fresh code flow with PKCE of OIDC_CLIENT_ID at `issuer`. */
export function authorization(issuer: string = env.issuer, extra: Record<string, string> = {}): Authorization {
  const verifier = b64url(randomBytes(32));
  const query = new URLSearchParams({
    response_type: 'code', client_id: env.clientId, redirect_uri: redirectUriFor(issuer), scope: 'openid profile email',
    state: b64url(randomBytes(16)), nonce: b64url(randomBytes(16)),
    code_challenge: createHash('sha256').update(verifier).digest('base64url'), code_challenge_method: 'S256', ...extra,
  });
  return { url: `${issuer}/oauth2/authorize?${query.toString()}`, verifier };
}

/** Follows redirects that stay on `origin` and returns the first page that does not. */
async function settle(browser: Browser, page: Page, origin: string): Promise<Page> {
  let current = page;
  for (let hop = 0; hop < 8 && current.location !== null && new URL(current.location).origin === origin; hop += 1) {
    current = await browser.get(current.location);
  }
  return current;
}

/** The sign-in page of a new authorization request in `browser`. */
export async function openSignIn(browser: Browser, issuer: string = env.issuer, extra: Record<string, string> = {}): Promise<{ page: Page; auth: Authorization }> {
  const auth = authorization(issuer, extra);
  const page = await settle(browser, await browser.get(auth.url), new URL(issuer).origin);
  return { page, auth };
}

/** The form of the method section `method-<name>`, or null. */
export function methodForm(page: Page, name: string): Form | null {
  const section = page.text.match(new RegExp(`<section\\b[^>]*\\bid="method-${name}"[^>]*>([\\s\\S]*?)</section>`));
  return section === null ? null : formWith({ ...page, text: section[1] }, 'method');
}

export interface Start {
  /** The sign-in page the start was made from. */
  readonly page: Page;
  readonly auth: Authorization;
  /** The start's answer: a 303 to the provider. */
  readonly answer: Page;
  /** The authorization URL at the provider, as Keycloak's origin names it. */
  readonly idp: URL;
}

/** Opens the sign-in page and posts the method's start; expects a 303 to the provider. */
export async function start(browser: Browser, method: string, issuer: string = env.issuer): Promise<Start> {
  const { page, auth } = await openSignIn(browser, issuer);
  const form = methodForm(page, method);
  expect(form, `the sign-in page offers ${method}`).not.toBeNull();
  const answer = await browser.postForm((form as Form).action, (form as Form).hidden);
  expect(answer.status, `the start: ${answer.text.slice(0, 200)}`).toBe(303);
  return { page, auth, answer, idp: new URL(String(answer.location)) };
}

/**
 * Signs `user` in at Keycloak for `idp` in the IdP's own cookie jar (`kc.request`) and returns the
 * callback URL Keycloak redirects to (Kelta's `I/federation/callback?code&state&iss`).
 */
export async function atKeycloak(kc: Keycloak, idp: URL, user: IdpUser): Promise<string> {
  const jar = await kc.loginContext();
  try {
    let answer = await jar.get(toKeycloak(idp.toString()), { maxRedirects: 0, failOnStatusCode: false });
    // Follow only redirects that stay on Keycloak; one that leaves it is the callback.
    for (let hop = 0; hop < 4 && answer.status() >= 300 && answer.status() < 400; hop += 1) {
      const location = String(answer.headers().location);
      if (!location.startsWith(keycloak.issuerOrigin) && !location.startsWith(keycloak.url)) return location;
      answer = await jar.get(toKeycloak(location), { maxRedirects: 0, failOnStatusCode: false });
    }
    const html = await answer.text();
    const action = html.match(/<form\b[^>]*\bid="kc-form-login"[^>]*\baction="([^"]+)"/)?.[1];
    expect(action, `Keycloak's login form: ${html.slice(0, 200)}`).toBeDefined();
    const posted = await jar.post(toKeycloak(decodeEntities(String(action))), {
      form: { username: user.username, password: user.password, credentialId: '' }, maxRedirects: 0, failOnStatusCode: false,
    });
    expect([302, 303], `Keycloak's answer to the login: ${(await posted.text()).slice(0, 200)}`).toContain(posted.status());
    return String(posted.headers().location);
  } finally {
    await jar.dispose();
  }
}

/** The callback URL with its `state` (or another member) replaced. */
export function withParam(url: string, name: string, value: string | null): string {
  const next = new URL(url);
  if (value === null) next.searchParams.delete(name); else next.searchParams.set(name, value);
  return next.toString();
}

/** The start's `state` at the provider. */
export function stateOf(s: Start): string {
  return String(s.idp.searchParams.get('state'));
}

export interface Finish {
  /** The callback's answer. */
  readonly callback: Page;
  /** The client's redirect with a code, or null. */
  readonly code: URL | null;
}

/** Delivers `callbackUrl` in `browser` and follows Kelta's redirects to the client, if any. */
export async function deliver(browser: Browser, callbackUrl: string): Promise<Finish> {
  const callback = await browser.get(callbackUrl);
  let current = callback;
  const target = new URL(env.redirectUri);
  for (let hop = 0; hop < 6 && current.location !== null; hop += 1) {
    const next = new URL(current.location);
    if (next.origin === target.origin && next.pathname === target.pathname) {
      return { callback, code: next.searchParams.get('code') === null ? null : next };
    }
    current = await browser.get(current.location);
  }
  return { callback: current, code: null };
}

/** A whole federated sign-in: start, Keycloak, callback. */
export async function federatedSignIn(browser: Browser, kc: Keycloak, method: string, user: IdpUser, issuer: string = env.issuer): Promise<Finish & { start: Start }> {
  const s = await start(browser, method, issuer);
  const callbackUrl = await atKeycloak(kc, s.idp, user);
  return { start: s, ...(await deliver(browser, callbackUrl)) };
}

/** Redeems a code of OIDC_CLIENT_ID; returns the token answer. */
export async function redeem(request: APIRequestContext, code: URL, verifier: string, issuer: string = env.issuer): Promise<Json> {
  const answer = await request.post(`${issuer}/oauth2/token`, {
    form: { grant_type: 'authorization_code', code: String(code.searchParams.get('code')), redirect_uri: env.redirectUri, client_id: env.clientId, code_verifier: verifier },
    headers: { Accept: 'application/json', Origin: appOrigin() }, failOnStatusCode: false,
  });
  expect(answer.status(), (await answer.text()).slice(0, 300)).toBe(200);
  const json = (await answer.json()) as Json;
  if (typeof json.access_token === 'string') registerRunSecret(json.access_token);
  return json;
}

/** The payload of a compact JWT, unverified (the issuer's own tokens). */
export function claims(jwt: string): Json {
  const part = jwt.split('.')[1] ?? '';
  return JSON.parse(Buffer.from(part, 'base64url').toString('utf8')) as Json;
}

/** True when a page carries the federation failure notice (spec §1 → Notices). */
export function failedNotice(page: Page): boolean {
  return /<[^>]*\bid="federation-failed"/.test(page.text);
}

/** The confirmation page's form (`I/federation/confirm`), or null. */
export function confirmForm(page: Page): Form | null {
  const form = formWith(page, 'password');
  return form !== null && 'link_request' in form.hidden ? form : null;
}

// ---------------------------------------------------------------------------------------------
// Federated identities and audit
// ---------------------------------------------------------------------------------------------

/** The p5/06 identity list uses the stored user UUID. */
export async function identitiesOf(request: APIRequestContext, userId: string, client: Client = admin(), issuer: string = env.issuer): Promise<Json[]> {
  const listed = await api(request, 'GET', `${issuer}/federated-identities?filter[user]=${encodeURIComponent(storedId('usr', userId))}`, undefined, { ...client, base: '' });
  expect(listed.status, show(listed)).toBe(200);
  return rows(listed);
}

/** `DELETE I/federated-identities/{id}`; returns the status. */
export async function unlink(request: APIRequestContext, id: string, client: Client = admin(), issuer: string = env.issuer): Promise<number> {
  return (await api(request, 'DELETE', `${issuer}/federated-identities/${id}`, undefined, { ...client, base: '' })).status;
}

/** The user row of an email in tenant A, or undefined. */
export async function userByEmail(request: APIRequestContext, email: string, client: Client = admin()): Promise<Json | undefined> {
  return rowBy(request, 'users', 'email', email, client);
}

/** Waits for an audit entry of `eventType` about `userId` (or any user) whose details match `details` (`null` matches an absent member). */
export async function auditWith(request: APIRequestContext, eventType: string, details: Json, userId?: string, client: Client = admin()): Promise<Json> {
  let found: Json | undefined;
  await expect.poll(async () => {
    const user = userId === undefined ? '' : `&filter[user][eq]=${userId}`;
    const events = rows(await api(request, 'GET', `/api/audit-events?filter[eventType][eq]=${eventType}${user}&sort=-occurredAt&page[size]=50`, undefined, client));
    found = events.map(attrs).find((event) => isRecord(event.details)
      && Object.entries(details).every(([key, value]) => ((event.details as Json)[key] ?? null) === value));
    return found !== undefined;
  }, { timeout: 30_000 }).toBe(true);
  return found as Json;
}
