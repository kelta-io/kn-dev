/**
 * kn-mcp's OAuth discovery (kn-dev specs/p8/07-mcp-oauth-discovery.md): the protected-resource
 * metadata, the endpoint's challenge and a URL client's sign-in that yields a resource token. Not a
 * test file.
 *
 * The endpoint is an OAuth protected resource once kn-mcp's install is at 1.6.0 or later (its route
 * sets `oauthResource`, spec C18); `ensureFlagged` installs or upgrades it through the admin's plan
 * and apply when it is older. A `401` from it names `{origin}/.well-known/oauth-protected-resource/
 * {slug}/modules/kn-mcp` (C3, C4), which names the tenant issuer `{OIDC_ISSUER_BASE}/{slug}`.
 *
 * `resourceToken` signs tenant A's admin (`UI_USERNAME`, `UI_PASSWORD`) in with a fresh URL client
 * of the client document host `client-docs.test` (compose/overlays/p8.test.yaml; acceptance/auth's
 * fixtures/client-docs/ documents it), as a browser without JavaScript does: the authorization
 * request with `resource` and PKCE, the sign-in form, the consent page's approval, and the code at
 * the token endpoint. The edge's `429` (the URL-client authorize budget, C8) is waited out after
 * its `Retry-After`. Every token and code is registered with the run's secret inventory.
 *
 * Environment, besides support/api.ts's: OIDC_ISSUER_BASE (the stack's issuer base, as
 * support/cli.ts reads it), UI_USERNAME and UI_PASSWORD (the API_TOKEN user, with a password).
 */
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { expect, type APIRequestContext, type APIResponse } from '@playwright/test';

import { credentialRequest, credentialText } from '../../support/credential-results';
import { call, isRecord, resourceOf, show, type Client } from './api';
import { ensureInstalled, latestVersionId, MODULE_ID, send } from './mcp';
import { registerSecret } from './run-secrets';

/** kn-mcp's first version whose route sets `oauthResource` (spec C18). */
export const FLAGGED_VERSION = '1.6.0';
/** The client document host and the valid documents' redirect URI (never fetched). */
export const DOCS = 'https://client-docs.test';
export const CALLBACK = `${DOCS}/callback`;

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) throw new Error(`${name} is required for the OAuth cases (see README.md)`);
  return value;
}

/** Tenant A's slug: the last path segment of the client's base (`<edge origin>/<slug>`). */
export function slugOf(client: Client): string {
  return new URL(client.base).pathname.replace(/\/+$/, '').split('/').pop() ?? '';
}

/** Tenant A's issuer, `{OIDC_ISSUER_BASE}/{slug}`. */
export function issuerOf(client: Client): string {
  return `${required('OIDC_ISSUER_BASE').replace(/\/+$/, '')}/${slugOf(client)}`;
}

/** The protected-resource metadata URL of `{slug}/modules/{rest}` on the client's origin. */
export function metadataUrl(client: Client, rest: string, slug = slugOf(client)): string {
  return `${new URL(client.base).origin}/.well-known/oauth-protected-resource/${slug}/modules/${rest}`;
}

/** The `resource_metadata` and `error` parameters of a `WWW-Authenticate: Bearer` challenge. */
export function challengeOf(header: string | undefined): { scheme: string; resourceMetadata: string | null; error: string | null } {
  const value = header ?? '';
  return {
    scheme: value.split(/\s/, 1)[0] ?? '',
    resourceMetadata: /resource_metadata="([^"]+)"/.exec(value)?.[1] ?? null,
    error: /error="([^"]+)"/.exec(value)?.[1] ?? null,
  };
}

export interface Fetched {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: unknown;
}

/** An anonymous `GET` (or `OPTIONS`) of `url`; the body parsed as JSON when it is. */
export async function fetchAnonymous(request: APIRequestContext, url: string, headers: Record<string, string> = {}, method = 'GET'): Promise<Fetched> {
  const response = await request.fetch(url, { method, headers: { Accept: 'application/json', ...headers }, failOnStatusCode: false, maxRedirects: 0 });
  const text = await response.text();
  let body: unknown = null;
  try {
    body = text === '' ? null : JSON.parse(text);
  } catch {
    body = text.slice(0, 300);
  }
  return { status: response.status(), headers: response.headers(), body };
}

/** Polls `read` every 250 ms until `done` or `ms` pass; answers the last result. */
export async function settle<T>(read: () => Promise<T>, done: (value: T) => boolean, ms = 15_000): Promise<T> {
  const deadline = Date.now() + ms;
  let last = await read();
  while (!done(last) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    last = await read();
  }
  return last;
}

