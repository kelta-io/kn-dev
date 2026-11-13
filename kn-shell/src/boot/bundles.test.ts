import { createHash } from 'node:crypto';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import {
  BUNDLE_RELOAD_KEY,
  type BundleManifest,
  type BundleRef,
  BundleUnavailableError,
  createBundleLoader,
  createModuleLoader,
  isModuleComponent,
  type ModuleSurface,
  ModuleUnavailableError,
  manifestProblem,
  readModuleRef,
  type SharedModule,
  satisfies,
  sharedProblem,
  sriHex,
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

// Module bundles (kn-dev spec p4/08 C9, Annex D).
const MODULE_MANIFEST: BundleManifest = {
  name: 'acc-example',
  version: '1.1.0',
  shared: {
    react: { range: '^1.0', imports: ['useState'] },
    '@kn/shell-api': { range: '^1.0', imports: ['registerComponent'] },
  },
  exposes: {
    'acc-example.plan-card': { kind: 'block', file: 'assets/plan-1.js', export: 'planCard', imports: [] },
    'acc-example.resend': { kind: 'action', file: 'assets/resend-2.js', export: 'resend', imports: [] },
  },
  files: { 'assets/plan-1.js': FILE_HASH, 'assets/resend-2.js': FILE_HASH },
};

const SURFACE: ModuleSurface = {
  formatVersion: 1,
  specifiers: {
    react: { version: '1.0.0', exports: ['useState', 'useEffect'] },
    '@kn/shell-api': { version: '1.0.0', exports: ['registerComponent'] },
  },
};

const CONTRACT = { version: '1.0.0', props: { type: 'object', properties: {} }, slots: [], events: [] };
const hexOf = (text: string) => createHash('sha256').update(text).digest('hex');

function moduleResource(text: string, over: Record<string, unknown> = {}) {
  return {
    type: 'ui-module-bundles',
    id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b',
    attributes: {
      moduleId: 'acc-example',
      version: '1.1.0',
      manifest: `/ui/modules/acc-example/${hexOf(text)}/ui-manifest.json`,
      integrity: HASH(text),
      exposes: {
        'acc-example.plan-card': { kind: 'block', contract: CONTRACT },
        'acc-example.resend': { kind: 'action', contract: null },
      },
      ...over,
    },
  };
}

function PlanCard(): null {
  return null;
}
const RESEND = { key: 'acc-example.resend', labelKey: 'module.acc-example.resend', Dialog: PlanCard };

function moduleHarness(options: { manifestText?: string; pinned?: string; failing?: Set<string> } = {}) {
  const text = options.manifestText ?? JSON.stringify(MODULE_MANIFEST);
  const fetchImpl = vi.fn(async () => new Response(text));
  const importModule = vi.fn(async (url: string) =>
    url.endsWith('plan-1.js')
      ? { planCard: Object.freeze({ key: 'acc-example.plan-card', kind: 'block', value: PlanCard }) }
      : { resend: Object.freeze({ key: 'acc-example.resend', kind: 'action', value: RESEND }) },
  );
  const log = vi.fn();
  const loader = createModuleLoader(
    SURFACE,
    new Set(['kn.page', 'core.users.invite']),
    {
      fetch: fetchImpl as unknown as typeof fetch,
      timeoutMs: () => 5_000,
      document,
      origin: ORIGIN,
      importModule: importModule as never,
      digest: async (bytes) => {
        const digest = createHash('sha256').update(new Uint8Array(bytes)).digest();
        return digest.buffer.slice(digest.byteOffset, digest.byteOffset + digest.byteLength);
      },
    },
    log,
  );
  loader.setRefs([moduleResource(options.pinned ?? text)]);
  return { loader, fetchImpl, importModule, log, text };
}

describe('boot/bundles: module refs', () => {
  const text = JSON.stringify(MODULE_MANIFEST);
  const firstParty = new Set(['kn.page', 'shell.view', 'core.users.invite']);

  it.each([
    ['L1', { moduleId: 'Bad' }],
    ['L1', { moduleId: 'kn' }],
    ['L1', { moduleId: 'tenant' }],
    ['L2', { manifest: '/ui/setup/ui-manifest.json' }],
    ['L2', { manifest: `/ui/modules/acc-example/${'0'.repeat(64)}/ui-manifest.json` }],
    ['L2', { integrity: 'sha256-short' }],
    ['L3', { exposes: { 'other.plan-card': { kind: 'block', contract: CONTRACT } } }],
    ['L3', { exposes: { 'acc-example.Plan': { kind: 'block', contract: CONTRACT } } }],
    ['L3', { exposes: { 'acc-example.page': { kind: 'page', contract: null } } }],
    ['L5', { exposes: { 'acc-example.plan-card': { kind: 'block', contract: null } } }],
    ['L5', { exposes: { 'acc-example.resend': { kind: 'action', contract: CONTRACT } } }],
  ])('%s refuses a ref (%j) before any request', async (check, over) => {
    expect(readModuleRef(moduleResource(text, over), firstParty)).toEqual({ refused: check });
    const t = moduleHarness();
    t.loader.setRefs([moduleResource(text, over)]);
    expect(t.loader.refs()).toEqual([]);
    expect(t.log).toHaveBeenCalledWith(`kn-shell: a module bundle ref was refused (${check})`);
    // No value from the ref's body reaches the log.
    expect(JSON.stringify(t.log.mock.calls)).not.toContain('acc-example');
    await expect(t.loader.loadModule('acc-example.plan-card')).rejects.toBeInstanceOf(ModuleUnavailableError);
    expect(t.fetchImpl).not.toHaveBeenCalled();
  });

  it('L4 refuses a ref exposing a first-party key', () => {
    const ref = moduleResource(text, { moduleId: 'acc-example' });
    expect(readModuleRef(ref, new Set(['acc-example.plan-card']))).toEqual({ refused: 'L4' });
  });

  it('a refusal is logged once', () => {
    const t = moduleHarness();
    t.loader.setRefs([moduleResource(text, { moduleId: 'kn' })]);
    t.loader.setRefs([moduleResource(text, { moduleId: 'core' })]);
    expect(t.log).toHaveBeenCalledTimes(1);
  });

  it('loads a block and an action: the manifest by its pin, each file preloaded, the registered value', async () => {
    observer = preloads();
    const t = moduleHarness();
    expect(t.loader.refFor('acc-example.plan-card')?.moduleId).toBe('acc-example');
    await expect(t.loader.loadModule('acc-example.plan-card')).resolves.toBe(PlanCard);
    await expect(t.loader.loadModule('acc-example.resend')).resolves.toBe(RESEND);
    const base = `${ORIGIN}/ui/modules/acc-example/${hexOf(text)}`;
    expect(t.fetchImpl).toHaveBeenCalledTimes(1);
    expect(t.fetchImpl).toHaveBeenCalledWith(`${base}/ui-manifest.json`, {
      integrity: HASH(text),
      credentials: 'omit',
      signal: expect.any(AbortSignal),
    });
    expect(links().map((link) => [link.href, link.integrity])).toEqual([
      [`${base}/assets/plan-1.js`, FILE_HASH],
      [`${base}/assets/resend-2.js`, FILE_HASH],
    ]);
  });

  it('nothing is requested before a key is loaded', () => {
    const t = moduleHarness();
    expect(t.loader.refs()).toHaveLength(1);
    expect(t.fetchImpl).not.toHaveBeenCalled();
  });

  it('a manifest whose integrity does not match: no preload, no import', async () => {
    observer = preloads();
    const t = moduleHarness({ pinned: 'another manifest' });
    await expect(t.loader.loadModule('acc-example.plan-card')).rejects.toBeInstanceOf(ModuleUnavailableError);
    expect(links()).toEqual([]);
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it.each([
    ['name', { ...MODULE_MANIFEST, name: 'other' }],
    ['version', { ...MODULE_MANIFEST, version: '1.2.0' }],
    [
      'exposes',
      { ...MODULE_MANIFEST, exposes: { 'acc-example.plan-card': MODULE_MANIFEST.exposes['acc-example.plan-card'] } },
    ],
    ['shared off the surface', { ...MODULE_MANIFEST, shared: { 'react-dom': { range: '^1.0', imports: [] } } }],
    ['shared name off the surface', { ...MODULE_MANIFEST, shared: { react: { range: '^1.0', imports: ['lazy'] } } }],
    ['shared range', { ...MODULE_MANIFEST, shared: { react: { range: '^2.0', imports: ['useState'] } } }],
  ])('a manifest with another %s is refused before any preload (L5, C12)', async (_what, manifest) => {
    observer = preloads();
    const t = moduleHarness({ manifestText: JSON.stringify(manifest) });
    await expect(t.loader.loadModule('acc-example.plan-card')).rejects.toBeInstanceOf(ModuleUnavailableError);
    expect(links()).toEqual([]);
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it('L6: a file path that would leave the bundle never passes the manifest schema', () => {
    expect(manifestProblem({ ...MODULE_MANIFEST, files: { 'assets/../x.js': FILE_HASH } })).not.toBeNull();
  });

  it('a preload error fails the load without importing', async () => {
    const text2 = JSON.stringify(MODULE_MANIFEST);
    observer = preloads(new Set([`${ORIGIN}/ui/modules/acc-example/${hexOf(text2)}/assets/plan-1.js`]));
    const t = moduleHarness();
    await expect(t.loader.loadModule('acc-example.plan-card')).rejects.toBeInstanceOf(ModuleUnavailableError);
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it.each([
    ['a bare component', PlanCard],
    ['an unfrozen ModuleComponent', { key: 'acc-example.plan-card', kind: 'block', value: PlanCard }],
    ['another key', Object.freeze({ key: 'acc-example.other', kind: 'block', value: PlanCard })],
    ['another kind', Object.freeze({ key: 'acc-example.plan-card', kind: 'action', value: RESEND })],
    ['a value of the wrong kind', Object.freeze({ key: 'acc-example.plan-card', kind: 'block', value: 'text' })],
  ])('an export that is %s is refused', async (_what, value) => {
    observer = preloads();
    const t = moduleHarness();
    t.importModule.mockImplementation(async () => ({ planCard: value }) as never);
    await expect(t.loader.loadModule('acc-example.plan-card')).rejects.toBeInstanceOf(ModuleUnavailableError);
    expect(isModuleComponent(value, 'acc-example.plan-card', 'block')).toBe(false);
  });

  it('a manifest re-read replaces the refs, and tells subscribers only on a change', () => {
    const t = moduleHarness();
    const listener = vi.fn();
    t.loader.subscribe(listener);
    t.loader.setRefs([moduleResource(text)]);
    expect(listener).not.toHaveBeenCalled();
    t.loader.setRefs([]);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(t.loader.refFor('acc-example.plan-card')).toBeUndefined();
    t.loader.setRefs([moduleResource(text, { version: '1.2.0' })]);
    expect(listener).toHaveBeenCalledTimes(2);
    expect(t.loader.refFor('acc-example.plan-card')?.version).toBe('1.2.0');
  });

  it('sriHex is the hex of an SRI digest', () => {
    expect(sriHex(HASH('x'))).toBe(hexOf('x'));
    expect(sriHex('md5-x')).toBeNull();
  });
});
