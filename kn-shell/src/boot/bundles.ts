// The bundle loader (spec p2/09a → The loader; D7, D8). A UI bundle's code reaches the browser
// only through here, along one chain of pins: the bundle map (built into the entry) pins the
// bundle's `ui-manifest.json` by hash, and the manifest pins every file by hash, which the loader
// hands to `<link rel="modulepreload" integrity>` before it imports anything.
//
// `loadExpose(key)` is memoized per key, and concurrent callers share one load. A failure goes
// through a reload guard like Phase 1's (spec p1/11 C16) but with its own key,
// `BUNDLE_RELOAD_KEY`: the first failure in a page's life reloads it once, a later one is
// `BundleUnavailableError`, and a bundle success clears the guard. The key is not the shell's
// chunk key, which every successful lazy chunk clears: after the reload a shell chunk loads before
// the setup bundle fails, and a shared key let each failure reload again, without end (p2/41). A
// failed load is forgotten, so Retry loads again (manifest included).
//
// The loader takes first-party refs only: the build-time bundle map is its one source. Module code
// UI is retired (kn-dev spec p4/16 C15): a module's UI is catalog views, so no ref from the
// tenant's manifest reaches here, and a key no first-party bundle exposes is an unknown key.
//
// No new Trusted Types policy: `link.href`, `link.integrity` and `import()` are not sinks, and
// `script-src 'self'` allows the same-origin preloads and imports.
import type { ChunkDeps } from './chunk.ts';

/** The bundle loader's reload guard (`sessionStorage`), apart from the shell's chunk guard. */
export const BUNDLE_RELOAD_KEY = 'kn_shell_bundle_reload';

export type ExposeKind = 'page' | 'chrome' | 'action' | 'block';

/** One first-party bundle, as the build-time bundle map holds it (spec D5). */
export interface BundleRef {
  readonly name: string;
  /** The manifest's URL path, e.g. `/ui/setup/ui-manifest.json`. */
  readonly manifest: string;
  /** The manifest's SHA-256, SRI form. */
  readonly integrity: string;
  readonly exposes: Readonly<Record<string, ExposeKind>>;
}

/** A shared specifier as the shell provides it: the version it bundles and its facade's exports. */
export interface SharedModule {
  readonly version: string;
  readonly exports: readonly string[];
}

/** A bundle's `ui-manifest.json` (kn-protocol `ui-bundle-manifest.v1`). */
export interface BundleManifest {
  readonly name: string;
  readonly version: string;
  readonly shared: Readonly<Record<string, { readonly range: string; readonly imports: readonly string[] }>>;
  readonly exposes: Readonly<
    Record<
      string,
      { readonly kind: ExposeKind; readonly file: string; readonly export: string; readonly imports: readonly string[] }
    >
  >;
  readonly files: Readonly<Record<string, string>>;
}

/** A bundle could not be loaded, after the one reload (spec D8). */
export class BundleUnavailableError extends Error {
  override readonly name = 'BundleUnavailableError';
}

export interface BundleLoaderDeps extends ChunkDeps {
  readonly fetch: typeof fetch;
  readonly timeoutMs: () => number;
  readonly document: Document;
  /** The page's origin: manifest and file URLs are resolved against it. */
  readonly origin: string;
  readonly importModule: (url: string) => Promise<Readonly<Record<string, unknown>>>;
  readonly digest: (bytes: ArrayBuffer) => Promise<ArrayBuffer>;
}

export interface BundleLoader {
  /** The bundle that exposes `key`, if any. */
  bundleFor(key: string): BundleRef | undefined;
  /** The exposed value (a component, an action or a view block), loaded once. */
  loadExpose(key: string): Promise<unknown>;
}

const SRI = /^sha256-[A-Za-z0-9+/]{43}=$/;
const FILE = /^assets\/[A-Za-z0-9_.-]+\.js$/;
const NAME = /^(?:default|[A-Za-z_$][A-Za-z0-9_$]*)$/;
const KINDS: ReadonlySet<string> = new Set(['page', 'chrome', 'action', 'block']);

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const isStringList = (value: unknown, pattern: RegExp): value is readonly string[] =>
  Array.isArray(value) && value.every((item) => typeof item === 'string' && pattern.test(item));

/**
 * Checks a manifest against `ui-bundle-manifest.v1`'s rules, without code generated at run time
 * (spec p1/11 Q14). Returns the reason it fails, or null.
 */
