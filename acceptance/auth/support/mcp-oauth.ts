/**
 * Fixtures for slice p8/07, MCP OAuth discovery (kn-dev specs/p8/07-mcp-oauth-discovery.md). Not a
 * test file.
 *
 * A URL client is a `client_id` that is the `https` URL of its client ID metadata document (spec
 * C7). The documents are published by the client document host `client-docs.test`
 * (compose/client-docs.yaml, which compose/overlays/p8.test.yaml runs): the fixed ones of
 * ../fixtures/client-docs/ and two generated families, `/family/<id>` (valid) and `/loopback/<id>`
 * (loopback redirect URIs only), whose `client_id` is their own URL, so a case takes a fresh client
 * with no cached document and no consent row by choosing a new id (`familyClient`). kn-identity
 * reaches the host because the stack lists it in the platform setting
 * `identity.client-metadata-documents.private-hosts` (fixtures.sh, stack-origin.sh).
 *
 * The resource is kn-mcp's endpoint `{API_BASE_URL}/modules/kn-mcp` (spec C2, C18): `mcpResource`
 * reads it the way a client does, from the endpoint's `401` challenge and the protected-resource
 * metadata it names (C3, C4). `ensureMcpFlagged` installs kn-mcp, or upgrades an older install, to
 * a version whose route sets `oauthResource` (1.6.0, C18) through the admin's plan and apply.
 *
 * `urlAuthorize` drives the code flow as a browser without JavaScript: the authorization request
 * with `resource` (RFC 8707) and PKCE, the sign-in form, the consent page and its decision. A `400`
 * page on the auth host ends it (`errorPage`): for a URL client every error before the consent
 * decision is that page and never a redirect (C11). No URL-client budget is seeded (C8, amendment
 * 2026-12-02), but an operator may add `edge.rate-limit.ip-path-budgets`' `urlClient` rule: a `429`
 * is waited out after its `Retry-After`, within a bounded window, and asked again.
 *
 * Every token, code and verifier is registered with the run's secret inventory (support/issuer.ts
 * `secret`). A client redirect carries a code, so a case never prints one (acceptance.md).
 */
import { randomUUID } from 'node:crypto';
import { expect, type APIRequestContext, type APIResponse, type PlaywrightWorkerArgs } from '@playwright/test';
import { credentialRequest, credentialText } from '../../support/credential-results';
import {
  answerConsent,
  api,
  consentForm,
  discovery,
  env,
  identity,
  isRecord,
  newVerifier,
  optional,
  passwordForm,
  reach,
  relatedId,
  resourcesOf,
  s256,
  secret,
  show,
  sleep,
  tokenRequest,
  until,
  type ConsentPage,
  type Resource,
  type Result,
  type TokenAnswer,
} from './issuer';
import {
  adminForMutation,
  call as authCall,
  claimPassword,
  createUser,
  retireUser,
  show as showAuth,
} from './auth';

type Playwright = { request: { newContext: (options?: { ignoreHTTPSErrors?: boolean }) => Promise<APIRequestContext> } };

/** The client document host (compose/client-docs.yaml). */
export const DOCS = 'https://client-docs.test';
/** The valid documents' https redirect URI: on the `client_id`'s own host, never fetched. */
export const CALLBACK = `${DOCS}/callback`;
/** A subdomain of the `client_id`'s host that the valid documents also list (C10). */
export const SUBDOMAIN_CALLBACK = 'https://app.client-docs.test/callback';
/** The loopback documents' first redirect URI (port 53690; no server answers it). */
export const LOOPBACK = 'http://127.0.0.1:53690/p807/callback';
/** The `client_name` of the valid documents, and of the loopback ones. */
export const CLIENT_NAME = 'Acme Agent';
export const LOOPBACK_CLIENT_NAME = 'Acme Desktop Agent';
/** kn-mcp's first version whose route sets `oauthResource` (spec C18). */
export const FLAGGED_VERSION = '1.6.0';
/** kn-mcp's first version with the admin address (spec p8/41 R14). */
export const ADMIN_ADDRESS_VERSION = '1.34.0';
export const MCP = 'kn-mcp';
export const PROTOCOL = '2025-11-25';

/** A fixed document of ../fixtures/client-docs/ by its file's stem (`valid`, `over-cap`, …). */
export function fixtureClient(stem: string): string {
  return `${DOCS}/${stem}.json`;
}

