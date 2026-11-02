// The browser behind every port the boot, the sign-in pages and the shell take (spec p1/11 →
// Boot). Built once by the entry module, so its identity is stable for the hooks that depend on
// it. `ui.http.timeout-ms` replaces the default once the settings are loaded (X18).
import { createApiClient, DEFAULT_TIMEOUT_MS } from '@kn/sdk';
import { browserLocks } from '../auth/locks.ts';
import type { SignInDeps } from '../auth/login.ts';
import { browserNavigation } from '../auth/navigation.ts';
import { realSleep } from '../auth/retry.ts';
import type { SignedInSessionDeps } from '../auth/useSignedInSession.ts';
import { type BundleLoaderDeps, browserBundleDeps } from '../boot/bundles.ts';
import { hasSecureContext } from '../boot/config.ts';
import type { BootDeps } from '../boot/machine.ts';

export interface AppDeps extends BootDeps, SignInDeps {
  readonly document: Document;
  readonly window: SignedInSessionDeps['window'];
  /** The bundle loader's ports (spec p2/09a). */
  readonly bundles: BundleLoaderDeps;
}

export function browserDeps(): AppDeps {
  let timeoutMs = DEFAULT_TIMEOUT_MS;
  const fetchFn: typeof fetch = (input, init) => globalThis.fetch(input, init);
  const origin = window.location.origin;
  return {
    fetch: fetchFn,
    timeoutMs: () => timeoutMs,
    setTimeoutMs: (ms) => {
      timeoutMs = ms;
    },
    localStorage: window.localStorage,
    sessionStorage: window.sessionStorage,
    locks: browserLocks(),
    now: () => Date.now(),
    navigation: browserNavigation,
    origin,
    location: window.location,
    sleep: realSleep,
    isSecureContext: () => hasSecureContext(),
    apiFor: (slug, session) =>
      createApiClient({
        slug,
        origin,
        timeoutMs: () => timeoutMs,
        fetch: fetchFn,
        ...(session === undefined ? {} : { session }),
      }),
    document,
    window,
    bundles: browserBundleDeps(() => timeoutMs),
  };
}
