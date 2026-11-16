// The callback (spec p1/11 → Sign-in, Callback; R9): checks the answer against this tab's
// transaction, exchanges the code once, stores the session and replaces the URL before any boot
// load. Any failure goes to the login page with a fixed error code, never back to the provider.
import * as oauth from 'oauth4webapi';
import type { ShellConfig } from '../boot/config.ts';
import { shellPaths } from '../boot/tenant.ts';
import { tenantIssuer } from './issuer.ts';
import { CALLBACK_PROCESSED_KEY, justLoggedOutKey, readKey, removeKey, writeKey } from './keys.ts';
import { type LoginErrorCode, sanitizeErrorCode } from './login.ts';
import type { PageNavigation } from './navigation.ts';
import { credentialEndpoints, discover, type OidcDeps, requestOptions, spaClient } from './oidc.ts';
import { resolveReturnPath } from './returnPath.ts';
import { type StoredSession, writeSession } from './storage.ts';
import { clearTransaction, readTransaction } from './transaction.ts';

export interface CallbackDeps extends OidcDeps {
  readonly navigation: PageNavigation;
  readonly localStorage: Storage;
  readonly sessionStorage: Storage;
  readonly origin: string;
  readonly now: () => number;
}

export type CallbackResult =
  /** Signed in; the URL already shows `returnTo`. */
  | { ok: true; returnTo: string }
  /** Sent to the login page with `?error=<code>`. */
  | { ok: false; code: string };

const inFlight = new Map<string, Promise<CallbackResult>>();

/**
 * Completes the callback at `url`. Calls with the same `state` share one exchange, so a double
 * render never exchanges twice; a reload after the exchange finds `kelta_auth_callback_processed`.
 */
export function completeCallback(
  config: ShellConfig,
  slug: string,
  url: URL,
  deps: CallbackDeps,
): Promise<CallbackResult> {
  const key = `${slug}\n${url.searchParams.get('state') ?? ''}`;
  const running = inFlight.get(key);
  if (running !== undefined) {
    return running;
  }
  const result = run(config, slug, url, deps).finally(() => inFlight.delete(key));
  inFlight.set(key, result);
  return result;
}

async function run(config: ShellConfig, slug: string, url: URL, deps: CallbackDeps): Promise<CallbackResult> {
  const fail = (code: LoginErrorCode | string): CallbackResult => {
    clearTransaction(deps.sessionStorage, slug);
    deps.navigation.replace(shellPaths.login(slug, { error: code }));
    return { ok: false, code };
  };
  const issuer = tenantIssuer(config.issuerBase, slug);
  const params = url.searchParams;
  const transaction = readTransaction(deps.sessionStorage, slug);
  // A missing transaction, or one of another workspace or issuer, is refused.
  if (transaction === null || transaction.slug !== slug || transaction.issuer !== issuer) {
    return fail('state_mismatch');
  }
  if (params.has('error')) {
    return fail(sanitizeErrorCode(params.get('error')));
  }
  if (params.get('state') !== transaction.state) {
    return fail('state_mismatch');
  }
  // RFC 9207: kn-identity advertises authorization_response_iss_parameter_supported.
  if (params.get('iss') !== issuer) {
    return fail('iss_mismatch');
  }
  if (readKey(deps.sessionStorage, CALLBACK_PROCESSED_KEY) === transaction.state) {
    // This tab already sent this code; a code is never sent twice.
    return fail('exchange_failed');
  }

  let as: oauth.AuthorizationServer;
  try {
    as = await discover(config, slug, deps);
  } catch {
    return fail('exchange_failed');
  }
  const client = spaClient(config);
  let callbackParameters: URLSearchParams;
  try {
    callbackParameters = oauth.validateAuthResponse(as, client, params, transaction.state);
  } catch {
    return fail('state_mismatch');
  }

  writeKey(deps.sessionStorage, CALLBACK_PROCESSED_KEY, transaction.state);
  let tokens: oauth.TokenEndpointResponse;
  try {
    const response = await oauth.authorizationCodeGrantRequest(
      as,
      client,
      oauth.None(),
      callbackParameters,
      `${deps.origin}${shellPaths.callback(slug)}`,
      transaction.verifier,
      requestOptions(issuer, deps, credentialEndpoints(as)),
    );
    // Checks the ID token's iss, aud (contains client_id), nonce and exp. The token came
    // straight from the token endpoint over TLS, so its signature is not re-checked (OIDC Core
    // §3.1.3.7, item 6).
    tokens = await oauth.processAuthorizationCodeResponse(as, client, response, {
      expectedNonce: transaction.nonce,
      requireIdToken: true,
    });
  } catch {
    return fail('exchange_failed');
  }
  const claims = oauth.getValidatedIdTokenClaims(tokens);
  if (claims === undefined || claims.iss !== issuer || typeof tokens.id_token !== 'string') {
    return fail('exchange_failed');
  }

  writeSession(deps.localStorage, slug, sessionFromTokens(tokens, tokens.id_token, issuer, deps.now()));
  clearTransaction(deps.sessionStorage, slug);
  removeKey(deps.sessionStorage, justLoggedOutKey(slug));
  const returnTo = resolveReturnPath(transaction.returnTo, deps.origin, slug);
  // Before any boot load, so no request is made from a URL holding `code`.
  deps.navigation.replaceUrl(returnTo);
  return { ok: true, returnTo };
}

/**
 * The stored session of a token answer. `refresh_token` is never read: a `refreshTokenCookie`
 * client gets it as a cookie, and `refresh_expires_in` says when the session ends (spec p1/09b).
 */
export function sessionFromTokens(
  tokens: oauth.TokenEndpointResponse,
  idToken: string,
  issuer: string,
  now: number,
): StoredSession {
  const expiresIn = typeof tokens.expires_in === 'number' ? tokens.expires_in : 0;
  const refreshExpiresIn = tokens.refresh_expires_in;
  return {
    accessToken: tokens.access_token,
    idToken,
    expiresAt: now + expiresIn * 1000,
    ...(typeof refreshExpiresIn === 'number' && refreshExpiresIn > 0
      ? { refreshExpiresAt: now + refreshExpiresIn * 1000 }
      : {}),
    issuer,
  };
}
