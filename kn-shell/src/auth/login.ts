// Sign-in (spec p1/11 → Sign-in; R6–R8): the login page's modes, the authorization request and
// the fixed messages for sign-in error codes.
import type * as oauth from 'oauth4webapi';
import type { ShellConfig } from '../boot/config.ts';
import { shellPaths } from '../boot/tenant.ts';
import { tenantIssuer } from './issuer.ts';
import { justLoggedOutKey, readKey, removeKey, returnToKey, writeKey } from './keys.ts';
import { mayTripAutomatically, recordAutomaticTrip } from './loopGuard.ts';
import type { PageNavigation } from './navigation.ts';
import { discover, type IssuerCallError, type OidcDeps } from './oidc.ts';
import { storedNode } from './orgNode.ts';
import { codeChallenge, createCodeVerifier, createRandomToken } from './pkce.ts';
import { resolveReturnPath } from './returnPath.ts';
import { saveTransaction } from './transaction.ts';

/** The codes the login page has a fixed message for (R7); any other code gets the generic one. */
export const LOGIN_ERROR_CODES = [
  'access_denied',
  'login_required',
  'invalid_request',
  'server_error',
  'temporarily_unavailable',
  'state_mismatch',
  'iss_mismatch',
  'exchange_failed',
  'no_active_assignment',
] as const;
export type LoginErrorCode = (typeof LOGIN_ERROR_CODES)[number];

/** The message key for `?error=<code>`; `error_description` is never shown. */
export function loginErrorMessageKey(code: string): string {
  return (LOGIN_ERROR_CODES as readonly string[]).includes(code) ? `auth.error.${code}` : 'auth.error.generic';
}

/** A code safe to put back in a URL: OAuth codes are lower-case words with underscores. */
export function sanitizeErrorCode(code: string | null): string {
  return code !== null && /^[a-z_]{1,64}$/.test(code) ? code : 'unknown';
}

/** kn-identity's `error_description` for a user with no live assignment (kn-dev spec p9/02 R13). */
export const NO_ACTIVE_ASSIGNMENT = 'No active assignment';

/**
 * The login page's code for a provider's error answer: its sanitized `error`, except that
 * `access_denied` with exactly "No active assignment" is `no_active_assignment` (kn-dev spec p9/02
 * §5 Q1). The description is compared, never shown.
 */
export function callbackErrorCode(params: URLSearchParams): string {
  const code = sanitizeErrorCode(params.get('error'));
  return code === 'access_denied' && params.get('error_description') === NO_ACTIVE_ASSIGNMENT
    ? 'no_active_assignment'
    : code;
}

export type LoginMode =
  /** Start sign-in at once (R6), an automatic trip through the loop guard. */
  | { kind: 'auto' }
  /** Signed out in this tab (or in another one): show Sign in, start nothing. */
  | { kind: 'signed-out' }
  /** The callback or the provider failed: the fixed message and Sign in. */
  | { kind: 'error'; messageKey: string }
  /**
   * The user has no live assignment (kn-dev spec p9/02 §5 Q1): its message and Sign out. Signing
   * in again would land here again; the user stays signed in to the issuer.
   */
  | { kind: 'no-assignment'; messageKey: string };

export function loginMode(search: string, sessionStorage: Storage, slug: string): LoginMode {
  const query = new URLSearchParams(search);
  const error = query.get('error');
  if (error === 'no_active_assignment') {
    return { kind: 'no-assignment', messageKey: loginErrorMessageKey(error) };
  }
  if (error !== null) {
    return { kind: 'error', messageKey: loginErrorMessageKey(error) };
  }
  if (query.get('logged_out') === 'true' || readKey(sessionStorage, justLoggedOutKey(slug)) !== null) {
    return { kind: 'signed-out' };
  }
  return { kind: 'auto' };
}

/** Boot step 5: remembers where to return, for the login page to put in the transaction. */
export function rememberReturnPath(sessionStorage: Storage, slug: string, path: string, origin: string): void {
  writeKey(sessionStorage, returnToKey(slug), resolveReturnPath(path, origin, slug));
}

export interface SignInDeps extends OidcDeps {
  readonly navigation: PageNavigation;
  /** Holds the stored node (`kelta_org_node:<slug>`, kn-dev spec p9/08 R13). */
  readonly localStorage: Storage;
  readonly sessionStorage: Storage;
  readonly origin: string;
  readonly now: () => number;
}

export type SignInResult =
  | { kind: 'redirected' }
  /** The loop guard refused an automatic trip: "Your session could not be started". */
  | { kind: 'refused' }
  /** Discovery failed (or the CSP blocked it): bootstrap-error with Retry; no trip recorded. */
  | { kind: 'failed'; error: IssuerCallError };

