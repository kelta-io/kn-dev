/**
 * Shared helpers of acceptance/auth/: the environment, JSON:API calls through the edge, calls to
 * kn-identity's routes on the tenant issuer, the token endpoint and a minimal code-flow driver.
 * Not a test file.
 *
 * Every secret a case receives (a client secret, an access or refresh token, a PAT, a code) is
 * registered with the gate's secret inventory before it is kept or sent
 * (acceptance/support/credential-results.ts), so the gate's scan finds it in retained output.
 *
 * Environment (README.md → Environment):
 *   API_BASE_URL      tenant A's API base, `<origin>/<slug>`
 *   API_TOKEN         a session (`amr` oidc) access token of tenant A's admin
 *   OIDC_ISSUER       tenant A's issuer, `{issuer base}/<slug>`
 *   OIDC_USERNAME     tenant A's admin, for the code-flow cases
 *   OIDC_PASSWORD
 *   TENANT_B_ISSUER   optional: tenant B's issuer, for the cross-tenant cases
 *   TENANT_B_TOKEN    optional: a session token of tenant B's admin, for the cross-tenant routes
 *   MEMBER_TOKEN      optional: a session token of a tenant A user without MANAGE_CONNECTED_APPS
 *   DELEGATE_TOKEN    optional: a session token of a tenant A user who holds MANAGE_CONNECTED_APPS
 *                     and no grant on the cases' scratch collections, for the grant-bound cases
 *   AUTH_BASE_URL     optional: reach the issuer's origin through this origin instead
 *   ALLOW_MUTATION    `1` lets the cases create apps, secrets, collections and tokens
 */
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext, type APIResponse } from '@playwright/test';
import { credentialRequest, credentialText, registerGeneratedSecret } from '../../support/credential-results';
import { decodeEntities } from './entities';

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

function required(name: string): string {
  const value = optional(name);
  test.skip(value === null, `needs ${name}`);
  return value as string;
}

export const env = {
  get apiBase(): string {
    return trimBase(required('API_BASE_URL'));
  },
  get adminToken(): string {
    return required('API_TOKEN');
  },
  get issuer(): string {
    return trimBase(required('OIDC_ISSUER'));
  },
  get username(): string {
    return required('OIDC_USERNAME');
  },
  get password(): string {
    return required('OIDC_PASSWORD');
  },
  get tenantBIssuer(): string | null {
    const value = optional('TENANT_B_ISSUER');
    return value === null ? null : trimBase(value);
  },
  get memberToken(): string | null {
    return optional('MEMBER_TOKEN');
  },
  get delegateToken(): string | null {
    return optional('DELEGATE_TOKEN');
  },
  get tenantBToken(): string | null {
    return optional('TENANT_B_TOKEN');
  },
};

/** Skips a case that writes unless ALLOW_MUTATION=1. */
export function needMutation(): void {
  test.skip(optional('ALLOW_MUTATION') !== '1', 'needs ALLOW_MUTATION=1');
}

/** Registers a secret with the run's inventory and answers it. */
export function secret<T extends string>(value: T): T {
  registerGeneratedSecret(value);
  return value;
}