export function manifestProblem(value: unknown): string | null {
  if (!isObject(value)) {
    return 'not an object';
  }
  if (typeof value.name !== 'string' || !/^[a-z][a-z0-9-]{0,62}$/.test(value.name)) {
    return 'name';
  }
  if (typeof value.version !== 'string' || !/^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$/.test(value.version)) {
    return 'version';
  }
  if (!isObject(value.shared) || !isObject(value.exposes) || !isObject(value.files)) {
    return 'shared, exposes or files';
  }
  for (const [spec, entry] of Object.entries(value.shared)) {
    if (!isObject(entry) || typeof entry.range !== 'string' || !isStringList(entry.imports, NAME)) {
      return `shared ${spec}`;
    }
  }
  for (const [file, hash] of Object.entries(value.files)) {
    if (!FILE.test(file) || typeof hash !== 'string' || !SRI.test(hash)) {
      return `files ${file}`;
    }
  }
  for (const [key, entry] of Object.entries(value.exposes)) {
    if (
      !isObject(entry) ||
      typeof entry.kind !== 'string' ||
      !KINDS.has(entry.kind) ||
      typeof entry.file !== 'string' ||
      !FILE.test(entry.file) ||
      typeof entry.export !== 'string' ||
      !NAME.test(entry.export) ||
      !isStringList(entry.imports, FILE)
    ) {
      return `exposes ${key}`;
    }
  }
  return null;
}

type Version = readonly [number, number, number];

function parseVersion(text: string): Version | null {
  const match = /^([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+].*)?$/.exec(text);
  return match === null ? null : [Number(match[1]), Number(match[2]), Number(match[3])];
}

function compare(a: Version, b: Version): number {
  return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
}

/**
 * Whether `version` satisfies `range`: `^x.y`, `^x.y.z` (semver caret: the left-most non-zero part
 * is fixed; `^0.1` is `>=0.1.0 <0.2.0`) or an exact `x.y.z`. Any other range is refused.
 */
export function satisfies(version: string, range: string): boolean {
  const have = parseVersion(version);
  if (have === null) {
    return false;
  }
  const exact = parseVersion(range);
  if (exact !== null && /^[0-9]+\.[0-9]+\.[0-9]+$/.test(range)) {
    return compare(have, exact) === 0;
  }
  const caret = /^\^([0-9]+)\.([0-9]+)(?:\.([0-9]+))?$/.exec(range);
  if (caret === null) {
    return false;
  }
  const low: Version = [Number(caret[1]), Number(caret[2]), Number(caret[3] ?? 0)];
  const high: Version = low[0] > 0 ? [low[0] + 1, 0, 0] : low[1] > 0 ? [0, low[1] + 1, 0] : [0, 0, low[2] + 1];
  // `^0.0` (no patch given) is `>=0.0.0 <0.1.0`, as semver's caret reads it.
  const top: Version = low[0] === 0 && low[1] === 0 && caret[3] === undefined ? [0, 1, 0] : high;
  return compare(have, low) >= 0 && compare(have, top) < 0;
}

/** Why the shell cannot give a bundle its shared modules, or null (spec → The loader, step 2). */
export function sharedProblem(manifest: BundleManifest, shell: Readonly<Record<string, SharedModule>>): string | null {
  for (const [spec, need] of Object.entries(manifest.shared)) {
    const have = Object.hasOwn(shell, spec) ? shell[spec] : undefined;
    if (have === undefined) {
      return `${spec} is not shared by the shell`;
    }
    if (!satisfies(have.version, need.range)) {
      return `${spec} ${have.version} does not satisfy ${need.range}`;
    }
    const missing = need.imports.filter((name) => !have.exports.includes(name));
    if (missing.length > 0) {
      return `${spec} does not export ${missing.join(', ')}`;
    }
  }
  return null;
}

