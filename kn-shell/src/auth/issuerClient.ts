// The issuer client (spec p1/11 and p2/17): explicit authenticated password,
// claim-link, delivery, unlock (kn-dev spec p5/04 C10) and email verification (kn-dev spec p5/03) commands, the connected-app secret and grant commands (kn-dev spec
// p5/08 C6, C7, C20, C21), the MFA status read and reset (kn-dev spec p5/05 C11), and the caller's own app
// consents, listed and withdrawn (kn-dev spec p5/09 C11, C12), and the device sessions, sign out
// everywhere and device approvals (kn-dev spec p8/03 R17, R20–R23). Discovery, the token
// and revocation endpoints and end-session go through oauth4webapi with `oidcFetch`, which
// includes credentials only on the token and revocation endpoints.
import type { ShellConfig } from '../boot/config.ts';
import { tenantIssuer } from './issuer.ts';

/** The only issuer paths (under `{issuerBase}/{slug}`) that receive `Authorization`. */
export const BEARER_ISSUER_PATHS = [
  '/auth/password/change',
  '/claim-links',
  '/user-invitations',
  '/admin-password-resets',
  '/account-unlocks',
  '/email-verifications',
  // Kn-dev spec p8/03 R23, R17.
  '/user-sign-outs',
  '/device-approvals',
] as const;
export type BearerIssuerPath = (typeof BEARER_ISSUER_PATHS)[number];

/**
 * The issuer's JSON:API resources (spec p5/08) that receive `Authorization`: the collection path,
 * with only the query parameters `RESOURCE_QUERY` names, or one member by an id segment.
 */
export const BEARER_ISSUER_RESOURCES = [
  '/connected-app-secrets',
  '/connected-app-grants',
  '/mfa-factors',
  '/app-consents',
  '/device-sessions',
  // Kn-dev spec p10/14 R39, R44: the staff user's own token opens and ends an impersonation.
  '/impersonations',
] as const;
export type BearerIssuerResource = (typeof BEARER_ISSUER_RESOURCES)[number];
/** Each resource's collection query parameters; any other parameter gets no `Authorization`. */
const RESOURCE_QUERY: Readonly<Record<BearerIssuerResource, ReadonlySet<string>>> = {
  '/connected-app-secrets': new Set(['filter[connectedApp]', 'filter[active]', 'page[after]', 'page[size]']),
  '/connected-app-grants': new Set(['filter[connectedApp]', 'filter[active]', 'page[after]', 'page[size]']),
  '/mfa-factors': new Set(['filter[user]']),
  '/app-consents': new Set(['page[after]', 'page[size]']),
  '/device-sessions': new Set(['filter[user]', 'page[after]', 'page[size]']),
  '/impersonations': new Set(['filter[user]']),
};
const MEMBER_ID = /^[A-Za-z0-9_-]{1,128}$/;

export interface IssuerClientDeps {
  readonly fetch: typeof fetch;
  readonly timeoutMs: () => number;
  /** The workspace's access token, or undefined. */
  readonly accessToken: () => string | undefined;
  /**
   * The signed-in person's own token, which `/impersonations` always takes: while a tab acts as
   * another user, `accessToken` is the impersonation's (kn-dev spec p10/14 R47: it cannot open or
   * end one). Defaults to `accessToken`.
   */
  readonly actorAccessToken?: () => string | undefined;
}

/** What `POST {issuer}/impersonations` asks (kn-dev spec p10/14 R39). */
export interface ImpersonationRequest {
  readonly userId: string;
  readonly reason: string;
  readonly mode: 'read-only' | 'read-write';
  readonly ttlSeconds?: number | undefined;
}

export interface IssuerAnswer {
  readonly status: number;
  /** The parsed JSON body, or undefined (204, or not JSON). */
  readonly body: unknown;
  readonly requestId: string | null;
}

