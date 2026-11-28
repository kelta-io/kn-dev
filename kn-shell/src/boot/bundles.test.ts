import { createHash } from 'node:crypto';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import * as bundles from './bundles.ts';
import {
  BUNDLE_RELOAD_KEY,
  type BundleManifest,
  type BundleRef,
  BundleUnavailableError,
  createBundleLoader,
  manifestProblem,
  type SharedModule,
  satisfies,
  sharedProblem,
} from './bundles.ts';
import { CHUNK_RELOAD_KEY, lazyWithReload } from './chunk.ts';

const ORIGIN = 'https://kelta.test';
const HASH = (text: string) => `sha256-${createHash('sha256').update(text).digest('base64')}`;
const FILE_HASH = `sha256-${'B'.repeat(43)}=`;

const MANIFEST: BundleManifest = {
  name: 'setup',
  version: '0.2.0',
  shared: { react: { range: '^19.2', imports: ['useState'] } },
  exposes: {
    setup: { kind: 'chrome', file: 'assets/chrome-1.js', export: 'SetupChrome', imports: ['assets/shared-2.js'] },
    'core.page': { kind: 'page', file: 'assets/page-3.js', export: 'Page', imports: [] },
  },
  files: { 'assets/chrome-1.js': FILE_HASH, 'assets/shared-2.js': FILE_HASH, 'assets/page-3.js': FILE_HASH },
};

const SHARED: Readonly<Record<string, SharedModule>> = { react: { version: '19.2.9', exports: ['useState'] } };

function bundleRef(text: string): BundleRef {
  return {
    name: 'setup',
    manifest: '/ui/setup/ui-manifest.json',
    integrity: HASH(text),
    exposes: { setup: 'chrome', 'core.page': 'page' },
  };
}

/** Answers each new modulepreload link with `load`, or `error` for an href in `failing`. */
function preloads(failing: Set<string> = new Set()) {
  const observer = new MutationObserver((records) => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node instanceof HTMLLinkElement && node.rel === 'modulepreload') {
          queueMicrotask(() => node.dispatchEvent(new Event(failing.has(node.href) ? 'error' : 'load')));
        }
      }
    }
  });
  observer.observe(document.head, { childList: true });
  return observer;
}

function harness(options: { manifestText?: string; pinned?: string; failing?: Set<string>; status?: number } = {}) {
  const text = options.manifestText ?? JSON.stringify(MANIFEST);
  const fetchImpl = vi.fn(async () => new Response(text, { status: options.status ?? 200 }));
  const sessionStorage = new MemoryStorage();
  const reload = vi.fn();
  const importModule = vi.fn(async (url: string) => ({
    SetupChrome: `chrome from ${url}`,
    Page: `page from ${url}`,
  }));
  const loader = createBundleLoader([bundleRef(options.pinned ?? text)], SHARED, {
    fetch: fetchImpl as unknown as typeof fetch,
    timeoutMs: () => 5_000,
    document,
    origin: ORIGIN,
    sessionStorage,
    reload,
    importModule,
    digest: async (bytes) => {
      const digest = createHash('sha256').update(new Uint8Array(bytes)).digest();
      return digest.buffer.slice(digest.byteOffset, digest.byteOffset + digest.byteLength);
    },
  });
  return { loader, fetchImpl, sessionStorage, reload, importModule };
}

const links = () => [...document.head.querySelectorAll<HTMLLinkElement>('link[rel="modulepreload"]')];
const never = Symbol('never');
const settled = (promise: Promise<unknown>) =>
  Promise.race([promise, new Promise((resolve) => setTimeout(() => resolve(never), 20))]);

let observer: MutationObserver | null = null;

beforeEach(() => {
  document.head.innerHTML = '';
});

afterEach(() => {
  observer?.disconnect();
  observer = null;
});

