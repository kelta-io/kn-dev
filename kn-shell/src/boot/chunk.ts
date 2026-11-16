// A rollout can remove an asset an open tab still asks for (spec p1/11 → Serving, Rollout; C16).
// A failed lazy import reloads the page once (a `sessionStorage` guard); a second failure is
// `NewVersionError`, which the shell shows as "A new version is available" with Reload.

export const CHUNK_RELOAD_KEY = 'kn_shell_chunk_reload';

export class NewVersionError extends Error {
  override readonly name = 'NewVersionError';
}

export interface ChunkDeps {
  readonly sessionStorage: Storage;
  readonly reload: () => void;
}

const browserChunkDeps = (): ChunkDeps => ({
  sessionStorage: window.sessionStorage,
  reload: () => window.location.reload(),
});

/** Wraps a dynamic import for `React.lazy` or a route's `lazy`. */
export function lazyWithReload<T>(
  importer: () => Promise<T>,
  deps: () => ChunkDeps = browserChunkDeps,
): () => Promise<T> {
  return async () => {
    const { sessionStorage, reload } = deps();
    try {
      const module = await importer();
      sessionStorage.removeItem(CHUNK_RELOAD_KEY);
      return module;
    } catch (error) {
      if (sessionStorage.getItem(CHUNK_RELOAD_KEY) === null) {
        sessionStorage.setItem(CHUNK_RELOAD_KEY, 'true');
        reload();
        // The page is going away; never settle.
        return new Promise<T>(() => undefined);
      }
      throw new NewVersionError('a new version is available', { cause: error });
    }
  };
}

/** The Reload button of the "new version" message: a fresh page may reload once again. */
export function reloadForNewVersion(deps: ChunkDeps = browserChunkDeps()): void {
  deps.sessionStorage.removeItem(CHUNK_RELOAD_KEY);
  deps.reload();
}