function base64(bytes: ArrayBuffer): string {
  let binary = '';
  for (const byte of new Uint8Array(bytes)) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

function preload(document: Document, href: string, integrity: string): Promise<void> {
  const existing = [...document.head.querySelectorAll<HTMLLinkElement>('link[rel="modulepreload"]')].find(
    (link) => link.href === href,
  );
  if (existing?.dataset.knLoaded === 'true') {
    return Promise.resolve();
  }
  const link = existing ?? document.createElement('link');
  const done = new Promise<void>((resolve, reject) => {
    link.addEventListener('load', () => {
      link.dataset.knLoaded = 'true';
      resolve();
    });
    link.addEventListener('error', () => {
      // A failed preload leaves the module map's entry empty: a later attempt needs a new link.
      link.remove();
      reject(new Error(`preload failed: ${href}`));
    });
  });
  if (existing === undefined) {
    link.rel = 'modulepreload';
    link.integrity = integrity;
    link.crossOrigin = 'anonymous';
    link.href = href;
    document.head.append(link);
  }
  return done;
}

export function createBundleLoader(
  bundles: readonly BundleRef[],
  shared: Readonly<Record<string, SharedModule>>,
  deps: BundleLoaderDeps,
): BundleLoader {
  const byKey = new Map<string, BundleRef>();
  for (const bundle of bundles) {
    for (const key of Object.keys(bundle.exposes)) {
      byKey.set(key, bundle);
    }
  }
  const manifests = new Map<string, Promise<BundleManifest>>();
  const loads = new Map<string, Promise<unknown>>();
  let reloading = false;

  const fetchManifest = async (bundle: BundleRef): Promise<BundleManifest> => {
    const url = new URL(bundle.manifest, deps.origin).href;
    const response = await deps.fetch(url, {
      integrity: bundle.integrity,
      cache: 'no-cache',
      credentials: 'omit',
      signal: AbortSignal.timeout(deps.timeoutMs()),
    });
    if (!response.ok) {
      throw new Error(`${bundle.manifest}: ${response.status}`);
    }
    const bytes = await response.arrayBuffer();
    // The browser checks `integrity` too; checking here as well keeps the pin when it does not.
    if (`sha256-${base64(await deps.digest(bytes))}` !== bundle.integrity) {
      throw new Error(`${bundle.manifest}: the manifest does not match the shell's pin`);
    }
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes));
    const problem = manifestProblem(value);
    if (problem !== null) {
      throw new Error(`${bundle.manifest}: ${problem}`);
    }
    const manifest = value as BundleManifest;
    const skew = manifest.name === bundle.name ? sharedProblem(manifest, shared) : `name ${manifest.name}`;
    if (skew !== null) {
      throw new Error(`${bundle.manifest}: ${skew}`);
    }
    return manifest;
  };

  const load = async (key: string): Promise<unknown> => {
    const bundle = byKey.get(key);
    if (bundle === undefined) {
      throw new Error(`no bundle exposes ${key}`);
    }
    let manifest = manifests.get(bundle.name);
    if (manifest === undefined) {
      manifest = fetchManifest(bundle);
      manifests.set(bundle.name, manifest);
    }
    const resolved = await manifest;
    const expose = Object.hasOwn(resolved.exposes, key) ? resolved.exposes[key] : undefined;
    if (expose === undefined || expose.kind !== bundle.exposes[key]) {
      throw new Error(`${bundle.manifest}: ${key} is not exposed as a ${bundle.exposes[key]}`);
    }
    const base = new URL(bundle.manifest, deps.origin);
    const files = [expose.file, ...expose.imports].map((file) => {
      const integrity = Object.hasOwn(resolved.files, file) ? resolved.files[file] : undefined;
      if (integrity === undefined) {
        throw new Error(`${bundle.manifest}: ${file} has no hash`);
      }
      return { href: new URL(file, base).href, integrity };
    });
    await Promise.all(files.map((file) => preload(deps.document, file.href, file.integrity)));
    const [entry] = files;
    const module = await deps.importModule(entry?.href ?? '');
    const value = Object.hasOwn(module, expose.export) ? module[expose.export] : undefined;
    if (value === undefined) {
      throw new Error(`${expose.file} has no export ${expose.export}`);
    }
    return value;
  };

  const guarded = async (key: string): Promise<unknown> => {
    try {
      const value = await load(key);
      deps.sessionStorage.removeItem(BUNDLE_RELOAD_KEY);
      return value;
    } catch (error) {
      const bundle = byKey.get(key);
      loads.delete(key);
      if (bundle !== undefined) {
        manifests.delete(bundle.name);
      }
      if (reloading || deps.sessionStorage.getItem(BUNDLE_RELOAD_KEY) === null) {
        if (!reloading) {
          reloading = true;
          deps.sessionStorage.setItem(BUNDLE_RELOAD_KEY, 'true');
          deps.reload();
        }
        // The page is going away; never settle.
        return new Promise<never>(() => undefined);
      }
      throw new BundleUnavailableError(`the ${bundle?.name ?? 'unknown'} bundle could not be loaded`, {
        cause: error,
      });
    }
  };

  return {
    bundleFor: (key) => byKey.get(key),
    loadExpose: (key) => {
      let pending = loads.get(key);
      if (pending === undefined) {
        pending = guarded(key);
        loads.set(key, pending);
      }
      return pending;
    },
  };
}

/** The browser's loader ports. */
export function browserBundleDeps(timeoutMs: () => number): BundleLoaderDeps {
  return {
    fetch: (input, init) => globalThis.fetch(input, init),
    timeoutMs,
    document,
    origin: window.location.origin,
    sessionStorage: window.sessionStorage,
    reload: () => window.location.reload(),
    importModule: (url) => import(/* @vite-ignore */ url),
    digest: (bytes) => crypto.subtle.digest('SHA-256', bytes),
  };
}
