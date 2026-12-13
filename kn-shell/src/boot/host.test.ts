// Custom-host mode (kn-dev spec p9/10 R26): boot reads `/ui/shell/host.json` after `config.json`.
import { describe, expect, it, vi } from 'vitest';
import { customHostSlugKey, returnToKey, sessionKey } from '../auth/keys.ts';
import { localLocks } from '../auth/locks.ts';
import { resolveReturnPath } from '../auth/returnPath.ts';
import { realtimeUrl } from '../realtime/client.ts';
import { CONFIG, fakeFetch, json, MemoryStorage, recordingNavigation, SLUG } from '../testing/fakes.ts';
import { clearOriginStores, enterMount, HOST_PATH, loadHost, type OriginStores } from './host.ts';
import { type BootDeps, runBoot } from './machine.ts';
import { currentMount, setMount } from './mount.ts';
import type { BootApi } from './ports.ts';
import { parseLocation, shellPaths } from './tenant.ts';

const HOST = 'https://portal.customer.example';

function hostFetch(answer: () => Response) {
  return fakeFetch({ [HOST_PATH]: answer });
}

/** A boot whose API answers the anonymous tenant view only; records the slug of every client. */
function make(path: string, host: () => Response, localStorage = new MemoryStorage()) {
  const { fetch } = hostFetch(host);
  const slugs: string[] = [];
  const apiFor = (slug: string): BootApi => {
    slugs.push(slug);
    return {
      get: async <T>() => ({
        status: 200,
        data: { data: [{ attributes: { name: 'Acme' } }] } as T,
        requestId: null,
        etag: null,
      }),
      getLink: async () => {
        throw new Error('unused');
      },
      post: async () => {
        throw new Error('unused');
      },
    } as BootApi;
  };
  const navigation = recordingNavigation();
  const sessionStorage = new MemoryStorage();
  const url = new URL(path, HOST);
  const deps: BootDeps = {
    location: { pathname: url.pathname, search: url.search, hash: '' },
    fetch,
    timeoutMs: () => 30_000,
    localStorage,
    sessionStorage,
    navigation,
    locks: localLocks(),
    now: () => 1_000_000,
    origin: HOST,
    sleep: async () => undefined,
    isSecureContext: () => true,
    apiFor,
    setTimeoutMs: vi.fn(),
    loadConfig: async () => CONFIG,
    originStores: {},
  };
  return { deps, slugs, navigation, localStorage, sessionStorage };
}

const custom = (): Response => json(200, { slug: SLUG });