export interface IssuerClient {
  /** `POST {issuer}/auth/password/change` (spec p1/09b C15); 204 on success. */
  changePassword(currentPassword: string, newPassword: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/claim-links` (spec p1/09a Claim links); 201 with the one-time link. */
  mintClaimLink(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** Queue a first-password invitation; no credential URL is returned. */
  inviteUser(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** Revoke sessions and queue a single-use password reset after explicit confirmation. */
  resetUserPassword(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/account-unlocks` (kn-dev spec p5/04 C10); 201 with `wasLocked`. */
  unlockUser(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/email-verifications` (kn-dev spec p5/03); 202, and the mail is queued. */
  requestEmailVerification(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `GET {issuer}/connected-app-secrets?filter[connectedApp]=` (spec p5/08 C7): never a secret. */
  listConnectedAppSecrets(appId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/connected-app-secrets` (spec p5/08 C6); 201 carries the secret, once. */
  mintConnectedAppSecret(appId: string, expiresAt: string | null, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/connected-app-secrets/{id}` (spec p5/08 C7); 204. */
  deleteConnectedAppSecret(secretId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `GET {issuer}/connected-app-grants` (spec p5/08 C20), newest first, one cursor page. */
  listConnectedAppGrants(appId: string, page: ConnectedAppGrantPage, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/connected-app-grants/{id}` (spec p5/08 C21); 204. */
  revokeConnectedAppGrant(grantId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `GET {issuer}/mfa-factors?filter[user]=` (kn-dev spec p5/05 C11): 0 or 1 factor, never a seed. */
  listMfaFactors(userId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/mfa-factors/{id}` (kn-dev spec p5/05 C11); 204. */
  resetMfaFactor(factorId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `GET {issuer}/app-consents` (kn-dev spec p5/09 C11): the caller's own, newest first, one cursor page. */
  listAppConsents(after: string | undefined, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/app-consents/{id}` (kn-dev spec p5/09 C12): the withdrawal; 204. */
  withdrawAppConsent(consentId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /**
   * `GET {issuer}/device-sessions` (kn-dev spec p8/03 R21): the caller's own, or `userId`'s with
   * `MANAGE_USERS` (`filter[user]`); newest use first, one cursor page.
   */
  listDeviceSessions(
    userId: string | undefined,
    after: string | undefined,
    signal?: AbortSignal,
  ): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/device-sessions/{id}` (kn-dev spec p8/03 R22): the family ends; 204. */
  deleteDeviceSession(sessionId: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/user-sign-outs` (kn-dev spec p8/03 R23); 201 with the counts. */
  signOutEverywhere(userId: string, includeCurrent: boolean, signal?: AbortSignal): Promise<IssuerAnswer>;
  /**
   * `POST {issuer}/impersonations` (kn-dev spec p10/14 R39), with the person's own token; 201
   * carries `meta.token`, once.
   */
  startImpersonation(request: ImpersonationRequest, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `DELETE {issuer}/impersonations/{id}` (kn-dev spec p10/14 R44), with the person's own token; 204. */
  endImpersonation(id: string, signal?: AbortSignal): Promise<IssuerAnswer>;
  /** `POST {issuer}/device-approvals` (kn-dev spec p8/03 R17); 201 with the client's name. */
  decideDevice(userCode: string, decision: 'approve' | 'deny', signal?: AbortSignal): Promise<IssuerAnswer>;
}

/** One page of an app's grants: `filter[active]=true` when `active`, after the cursor `after`. */
export interface ConnectedAppGrantPage {
  readonly active: boolean;
  readonly after?: string | undefined;
}

/** `true` when `url` is a resource path of `BEARER_ISSUER_RESOURCES` under `issuerPath`. */
function isBearerResource(target: URL, issuerPath: string): boolean {
  for (const resource of BEARER_ISSUER_RESOURCES) {
    const base = `${issuerPath}${resource}`;
    if (target.pathname === base) {
      return [...target.searchParams.keys()].every((key) => RESOURCE_QUERY[resource].has(key));
    }
    if (target.pathname.startsWith(`${base}/`)) {
      return target.search === '' && MEMBER_ID.test(target.pathname.slice(base.length + 1));
    }
  }
  return false;
}

/** `true` when `url` is one of the bearer paths of this workspace's issuer, exactly. */
export function mayCarryBearer(url: string, config: ShellConfig, slug: string): boolean {
  const issuer = new URL(tenantIssuer(config.issuerBase, slug));
  let target: URL;
  try {
    target = new URL(url);
  } catch {
    return false;
  }
  return (
    target.origin === issuer.origin &&
    ((target.search === '' && BEARER_ISSUER_PATHS.some((path) => target.pathname === `${issuer.pathname}${path}`)) ||
      isBearerResource(target, issuer.pathname))
  );
}

export function createIssuerClient(config: ShellConfig, slug: string, deps: IssuerClientDeps): IssuerClient {
  const issuer = tenantIssuer(config.issuerBase, slug);
  const send = async (
    method: 'GET' | 'POST' | 'DELETE',
    url: string,
    document: unknown,
    signal?: AbortSignal,
    ownToken = false,
  ): Promise<IssuerAnswer> => {
    const headers = new Headers({ Accept: 'application/vnd.api+json' });
    if (document !== undefined) {
      headers.set('Content-Type', 'application/vnd.api+json');
    }
    const token = ownToken ? (deps.actorAccessToken ?? deps.accessToken)() : deps.accessToken();
    if (token !== undefined && mayCarryBearer(url, config, slug)) {
      headers.set('Authorization', `Bearer ${token}`);
    }
    const timeout = AbortSignal.timeout(deps.timeoutMs());
    const response = await deps.fetch(url, {
      method,
      headers,
      ...(document === undefined ? {} : { body: JSON.stringify(document) }),
      credentials: 'omit',
      redirect: 'error',
      signal: signal === undefined ? timeout : AbortSignal.any([signal, timeout]),
    });
    let body: unknown;
    try {
      body = response.status === 204 ? undefined : await response.json();
    } catch {
      body = undefined;
    }
    return { status: response.status, body, requestId: response.headers.get('X-Request-Id') };
  };
  const post = (path: BearerIssuerPath, document: unknown, signal?: AbortSignal): Promise<IssuerAnswer> =>
    send('POST', `${issuer}${path}`, document, signal);
  const member = (resource: BearerIssuerResource, id: string): string =>
    `${issuer}${resource}/${encodeURIComponent(id)}`;
  const collection = (resource: BearerIssuerResource, query: Readonly<Record<string, string>>): string =>
    `${issuer}${resource}?${new URLSearchParams(query).toString()}`;
  return {
    changePassword: (currentPassword, newPassword, signal) =>
      post(
        '/auth/password/change',
        { data: { type: 'password-changes', attributes: { currentPassword, newPassword } } },
        signal,
      ),
    mintClaimLink: (userId, signal) =>
      post('/claim-links', { data: { type: 'claim-links', attributes: { userId } } }, signal),
    inviteUser: (userId, signal) =>
      post('/user-invitations', { data: { type: 'user-invitations', attributes: { userId } } }, signal),
    resetUserPassword: (userId, signal) =>
      post('/admin-password-resets', { data: { type: 'admin-password-resets', attributes: { userId } } }, signal),
    unlockUser: (userId, signal) =>
      post('/account-unlocks', { data: { type: 'account-unlocks', attributes: { userId } } }, signal),
    requestEmailVerification: (userId, signal) =>
      post('/email-verifications', { data: { type: 'email-verifications', attributes: { userId } } }, signal),
    listConnectedAppSecrets: (appId, signal) =>
      send('GET', collection('/connected-app-secrets', { 'filter[connectedApp]': appId }), undefined, signal),
    mintConnectedAppSecret: (appId, expiresAt, signal) =>
      send(
        'POST',
        `${issuer}/connected-app-secrets`,
        {
          data: {
            type: 'connected-app-secrets',
            attributes: expiresAt === null ? {} : { expiresAt },
            relationships: { connectedApp: { data: { type: 'connected-apps', id: appId } } },
          },
        },
        signal,
      ),
    deleteConnectedAppSecret: (secretId, signal) =>
      send('DELETE', member('/connected-app-secrets', secretId), undefined, signal),
    listConnectedAppGrants: (appId, page, signal) =>
      send(
        'GET',
        collection('/connected-app-grants', {
          'filter[connectedApp]': appId,
          ...(page.active ? { 'filter[active]': 'true' } : {}),
          ...(page.after === undefined ? {} : { 'page[after]': page.after }),
        }),
        undefined,
        signal,
      ),
    revokeConnectedAppGrant: (grantId, signal) =>
      send('DELETE', member('/connected-app-grants', grantId), undefined, signal),
    listMfaFactors: (userId, signal) =>
      send('GET', collection('/mfa-factors', { 'filter[user]': userId }), undefined, signal),
    resetMfaFactor: (factorId, signal) => send('DELETE', member('/mfa-factors', factorId), undefined, signal),
    listAppConsents: (after, signal) =>
      send(
        'GET',
        after === undefined ? `${issuer}/app-consents` : collection('/app-consents', { 'page[after]': after }),
        undefined,
        signal,
      ),
    withdrawAppConsent: (consentId, signal) => send('DELETE', member('/app-consents', consentId), undefined, signal),
    listDeviceSessions: (userId, after, signal) => {
      const query: Record<string, string> = {
        ...(userId === undefined ? {} : { 'filter[user]': userId }),
        ...(after === undefined ? {} : { 'page[after]': after }),
      };
      return send(
        'GET',
        Object.keys(query).length === 0 ? `${issuer}/device-sessions` : collection('/device-sessions', query),
        undefined,
        signal,
      );
    },
    deleteDeviceSession: (sessionId, signal) =>
      send('DELETE', member('/device-sessions', sessionId), undefined, signal),
    signOutEverywhere: (userId, includeCurrent, signal) =>
      post(
        '/user-sign-outs',
        { data: { type: 'user-sign-outs', attributes: { userId, ...(includeCurrent ? { includeCurrent } : {}) } } },
        signal,
      ),
    startImpersonation: (request, signal) =>
      send(
        'POST',
        `${issuer}/impersonations`,
        {
          data: {
            type: 'impersonations',
            attributes: {
              reason: request.reason,
              mode: request.mode,
              ...(request.ttlSeconds === undefined ? {} : { ttlSeconds: request.ttlSeconds }),
            },
            relationships: { user: { data: { type: 'users', id: request.userId } } },
          },
        },
        signal,
        true,
      ),
    endImpersonation: (id, signal) => send('DELETE', member('/impersonations', id), undefined, signal, true),
    decideDevice: (userCode, decision, signal) =>
      post('/device-approvals', { data: { type: 'device-approvals', attributes: { userCode, decision } } }, signal),
  };
}
