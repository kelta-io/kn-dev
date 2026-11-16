/** The part of the Web Locks API the refresh uses; a port so tests can count the lock. */
export interface LockManagerLike {
  request<T>(name: string, callback: () => Promise<T>): Promise<T>;
}

/** An in-tab mutex for a browser without Web Locks: the refresh still runs one at a time here. */
export function localLocks(): LockManagerLike {
  const tails = new Map<string, Promise<unknown>>();
  return {
    request<T>(name: string, callback: () => Promise<T>): Promise<T> {
      const previous = tails.get(name) ?? Promise.resolve();
      const next = previous.then(callback, callback);
      tails.set(
        name,
        next.catch(() => undefined),
      );
      return next;
    },
  };
}

export function browserLocks(): LockManagerLike {
  const locks = (globalThis.navigator as Navigator | undefined)?.locks;
  if (locks === undefined) {
    return localLocks();
  }
  return {
    request: <T>(name: string, callback: () => Promise<T>): Promise<T> => locks.request(name, callback) as Promise<T>,
  };
}
