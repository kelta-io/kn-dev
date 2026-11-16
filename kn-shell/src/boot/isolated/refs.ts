// Isolated refs (kn-dev spec p4/14 C10, Annex D; a security path). The manifest's
// `isolatedModules` (included `ui-isolated-modules`) names each install of a tenant version whose UI
// runs only in a sandboxed frame on the isolated origin. A ref is accepted only after IL1–IL6,
// before any frame is made; a refused ref is dropped and logged once per check, with no value from
// its body. The refs are replaced at each manifest re-read, like the module loader's (spec p4/08
// C9). Nothing here fetches, preloads or imports anything (C11): the shell's only contact with an
// isolated module is the `<iframe>` element and the bridge (`IsolatedBlock.tsx`, `bridge.ts`).

import { BRIDGE_LIMITS } from '@kn/shell-api/isolated';
import { isLoopbackHost } from '../../auth/issuer.ts';
import { type ModuleContract, RESERVED_MODULE_IDS } from '../bundles.ts';

/** One block an isolated version exposes (IL3: blocks only; IL4: no slots). */
export interface IsolatedExpose {
  readonly kind: 'block';
  readonly contract: ModuleContract;
}

/** One accepted entry of the manifest's `isolatedModules` (kn-protocol `ui-manifest.v1`, Annex C). */
export interface IsolatedRef {
  /** The install's id. */
  readonly id: string;
  readonly moduleId: string;
  readonly version: string;
  /** The module's display name, for the attribution line (C18). */
  readonly name: string;
  /** `{isolated origin}/{slug}/module-ui/{moduleId}/{uiSha256}/frames/`. */
  readonly frames: string;
  readonly exposes: Readonly<Record<string, IsolatedExpose>>;
}

/** What IL2 and IL5 compare a ref with. */
export interface IsolatedRefContext {
  /** `location.origin`. */
  readonly origin: string;
  /** The issuer base's origin (`config.json`'s `issuerBase`). */
  readonly issuerOrigin: string;
  readonly slug: string;
  /** Every key of the shell's registry, compiled table and first-party bundle map (IL5). */
  readonly firstParty: ReadonlySet<string>;
}

const MODULE_ID = /^[a-z][a-z0-9-]{1,62}$/;
const COMPONENT_KEY = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const SEMVER = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const EVENT_NAME = /^[a-z][a-zA-Z0-9]*$/;
const FRAMES_PATH = /^\/([a-z0-9-]+)\/module-ui\/([a-z][a-z0-9-]{1,62})\/[0-9a-f]{64}\/frames\/$/;

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** IL4 with the contract's shape: a version, a props schema, `slots: []` and event names. */
function contractOf(value: unknown): ModuleContract | 'IL4' | null {
  if (!isObject(value) || typeof value.version !== 'string' || !SEMVER.test(value.version) || !isObject(value.props)) {
    return null;
  }
  if (!Array.isArray(value.slots)) {
    return null;
  }
  if (value.slots.length !== 0) {
    return 'IL4';
  }
  const events = value.events;
  if (!Array.isArray(events) || !events.every((event) => typeof event === 'string' && EVENT_NAME.test(event))) {
    return null;
  }
  return { version: value.version, props: value.props, slots: [], events: [...events] as string[] };
}

/** IL2: the frames URL is on its own origin, `https` (or loopback `http`), at exactly the frames path. */
function framesProblem(frames: unknown, moduleId: string, context: IsolatedRefContext): boolean {
  if (typeof frames !== 'string' || frames.length > 2048) {
    return true;
  }
  let url: URL;
  try {
    url = new URL(frames);
  } catch {
    return true;
  }
  const secure = url.protocol === 'https:' || (url.protocol === 'http:' && isLoopbackHost(url.hostname));
  const match = FRAMES_PATH.exec(url.pathname);
  return (
    !secure ||
    url.username !== '' ||
    url.password !== '' ||
    url.search !== '' ||
    url.hash !== '' ||
    url.href !== frames ||
    url.origin === context.origin ||
    url.origin === context.issuerOrigin ||
    match === null ||
    match[1] !== context.slug ||
    match[2] !== moduleId
  );
}

/**
 * Checks a `ui-isolated-modules` resource before any frame is made (Annex D, IL1–IL5; IL6 needs the
 * whole list, `partitionRefs`). Returns the ref, or the check it fails.
 */