describe('boot/bundles', () => {
  it('loads an expose: the manifest against its pin, each file preloaded with its hash, then the export', async () => {
    observer = preloads();
    const t = harness();
    const sessionStorage = t.sessionStorage;
    sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).resolves.toBe(`chrome from ${ORIGIN}/ui/setup/assets/chrome-1.js`);
    expect(t.fetchImpl).toHaveBeenCalledWith(`${ORIGIN}/ui/setup/ui-manifest.json`, {
      integrity: HASH(JSON.stringify(MANIFEST)),
      cache: 'no-cache',
      credentials: 'omit',
      signal: expect.any(AbortSignal),
    });
    expect(links().map((link) => [link.href, link.integrity])).toEqual([
      [`${ORIGIN}/ui/setup/assets/chrome-1.js`, FILE_HASH],
      [`${ORIGIN}/ui/setup/assets/shared-2.js`, FILE_HASH],
    ]);
    // A success clears the reload guard.
    expect(sessionStorage.getItem(BUNDLE_RELOAD_KEY)).toBeNull();
  });

  it('one load serves concurrent callers, and one manifest serves every key of the bundle', async () => {
    observer = preloads();
    const t = harness();
    const [a, b] = await Promise.all([t.loader.loadExpose('setup'), t.loader.loadExpose('setup')]);
    expect(a).toBe(b);
    await t.loader.loadExpose('core.page');
    expect(t.fetchImpl).toHaveBeenCalledTimes(1);
    expect(t.importModule).toHaveBeenCalledTimes(2);
  });

  it('a manifest that does not match its pin preloads nothing, and the first failure reloads once', async () => {
    observer = preloads();
    const t = harness({ pinned: 'another manifest' });
    expect(await settled(t.loader.loadExpose('setup'))).toBe(never);
    expect(t.reload).toHaveBeenCalledTimes(1);
    expect(t.sessionStorage.getItem(BUNDLE_RELOAD_KEY)).toBe('true');
    expect(links()).toEqual([]);
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it('after the reload a failure is bundle-unavailable; Retry loads again without a reload', async () => {
    observer = preloads();
    const t = harness({ status: 503 });
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).rejects.toBeInstanceOf(BundleUnavailableError);
    expect(t.reload).not.toHaveBeenCalled();
    t.fetchImpl.mockImplementation(async () => new Response(JSON.stringify(MANIFEST)));
    await expect(t.loader.loadExpose('setup')).resolves.toContain('chrome from');
    expect(t.fetchImpl).toHaveBeenCalledTimes(2);
  });

  it("a shell chunk that loads after the reload does not re-arm the bundle's reload (no loop)", async () => {
    observer = preloads();
    // Before the reload: the first failure reloads the page once.
    const before = harness({ status: 503 });
    expect(await settled(before.loader.loadExpose('setup'))).toBe(never);
    expect(before.reload).toHaveBeenCalledTimes(1);
    // After it, in the same tab: a lazy shell chunk loads first (its guard clears on success)...
    const after = harness({ status: 503 });
    for (const key of before.sessionStorage.keys()) {
      after.sessionStorage.setItem(key, before.sessionStorage.getItem(key) ?? '');
    }
    const chunk = lazyWithReload(
      async () => 'chunk',
      () => ({ sessionStorage: after.sessionStorage, reload: after.reload }),
    );
    await expect(chunk()).resolves.toBe('chunk');
    // ...and the bundle's second failure is the notice, not another reload.
    await expect(after.loader.loadExpose('setup')).rejects.toBeInstanceOf(BundleUnavailableError);
    expect(after.reload).not.toHaveBeenCalled();
    expect(BUNDLE_RELOAD_KEY).not.toBe(CHUNK_RELOAD_KEY);
  });

  it('a manifest that breaks the schema is refused', async () => {
    const text = JSON.stringify({ ...MANIFEST, files: { 'assets/x.js': 'md5-nope' } });
    const t = harness({ manifestText: text });
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).rejects.toThrow(BundleUnavailableError);
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it('a shared module the shell cannot give is skew: refused before any preload', async () => {
    const text = JSON.stringify({ ...MANIFEST, shared: { react: { range: '^20.0', imports: ['useState'] } } });
    const t = harness({ manifestText: text });
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).rejects.toThrow(BundleUnavailableError);
    expect(links()).toEqual([]);
  });

  it('a preload error fails the load without importing anything', async () => {
    observer = preloads(new Set([`${ORIGIN}/ui/setup/assets/shared-2.js`]));
    const t = harness();
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).rejects.toThrow(BundleUnavailableError);
    expect(t.importModule).not.toHaveBeenCalled();
    // The failed link is gone, so a later attempt preloads again.
    expect(links().map((link) => link.href)).toEqual([`${ORIGIN}/ui/setup/assets/chrome-1.js`]);
  });

  it('a missing export fails the load', async () => {
    observer = preloads();
    const t = harness();
    t.importModule.mockImplementation(async () => ({ Other: 1 }) as never);
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('setup')).rejects.toThrow(BundleUnavailableError);
  });

  it('a key no bundle exposes is unknown to the loader', () => {
    expect(harness().loader.bundleFor('core.nope')).toBeUndefined();
    expect(harness().loader.bundleFor('setup')?.name).toBe('setup');
  });
});

