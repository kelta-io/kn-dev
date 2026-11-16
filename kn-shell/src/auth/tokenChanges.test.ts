import { describe, expect, it, vi } from 'vitest';
import { sessionKey } from './keys.ts';
import { createTokenChanges } from './tokenChanges.ts';

const SLUG = 'acme-co';

const storageEvent = (key: string | null, oldValue: string | null, newValue: string | null): StorageEvent =>
  new StorageEvent('storage', { key, oldValue, newValue });

describe('createTokenChanges', () => {
  it("reports this tab's refresh and another tab's, never a sign-in, a sign-out or another key", () => {
    const target = new EventTarget() as unknown as Window;
    const feed = createTokenChanges(SLUG, target);
    const listener = vi.fn();
    const stop = feed.subscribe(listener);

    feed.notify();
    target.dispatchEvent(storageEvent(sessionKey(SLUG), 'a', 'b'));
    expect(listener).toHaveBeenCalledTimes(2);

    target.dispatchEvent(storageEvent(sessionKey(SLUG), null, 'b'));
    target.dispatchEvent(storageEvent(sessionKey(SLUG), 'b', null));
    target.dispatchEvent(storageEvent(sessionKey('other'), 'a', 'b'));
    target.dispatchEvent(storageEvent(null, null, null));
    expect(listener).toHaveBeenCalledTimes(2);

    stop();
    feed.notify();
    target.dispatchEvent(storageEvent(sessionKey(SLUG), 'a', 'b'));
    expect(listener).toHaveBeenCalledTimes(2);
  });
});
