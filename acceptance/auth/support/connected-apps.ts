/**
 * Connected-app fixtures for slice p5/08 (kn-dev specs/p5/08-connected-apps.md). Not a test file.
 *
 * An app is a `connected-apps` item of tenant A, written through core's records API with the
 * admin's session. Its secrets and grants are kn-identity's routes on tenant A's issuer
 * (`I/connected-app-secrets`, `I/connected-app-grants`). Every secret and token is registered with
 * the run's inventory (support/issuer.ts `secret`).
 */
import { withCollectionPrefix, storedId } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import { expect, type APIRequestContext } from '@playwright/test';
import {
  api,
  discovery,
  env,
  identity,
  reach,
  resourceOf,
  resourcesOf,
  secret,
  show,
  tokenRequest,
  uniqueName,
  until,
  type Resource,
  type Result,
  type TokenAnswer,
} from './issuer';

/** Spec C2: `kca_` and 26 lower-case Crockford base32 characters. */
export const CLIENT_ID = /^kca_[0-9a-hjkmnp-tv-z]{26}$/;
/** Spec C5: `kcs_` and 43 base64url characters. */
export const SECRET = /^kcs_[A-Za-z0-9_-]{43}$/;
/** A redirect URI no server answers: the cases read the code from the redirect itself. */
export const REDIRECT_URI = 'http://127.0.0.1:53682/p508/callback';

export type AppAttributes = {
  readonly type?: 'confidential' | 'public';
  readonly grantTypes?: readonly string[];
  readonly scopes?: readonly string[];
  readonly redirectUris?: readonly string[];
  readonly permissions?: Record<string, unknown>;
  readonly accessTokenTtlSeconds?: number;
  readonly active?: boolean;
} & Record<string, unknown>;

/** The body of a create: a machine app by default. */
export function appBody(attributes: AppAttributes = {}): unknown {
  return {
    data: {
      type: 'connected-apps',
      attributes: {
        name: uniqueName('acc-p508'),
        clientType: 'confidential',
        grantTypes: ['client_credentials'],
        scopes: ['api'],
        ...attributes,
      },
    },
  };
}

export function postApp(request: APIRequestContext, attributes: AppAttributes = {}, token = env.adminToken): Promise<Result> {
  return api(request, token, 'POST', '/api/connected-apps', appBody(attributes));
}

export async function createApp(request: APIRequestContext, attributes: AppAttributes = {}): Promise<Resource> {
  const created = await postApp(request, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/**
 * A code-flow app: confidential unless `type` says otherwise, refresh on, the test redirect URI.
 * Answers once kn-identity knows it (spec C9: its registry follows `ConfigChanged`).
 */
export async function createCodeApp(request: APIRequestContext, attributes: AppAttributes = {}): Promise<Resource> {
  const created = await createApp(request, {
    grantTypes: ['authorization_code', 'refresh_token'],
    scopes: ['openid', 'profile', 'api'],
    redirectUris: [REDIRECT_URI],
    ...attributes,
  });
  await codeAppKnown(request, created);
  return created;
}

/**
 * Waits until the authorization endpoint knows `app`: an unknown client answers `400` on the auth
 * host (spec p1/09a), a known one redirects to sign-in. No session, no code is issued.
 */
export async function codeAppKnown(request: APIRequestContext, app: Resource): Promise<void> {
  const document = await discovery(request, env.issuer);
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: clientIdOf(app),
    redirect_uri: REDIRECT_URI,
    scope: 'openid',
    code_challenge: 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM',
    code_challenge_method: 'S256',
  });
  const url = reach(`${document.authorization_endpoint}?${query.toString()}`, env.issuer);
  const last = await until(
    () => request.get(url, { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }),
    (r) => r.status() !== 400,
    15_000,
  );
  expect(last.status(), 'kn-identity knows the app').not.toBe(400);
}

export function patchApp(request: APIRequestContext, id: string, attributes: Record<string, unknown>): Promise<Result> {
  return api(request, env.adminToken, 'PATCH', `/api/connected-apps/${id}`, {
    data: { type: 'connected-apps', id, attributes },
  });
}

/** Deletes an app; any status is accepted (cleanup). */
export async function deleteApp(request: APIRequestContext, app: Resource | null): Promise<void> {
  if (app !== null) await api(request, env.adminToken, 'DELETE', `/api/connected-apps/${app.id}`);
}

export function clientIdOf(app: Resource): string {
  return String(app.attributes.clientId);
}

