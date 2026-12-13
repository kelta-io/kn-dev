// The signed-in page's session upkeep (spec p1/11 → Sign-in; R4, R12): the refresh timer, the
// cross-tab sign-out watcher and the cross-tab assignment switch (kn-dev spec p9/02 C16), started
// at Ready and stopped on unmount.
import { useEffect } from 'react';
import type { ShellConfig } from '../boot/config.ts';
import { shellPaths } from '../boot/tenant.ts';
import { startRefreshTimer } from './refresh.ts';
import { endSessionAndSignIn, type SessionDeps } from './session.ts';
import { watchAssignmentSwitch, watchSessionRemoval } from './watch.ts';

export interface SignedInSessionDeps extends SessionDeps {
  readonly window: Pick<Window, 'addEventListener' | 'removeEventListener' | 'setTimeout' | 'clearTimeout'>;
  /** After the refresh timer stored a new access token (spec p2/02 S4). */
  readonly onRefreshed?: () => void;
}

/**
 * Refreshes 30 s before expiry; a refresh that ends the session (401, `invalid_grant`) goes to
 * the login page through the loop guard. A sign-out in another tab shows the signed-out login
 * page with no automatic trip. A switch in another tab reloads this page on the new binding. Each
 * is a full page load, so in-memory state goes with the page.
 * Pass stable `config` and `deps` (memoized): a new object restarts the timer.
 */
export function useSignedInSession(config: ShellConfig, slug: string, deps: SignedInSessionDeps): void {
  useEffect(() => {
    const stopTimer = startRefreshTimer(config, slug, {
      ...deps,
      setTimeout: (callback, ms) => deps.window.setTimeout(callback, ms),
      clearTimeout: (handle) => deps.window.clearTimeout(handle as number),
      onEnded: () => endSessionAndSignIn(slug, deps),
    });
    const stopWatch = watchSessionRemoval(slug, deps.window, deps.sessionStorage, () =>
      deps.navigation.assign(shellPaths.login(slug)),
    );
    const stopSwitch = watchAssignmentSwitch(slug, deps.window, () => deps.navigation.replace(deps.currentPath()));
    return () => {
      stopTimer();
      stopWatch();
      stopSwitch();
    };
  }, [config, slug, deps]);
}
