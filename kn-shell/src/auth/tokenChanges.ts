// The access token's change feed (spec p2/02 → Shell, S4): the realtime provider swaps its
// socket make-before-break when the stored access token changes. It learns that here, from the
// auth module, never by reading the token store itself: this tab's refresh timer calls `notify`
// after it stored a new token, and the `storage` event reports another tab's refresh. Listeners
// get no token: they read it from the `ApiSession` when they open a socket.
import { sessionKey } from './keys.ts';

export interface TokenChangeFeed {
  /** Calls `listener` after each stored refresh; returns a stop function. */
  subscribe(listener: () => void): () => void;
  /** This tab stored a new access token. */
  notify(): void;
}

export function createTokenChanges(
  slug: string,
  target: Pick<Window, 'addEventListener' | 'removeEventListener'>,
): TokenChangeFeed {
  const listeners = new Set<() => void>();
  return {
    subscribe(listener) {
      const local = (): void => listener();
      // Another tab wrote a new session (its refresh); a removal is sign-out, handled by watch.ts.
      const storage = (event: StorageEvent): void => {
        if (event.key === sessionKey(slug) && event.newValue !== null && event.oldValue !== null) {
          listener();
        }
      };
      listeners.add(local);
      target.addEventListener('storage', storage);
      return () => {
        listeners.delete(local);
        target.removeEventListener('storage', storage);
      };
    },
    notify() {
      for (const listener of [...listeners]) {
        listener();
      }
    },
  };
}