/** A fresh valid URL client: no document cached for it, no consent row. */
export function familyClient(): string {
  return `${DOCS}/family/${randomUUID()}`;
}

/** A fresh URL client whose redirect URIs are loopback only (port 53690). */
export function loopbackClient(): string {
  return `${DOCS}/loopback/${randomUUID()}`;
}

/** The URL clients a case used, so `forgetClients` withdraws their consents. */
const used = new Set<string>();

function remember(clientId: string): void {
  if (clientId.startsWith('https://')) used.add(clientId);
}

/** Withdraws tenant A's admin's consents of every URL client a case used (cleanup: any status). */
export async function forgetClients(request: APIRequestContext): Promise<void> {
  if (used.size === 0) return;
  const listed = await identity(request, env.adminToken, 'GET', '/app-consents');
  const rows = listed.status === 200 && Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
  for (const row of rows) {
    const attributes = isRecord(row.attributes) ? row.attributes : {};
    if (typeof attributes.clientId === 'string' && used.has(attributes.clientId)) {
      await identity(request, env.adminToken, 'DELETE', `/app-consents/${String(row.id)}`);
    }
  }
  used.clear();
}

// ---------------------------------------------------------------------------------------------
// The protected resource (C2–C4)
// ---------------------------------------------------------------------------------------------

/** kn-mcp's two addresses, each a resource of its own (spec p8/41 R14, R26). */
export type McpAddress = 'user' | 'admin';

/** kn-mcp's endpoint in tenant A. */
export function mcpEndpoint(address: McpAddress = 'user'): string {
  return `${env.apiBase}/modules/${MCP}${address === 'admin' ? '/admin' : ''}`;
}

export interface McpAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
}

/** `POST` a JSON-RPC `ping` to kn-mcp's endpoint with `token` (null: none); asserts nothing. */
export async function mcpPing(request: APIRequestContext, token: string | null, address: McpAddress = 'user'): Promise<McpAnswer> {
  const headers: Record<string, string> = {
    Accept: 'application/json, text/event-stream',
    'Content-Type': 'application/json',
    'MCP-Protocol-Version': PROTOCOL,
  };
  if (token !== null) headers.Authorization = `Bearer ${secret(token)}`;
  const response = await request.post(mcpEndpoint(address), {
    headers,
    data: Buffer.from(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), 'utf8'),
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return { status: response.status(), headers: response.headers(), text: await response.text() };
}

/** The `resource_metadata` URL of a `WWW-Authenticate` challenge, or null. */
export function resourceMetadataOf(challenge: string | undefined): string | null {
  const match = /resource_metadata="([^"]+)"/.exec(challenge ?? '');
  return match === null ? null : match[1];
}

const resources = new Map<McpAddress, string>();

/**
 * kn-mcp's resource URI, as a client learns it: the endpoint's `401` names the protected-resource
 * metadata, whose `resource` it is. Waits for the edge's tenant document to carry the flag.
 */
export async function mcpResource(request: APIRequestContext, address: McpAddress = 'user'): Promise<string> {
  const known = resources.get(address);
  if (known !== undefined) return known;
  const answer = await until(() => mcpPing(request, null, address), (a) => resourceMetadataOf(a.headers['www-authenticate']) !== null, 30_000);
  const url = resourceMetadataOf(answer.headers['www-authenticate']);
  expect(url, `the endpoint's 401 names its metadata: ${answer.headers['www-authenticate'] ?? '(no challenge)'}`).not.toBeNull();
  const metadata = await request.get(url as string, { headers: { Accept: 'application/json' }, failOnStatusCode: false });
  expect(metadata.status(), url as string).toBe(200);
  const body: unknown = await metadata.json();
  expect(isRecord(body) && typeof body.resource === 'string', JSON.stringify(body)).toBe(true);
  const resource = String((body as Record<string, unknown>).resource);
  resources.set(address, resource);
  return resource;
}

/** Another resource URI of tenant A that names no resource route (C11's `invalid_target`). */
export function unknownResource(known: string): string {
  return known.replace(/\/modules\/[^/]+$/, '/modules/no-such-module');
}

// ---------------------------------------------------------------------------------------------
// kn-mcp's install (C18; spec p4/03's plan and apply)
// ---------------------------------------------------------------------------------------------

/** Compares two `x.y.z` versions numerically. */
export function compareVersions(a: string, b: string): number {
  const parts = (version: string): number[] => version.split(/[.+-]/).slice(0, 3).map((part) => Number(part) || 0);
  const [left, right] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i += 1) if (left[i] !== right[i]) return left[i] - right[i];
  return 0;
}

