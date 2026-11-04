// The issuer client (spec p1/11 and p2/17): explicit authenticated password,
// claim-link and delivery commands. Discovery, the token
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
] as const;
export type BearerIssuerPath = (typeof BEARER_ISSUER_PATHS)[number];

export interface IssuerClientDeps {
  readonly fetch: typeof fetch;
  readonly timeoutMs: () => number;
  /** The workspace's access token, or undefined. */
  readonly accessToken: () => string | undefined;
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
    target.search === '' &&
    BEARER_ISSUER_PATHS.some((path) => target.pathname === `${issuer.pathname}${path}`)
  );
}

export function createIssuerClient(config: ShellConfig, slug: string, deps: IssuerClientDeps): IssuerClient {
  const issuer = tenantIssuer(config.issuerBase, slug);
  const post = async (path: BearerIssuerPath, document: unknown, signal?: AbortSignal): Promise<IssuerAnswer> => {
    const url = `${issuer}${path}`;
    const headers = new Headers({
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
    });
    const token = deps.accessToken();
    if (token !== undefined && mayCarryBearer(url, config, slug)) {
      headers.set('Authorization', `Bearer ${token}`);
    }
    const timeout = AbortSignal.timeout(deps.timeoutMs());
    const response = await deps.fetch(url, {
      method: 'POST',
      headers,
      body: JSON.stringify(document),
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
  };
}
