// Sign-out in another tab (spec p1/11 → Sign-in; R12): the `storage` event tells this tab that
// the workspace's session was removed. The tab drops its in-memory state and shows the
// signed-out login page, with no automatic trip.
import { useEffect } from 'react';
import { assignmentSwitchKey, justLoggedOutKey, sessionKey, writeKey } from './keys.ts';

/** Watches the workspace's session key; returns a stop function. */
export function watchSessionRemoval(
  slug: string,
  target: Pick<Window, 'addEventListener' | 'removeEventListener'>,
  sessionStorage: Storage,
  onRemoved: () => void,
): () => void {
  const listener = (event: StorageEvent): void => {
    // `key === null` is a `clear()` of the whole storage.
    if ((event.key === sessionKey(slug) || event.key === null) && event.newValue === null) {
      // The login page then shows Sign in instead of starting sign-in.
      writeKey(sessionStorage, justLoggedOutKey(slug), 'true');
      onRemoved();
    }
  };
  target.addEventListener('storage', listener);
  return () => target.removeEventListener('storage', listener);
}

/**
 * An assignment switch in another tab (kn-dev spec p9/02 C16, §5 Q2: the tabs of one browser share
 * the session and move together): calls `onSwitched` so this tab boots again on the new binding.
 */
export function watchAssignmentSwitch(
  slug: string,
  target: Pick<Window, 'addEventListener' | 'removeEventListener'>,
  onSwitched: () => void,
): () => void {
  const listener = (event: StorageEvent): void => {
    if (event.key === assignmentSwitchKey(slug) && event.newValue !== null) {
      onSwitched();
    }
  };
  target.addEventListener('storage', listener);
  return () => target.removeEventListener('storage', listener);
}

/** The hook form: `onRemoved` should drop the query cache and show the signed-out login page. */
export function useSessionWatcher(slug: string | null, onRemoved: () => void): void {
  useEffect(() => {
    if (slug === null) {
      return undefined;
    }
    return watchSessionRemoval(slug, window, window.sessionStorage, onRemoved);
  }, [slug, onRemoved]);
}