describe('satisfies (caret ranges, no semver library)', () => {
  it.each([
    ['0.1.0', '^0.1', true],
    ['0.1.9', '^0.1', true],
    ['0.2.0', '^0.1', false],
    ['0.0.9', '^0.1', false],
    ['19.2.9', '^19.2', true],
    ['19.9.0', '^19.2', true],
    ['20.0.0', '^19.2', false],
    ['19.1.9', '^19.2', false],
    ['1.2.3', '^1.2.3', true],
    ['1.2.2', '^1.2.3', false],
    ['1.9.0', '^1.2.3', true],
    ['0.0.3', '^0.0.3', true],
    ['0.0.4', '^0.0.3', false],
    ['1.2.3', '1.2.3', true],
    ['1.2.4', '1.2.3', false],
  ])('%s against %s: %s', (version, range, expected) => {
    expect(satisfies(version, range)).toBe(expected);
  });

  it.each(['>=1.0.0', '~1.2', '1.x', '*', '^1', 'latest', ''])('refuses the range %j', (range) => {
    expect(satisfies('1.2.3', range)).toBe(false);
  });
});

describe('sharedProblem and manifestProblem', () => {
  it('names an unknown specifier, an unsatisfied range and a missing facade name', () => {
    expect(sharedProblem(MANIFEST, SHARED)).toBeNull();
    expect(sharedProblem({ ...MANIFEST, shared: { lodash: { range: '^4.0', imports: [] } } }, SHARED)).toContain(
      'not shared',
    );
    expect(
      sharedProblem({ ...MANIFEST, shared: { react: { range: '^19.3', imports: ['useState'] } } }, SHARED),
    ).toContain('does not satisfy');
    expect(sharedProblem({ ...MANIFEST, shared: { react: { range: '^19.2', imports: ['useId'] } } }, SHARED)).toContain(
      'does not export useId',
    );
  });

  it('checks the schema rules', () => {
    expect(manifestProblem(MANIFEST)).toBeNull();
    expect(manifestProblem(null)).not.toBeNull();
    expect(manifestProblem({ ...MANIFEST, name: 'Setup' })).toBe('name');
    expect(manifestProblem({ ...MANIFEST, version: '1' })).toBe('version');
    expect(manifestProblem({ ...MANIFEST, files: { '../x.js': FILE_HASH } })).toContain('files');
    expect(
      manifestProblem({
        ...MANIFEST,
        exposes: { x: { kind: 'widget', file: 'assets/a.js', export: 'A', imports: [] } },
      }),
    ).toContain('exposes x');
  });
});

// Module code UI is retired (kn-dev spec p4/16 C15): the bundle map is the loader's one source.
describe('boot/bundles, first-party only', () => {
  it('the loader takes first-party refs only', async () => {
    const t = harness();
    expect(Object.keys(t.loader).sort()).toEqual(['bundleFor', 'loadExpose']);
    expect(Object.keys(bundles).filter((name) => /module/i.test(name))).toEqual([]);
    expect(t.loader.bundleFor('setup')?.name).toBe('setup');
    expect(t.loader.bundleFor('acc-example.plan-card')).toBeUndefined();
    // A key no first-party bundle exposes is fetched from nowhere.
    t.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
    await expect(t.loader.loadExpose('acc-example.plan-card')).rejects.toBeInstanceOf(BundleUnavailableError);
    expect(t.fetchImpl).not.toHaveBeenCalled();
    expect(t.importModule).not.toHaveBeenCalled();
  });
});
