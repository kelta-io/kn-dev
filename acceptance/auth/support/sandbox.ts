/**
 * Sandboxes as their first admin meets them: create one, sign in to it, archive it (spec
 * specs/p6/03-sandboxes.md). Shared by sandbox-admin.spec.ts and sandbox-delivery.spec.ts. Not a
 * test file.
 *
 * The sandbox's issuer is OIDC_ISSUER with the parent's slug replaced by the sandbox's, and its
 * redirect URI is OIDC_REDIRECT_URI with the same replacement.
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { appOrigin, formWith, type Browser, type Form, type Page } from './auth';
import { admin, api, attrs, env, isRecord, show, type Client, type Json } from './sign-in';

export const SANDBOXES = '/api/admin/sandboxes';
const SETTLE_MS = 180_000;

export interface Sandbox {
  readonly id: string;
  readonly slug: string;
  readonly tenantId: string;
  readonly adminUserId: string;
}

function parentSlug(): string {
  return new URL(env.apiBase).pathname.split('/').filter(Boolean).pop() ?? '';
}

/** `value` with the parent's slug segment replaced by `slug`. */
export function forSandbox(value: string, slug: string): string {
  const url = new URL(value);
  url.pathname = url.pathname.split('/').map((segment) => (segment === parentSlug() ? slug : segment)).join('/');
  return url.toString().replace(/\/+$/, '');
}

export const b64url = (bytes: Buffer): string => bytes.toString('base64url');

export async function row(request: APIRequestContext, id: string): Promise<Json> {
  const reply = await api(request, 'GET', `${SANDBOXES}/${id}`);
  expect(reply.status, show(reply)).toBe(200);
  return isRecord(reply.body.data) ? attrs(reply.body.data) : {};
}

async function settled(request: APIRequestContext, id: string, statuses: readonly string[]): Promise<Json> {
  const deadline = Date.now() + SETTLE_MS;
  let last = await row(request, id);
  while (!statuses.includes(String(last.status)) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    last = await row(request, id);
  }
  expect(statuses, `status ${String(last.status)}`).toContain(String(last.status));
  return last;
}

export async function ownEmail(request: APIRequestContext, client: Client = admin()): Promise<string> {
  const me = await api(request, 'GET', '/api/me', undefined, client);
  expect(me.status, show(me)).toBe(200);
  return String(isRecord(me.body.data) ? attrs(me.body.data).email : '');
}

/** Creates a sandbox (no copy unless asked) and waits until it is ACTIVE. */
export async function sandbox(request: APIRequestContext, copyConfig = false): Promise<Sandbox> {
  const name = `acc-${Date.now().toString(36)}${randomBytes(2).toString('hex')}`;
  const created = await api(request, 'POST', SANDBOXES, { data: { type: 'sandboxes', attributes: { name, copyConfig } } });
  expect(created.status, show(created)).toBe(201);
  const id = String(isRecord(created.body.data) ? created.body.data.id : '');
  const active = await settled(request, id, ['ACTIVE']);
  return { id, slug: String(active.slug), tenantId: String(active.sandboxTenantId), adminUserId: String(active.adminUserId) };
}

export async function archive(request: APIRequestContext, id: string): Promise<void> {
  const current = await settled(request, id, ['ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED']);
  if (current.status === 'ACTIVE' || current.status === 'FAILED') {
    const reply = await api(request, 'POST', `${SANDBOXES}/${id}/archives`, { data: { type: 'sandbox-archives', attributes: {} } });
    expect(reply.status, show(reply)).toBe(202);
  }
  await settled(request, id, ['ARCHIVED']);
}

/** Signs in to the sandbox's issuer with a code flow and PKCE; returns the access token. */
export async function signInToSandbox(browser: Browser, slug: string, email: string, password: string): Promise<string> {
  const issuer = forSandbox(env.issuer, slug);
  const redirectUri = forSandbox(env.redirectUri, slug);
  const verifier = b64url(randomBytes(32));
  const query = new URLSearchParams({
    response_type: 'code', client_id: env.clientId, redirect_uri: redirectUri, scope: 'openid profile email',
    state: b64url(randomBytes(16)), nonce: b64url(randomBytes(16)),
    code_challenge: createHash('sha256').update(verifier).digest('base64url'), code_challenge_method: 'S256',
  });
  let page: Page = await browser.get(`${issuer}/oauth2/authorize?${query.toString()}`);
  for (let hop = 0; hop < 8 && page.location !== null && new URL(page.location).origin === new URL(issuer).origin; hop += 1) {
    page = await browser.get(page.location);
  }
  const form = formWith(page, 'password');
  expect(form, `the sandbox's sign-in form; got ${page.status}`).not.toBeNull();
  let current = await browser.postForm((form as Form).action, { ...(form as Form).hidden, username: email, password });
  let code: string | null = null;
  for (let hop = 0; hop < 8 && current.location !== null; hop += 1) {
    const target = new URL(current.location);
    if (`${target.origin}${target.pathname}` === redirectUri) {
      code = target.searchParams.get('code');
      break;
    }
    current = await browser.get(current.location);
  }
  expect(code, `no code; the post answered ${current.status}`).not.toBeNull();
  const answer = await browser.request.post(`${issuer}/oauth2/token`, {
    form: { grant_type: 'authorization_code', code: String(code), redirect_uri: redirectUri, client_id: env.clientId, code_verifier: verifier },
    headers: { Accept: 'application/json', Origin: appOrigin(redirectUri) }, failOnStatusCode: false,
  });
  expect(answer.status()).toBe(200);
  const token = String(((await answer.json()) as Json).access_token);
  registerRunSecret(token);
  return token;
}
