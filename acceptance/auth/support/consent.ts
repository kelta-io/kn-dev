/**
 * Consent fixtures for slice p5/09 (kn-dev specs/p5/09-consent.md). Not a test file.
 *
 * Apps are p5/08's `connected-apps` items (support/connected-apps.ts): confidential code-flow apps
 * with a secret, kept here by app id, so a code is redeemed and refreshed with `client_secret_basic`. The consent screen is driven by support/issuer.ts
 * `authorize` (`consent: 'approve' | 'deny' | 'stop'`). A user's consents are kn-identity's
 * `I/app-consents` (spec C10, C11). Every token is registered with the run's inventory.
 */
import { storedId } from '../../support/wire';
import { expect, type APIRequestContext } from '@playwright/test';
import { createCodeApp, clientIdOf, mintSecret, REDIRECT_URI, type AppAttributes } from './connected-apps';
import {
  authorize,
  codeOf,
  env,
  identity,
  newVerifier,
  optional,
  relatedId,
  resourcesOf,
  show,
  tokenRequest,
  type AuthorizeOutcome,
  type Resource,
  type Result,
} from './issuer';

type Playwright = Parameters<typeof authorize>[0];

/** The client secret of each confidential app made here, by app id. */
const secrets = new Map<string, string>();

/**
 * A confidential code-flow app with refresh and a secret, asking for consent unless `attributes`
 * say otherwise. Confidential, because a public app with a loopback redirect asks every time
 * (spec C3).
 */
export async function consentApp(request: APIRequestContext, attributes: AppAttributes = {}): Promise<Resource> {
  const created = await createCodeApp(request, { clientType: 'confidential', ...attributes });
  if (created.attributes.clientType !== 'public') secrets.set(created.id, (await mintSecret(request, created)).value);
  return created;
}

/** The client authentication of `app`: its secret (basic), or none for a public app. */
function clientAuth(app: Resource): { form: Record<string, string>; basic?: { clientId: string; secret: string } } {
  const value = secrets.get(app.id);
  return value === undefined
    ? { form: { client_id: clientIdOf(app) } }
    : { form: {}, basic: { clientId: clientIdOf(app), secret: value } };
}

/** A fresh cookie jar the caller disposes. */
export function jar(playwright: Playwright): Promise<APIRequestContext> {
  return playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' });
}

/** Runs the code flow for `app` as tenant A's admin and answers the outcome and the verifier. */
export async function flow(
  playwright: Playwright,
  app: Resource,
  scope: string,
  options: { consent?: 'approve' | 'deny' | 'stop'; prompt?: string; context?: APIRequestContext } = {},
): Promise<{ outcome: AuthorizeOutcome; verifier: string }> {
  const verifier = newVerifier();
  const outcome = await authorize(playwright, {
    clientId: clientIdOf(app),
    redirectUri: REDIRECT_URI,
    scope,
    verifier,
    ...options,
  });
  return { outcome, verifier };
}

/** Redeems `code` for `app`. */
export function redeem(request: APIRequestContext, app: Resource, code: string, verifier: string) {
  const auth = clientAuth(app);
  return tokenRequest(request, env.issuer, {
    grant_type: 'authorization_code',
    code,
    redirect_uri: REDIRECT_URI,
    code_verifier: verifier,
    ...auth.form,
  }, auth.basic);
}

/** An access and refresh token of tenant A's admin for `app`, approving consent when asked. */
export async function tokensFor(
  request: APIRequestContext,
  playwright: Playwright,
  app: Resource,
  scope: string,
): Promise<{ access: string; refresh: string }> {
  const { outcome, verifier } = await flow(playwright, app, scope);
  const answer = await redeem(request, app, codeOf(outcome), verifier);
  expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  return { access: String(answer.json.access_token), refresh: String(answer.json.refresh_token) };
}

/** A refresh of `app`. */
export function refresh(request: APIRequestContext, app: Resource, token: string) {
  const auth = clientAuth(app);
  return tokenRequest(request, env.issuer, { grant_type: 'refresh_token', refresh_token: token, ...auth.form }, auth.basic);
}

/** `GET I/app-consents` with `token`. */
export function listConsents(request: APIRequestContext, token: string = env.adminToken): Promise<Result> {
  return identity(request, token, 'GET', '/app-consents');
}

/** The caller's consents (`token`, tenant A's admin by default). */
export async function consentsOf(request: APIRequestContext, token: string = env.adminToken): Promise<Resource[]> {
  const result = await listConsents(request, token);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The caller's consent for `app`, or null. */
export async function consentFor(request: APIRequestContext, app: Resource, token: string = env.adminToken): Promise<Resource | null> {
  const all = await consentsOf(request, token);
  return all.find((c) => relatedId(c, 'connectedApp') === storedId('coa', app.id)) ?? null;
}

/** `DELETE I/app-consents/{id}` with `token`. */
export function withdraw(request: APIRequestContext, id: string, token: string = env.adminToken): Promise<Result> {
  return identity(request, token, 'DELETE', `/app-consents/${id}`);
}

/** The scopes the consent page lists (spec C7: `<li data-scope="…" data-new="true|false">`). */
export function scopesOnPage(html: string): Array<{ scope: string; isNew: boolean }> {
  const out: Array<{ scope: string; isNew: boolean }> = [];
  for (const match of html.matchAll(/<li\b[^>]*\bdata-scope="([^"]+)"[^>]*>/gi)) {
    out.push({ scope: match[1], isNew: /\bdata-new="true"/i.test(match[0]) });
  }
  return out;
}
