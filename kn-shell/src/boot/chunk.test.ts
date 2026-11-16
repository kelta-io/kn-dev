import { describe, expect, it, vi } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import { CHUNK_RELOAD_KEY, lazyWithReload, NewVersionError, reloadForNewVersion } from './chunk.ts';

describe('a lazy import after a rollout', () => {
  it('a failed lazy import reloads once', async () => {
    const sessionStorage = new MemoryStorage();
    const reload = vi.fn();
    const deps = () => ({ sessionStorage, reload });
    const failing = lazyWithReload(
      () => Promise.reject(new TypeError('Failed to fetch dynamically imported module')),
      deps,
    );
    const first = failing();
    await vi.waitFor(() => expect(reload).toHaveBeenCalledOnce());
    expect(sessionStorage.getItem(CHUNK_RELOAD_KEY)).toBe('true');
    // The page is going away: the first call never settles.
    const settled = await Promise.race([
      first.then(() => 'settled'),
      new Promise((r) => setTimeout(() => r('pending'), 10)),
    ]);
    expect(settled).toBe('pending');
    // After the reload the import still fails: "A new version is available".
    await expect(failing()).rejects.toBeInstanceOf(NewVersionError);
    expect(reload).toHaveBeenCalledOnce();
  });

  it('a successful import clears the guard', async () => {
    const sessionStorage = new MemoryStorage();
    sessionStorage.setItem(CHUNK_RELOAD_KEY, 'true');
    const ok = lazyWithReload(
      () => Promise.resolve({ default: 1 }),
      () => ({ sessionStorage, reload: vi.fn() }),
    );
    await expect(ok()).resolves.toEqual({ default: 1 });
    expect(sessionStorage.getItem(CHUNK_RELOAD_KEY)).toBeNull();
  });

  it('Reload clears the guard and reloads', () => {
    const sessionStorage = new MemoryStorage();
    sessionStorage.setItem(CHUNK_RELOAD_KEY, 'true');
    const reload = vi.fn();
    reloadForNewVersion({ sessionStorage, reload });
    expect(sessionStorage.getItem(CHUNK_RELOAD_KEY)).toBeNull();
    expect(reload).toHaveBeenCalledOnce();
  });
});
