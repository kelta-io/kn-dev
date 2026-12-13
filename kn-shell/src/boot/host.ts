// Boot step 1b (kn-dev spec p9/10 R24, R26): `/ui/shell/host.json`, which the edge answers on a
// custom host only. `200 {"slug"}` puts the shell in custom-host mode; `404` keeps today's path
// mode; any other answer, or a slug that fails `SLUG_PATTERN`, stops boot with the config error
// page. A host whose holder changed (spec R12) names another slug: the origin's storage belongs
// to the old tenant, so it is cleared before boot reads any of it.
import { customHostSlugKey, readKey, writeKey } from '../auth/keys.ts';
import { ConfigError } from './config.ts';
import { type Mount, setMount } from './mount.ts';
import { isSlug } from './tenant.ts';

export const HOST_PATH = '/ui/shell/host.json';

export type HostAnswer = { readonly kind: 'custom'; readonly slug: string } | { readonly kind: 'platform' };

/** Reads `host.json`; any answer but a valid `200` or a `404` is a `ConfigError`. */
export async function loadHost(fetchImpl: typeof fetch, timeoutMs: number): Promise<HostAnswer> {
  let response: Response;
  try {
    response = await fetchImpl(HOST_PATH, {
      headers: { Accept: 'application/json' },
      credentials: 'omit',
      cache: 'no-store',
      signal: AbortSignal.timeout(timeoutMs),
    });
  } catch (error) {
    throw new ConfigError('host.json could not be loaded', { cause: error });
  }
  if (response.status === 404) {
    return { kind: 'platform' };
  }
  if (response.status !== 200) {
    throw new ConfigError(`host.json answered ${response.status}`);
  }
  let body: unknown;
  try {
    body = await response.json();
  } catch (error) {
    throw new ConfigError('host.json is not JSON', { cause: error });
  }
  const slug =
    typeof body === 'object' && body !== null && !Array.isArray(body)
      ? (body as Record<string, unknown>).slug
      : undefined;
  if (typeof slug !== 'string' || !isSlug(slug)) {
    throw new ConfigError('host.json has no valid slug');
  }
  return { kind: 'custom', slug };
}

/** The browser's stores of this origin, beside the two `Storage`s. */
export interface OriginStores {
  readonly localStorage: Storage;
  readonly sessionStorage: Storage;
  /** `indexedDB`; absent where the browser has none. */
  readonly indexedDB?: Pick<IDBFactory, 'databases' | 'deleteDatabase'> | undefined;
  /** `navigator.serviceWorker`; absent where the browser has none. */
  readonly serviceWorker?: Pick<ServiceWorkerContainer, 'getRegistrations'> | undefined;
}

export function browserOriginStores(): OriginStores {
  return {
    localStorage: globalThis.localStorage,
    sessionStorage: globalThis.sessionStorage,
    indexedDB: globalThis.indexedDB,
    serviceWorker: globalThis.navigator?.serviceWorker,
  };
}

/** Empties every store of the origin: both storages, every IndexedDB database, every service worker. */
export async function clearOriginStores(stores: OriginStores): Promise<void> {
  for (const storage of [stores.localStorage, stores.sessionStorage]) {
    try {
      storage.clear();
    } catch {
      // A storage that refuses holds nothing this boot will read.
    }
  }
  try {
    const databases = (await stores.indexedDB?.databases()) ?? [];
    for (const { name } of databases) {
      if (name !== undefined) {
        stores.indexedDB?.deleteDatabase(name);
      }
    }
  } catch {
    // No IndexedDB to clear.
  }
  try {
    const registrations = (await stores.serviceWorker?.getRegistrations()) ?? [];
    await Promise.all(registrations.map((registration) => registration.unregister()));
  } catch {
    // No service workers to remove.
  }
}

/**
 * Applies the answer: the mount, and on a custom host the stored slug, clearing the origin's
 * stores first when the host now names another slug. Returns the mount.
 */
export async function enterMount(answer: HostAnswer, origin: string, stores: OriginStores): Promise<Mount> {
  if (answer.kind === 'platform') {
    const mount: Mount = { kind: 'path' };
    setMount(mount);
    return mount;
  }
  const stored = readKey(stores.localStorage, customHostSlugKey);
  if (stored !== null && stored !== answer.slug) {
    await clearOriginStores(stores);
  }
  writeKey(stores.localStorage, customHostSlugKey, answer.slug);
  const mount: Mount = { kind: 'host', slug: answer.slug, origin };
  setMount(mount);
  return mount;
}