export function readIsolatedRef(
  resource: unknown,
  context: IsolatedRefContext,
): { readonly ref: IsolatedRef } | { readonly refused: string } {
  const item = isObject(resource) ? resource : {};
  const attributes = isObject(item.attributes) ? item.attributes : {};
  const { moduleId, version, name, frames, exposes } = attributes;
  if (typeof moduleId !== 'string' || !MODULE_ID.test(moduleId) || RESERVED_MODULE_IDS.has(moduleId)) {
    return { refused: 'IL1' };
  }
  if (framesProblem(frames, moduleId, context)) {
    return { refused: 'IL2' };
  }
  if (!isObject(exposes)) {
    return { refused: 'IL3' };
  }
  const accepted: Record<string, IsolatedExpose> = {};
  for (const [key, expose] of Object.entries(exposes)) {
    if (
      !key.startsWith(`${moduleId}.`) ||
      !COMPONENT_KEY.test(key) ||
      key.length > 100 ||
      !isObject(expose) ||
      expose.kind !== 'block'
    ) {
      return { refused: 'IL3' };
    }
    if (context.firstParty.has(key)) {
      return { refused: 'IL5' };
    }
    const contract = contractOf(expose.contract);
    if (contract === 'IL4') {
      return { refused: 'IL4' };
    }
    if (contract === null) {
      return { refused: 'IL3' };
    }
    accepted[key] = { kind: 'block', contract };
  }
  if (
    typeof version !== 'string' ||
    version === '' ||
    version.length > 64 ||
    typeof name !== 'string' ||
    name === '' ||
    name.length > 200 ||
    typeof item.id !== 'string'
  ) {
    return { refused: 'IL3' };
  }
  return { ref: { id: item.id, moduleId, version, name, frames: frames as string, exposes: accepted } };
}

const moduleIdOf = (resource: unknown): string | null => {
  const attributes = isObject(resource) && isObject(resource.attributes) ? resource.attributes : {};
  return typeof attributes.moduleId === 'string' ? attributes.moduleId : null;
};

/**
 * IL6: a module id named by a module ref (spec p4/08) and an isolated ref, or by two isolated refs,
 * refuses every ref of that id, in both members. Returns the two lists without them, and the ids.
 */
export function partitionRefs(
  moduleBundles: readonly unknown[],
  isolatedModules: readonly unknown[],
): {
  readonly moduleBundles: readonly unknown[];
  readonly isolatedModules: readonly unknown[];
  readonly refused: ReadonlySet<string>;
} {
  const bundled = new Set(moduleBundles.map(moduleIdOf).filter((id) => id !== null));
  const seen = new Set<string>();
  const refused = new Set<string>();
  for (const id of isolatedModules.map(moduleIdOf)) {
    if (id === null) {
      continue;
    }
    if (bundled.has(id) || seen.has(id)) {
      refused.add(id);
    }
    seen.add(id);
  }
  const kept = (resource: unknown): boolean => {
    const id = moduleIdOf(resource);
    return id === null || !refused.has(id);
  };
  return { moduleBundles: moduleBundles.filter(kept), isolatedModules: isolatedModules.filter(kept), refused };
}

export interface IsolatedRefs {
  /**
   * Replaces the refs with a manifest's `isolatedModules` (each re-read), given its `moduleBundles`
   * for IL6; refused refs are dropped.
   */
  setRefs(isolatedModules: readonly unknown[], moduleBundles: readonly unknown[]): void;
  /** The accepted refs, in the manifest's order. */
  refs(): readonly IsolatedRef[];
  /** The ref whose `moduleId` is `key`'s first segment and that exposes `key`, if any. */
  refFor(key: string): IsolatedRef | undefined;
  /** Called after each `setRefs` that changed the refs. */
  subscribe(listener: () => void): () => void;
  /**
   * Takes one of the page's frames (Annex B: at most 32). Returns its release, or null at the cap.
   */
  claimFrame(): (() => void) | null;
}

export function createIsolatedRefs(
  context: IsolatedRefContext,
  log: (message: string) => void = (message) => console.warn(message),
): IsolatedRefs {
  let current: readonly IsolatedRef[] = [];
  let byKey = new Map<string, IsolatedRef>();
  const logged = new Set<string>();
  const listeners = new Set<() => void>();
  const frames = new Set<symbol>();
  const refuse = (check: string): void => {
    // Logged once per check, with no value from the ref's body.
    if (!logged.has(check)) {
      logged.add(check);
      log(`kn-shell: an isolated module ref was refused (${check})`);
    }
  };
  return {
    setRefs(isolatedModules, moduleBundles) {
      const split = partitionRefs(moduleBundles, isolatedModules);
      if (split.refused.size > 0) {
        refuse('IL6');
      }
      const next: IsolatedRef[] = [];
      for (const resource of split.isolatedModules) {
        const read = readIsolatedRef(resource, context);
        if ('refused' in read) {
          refuse(read.refused);
        } else {
          next.push(read.ref);
        }
      }
      if (JSON.stringify(next) === JSON.stringify(current)) {
        return;
      }
      current = next;
      byKey = new Map(next.flatMap((ref) => Object.keys(ref.exposes).map((key) => [key, ref] as const)));
      for (const listener of [...listeners]) {
        listener();
      }
    },
    refs: () => current,
    refFor: (key) => {
      const ref = byKey.get(key);
      return ref !== undefined && key.startsWith(`${ref.moduleId}.`) ? ref : undefined;
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    claimFrame() {
      if (frames.size >= BRIDGE_LIMITS.framesPerPage) {
        return null;
      }
      const slot = Symbol('frame');
      frames.add(slot);
      return () => {
        frames.delete(slot);
      };
    },
  };
}
