// The boot state machine (spec p1/11 → Boot): config, the host (kn-dev spec p9/10 R26), secure
// context, where, workspace, session,
// signed-in loads, Ready. Before a session exists the API client gets no session port: no token
// is sent and a 401 is bootstrap-error, never sign-in, so a 401 during bootstrap cannot loop
// sign-in (agent guide pitfall). Ready only when every signed-in load succeeded.
import { completeCallback } from '../auth/callback.ts';
import { currentImpersonation, holdImpersonation } from '../auth/impersonation.ts';
import { tenantIssuer } from '../auth/issuer.ts';
import { rememberReturnPath } from '../auth/login.ts';
import type { IssuerCallError } from '../auth/oidc.ts';
import { storeBoundNode } from '../auth/orgNode.ts';
import { type RefreshOutcome, refreshSession } from '../auth/refresh.ts';
import { backoffMs, MAX_RETRIES } from '../auth/retry.ts';
import { type ApiSession, createApiSession, endSessionAndSignIn, type SessionDeps } from '../auth/session.ts';
import { canRefresh, readSession, sessionDisplayName, sessionEmail } from '../auth/storage.ts';
import { rememberWorkspace } from '../workspaces/recent.ts';
import { loadShellConfig, type ShellConfig } from './config.ts';
import { browserOriginStores, enterMount, type HostAnswer, loadHost, type OriginStores } from './host.ts';
import { loadSignedIn, type SignedInLoads, timeoutSetting } from './loads.ts';
import { type ApiFactory, type BootApi, isApiErrorLike } from './ports.ts';
import {
  enterSafeMode,
  forgetSafeMode,
  keepSafeMode,
  rememberSafeMode,
  safeModeRequested,
  storedSafeModeFor,
} from './safeMode.ts';
import { parseLocation, shellPaths } from './tenant.ts';
import { lookupWorkspace } from './workspace.ts';

export type BootErrorReason =
  | 'config'
  | 'insecure'
  | 'network'
  | 'busy'
  | 'csp'
  | 'unauthorized-before-session'
  | 'unexpected';

export interface Workspace {
  readonly slug: string;
  readonly name: string;
}

export type BootState =
  | { readonly kind: 'loading' }
  /** The page is being replaced (sign-in, the login page); render nothing new. */
  | { readonly kind: 'redirecting' }
  /** `/`: the workspace chooser; no API call until the user picks one. */
  | { readonly kind: 'chooser'; readonly config: ShellConfig }
  /** `/{slug}/login`: the login page (`useLoginPage`). */
  | { readonly kind: 'login'; readonly config: ShellConfig; readonly workspace: Workspace }
  /** `workspace-unavailable`: 404 `TENANT_NOT_FOUND`, with a link to `/`. */
  | { readonly kind: 'workspace-unavailable'; readonly slug: string | null }
  /** `bootstrap-error` with Retry; the session (if any) is kept. */
  | { readonly kind: 'bootstrap-error'; readonly reason: BootErrorReason; readonly requestId: string | null }
  /** A boot load answered 403: access denied with "Logged in as" from the ID token, and Sign out. */
  | {
      readonly kind: 'access-denied';
      readonly config: ShellConfig;
      readonly workspace: Workspace;
      readonly email: string | null;
      /**
       * The edge refused the binding (`403 ORG_NODE_NOT_ENFORCED`, kn-dev spec p9/02 R28): the
       * page offers "Choose where to work", a sign-in with `prompt=select_account` (C16).
       */
      readonly chooseWhere: boolean;
    }
  | {
      readonly kind: 'ready';
      readonly config: ShellConfig;
      readonly workspace: Workspace;
      /** The workspace's API client, with the session port. */
      readonly api: BootApi;
      readonly session: ApiSession;
      readonly loads: SignedInLoads;
    };

export interface BootDeps extends Omit<SessionDeps, 'currentPath'> {
  readonly location: { readonly pathname: string; readonly search: string; readonly hash: string };
  readonly sleep: (ms: number) => Promise<void>;
  readonly isSecureContext: () => boolean;
  readonly apiFor: ApiFactory;
  /** `ui.http.timeout-ms` once the settings are loaded. */
  readonly setTimeoutMs: (ms: number) => void;
  readonly loadConfig?: () => Promise<ShellConfig>;
  /** `/ui/shell/host.json` (kn-dev spec p9/10 R26); the browser's fetch when absent. */
  readonly loadHost?: () => Promise<HostAnswer>;
  /** The origin's IndexedDB and service workers, cleared when a custom host names another slug. */
  readonly originStores?: Pick<OriginStores, 'indexedDB' | 'serviceWorker'>;
}