/** A call that asks again while core answers `503` with `Retry-After` (acceptance.md), up to 30 s. */
async function whileBusy(call: () => Promise<Result>): Promise<Result> {
  const deadline = Date.now() + 30_000;
  let result = await call();
  while (result.status === 503 && result.headers['retry-after'] !== undefined && Date.now() < deadline) {
    const seconds = Number(result.headers['retry-after']);
    await sleep(Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 500);
    result = await call();
  }
  return result;
}

/** kn-mcp's install in tenant A, or null. */
export async function mcpInstall(request: APIRequestContext): Promise<Resource | null> {
  const listed = await api(request, env.adminToken, 'GET', `/api/tenant-modules?filter%5BmoduleId%5D=${MCP}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).find((install) => install.attributes.moduleId === MCP) ?? null;
}

/** `PATCH /api/tenant-modules/{id}` `{enabled}`; asserts `200`. */
export async function setMcpEnabled(request: APIRequestContext, installId: string, enabled: boolean): Promise<void> {
  const patched = await whileBusy(() => api(request, env.adminToken, 'PATCH', `/api/tenant-modules/${installId}`, {
    data: { type: 'tenant-modules', id: installId, attributes: { enabled } },
  }));
  expect(patched.status, show(patched)).toBe(200);
}

/**
 * Installs kn-mcp in tenant A, or upgrades an install older than `minimum` to the newest
 * listed version, through the admin's plan and apply (the plan's digest is the consent, and it
 * shows the `oauthResource` widening, C1); leaves it enabled and answers its id once the endpoint's
 * `401` names its metadata (the edge holds the new document).
 */
export async function ensureMcpFlagged(request: APIRequestContext, minimum = FLAGGED_VERSION): Promise<string> {
  const versions = await api(request, env.adminToken, 'GET', `/api/module-versions?filter%5BmoduleId%5D=${MCP}`);
  expect(versions.status, show(versions)).toBe(200);
  const listed = resourcesOf(versions).filter((version) => version.attributes.moduleId === MCP);
  listed.sort((a, b) => compareVersions(String(b.attributes.version), String(a.attributes.version)));
  const newest = listed[0];
  expect(newest, show(versions)).toBeDefined();
  expect(compareVersions(String(newest.attributes.version), minimum), `kn-mcp ${minimum} or later is listed`).toBeGreaterThanOrEqual(0);

  const install = await mcpInstall(request);
  const current = install === null ? null : listed.find((version) => version.id === relatedId(install, 'moduleVersion')) ?? null;
  const older = current === null || compareVersions(String(current.attributes.version), minimum) < 0;
  if (install === null || older) {
    const operation = install === null ? 'install' : 'upgrade';
    const relationships: Record<string, unknown> = { moduleVersion: { data: { type: 'module-versions', id: newest.id } } };
    if (install !== null) relationships.tenantModule = { data: { type: 'tenant-modules', id: install.id } };
    const body = (type: string, extra: Record<string, unknown>): unknown => ({
      data: { type, attributes: { operation, ...extra }, relationships },
    });
    const plan = await whileBusy(() => api(request, env.adminToken, 'POST', '/api/tenant-module-plans', body('tenant-module-plans', {})));
    expect(plan.status, show(plan)).toBe(200);
    const digest = String((plan.body.data as Record<string, unknown>).id);
    const applied = await whileBusy(() => api(request, env.adminToken, 'POST', '/api/tenant-module-applies',
      body('tenant-module-applies', { planDigest: digest, allowDestructive: false })));
    expect([200, 201], show(applied)).toContain(applied.status);
  }
  const now = await mcpInstall(request);
  expect(now, 'kn-mcp is installed').not.toBeNull();
  if ((now as Resource).attributes.enabled === false) await setMcpEnabled(request, (now as Resource).id, true);
  await mcpResource(request);
  return (now as Resource).id;
}

// ---------------------------------------------------------------------------------------------
// The code flow of a URL client (C7–C13)
// ---------------------------------------------------------------------------------------------

export interface UrlAuthorize {
  readonly clientId: string;
  readonly redirectUri: string;
  /** The `resource` values (repeated in the query); none when empty. */
  readonly resources: readonly string[];
  /** `scope`, when set (`''` sends an empty one). */
  readonly scope?: string;
  /** The PKCE verifier; null leaves PKCE out. A new one by default. */
  readonly verifier?: string | null;
  readonly prompt?: string;
  /** What to do on a consent page: `approve` (the default), `deny`, or `stop` there. */
  readonly consent?: 'approve' | 'deny' | 'stop';
  /** A cookie jar to run in and keep (the caller disposes it); a fresh one by default. */
  readonly context?: APIRequestContext;
  /** Who signs in when the form shows: tenant A's admin by default. */
  readonly user?: { readonly username: string; readonly password: string };
}

export interface UrlOutcome {
  /** The redirect to `redirectUri`, or null when the flow ended on the auth host. */
  readonly callback: URL | null;
  /** The status of the last answer on the auth host. */
  readonly lastStatus: number;
  /** The consent page, when one was shown. */
  readonly consentPage: ConsentPage | null;
  /** The HTML of the `400` page the flow ended on, or null. */
  readonly errorPage: string | null;
  /** Whether the sign-in form was shown. */
  readonly signInShown: boolean;
  /** The verifier sent (null without PKCE). */
  readonly verifier: string | null;
}

export function jar(playwright: Playwright): Promise<APIRequestContext> {
  return playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' });
}

/** A request on the auth host, waiting out the edge's `429` after its `Retry-After` (up to 3 minutes). */
async function onAuthHost(url: string, send: () => Promise<APIResponse>, method: 'GET' | 'POST'): Promise<APIResponse> {
  const deadline = Date.now() + 180_000;
  let response = await credentialRequest(url, send, method);
  while (response.status() === 429 && Date.now() < deadline) {
    const seconds = Number(response.headers()['retry-after']);
    await sleep(Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 60_000) : 2_000);
    response = await credentialRequest(url, send, method);
  }
  return response;
}

/** The authorization request URL of `params` on tenant A's issuer. */
export async function authorizeUrl(request: APIRequestContext, params: UrlAuthorize, verifier: string | null): Promise<string> {
  const document = await discovery(request, env.issuer);
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: params.clientId,
    redirect_uri: params.redirectUri,
    state: randomUUID(),
  });
  if (params.scope !== undefined) query.set('scope', params.scope);
  for (const value of params.resources) query.append('resource', value);
  if (verifier !== null) {
    query.set('code_challenge', s256(verifier));
    query.set('code_challenge_method', 'S256');
  }
  if (params.prompt !== undefined) query.set('prompt', params.prompt);
  return `${document.authorization_endpoint}?${query.toString()}`;
}

/**
 * Runs the authorization request of a URL client (or any client) with `resource`, signs in when the
 * form shows, answers a consent page as `params.consent` says, and follows redirects on the auth
 * host until one reaches the redirect URI or a page ends the flow.
 */
export async function urlAuthorize(playwright: Playwright, params: UrlAuthorize): Promise<UrlOutcome> {
  remember(params.clientId);
  const issuer = env.issuer;
  const context = params.context ?? await jar(playwright);
  const verifier = params.verifier === undefined ? newVerifier() : params.verifier;
  const decision = params.consent ?? 'approve';
  const user = params.user ?? { username: env.username, password: env.password };
  const callbackBase = params.redirectUri.split('?')[0];
  const toApp = (target: URL): boolean => target.toString().startsWith(callbackBase);
  let consentPage: ConsentPage | null = null;
  let signInShown = false;
  const end = (callback: URL | null, lastStatus: number, errorPage: string | null = null): UrlOutcome =>
    ({ callback, lastStatus, consentPage, errorPage, signInShown, verifier });
  try {
    let next = await authorizeUrl(context, params, verifier);
    let consented = false;
    for (let hop = 0; hop < 12; hop++) {
      const url = reach(next, issuer);
      const response = await onAuthHost(url, () =>
        context.get(url, { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }), 'GET');
      const location = response.headers().location;
      if (location !== undefined) {
        const target = new URL(location, next);
        if (toApp(target)) return end(target, response.status());
        next = target.toString();
        continue;
      }
      const html = await credentialText(response);
      const consent = consentForm(html, next);
      if (consent !== null) {
        consentPage = { url: next, status: response.status(), headers: response.headers(), html, form: consent };
        if (decision === 'stop' || consented) return end(null, response.status());
        consented = true;
        const answered = await answerConsent(context, consent, decision, issuer);
        const after = answered.headers().location;
        if (after === undefined) return end(null, answered.status(), answered.status() === 400 ? await credentialText(answered) : null);
        const target = new URL(after, consent.action);
        if (toApp(target)) return end(target, answered.status());
        next = target.toString();
        continue;
      }
      const form = passwordForm(html, next);
      if (form === null || signInShown) return end(null, response.status(), response.status() === 400 ? html : null);
      signInShown = true;
      const action = reach(form.action, issuer);
      const posted = await onAuthHost(action, () =>
        context.post(action, {
          form: { ...form.hidden, username: user.username, password: secret(user.password) },
          headers: { Accept: 'text/html' },
          maxRedirects: 0,
          failOnStatusCode: false,
        }), 'POST');
      const after = posted.headers().location;
      if (after === undefined) return end(null, posted.status(), posted.status() === 400 ? await credentialText(posted) : null);
      const target = new URL(after, form.action);
      if (toApp(target)) return end(target, posted.status());
      next = target.toString();
    }
    throw new Error('more than 12 redirects');
  } finally {
    if (params.context === undefined) await context.dispose();
  }
}

/**
 * Asserts the flow ended on kn-identity's `400` error page and never reached the redirect URI
 * (C11: a URL client's errors before the consent decision). Prints no URL: a redirect would hold a
 * code (acceptance.md).
 */
export function expectErrorPage(outcome: UrlOutcome, what: string): void {
  expect(outcome.callback === null, `${what}: no redirect to the client`).toBe(true);
  expect(outcome.consentPage === null, `${what}: no consent page`).toBe(true);
  expect(outcome.lastStatus, `${what}: the error page`).toBe(400);
  expect(outcome.errorPage ?? '', `${what}: the sign-in error page`).toMatch(/<h1[^>]*>Sign-in error<\/h1>/);
}

/** The code of a callback (registered), or fails the case without printing the URL. */
export function codeOf(outcome: UrlOutcome): string {
  expect(outcome.callback !== null, `a redirect to the client (last status ${outcome.lastStatus})`).toBe(true);
  const code = (outcome.callback as URL).searchParams.get('code');
  expect(code !== null, `a code in the callback (error ${(outcome.callback as URL).searchParams.get('error') ?? 'none'})`).toBe(true);
  return secret(code as string);
}

/** The `error` of a callback, or null; fails the case when there is no callback. */
export function callbackError(outcome: UrlOutcome): string | null {
  expect(outcome.callback !== null, `a redirect to the client (last status ${outcome.lastStatus})`).toBe(true);
  return (outcome.callback as URL).searchParams.get('error');
}

/** Redeems `code` of a URL client (a public client: `client_id`, no secret); `resource` when given. */
export function redeem(
  request: APIRequestContext,
  clientId: string,
  redirectUri: string,
  code: string,
  verifier: string,
  resourceValue?: string,
): Promise<TokenAnswer> {
  const form: Record<string, string> = { grant_type: 'authorization_code', code, redirect_uri: redirectUri, code_verifier: verifier, client_id: clientId };
  if (resourceValue !== undefined) form.resource = resourceValue;
  return tokenRequest(request, env.issuer, form);
}

/** A refresh of a URL client; `resource` when given. */
export function refresh(request: APIRequestContext, clientId: string, token: string, resourceValue?: string): Promise<TokenAnswer> {
  const form: Record<string, string> = { grant_type: 'refresh_token', refresh_token: token, client_id: clientId };
  if (resourceValue !== undefined) form.resource = resourceValue;
  return tokenRequest(request, env.issuer, form);
}

export interface UrlTokens {
  readonly clientId: string;
  readonly redirectUri: string;
  readonly access: string;
  readonly refresh: string;
  readonly answer: TokenAnswer;
  readonly outcome: UrlOutcome;
}

/**
 * Signs tenant A's admin (or `options.user`) in with a URL client (a fresh family client by default)
 * for kn-mcp's resource, approves the consent page and redeems the code; fails the case unless the
 * token endpoint answers `200`.
 */
export async function signInUrlClient(
  request: APIRequestContext,
  playwright: Playwright,
  options: {
    clientId?: string;
    redirectUri?: string;
    context?: APIRequestContext;
    user?: UrlAuthorize['user'];
    scope?: string;
    address?: McpAddress;
  } = {},
): Promise<UrlTokens> {
  const clientId = options.clientId ?? familyClient();
  const redirectUri = options.redirectUri ?? CALLBACK;
  const resourceValue = await mcpResource(request, options.address);
  const outcome = await urlAuthorize(playwright, {
    clientId,
    redirectUri,
    resources: [resourceValue],
    context: options.context,
    user: options.user,
    scope: options.scope,
  });
  const answer = await redeem(request, clientId, redirectUri, codeOf(outcome), outcome.verifier as string);
  expect(answer.status, `token endpoint: ${String(answer.json.error ?? '')} ${String(answer.json.error_description ?? '')}`).toBe(200);
  return {
    clientId,
    redirectUri,
    access: String(answer.json.access_token),
    refresh: String(answer.json.refresh_token),
    answer,
    outcome,
  };
}

/** The status `token` gets at kn-mcp's endpoint once it settles on `status` (or after `ms`). */
export async function mcpStatusSoon(request: APIRequestContext, token: string, status: number, ms = 15_000): Promise<number> {
  const last = await until(() => mcpPing(request, token), (answer) => answer.status === status, ms);
  return last.status;
}

// ---------------------------------------------------------------------------------------------
// Consents (C12)
// ---------------------------------------------------------------------------------------------

/** Tenant A's admin's consent row of the URL client `clientId`, or null. */
export async function urlConsent(request: APIRequestContext, clientId: string): Promise<Resource | null> {
  const listed = await identity(request, env.adminToken, 'GET', '/app-consents');
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).find((row) => row.attributes.clientId === clientId) ?? null;
}

// ---------------------------------------------------------------------------------------------
// Issuer metadata (C7)
// ---------------------------------------------------------------------------------------------

/** The two metadata documents of tenant A's issuer: OpenID discovery and RFC 8414 (path-inserted). */
export function issuerMetadataUrls(): string[] {
  const issuer = new URL(env.issuer);
  const path = issuer.pathname.replace(/\/+$/, '');
  return [
    reach(`${env.issuer}/.well-known/openid-configuration`, env.issuer),
    reach(`${issuer.origin}/.well-known/oauth-authorization-server${path}`, env.issuer),
  ];
}

/** `client_id_metadata_document_supported` of a metadata document (undefined when absent). */
export async function cimdSupported(request: APIRequestContext, url: string): Promise<unknown> {
  const response = await request.get(url, { headers: { Accept: 'application/json' }, failOnStatusCode: false });
  expect(response.status(), url).toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body.client_id_metadata_document_supported : undefined;
}

// ---------------------------------------------------------------------------------------------
// A member without the route's permission (C11)
// ---------------------------------------------------------------------------------------------

/**
 * Runs `use` with a new user of tenant A on a scratch profile the case creates, which holds only
 * `permissions` (none by default, so neither `API_ACCESS` nor kn-mcp's `KN_MCP__USE`), and a first
 * password.
 * Afterwards the user moves to Standard User and is deactivated, and the profile is deleted.
 */
export async function withoutMcpUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  use: (user: { username: string; password: string }) => Promise<void>,
  permissions: readonly string[] = [],
): Promise<void> {
  const admin = adminForMutation();
  const name = `acc-p807-${randomUUID().slice(0, 8)}`;
  const made = await authCall(request, admin, 'POST', '/api/profiles', {
    data: { type: 'profiles', attributes: { name, description: 'p8/07 acceptance: no KN_MCP__USE' } },
  });
  expect(made.status, showAuth(made)).toBe(201);
  const profileId = String((made.body.data as Record<string, unknown>).id);
  let userId: string | null = null;
  try {
    for (const permissionName of permissions) {
      const granted = await authCall(request, admin, 'POST', '/api/profile-system-permissions', {
        data: {
          type: 'profile-system-permissions',
          attributes: { permissionName },
          relationships: { profileId: { data: { type: 'profiles', id: profileId } } },
        },
      });
      expect(granted.status, showAuth(granted)).toBe(201);
    }
    const user = await createUser(request, admin, name);
    userId = user.id;
    const password = await claimPassword(playwright, request, admin, user);
    await use({ username: user.email, password });
  } finally {
    if (userId !== null) {
      const standard = await authCall(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Standard User')}`);
      const rows = Array.isArray(standard.body.data) ? standard.body.data.filter(isRecord) : [];
      if (rows[0] !== undefined) {
        await authCall(request, admin, 'PATCH', `/api/users/${userId}`, {
          data: { type: 'users', id: userId, relationships: { profileId: { data: { type: 'profiles', id: String(rows[0].id) } } } },
        });
      }
      await retireUser(request, admin, userId);
    }
    await authCall(request, admin, 'DELETE', `/api/profiles/${profileId}`);
  }
}