/**
 * The `prompt` an authorization request may carry: `login` for a fresh sign-in, `select_account`
 * for kn-identity's assignment picker (kn-dev spec p9/02 R11, C11).
 */
export type Prompt = 'login' | 'select_account';

/**
 * The authorization request URL (R8). `orgNode` is the stored node (kn-dev spec p9/08 R13), sent
 * as `kn_org_node` so kn-identity's pages carry that node's brand; null sends nothing.
 */
export async function authorizationUrl(
  as: oauth.AuthorizationServer,
  config: ShellConfig,
  params: {
    redirectUri: string;
    state: string;
    nonce: string;
    verifier: string;
    prompt: Prompt | null;
    orgNode: string | null;
  },
): Promise<URL> {
  if (as.authorization_endpoint === undefined) {
    throw new TypeError('discovery has no authorization_endpoint');
  }
  const url = new URL(as.authorization_endpoint);
  url.searchParams.set('response_type', 'code');
  url.searchParams.set('client_id', config.clientId);
  url.searchParams.set('redirect_uri', params.redirectUri);
  url.searchParams.set('scope', 'openid profile email');
  url.searchParams.set('state', params.state);
  url.searchParams.set('nonce', params.nonce);
  url.searchParams.set('code_challenge', await codeChallenge(params.verifier));
  url.searchParams.set('code_challenge_method', 'S256');
  if (params.prompt !== null) {
    url.searchParams.set('prompt', params.prompt);
  }
  if (params.orgNode !== null) {
    url.searchParams.set('kn_org_node', params.orgNode);
  }
  return url;
}

/**
 * Starts sign-in for the workspace. An automatic start counts against the loop guard (and is
 * refused when the budget is spent); a manual one (the Sign in button) is never counted.
 * `prompt` asks the issuer for a fresh sign-in (`login`) or the assignment picker
 * (`select_account`); without it, a tab that just signed out asks for `login`.
 */
export async function startSignIn(
  config: ShellConfig,
  slug: string,
  kind: 'automatic' | 'manual',
  deps: SignInDeps,
  options: { readonly prompt?: Prompt } = {},
): Promise<SignInResult> {
  if (kind === 'automatic' && !mayTripAutomatically(deps.sessionStorage, slug, deps.now())) {
    return { kind: 'refused' };
  }
  let as: oauth.AuthorizationServer;
  try {
    as = await discover(config, slug, deps);
  } catch (error) {
    return { kind: 'failed', error: error as IssuerCallError };
  }
  if (kind === 'automatic' && !recordAutomaticTrip(deps.sessionStorage, slug, deps.now())) {
    return { kind: 'refused' };
  }
  const returnTo = resolveReturnPath(readKey(deps.sessionStorage, returnToKey(slug)), deps.origin, slug);
  removeKey(deps.sessionStorage, returnToKey(slug));
  const transaction = {
    slug,
    issuer: tenantIssuer(config.issuerBase, slug),
    state: createRandomToken(),
    nonce: createRandomToken(),
    verifier: createCodeVerifier(),
    returnTo,
  };
  const url = await authorizationUrl(as, config, {
    redirectUri: `${deps.origin}${shellPaths.callback(slug)}`,
    state: transaction.state,
    nonce: transaction.nonce,
    verifier: transaction.verifier,
    prompt: options.prompt ?? (readKey(deps.sessionStorage, justLoggedOutKey(slug)) !== null ? 'login' : null),
    orgNode: storedNode(deps.localStorage, slug),
  });
  saveTransaction(deps.sessionStorage, transaction);
  deps.navigation.assign(url.toString());
  return { kind: 'redirected' };
}

/**
 * A step-up (kn-dev spec p5/05 C11, C13): a manual sign-in with `prompt=login` that comes back to
 * `currentPath`, so a route that needs a recent sign-in can be retried. The session is kept until
 * the callback replaces it; a refusal or a discovery failure leaves the page as it is.
 */
export function reauthenticate(
  config: ShellConfig,
  slug: string,
  currentPath: string,
  deps: SignInDeps,
): Promise<SignInResult> {
  rememberReturnPath(deps.sessionStorage, slug, currentPath, deps.origin);
  return startSignIn(config, slug, 'manual', deps, { prompt: 'login' });
}

/**
 * Choose where to work (kn-dev spec p9/02 C16): a manual sign-in with `prompt=select_account`, so
 * kn-identity shows the assignment picker (and steps up when the picked profile needs it), then
 * comes back to `currentPath`. The session is kept until the callback replaces it.
 */
export function selectAssignment(
  config: ShellConfig,
  slug: string,
  currentPath: string,
  deps: SignInDeps,
): Promise<SignInResult> {
  rememberReturnPath(deps.sessionStorage, slug, currentPath, deps.origin);
  return startSignIn(config, slug, 'manual', deps, { prompt: 'select_account' });
}
