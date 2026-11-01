// The `ApiSession` port the `@kn/sdk` client takes once a session exists (spec p1/11 → Sign-in,
// HTTP client): the token for each request, one refresh after a 401, and the end of the session
// when a 401 survives it. Before a session exists the shell gives the client no port at all, so
// a 401 there is bootstrap-error, never sign-in (Boot, finding 9).
import type { ShellConfig } from '../boot/config.ts';
import { shellPaths } from '../boot/tenant.ts';
import { tenantIssuer } from './issuer.ts';
import { rememberReturnPath } from './login.ts';
import type { PageNavigation } from './navigation.ts';
import { type RefreshDeps, refreshSession } from './refresh.ts';
import { readSession, removeSession } from './storage.ts';

/** Structurally the `ApiSession` of `@kn/sdk` (interfaces.md). */
export interface ApiSession {
  accessToken(): string | undefined;
  refresh(): Promise<boolean>;
  unauthorized(): void;
}

export interface SessionDeps extends RefreshDeps {
  readonly sessionStorage: Storage;
  readonly navigation: PageNavigation;
  readonly origin: string;
  /** The page to come back to after sign-in (the current path and query). */
  readonly currentPath: () => string;
}

/**
 * Ends the workspace's session and goes to the login page, which makes the automatic trip
 * through the loop guard (it may refuse it). Idempotent per page: the first caller navigates.
 */
export function endSessionAndSignIn(slug: string, deps: SessionDeps): void {
  removeSession(deps.localStorage, slug);
  rememberReturnPath(deps.sessionStorage, slug, deps.currentPath(), deps.origin);
  deps.navigation.assign(shellPaths.login(slug));
}

export function createApiSession(config: ShellConfig, slug: string, deps: SessionDeps): ApiSession {
  const issuer = tenantIssuer(config.issuerBase, slug);
  let ended = false;
  return {
    accessToken: () => readSession(deps.localStorage, slug, issuer)?.accessToken,
    refresh: async () => {
      const session = readSession(deps.localStorage, slug, issuer);
      if (session === null) {
        return false;
      }
      const outcome = await refreshSession(config, slug, session.expiresAt, deps);
      return outcome.kind === 'refreshed' || outcome.kind === 'adopted';
    },
    unauthorized: () => {
      if (ended) {
        return;
      }
      ended = true;
      endSessionAndSignIn(slug, deps);
    },
  };
}