/** The p5/08 secret endpoint still identifies the app by its stored UUID. */
export function postSecret(request: APIRequestContext, appId: string, token: string = env.adminToken, attributes: Record<string, unknown> = {}): Promise<Result> {
  return identity(request, token, 'POST', '/connected-app-secrets', {
    data: {
      type: 'connected-app-secrets',
      attributes,
      relationships: { connectedApp: { data: { type: 'connected-apps', id: storedId('coa', appId) } } },
    },
  });
}

/** Mints a secret for `app`; answers its resource id and the secret (registered). */
export async function mintSecret(request: APIRequestContext, app: Resource): Promise<{ id: string; value: string }> {
  const minted = await postSecret(request, app.id);
  expect(minted.status, show(minted)).toBe(201);
  const resource = resourceOf(minted);
  const value = String(resource.attributes.secret);
  secret(value);
  return { id: resource.id, value };
}

/** `client_credentials` with `client_secret_basic`; `scope` is sent when given. */
export function machineTokenRequest(request: APIRequestContext, clientId: string, value: string, scope?: string, issuer = env.issuer): Promise<TokenAnswer> {
  const form: Record<string, string> = { grant_type: 'client_credentials' };
  if (scope !== undefined) form.scope = scope;
  return tokenRequest(request, issuer, form, { clientId, secret: value });
}

/**
 * A machine token of `app`, or fails the case. A new app reaches the token endpoint once
 * kn-identity's handler has run (spec C9), so `invalid_client` is retried for a few seconds.
 */
export async function machineToken(request: APIRequestContext, app: Resource, value: string): Promise<string> {
  const answer = await until(() => machineTokenRequest(request, clientIdOf(app), value), (a) => a.status !== 401, 15_000);
  expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  return String(answer.json.access_token);
}

/** The p5/08 identity endpoint uses stored app UUIDs until its p10/09 R40 conversion.
 * The app's grants, newest first (`filter[active]=true` when `active`). */
export async function grantsOf(request: APIRequestContext, app: Resource, active = false): Promise<Resource[]> {
  const result = await identity(request, env.adminToken, 'GET',
    `/connected-app-grants?filter[connectedApp]=${storedId('coa', app.id)}${active ? '&filter[active]=true' : ''}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Waits until `token` is refused at the API (`401`): a marker reached the edge. */
export async function refusedSoon(request: APIRequestContext, token: string, ms = 15_000): Promise<number> {
  const last = await until(() => api(request, token, 'GET', '/api/me'), (r) => r.status === 401, ms);
  return last.status;
}

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  if (!await until(check, (ok) => ok, 60_000)) throw new Error(`timed out: ${description}`);
}

/** The admin's own scratch collection, with only the explicit positive fixture access. */
export async function scratchCollection(request: APIRequestContext, access: RecordAccess = { canRead: true }): Promise<{ id: string; name: string; recordAccessGrant?: string }> {
  const name = uniqueName('acc_p508').replace(/-/g, '_');
  const created = await withCollectionPrefix(name, (idPrefix) => api(request, env.adminToken, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix } },
  }));
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => api(request, env.adminToken, method, path, body), settleFixture,
    sliceBuilt('p2/14'), { id, name }, access,
  );
  const field = await api(request, env.adminToken, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'label', displayName: 'Label', fieldType: 'STRING' },
      relationships: { collectionId: { data: { type: 'collections', id } } },
    },
  });
  expect(field.status, show(field)).toBe(201);
  const ready = await until(() => api(request, env.adminToken, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name, recordAccessGrant };
}

export async function dropScratch(request: APIRequestContext, scratch: { id: string; recordAccessGrant?: string } | null): Promise<void> {
  if (scratch === null) return;
  try {
    if (scratch.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
      (method, path, body) => api(request, env.adminToken, method, path, body), settleFixture, scratch.recordAccessGrant,
    );
  } finally {
    await api(request, env.adminToken, 'DELETE', `/api/collections/${scratch.id}?confirmDestructive=true`);
  }
}

/** A tenant audit entry of `eventType` about an app; its target is stored as a UUID string. */
export async function auditEntry(request: APIRequestContext, eventType: string, targetId: string): Promise<Resource | null> {
  const result = await until(
    () => api(request, env.adminToken, 'GET', `/api/audit-events?filter[eventType][eq]=${eventType}&filter[targetId][eq]=${storedId('coa', targetId)}`),
    (r) => r.status === 200 && Array.isArray(r.body.data) && r.body.data.length > 0,
    30_000,
  );
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result)[0] ?? null;
}