describe('custom-host mode', () => {
  it('custom-host mode drops the slug from page paths', async () => {
    const t = make('/app/home?x=1', custom);
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(currentMount()).toEqual({ kind: 'host', slug: SLUG, origin: HOST });
    // No session: the login page at the host's root, and the return path without the slug.
    expect(t.navigation.moves).toEqual([['assign', '/login']]);
    expect(t.sessionStorage.getItem(returnToKey(SLUG))).toBe('/app/home?x=1');
    expect(parseLocation('/')).toEqual({ kind: 'page', slug: SLUG, path: '/' });
    expect(parseLocation('/login')).toEqual({ kind: 'login', slug: SLUG });
    expect(parseLocation('/auth/callback')).toEqual({ kind: 'callback', slug: SLUG });
    expect(shellPaths.login(SLUG, { loggedOut: true })).toBe('/login?logged_out=true');
    expect(shellPaths.callback(SLUG)).toBe('/auth/callback');
    expect(shellPaths.home(SLUG)).toBe('/auth/home');
    expect(shellPaths.app(SLUG)).toBe('/app');
    expect(resolveReturnPath('/app/o/projects', HOST, SLUG)).toBe('/app/o/projects');
    expect(resolveReturnPath('/login', HOST, SLUG)).toBe('/auth/home');
    expect(resolveReturnPath('https://elsewhere.example/app', HOST, SLUG)).toBe('/auth/home');
  });

  it("the API base keeps the slug on the host's origin", async () => {
    const t = make('/app', custom);
    await runBoot(t.deps);
    // Every client is the holder's: `{origin}/{slug}/api` on the host (spec R21 step 2, C19).
    expect(t.slugs).toEqual([SLUG]);
    expect(realtimeUrl(HOST, SLUG)).toBe(`wss://portal.customer.example/${SLUG}/ws/realtime`);
  });

  it('a 404 keeps the path mode', async () => {
    const t = make(`/${SLUG}/app/home`, () => json(404, { errors: [{ status: '404', code: 'NOT_FOUND' }] }));
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(currentMount()).toEqual({ kind: 'path' });
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(parseLocation('/')).toEqual({ kind: 'chooser' });
    expect(t.localStorage.getItem(customHostSlugKey)).toBeNull();
  });

  it('a bad slug stops boot', async () => {
    for (const answer of [
      () => json(200, { slug: 'Not-A-Slug' }),
      () => json(200, { slug: 'ab' }),
      () => json(200, {}),
      () => json(200, []),
      () => new Response('<!doctype html>', { status: 200, headers: { 'Content-Type': 'text/html' } }),
      () => json(500, {}),
      () => json(403, {}),
    ]) {
      const t = make('/app', answer);
      await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'bootstrap-error', reason: 'config', requestId: null });
      expect(t.navigation.moves).toEqual([]);
    }
    await expect(loadHost(hostFetch(() => json(200, { slug: 'x_y' })).fetch, 1000)).rejects.toThrow(/slug/);
  });

  it('a changed slug clears origin storage', async () => {
    const deleted: string[] = [];
    const unregister = vi.fn(async () => true);
    const stores = (local: Storage, session: Storage): OriginStores => ({
      localStorage: local,
      sessionStorage: session,
      indexedDB: {
        databases: async () => [{ name: 'kn-cache', version: 1 }],
        deleteDatabase: (name: string) => {
          deleted.push(name);
          return {} as IDBOpenDBRequest;
        },
      },
      serviceWorker: { getRegistrations: async () => [{ unregister } as unknown as ServiceWorkerRegistration] },
    });
    const local = new MemoryStorage();
    const session = new MemoryStorage();
    local.setItem(customHostSlugKey, 'old-tenant');
    local.setItem(sessionKey('old-tenant'), '{"accessToken":"t"}');
    session.setItem('anything', 'x');
    await enterMount({ kind: 'custom', slug: SLUG }, HOST, stores(local, session));
    expect(local.getItem(sessionKey('old-tenant'))).toBeNull();
    expect(session.getItem('anything')).toBeNull();
    expect(deleted).toEqual(['kn-cache']);
    expect(unregister).toHaveBeenCalledOnce();
    expect(local.getItem(customHostSlugKey)).toBe(SLUG);
    // The same slug again clears nothing.
    local.setItem(sessionKey(SLUG), '{"accessToken":"t"}');
    await enterMount({ kind: 'custom', slug: SLUG }, HOST, stores(local, session));
    expect(local.getItem(sessionKey(SLUG))).not.toBeNull();
    expect(deleted).toEqual(['kn-cache']);
    // Stores the browser lacks are skipped.
    await expect(clearOriginStores({ localStorage: local, sessionStorage: session })).resolves.toBeUndefined();
  });

  it('boot clears the origin when host.json names another slug', async () => {
    const local = new MemoryStorage();
    local.setItem(customHostSlugKey, 'old-tenant');
    local.setItem(sessionKey('old-tenant'), '{}');
    const t = make('/app', custom, local);
    await runBoot(t.deps);
    expect(local.getItem(sessionKey('old-tenant'))).toBeNull();
    expect(local.getItem(customHostSlugKey)).toBe(SLUG);
    setMount({ kind: 'path' });
  });
});