function compareVersions(a: string, b: string): number {
  const parts = (version: string): number[] => version.split(/[.+-]/).slice(0, 3).map((part) => Number(part) || 0);
  const [left, right] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i += 1) if (left[i] !== right[i]) return left[i] - right[i];
  return 0;
}

/**
 * kn-mcp installed in the client's tenant at FLAGGED_VERSION or later: an older install is upgraded
 * to the newest listed version through the plan and apply (spec p4/03 C2; the plan shows the
 * `oauthResource` widening, p8/07 C1). Answers the install's id once the endpoint's anonymous `401`
 * names its metadata (the edge holds the new tenant document).
 */
export async function ensureFlagged(request: APIRequestContext, client: Client): Promise<string> {
  const installId = await ensureInstalled(request, client);
  const target = await latestVersionId(request, client);
  const newest = await call(request, client, 'GET', `/api/module-versions/${target}`);
  expect(newest.status, show(newest)).toBe(200);
  expect(compareVersions(String(resourceOf(newest).attributes.version), FLAGGED_VERSION), `kn-mcp ${FLAGGED_VERSION} or later is listed`).toBeGreaterThanOrEqual(0);
  const read = await call(request, client, 'GET', `/api/tenant-modules/${installId}`);
  expect(read.status, show(read)).toBe(200);
  const linkage = resourceOf(read).relationships?.moduleVersion?.data;
  const currentId = isRecord(linkage) ? String(linkage.id) : '';
  const current = await call(request, client, 'GET', `/api/module-versions/${currentId}`);
  expect(current.status, show(current)).toBe(200);
  if (compareVersions(String(resourceOf(current).attributes.version), FLAGGED_VERSION) < 0) {
    const body = (type: string, extra: Record<string, unknown>): unknown => ({
      data: {
        type,
        attributes: { operation: 'upgrade', ...extra },
        relationships: {
          tenantModule: { data: { type: 'tenant-modules', id: installId } },
          moduleVersion: { data: { type: 'module-versions', id: target } },
        },
      },
    });
    const plan = await call(request, client, 'POST', '/api/tenant-module-plans', body('tenant-module-plans', {}));
    expect(plan.status, show(plan)).toBe(200);
    const applied = await call(request, client, 'POST', '/api/tenant-module-applies',
      body('tenant-module-applies', { planDigest: resourceOf(plan).id, allowDestructive: false }));
    expect([200, 201], show(applied)).toContain(applied.status);
  }
  const ping = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' });
  const answer = await settle(() => send(request, client, ping, { token: null }), (a) => challengeOf(a.headers['www-authenticate']).resourceMetadata !== null, 30_000);
  expect(challengeOf(answer.headers['www-authenticate']).resourceMetadata, `${MODULE_ID}'s 401 names its metadata`).not.toBeNull();
  return installId;
}

// ---------------------------------------------------------------------------------------------
// A URL client's sign-in (spec C7–C13)
// ---------------------------------------------------------------------------------------------

function decodeEntities(value: string): string {
  return value
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&#x27;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

function attr(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i'));
  return match === null ? null : decodeEntities(match[1] ?? match[2] ?? match[3] ?? '');
}

/** The form of `html` with a control named `control`: its action and hidden fields, or null. */
function formWith(html: string, base: string, control: string): { action: string; hidden: Record<string, string> } | null {
  for (const match of html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const controls = [...match[2].matchAll(/<(?:input|button)\b[^>]*>/gi)].map((m) => m[0]);
    if (!controls.some((c) => attr(c, 'name') === control)) continue;
    const hidden: Record<string, string> = {};
    for (const c of controls) {
      const name = attr(c, 'name');
      if (name !== null && /^<input/i.test(c) && (attr(c, 'type') ?? '').toLowerCase() === 'hidden') hidden[name] = attr(c, 'value') ?? '';
    }
    return { action: new URL(attr(` ${match[1]}`, 'action') ?? '', base).toString(), hidden };
  }
  return null;
}

async function onAuthHost(url: string, method: 'GET' | 'POST', go: () => Promise<APIResponse>): Promise<APIResponse> {
  const deadline = Date.now() + 180_000;
  let response = await credentialRequest(url, go, method);
  while (response.status() === 429 && Date.now() < deadline) {
    const seconds = Number(response.headers()['retry-after']);
    await new Promise((resolve) => setTimeout(resolve, Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 60_000) : 2_000));
    response = await credentialRequest(url, go, method);
  }
  return response;
}

export interface ResourceToken {
  readonly clientId: string;
  readonly access: string;
  readonly refresh: string;
}