const bootError = (reason: BootErrorReason, requestId: string | null = null): BootState => ({
  kind: 'bootstrap-error',
  reason,
  requestId,
});

function issuerFailureState(error: IssuerCallError, slug: string): BootState {
  switch (error.failure) {
    case 'tenant-not-found':
      return { kind: 'workspace-unavailable', slug };
    case 'csp':
      return bootError('csp');
    case 'busy':
      return bootError('busy');
    case 'network':
    case 'timeout':
      return bootError('network');
    default:
      return bootError('unexpected');
  }
}

/** Boot step 5's refresh, with the automatic retries of transient failures. */
async function refreshAtBoot(config: ShellConfig, slug: string, seen: number, deps: BootDeps): Promise<RefreshOutcome> {
  for (let attempt = 0; ; attempt += 1) {
    const outcome = await refreshSession(config, slug, seen, deps);
    if (outcome.kind !== 'failed' || !outcome.error.retryable || attempt >= MAX_RETRIES) {
      return outcome;
    }
    await deps.sleep(backoffMs(attempt, outcome.error.retryAfterMs));
  }
}

/** The edge's answer to a binding below the root outside its allow-list (kn-dev spec p9/02 R28). */
export const ORG_NODE_NOT_ENFORCED = 'ORG_NODE_NOT_ENFORCED';

/** A safe-mode read the server refused: the caller is not eligible (any more). */
const refusedSafeRead = (error: unknown): boolean =>
  isApiErrorLike(error) && error.status === 404 && error.code !== 'TENANT_NOT_FOUND';

/**
 * Step 6 with safe mode (kn-dev spec p2/41 → Safe mode). `?safe-mode=1` enters it, after the
 * server took the entry (`POST /api/ui/safe/entries`, audited); a refused entry boots normally.
 * A tab already in safe mode stays in it only for the same workspace and principal, and only while
 * the server still answers the safe manifest; anything else clears it and boots normally.
 */
async function signedInLoads(api: BootApi, slug: string, deps: BootDeps, signal?: AbortSignal): Promise<SignedInLoads> {
  const requested = safeModeRequested(deps.location.search);
  const safe = requested ? await enterSafeMode(api, signal) : storedSafeModeFor(deps.sessionStorage, slug);
  if (!safe) {
    if (requested) {
      forgetSafeMode(deps.sessionStorage);
    }
    return loadSignedIn(api, signal);
  }
  let loads: SignedInLoads;
  try {
    loads = await loadSignedIn(api, signal, true);
  } catch (error) {
    if (!refusedSafeRead(error)) {
      throw error;
    }
    forgetSafeMode(deps.sessionStorage);
    return loadSignedIn(api, signal);
  }
  const userId = loads.principal.userId;
  if (requested && userId !== null) {
    rememberSafeMode(deps.sessionStorage, slug, userId);
    return loads;
  }
  if (!requested && keepSafeMode(deps.sessionStorage, slug, userId)) {
    return loads;
  }
  forgetSafeMode(deps.sessionStorage);
  return loadSignedIn(api, signal);
}

