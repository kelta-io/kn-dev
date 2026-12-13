// The OIDC protocol work is oauth4webapi (spec p1/11 → Sign-in, Q13). This module keeps what is
// the shell's own: which requests carry credentials, the insecure-request option (only for a
// loopback http issuer), timeouts, and how a failed issuer call is reported.
import * as oauth from 'oauth4webapi';
import type { ShellConfig } from '../boot/config.ts';
import { hostCredentialEndpoints } from '../boot/mount.ts';
import { isLoopbackHttp, tenantIssuer } from './issuer.ts';
import { parseRetryAfter, type Retryable } from './retry.ts';

export interface OidcDeps {
  readonly fetch: typeof fetch;
  /** `ui.http.timeout-ms` (30 000 before settings are loaded). */
  readonly timeoutMs: () => number;
}

/** Why an issuer call failed, as the pages show it. */
export type IssuerFailure = 'network' | 'timeout' | 'busy' | 'csp' | 'tenant-not-found' | 'protocol';

export class IssuerCallError extends Error implements Retryable {
  override readonly name = 'IssuerCallError';
  readonly retryable: boolean;
  constructor(
    readonly failure: IssuerFailure,
    readonly status: number | null,
    readonly retryAfterMs: number | null,
    options?: ErrorOptions,
  ) {
    super(`issuer call failed: ${failure}${status === null ? '' : ` (${status})`}`, options);
    this.retryable = failure === 'network' || failure === 'timeout' || failure === 'busy';
  }
}

export const spaClient = (config: ShellConfig): oauth.Client => ({
  client_id: config.clientId,
  token_endpoint_auth_method: 'none',
});

/** The token and revocation endpoints: the only issuer requests that carry the refresh cookie. */
export function credentialEndpoints(as: oauth.AuthorizationServer): string[] {
  return [as.token_endpoint, as.revocation_endpoint].filter((url): url is string => typeof url === 'string');
}

/**
 * oauth4webapi's `customFetch`: `credentials: 'include'` only on `credentialUrls` (spec p1/11
 * → HTTP client, Issuer calls), `omit` on every other issuer request.
 */
export function oidcFetch(deps: OidcDeps, credentialUrls: readonly string[]) {
  return (url: string, options: oauth.CustomFetchOptions<string, unknown>): Promise<Response> => {
    const target = new URL(url);
    const withCredentials = credentialUrls.some((allowed) => sameEndpoint(allowed, target));
    return deps.fetch(url, {
      method: options.method,
      headers: options.headers,
      body: options.body as BodyInit | null | undefined,
      redirect: options.redirect,
      signal: options.signal,
      credentials: withCredentials ? 'include' : 'omit',
    } as RequestInit);
  };
}

function sameEndpoint(allowed: string, target: URL): boolean {
  try {
    const url = new URL(allowed);
    return url.origin === target.origin && url.pathname === target.pathname;
  } catch {
    return false;
  }
}

/** The options every oauth4webapi request of the shell takes. */
export function requestOptions(
  issuer: string,
  deps: OidcDeps,
  credentialUrls: readonly string[],
): { signal: AbortSignal; [oauth.customFetch]: ReturnType<typeof oidcFetch>; [oauth.allowInsecureRequests]?: true } {
  return {
    signal: AbortSignal.timeout(deps.timeoutMs()),
    [oauth.customFetch]: oidcFetch(deps, credentialUrls),
    ...(isLoopbackHttp(issuer) ? { [oauth.allowInsecureRequests]: true as const } : {}),
  };
}

/**
 * Discovery of `{issuerBase}/{slug}`. The answer must name exactly that issuer (oauth4webapi
 * checks it). A failure is an `IssuerCallError`. On a custom host (kn-dev spec p9/10 R26, C8) the
 * token and revocation endpoints are the host's own `/oauth2/token` and `/oauth2/revoke`, so the
 * refresh cookie is first-party there; authorization and end-session stay the issuer's.
 */
export async function discover(
  config: ShellConfig,
  slug: string,
  deps: OidcDeps,
  violations: CspWatch = watchCspViolations(),
): Promise<oauth.AuthorizationServer> {
  const issuer = tenantIssuer(config.issuerBase, slug);
  const issuerUrl = new URL(issuer);
  try {
    const response = await oauth.discoveryRequest(issuerUrl, {
      ...requestOptions(issuer, deps, []),
      algorithm: 'oidc',
    });
    if (!response.ok) {
      throw await failureOf(response);
    }
    return onHost(await oauth.processDiscoveryResponse(issuerUrl, response));
  } catch (error) {
    throw await classifyIssuerError(error, violations, issuerUrl.origin);
  } finally {
    violations.stop();
  }
}

/** Discovery's endpoints with the custom host's token and revocation endpoints, in host mode. */
export function onHost(as: oauth.AuthorizationServer): oauth.AuthorizationServer {
  const host = hostCredentialEndpoints();
  return host === null ? as : { ...as, token_endpoint: host.token, revocation_endpoint: host.revocation };
}

/** A non-2xx issuer answer as an `IssuerCallError`. */
export async function failureOf(response: Response): Promise<IssuerCallError> {
  const retryAfter = parseRetryAfter(response.headers.get('Retry-After'));
  if (response.status === 404 && (await errorCode(response.clone())) === 'TENANT_NOT_FOUND') {
    return new IssuerCallError('tenant-not-found', 404, null);
  }
  if (response.status >= 500) {
    return new IssuerCallError('busy', response.status, retryAfter);
  }
  return new IssuerCallError('protocol', response.status, null);
}

async function errorCode(response: Response): Promise<string | null> {
  try {
    const body: unknown = await response.json();
    const first = (body as { errors?: Array<{ code?: unknown }> }).errors?.[0];
    return typeof first?.code === 'string' ? first.code : null;
  } catch {
    return null;
  }
}

/** Maps anything a fetch-based issuer call threw to an `IssuerCallError`. */
export async function classifyIssuerError(
  error: unknown,
  violations: CspWatch,
  issuerOrigin: string,
): Promise<IssuerCallError> {
  if (error instanceof IssuerCallError) {
    return error;
  }
  if (error instanceof DOMException && (error.name === 'TimeoutError' || error.name === 'AbortError')) {
    return new IssuerCallError('timeout', null, null, { cause: error });
  }
  if (error instanceof TypeError) {
    // A CSP block and a network failure both reject with a TypeError; the violation event
    // arrives as a separate task, so give it one turn.
    await new Promise((resolve) => setTimeout(resolve, 0));
    const failure = violations.blocked(issuerOrigin) ? 'csp' : 'network';
    return new IssuerCallError(failure, null, null, { cause: error });
  }
  return new IssuerCallError('protocol', null, null, { cause: error });
}

export interface CspWatch {
  blocked(origin: string): boolean;
  stop(): void;
}

/** Records `connect-src` violations while an issuer call runs (spec p1/11: a CSP block is named). */
export function watchCspViolations(
  target: Pick<Document, 'addEventListener' | 'removeEventListener'> | null = globalThis.document ?? null,
): CspWatch {
  const blockedUris: string[] = [];
  const listener = (event: Event): void => {
    const violation = event as SecurityPolicyViolationEvent;
    if (violation.effectiveDirective === 'connect-src') {
      blockedUris.push(violation.blockedURI);
    }
  };
  target?.addEventListener('securitypolicyviolation', listener);
  return {
    blocked: (origin) => blockedUris.some((uri) => uri === origin || uri.startsWith(`${origin}/`)),
    stop: () => target?.removeEventListener('securitypolicyviolation', listener),
  };
}