export function uniqueName(prefix: string): string {
  return `${prefix}-${randomUUID().slice(0, 8)}`;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Polls `check` until it answers true or `ms` pass; answers the last result. */
export async function until<T>(read: () => Promise<T>, done: (value: T) => boolean, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  let last = await read();
  while (!done(last) && Date.now() < end) {
    await sleep(500);
    last = await read();
  }
  return last;
}

// ---------------------------------------------------------------------------------------------
// JSON:API
// ---------------------------------------------------------------------------------------------

export interface Result {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships: Record<string, unknown>;
}

async function read(response: APIResponse): Promise<Result> {
  const text = await credentialText(response);
  let body: Record<string, unknown> = {};
  try {
    const parsed: unknown = text === '' ? {} : JSON.parse(text);
    body = isRecord(parsed) ? parsed : { value: parsed };
  } catch {
    body = { text: text.slice(0, 300) };
  }
  return { status: response.status(), headers: response.headers(), body };
}

/** The URL to fetch for `url`: on AUTH_BASE_URL's origin when it is set and `url` is on `issuer`'s. */
export function reach(url: string, issuer: string): string {
  const via = optional('AUTH_BASE_URL');
  if (via === null || new URL(url).origin !== new URL(issuer).origin) return url;
  const target = new URL(url);
  return `${new URL(via).origin}${target.pathname}${target.search}`;
}

/** A JSON:API request to `url` with `token` as the bearer (null: none). */
export async function jsonApi(
  request: APIRequestContext,
  url: string,
  token: string | null,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  body?: unknown,
): Promise<Result> {
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (token !== null) headers.Authorization = `Bearer ${secret(token)}`;
  if (body !== undefined) headers['Content-Type'] = 'application/vnd.api+json';
  const response = await credentialRequest(url, () =>
    request.fetch(url, {
      method,
      headers,
      data: body === undefined ? undefined : JSON.stringify(body),
      failOnStatusCode: false,
      maxRedirects: 0,
    }), method);
  return read(response);
}

/** A call to tenant A's API (`path` starts with `/api/`). */
export function api(
  request: APIRequestContext,
  token: string | null,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<Result> {
  return jsonApi(request, `${env.apiBase}${path}`, token, method, body);
}

/** A call to a kn-identity route on tenant A's issuer (`path` starts with `/`). */
export function identity(
  request: APIRequestContext,
  token: string | null,
  method: 'GET' | 'POST' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<Result> {
  const issuer = env.issuer;
  return jsonApi(request, reach(`${issuer}${path}`, issuer), token, method, body);
}

export function show(result: Result): string {
  return `${result.status} ${JSON.stringify(result.body).slice(0, 600)}`;
}

export function resourceOf(result: Result): Resource {
  const data = result.body.data;
  expect(isRecord(data), show(result)).toBe(true);
  return toResource(data as Record<string, unknown>);
}

export function resourcesOf(result: Result): Resource[] {
  const data = result.body.data;
  expect(Array.isArray(data), show(result)).toBe(true);
  return (data as unknown[]).filter(isRecord).map(toResource);
}

function toResource(data: Record<string, unknown>): Resource {
  return {
    id: String(data.id),
    type: String(data.type),
    attributes: isRecord(data.attributes) ? data.attributes : {},
    relationships: isRecord(data.relationships) ? data.relationships : {},
  };
}

export function relatedId(resource: Resource, name: string): string | null {
  const relationship = resource.relationships[name];
  const data = isRecord(relationship) ? relationship.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

export function errorsOf(result: Result): Array<Record<string, unknown>> {
  const errors = result.body.errors;
  return Array.isArray(errors) ? errors.filter(isRecord) : [];
}

/** Asserts `status` and an error with `code` (and `pointer`, when given). */
export function expectError(result: Result, status: number, code: string, pointer?: string): void {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find((error) => {
    if (error.code !== code) return false;
    if (pointer === undefined) return true;
    const source = isRecord(error.source) ? error.source : {};
    return typeof source.pointer === 'string' && source.pointer.startsWith(pointer);
  });
  expect(match, `${code}${pointer === undefined ? '' : ` at ${pointer}`} in ${show(result)}`).toBeDefined();
}

// ---------------------------------------------------------------------------------------------
// OAuth: discovery, the token endpoint, JWTs
// ---------------------------------------------------------------------------------------------

export interface Discovery {
  readonly issuer: string;
  readonly authorization_endpoint: string;
  readonly token_endpoint: string;
  readonly userinfo_endpoint: string;
  readonly revocation_endpoint?: string;
  readonly grant_types_supported?: string[];
}

export async function discovery(request: APIRequestContext, issuer: string): Promise<Discovery> {
  const url = reach(`${issuer}/.well-known/openid-configuration`, issuer);
  const response = await request.get(url, { failOnStatusCode: false });
  expect(response.status(), url).toBe(200);
  return (await response.json()) as Discovery;
}

export interface TokenAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly json: Record<string, unknown>;
}

/**
 * `POST <token endpoint>` of `issuer` with `form`; `basic` sends `client_secret_basic`
 * (RFC 6749 §2.3.1: each part form-encoded, then base64).
 */
export async function tokenRequest(
  request: APIRequestContext,
  issuer: string,
  form: Record<string, string>,
  basic?: { clientId: string; secret: string },
): Promise<TokenAnswer> {
  const { token_endpoint } = await discovery(request, issuer);
  const url = reach(token_endpoint, issuer);
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (basic !== undefined) {
    const pair = `${encodeURIComponent(basic.clientId)}:${encodeURIComponent(secret(basic.secret))}`;
    headers.Authorization = `Basic ${Buffer.from(pair).toString('base64')}`;
  }
  for (const key of ['client_secret', 'code', 'code_verifier', 'refresh_token']) {
    if (typeof form[key] === 'string' && form[key] !== '') secret(form[key]);
  }
  const response = await credentialRequest(url, () =>
    request.post(url, { form, headers, failOnStatusCode: false, maxRedirects: 0 }), 'POST');
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : {};
  } catch {
    json = {};
  }
  for (const key of ['access_token', 'refresh_token', 'id_token']) {
    if (typeof json[key] === 'string') secret(json[key] as string);
  }
  return { status: response.status(), headers: response.headers(), json };
}

export function decodeJwt(token: string): { header: Record<string, unknown>; claims: Record<string, unknown> } {
  const [header, claims] = token.split('.').slice(0, 2).map((part) => JSON.parse(Buffer.from(part, 'base64url').toString('utf8')) as unknown);
  return { header: isRecord(header) ? header : {}, claims: isRecord(claims) ? claims : {} };
}

export function audiences(claims: Record<string, unknown>): string[] {
  const aud = claims.aud;
  return Array.isArray(aud) ? aud.map(String) : typeof aud === 'string' ? [aud] : [];
}

/** `GET` userinfo with `token`; answers the status. */
export async function userinfoStatus(request: APIRequestContext, issuer: string, token: string): Promise<number> {
  const { userinfo_endpoint } = await discovery(request, issuer);
  const response = await request.get(reach(userinfo_endpoint, issuer), {
    headers: { Authorization: `Bearer ${secret(token)}` },
    failOnStatusCode: false,
  });
  return response.status();
}

/** Mints a PAT with `token` at `POST /api/me/tokens`; answers the result (the PAT is registered). */
export async function mintPat(request: APIRequestContext, token: string): Promise<Result> {
  const result = await api(request, token, 'POST', '/api/me/tokens', {
    // expiresAt is required (spec p2/01 rule 3: missing is `nullable`); one day is enough for a case.
    data: { type: 'personal-access-tokens', attributes: { name: uniqueName('acc-p508'), expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
  });
  const data = result.body.data;
  if (isRecord(data) && isRecord(data.attributes) && typeof data.attributes.token === 'string') {
    secret(data.attributes.token);
  }
  return result;
}

// ---------------------------------------------------------------------------------------------
// The code flow (spec p1/09a), as a browser without JavaScript drives it
// ---------------------------------------------------------------------------------------------

export function newVerifier(): string {
  return secret(randomBytes(32).toString('base64url'));
}

export function s256(verifier: string): string {
  return createHash('sha256').update(verifier).digest('base64url');
}

function attr(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i'));
  if (match === null) return null;
  return decodeEntities(match[1] ?? match[2] ?? match[3] ?? '');
}

export interface Form {
  readonly action: string;
  readonly hidden: Record<string, string>;
}

/** The sign-in form (the form with a `password` input): its action and hidden fields, or null. */
export function passwordForm(html: string, base: string): Form | null {
  for (const match of html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const inputs = [...match[2].matchAll(/<input\b[^>]*>/gi)].map((m) => m[0]);
    if (!inputs.some((input) => attr(input, 'name') === 'password')) continue;
    const hidden: Record<string, string> = {};
    for (const input of inputs) {
      const name = attr(input, 'name');
      if (name !== null && (attr(input, 'type') ?? '').toLowerCase() === 'hidden') hidden[name] = attr(input, 'value') ?? '';
    }
    return { action: new URL(attr(` ${match[1]}`, 'action') ?? '', base).toString(), hidden };
  }
  return null;
}

/**
 * The consent form (kn-dev spec p5/09 C7): the form with a `decision` button. Answers its action,
 * its hidden fields and the HTML of the page it is on.
 */
export function consentForm(html: string, base: string): (Form & { readonly html: string }) | null {
  for (const match of html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const controls = [...match[2].matchAll(/<(?:input|button)\b[^>]*>/gi)].map((m) => m[0]);
    if (!controls.some((control) => attr(control, 'name') === 'decision')) continue;
    const hidden: Record<string, string> = {};
    for (const control of controls) {
      const name = attr(control, 'name');
      if (name !== null && /^<input/i.test(control) && (attr(control, 'type') ?? '').toLowerCase() === 'hidden') {
        hidden[name] = attr(control, 'value') ?? '';
      }
    }
    return { action: new URL(attr(` ${match[1]}`, 'action') ?? '', base).toString(), hidden, html };
  }
  return null;
}

export interface Authorize {
  readonly clientId: string;
  readonly redirectUri: string;
  readonly scope: string;
  /** Null leaves PKCE out. */
  readonly verifier: string | null;
  /**
   * What to do on a consent screen (kn-dev spec p5/09): `approve` (the default, so cases of other
   * slices pass whether or not the stack asks), `deny`, or `stop` (answer with the page).
   */
  readonly consent?: 'approve' | 'deny' | 'stop';
  /** `prompt`, when set. */
  readonly prompt?: string;
  /** A cookie jar to run in and keep (the caller disposes it); a fresh one by default. */
  readonly context?: APIRequestContext;
}

export interface ConsentPage {
  /** The URL the page was served at. */
  readonly url: string;
  /** Its status. */
  readonly status: number;
  /** Its headers. */
  readonly headers: Record<string, string>;
  /** Its HTML. */
  readonly html: string;
  /** Its form: the action and the hidden fields. */
  readonly form: Form;
}

export interface AuthorizeOutcome {
  /** The redirect to the app's redirect URI, or null when the flow stopped on the auth host. */
  readonly callback: URL | null;
  /** The status of the last answer on the auth host. */
  readonly lastStatus: number;
  /** The consent screen, when one was shown (the last one, if several). */
  readonly consentPage: ConsentPage | null;
}

/**
 * Posts `decision` on a consent form in `context` as a browser posting from the page does
 * (`Sec-Fetch-Site: same-origin`, spec p5/09 C8); answers the response (no redirect followed).
 */
export async function answerConsent(
  context: APIRequestContext,
  form: Form,
  decision: 'approve' | 'deny',
  issuer = env.issuer,
  fetchSite: 'same-origin' | 'same-site' | 'cross-site' = 'same-origin',
): Promise<APIResponse> {
  return credentialRequest(reach(form.action, issuer), () =>
    context.post(reach(form.action, issuer), {
      form: { ...form.hidden, decision },
      headers: { Accept: 'text/html', 'Sec-Fetch-Site': fetchSite },
      maxRedirects: 0,
      failOnStatusCode: false,
    }), 'POST');
}

/**
 * Runs the authorization request in a fresh cookie jar (or `params.context`), signs in with tenant
 * A's admin when the password form shows, answers a consent screen as `params.consent` says, and
 * follows redirects on the auth host until one goes to the redirect URI.
 */
export async function authorize(
  playwright: { request: { newContext: (options?: { ignoreHTTPSErrors?: boolean }) => Promise<APIRequestContext> } },
  params: Authorize,
): Promise<AuthorizeOutcome> {
  const issuer = env.issuer;
  const context = params.context ?? await playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' });
  // Only a connected app (`kca_…`) is approved by default: a platform client never asks (spec
  // p5/09 R5), so its page stops the flow and `codeOf` fails the case.
  const decision = params.consent ?? (params.clientId.startsWith('kca_') ? 'approve' : 'stop');
  let consentPage: ConsentPage | null = null;
  const toApp = (target: URL): boolean => target.toString().startsWith(params.redirectUri.split('?')[0]);
  try {
    const document = await discovery(context, issuer);
    const query = new URLSearchParams({
      response_type: 'code',
      client_id: params.clientId,
      redirect_uri: params.redirectUri,
      scope: params.scope,
      state: randomUUID(),
      nonce: randomUUID(),
    });
    if (params.verifier !== null) {
      query.set('code_challenge', s256(params.verifier));
      query.set('code_challenge_method', 'S256');
    }
    if (params.prompt !== undefined) query.set('prompt', params.prompt);
    let next = `${document.authorization_endpoint}?${query.toString()}`;
    let signedIn = false;
    let consented = false;
    for (let hop = 0; hop < 12; hop++) {
      const response = await credentialRequest(reach(next, issuer), () =>
        context.get(reach(next, issuer), { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }), 'GET');
      const location = response.headers().location;
      if (location !== undefined) {
        const target = new URL(location, next);
        if (toApp(target)) return { callback: target, lastStatus: response.status(), consentPage };
        next = target.toString();
        continue;
      }
      const html = await credentialText(response);
      const consent = consentForm(html, next);
      if (consent !== null) {
        consentPage = { url: next, status: response.status(), headers: response.headers(), html, form: consent };
        if (decision === 'stop' || consented) return { callback: null, lastStatus: response.status(), consentPage };
        consented = true;
        const answered = await answerConsent(context, consent, decision, issuer);
        const after = answered.headers().location;
        if (after === undefined) return { callback: null, lastStatus: answered.status(), consentPage };
        const target = new URL(after, consent.action);
        if (toApp(target)) return { callback: target, lastStatus: answered.status(), consentPage };
        next = target.toString();
        continue;
      }
      const form = passwordForm(html, next);
      if (form === null || signedIn) return { callback: null, lastStatus: response.status(), consentPage };
      signedIn = true;
      const posted = await credentialRequest(reach(form.action, issuer), () =>
        context.post(reach(form.action, issuer), {
          form: { ...form.hidden, username: env.username, password: secret(env.password) },
          headers: { Accept: 'text/html' },
          maxRedirects: 0,
          failOnStatusCode: false,
        }), 'POST');
      const after = posted.headers().location;
      if (after === undefined) return { callback: null, lastStatus: posted.status(), consentPage };
      const target = new URL(after, form.action);
      if (toApp(target)) return { callback: target, lastStatus: posted.status(), consentPage };
      next = target.toString();
    }
    throw new Error('more than 12 redirects');
  } finally {
    if (params.context === undefined) await context.dispose();
  }
}

/** The code of a callback (registered), or fails the case. */
export function codeOf(outcome: AuthorizeOutcome): string {
  expect(outcome.callback, `no redirect to the app (last status ${outcome.lastStatus})`).not.toBeNull();
  const code = (outcome.callback as URL).searchParams.get('code');
  expect(code, `callback without a code: ${(outcome.callback as URL).search}`).not.toBeNull();
  return secret(code as string);
}