/** Runs boot from the current location to a state the shell renders. */
export async function runBoot(deps: BootDeps, signal?: AbortSignal): Promise<BootState> {
  // 1. Config.
  let config: ShellConfig;
  try {
    config = await (deps.loadConfig ?? (() => loadShellConfig(deps.fetch, deps.timeoutMs())))();
  } catch {
    return bootError('config');
  }
  // 1b. Host (kn-dev spec p9/10 R26): a custom host is the whole workspace.
  try {
    const host = await (deps.loadHost ?? (() => loadHost(deps.fetch, deps.timeoutMs())))();
    const browser = deps.originStores ?? browserOriginStores();
    await enterMount(host, deps.origin, {
      localStorage: deps.localStorage,
      sessionStorage: deps.sessionStorage,
      indexedDB: browser.indexedDB,
      serviceWorker: browser.serviceWorker,
    });
  } catch {
    return bootError('config');
  }
  // 2. Secure context.
  if (!deps.isSecureContext()) {
    return bootError('insecure');
  }
  // 3. Where.
  let where = parseLocation(deps.location.pathname, deps.location.search);
  if (where.kind === 'chooser') {
    return { kind: 'chooser', config };
  }
  if (where.kind === 'not-a-workspace') {
    return { kind: 'workspace-unavailable', slug: null };
  }
  if (where.kind === 'callback') {
    const url = new URL(`${deps.location.pathname}${deps.location.search}`, deps.origin);
    const result = await completeCallback(config, where.slug, url, deps);
    if (!result.ok) {
      return { kind: 'redirecting' };
    }
    // The URL now shows the return path; boot goes on there.
    const returnUrl = new URL(result.returnTo, deps.origin);
    where = parseLocation(returnUrl.pathname, returnUrl.search);
    if (where.kind !== 'page') {
      return { kind: 'redirecting' };
    }
  }
  const slug = where.slug;

  // 4. Workspace: anonymous, no session port.
  const lookup = await lookupWorkspace(deps.apiFor(slug), signal);
  if (lookup.kind === 'not-found') {
    return { kind: 'workspace-unavailable', slug };
  }
  if (lookup.kind === 'unavailable') {
    return bootError(lookup.reason, lookup.requestId);
  }
  if (lookup.kind === 'refused') {
    return bootError(lookup.status === 401 ? 'unauthorized-before-session' : 'unexpected', lookup.requestId);
  }
  const workspace: Workspace = { slug, name: lookup.name };
  if (where.kind === 'login') {
    return { kind: 'login', config, workspace };
  }
  const currentPath = where.path;
  const sessionDeps: SessionDeps = { ...deps, currentPath: () => currentPath };

  // 5. Session.
  const issuer = tenantIssuer(config.issuerBase, slug);
  const session = readSession(deps.localStorage, slug, issuer);
  if (session === null) {
    rememberReturnPath(deps.sessionStorage, slug, currentPath, deps.origin);
    deps.navigation.assign(shellPaths.login(slug));
    return { kind: 'redirecting' };
  }
  if (session.expiresAt <= deps.now()) {
    if (!canRefresh(session, deps.now())) {
      endSessionAndSignIn(slug, sessionDeps);
      return { kind: 'redirecting' };
    }
    const outcome = await refreshAtBoot(config, slug, session.expiresAt, deps);
    if (outcome.kind === 'ended' || outcome.kind === 'unavailable') {
      endSessionAndSignIn(slug, sessionDeps);
      return { kind: 'redirecting' };
    }
    if (outcome.kind === 'failed') {
      return issuerFailureState(outcome.error, slug);
    }
  }

  // 6. Signed-in loads.
  const apiSession = createApiSession(config, slug, sessionDeps);
  const api = deps.apiFor(slug, apiSession);
  let loads: SignedInLoads;
  try {
    loads = await signedInLoads(api, slug, deps, signal);
  } catch (error) {
    if (!isApiErrorLike(error)) {
      return bootError('unexpected');
    }
    if (error.status === 401) {
      if (currentImpersonation() !== null) {
        // An impersonation ended while this tab held it: boot again as the signed-in person.
        holdImpersonation(null);
        return runBoot(deps, signal);
      }
      // The client already refreshed once; this ends the session through the loop guard.
      apiSession.unauthorized();
      return { kind: 'redirecting' };
    }
    if (error.status === 403) {
      return {
        kind: 'access-denied',
        config,
        workspace,
        email: sessionEmail(readSession(deps.localStorage, slug, issuer) ?? session),
        chooseWhere: error.code === ORG_NODE_NOT_ENFORCED,
      };
    }
    if (error.status === 404 && error.code === 'TENANT_NOT_FOUND') {
      return { kind: 'workspace-unavailable', slug };
    }
    if (error.kind === 'network' || error.kind === 'timeout') {
      return bootError('network', error.requestId);
    }
    if (error.status !== null && error.status >= 500) {
      return bootError('busy', error.requestId);
    }
    return bootError('unexpected', error.requestId);
  }

  // 7. Ready.
  const timeout = timeoutSetting(loads.settings);
  if (timeout !== null) {
    deps.setTimeoutMs(timeout);
  }
  // The next sign-in names this node's brand (kn-dev spec p9/08 R13); a root binding clears it.
  storeBoundNode(deps.localStorage, slug, loads.principal.orgNodeId);
  const current = readSession(deps.localStorage, slug, issuer) ?? session;
  const email = loads.principal.email ?? sessionEmail(current);
  rememberWorkspace(deps.localStorage, {
    slug,
    name: workspace.name,
    user: email === null ? null : { email, name: sessionDisplayName(current) ?? '' },
    now: deps.now(),
  });
  return { kind: 'ready', config, workspace, api, session: apiSession, loads };
}