/**
 * Signs tenant A's admin in with a fresh URL client for `resource`, approves the consent page and
 * redeems the code; answers the tokens (registered). Fails the case on any other outcome, without
 * printing a URL (a client redirect holds a code).
 */
export async function resourceToken(
  playwright: { request: { newContext: () => Promise<APIRequestContext> } },
  request: APIRequestContext,
  client: Client,
  resource: string,
): Promise<ResourceToken> {
  const issuer = issuerOf(client);
  const clientId = `${DOCS}/family/${randomUUID()}`;
  const verifier = registerSecret(randomBytes(32).toString('base64url'));
  const context = await playwright.request.newContext();
  try {
    const discovered = await fetchAnonymous(context, `${issuer}/.well-known/openid-configuration`);
    expect(discovered.status, 'the issuer metadata').toBe(200);
    const document = discovered.body as Record<string, unknown>;
    const query = new URLSearchParams({
      response_type: 'code',
      client_id: clientId,
      redirect_uri: CALLBACK,
      state: randomUUID(),
      resource,
      code_challenge: createHash('sha256').update(verifier).digest('base64url'),
      code_challenge_method: 'S256',
    });
    let next = `${String(document.authorization_endpoint)}?${query.toString()}`;
    let code: string | null = null;
    let signedIn = false;
    let consented = false;
    for (let hop = 0; hop < 12 && code === null; hop++) {
      const at = next;
      const response = await onAuthHost(at, 'GET', () => context.get(at, { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }));
      let location = response.headers().location;
      let base = at;
      if (location === undefined) {
        const html = await credentialText(response);
        const consent = consented ? null : formWith(html, at, 'decision');
        const signIn = signedIn ? null : formWith(html, at, 'password');
        let posted: APIResponse;
        if (consent !== null) {
          consented = true;
          posted = await credentialRequest(consent.action, () => context.post(consent.action, {
            form: { ...consent.hidden, decision: 'approve' },
            headers: { Accept: 'text/html', 'Sec-Fetch-Site': 'same-origin' },
            maxRedirects: 0,
            failOnStatusCode: false,
          }), 'POST');
          base = consent.action;
        } else if (signIn !== null) {
          signedIn = true;
          posted = await onAuthHost(signIn.action, 'POST', () => context.post(signIn.action, {
            form: { ...signIn.hidden, username: required('UI_USERNAME'), password: registerSecret(required('UI_PASSWORD')) },
            headers: { Accept: 'text/html' },
            maxRedirects: 0,
            failOnStatusCode: false,
          }));
          base = signIn.action;
        } else {
          throw new Error(`the URL client's sign-in stopped on a ${response.status()} page`);
        }
        location = posted.headers().location;
        if (location === undefined) throw new Error(`the URL client's sign-in stopped on a ${posted.status()} answer`);
      }
      const target = new URL(location, base);
      if (target.toString().startsWith(CALLBACK)) {
        const got = target.searchParams.get('code');
        if (got === null) throw new Error(`the URL client got ${target.searchParams.get('error') ?? 'no code'}`);
        code = registerSecret(got);
      } else {
        next = target.toString();
      }
    }
    expect(code !== null, 'a code for the URL client').toBe(true);
    const endpoint = String(document.token_endpoint);
    const redeemed = await credentialRequest(endpoint, () => request.post(endpoint, {
      form: { grant_type: 'authorization_code', code: code as string, redirect_uri: CALLBACK, code_verifier: verifier, client_id: clientId },
      headers: { Accept: 'application/json' },
      failOnStatusCode: false,
    }), 'POST');
    const json: unknown = JSON.parse(await credentialText(redeemed));
    const tokens = isRecord(json) ? json : {};
    expect(redeemed.status(), `token endpoint: ${String(tokens.error ?? '')}`).toBe(200);
    return { clientId, access: registerSecret(String(tokens.access_token)), refresh: registerSecret(String(tokens.refresh_token)) };
  } finally {
    await context.dispose();
  }
}

/** Withdraws the admin's consent of the URL client `clientId` on tenant A's issuer (cleanup). */
export async function withdrawConsent(request: APIRequestContext, client: Client, clientId: string): Promise<void> {
  const absolute = { ...client, base: issuerOf(client) };
  const rows = await call(request, absolute, 'GET', '/app-consents');
  const data = rows.status === 200 && Array.isArray(rows.body.data) ? rows.body.data.filter(isRecord) : [];
  for (const row of data) {
    if (isRecord(row.attributes) && row.attributes.clientId === clientId) {
      await call(request, absolute, 'DELETE', `/app-consents/${String(row.id)}`);
    }
  }
}
