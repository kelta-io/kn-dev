// Module keys in views (kn-dev spec p4/08 C10; a security path: key-to-ref resolution). A view
// node's type resolves in this order: (1) the shell's compiled table and registry (`kn.*`,
// `shell.*`), (2) first-party bundles under spec p2/41's setup rules, (3) a module ref or an
// isolated ref (kn-dev spec p4/14 C10), only for a key whose first segment is that ref's
// `moduleId`. An isolated key's component is the frame element (`boot/isolated/IsolatedBlock.tsx`),
// checked against the ref's contract like any module block; it never enters the module loader. A module key becomes a registry entry made from
// its ref: the ref's contract, `bundle: null`, and a component that loads the module's code on its
// first render, never before. A failure is that node's alone (`view-node-<id>-module-unavailable`,
// with Retry); a key whose owner is not first-party and that no ref exposes shows the same status
// without Retry. Every `ViewRuntime` the shell mounts gets this registry, and the record-actions
// provider gets the module actions a view's props name (`router/recordActions.tsx`).
//
// Retry re-reads the manifest. A node whose ref changed or left remounts: its entry's component is
// made per ref, so a new ref is a new component. With the same ref Retry reloads the page, once per
// click, since a browser keeps a failed module fetch for the document's life; the reload fires
// `beforeunload`, so the view builder's guard asks first. Nothing here reloads by itself.
import {
  type AdmittedView,
  createViewRegistry,
  type ViewComponentProps,
  type ViewRegistry,
  type ViewRegistryEntry,
} from '@kn/blocks/view-runtime';
import { Skeleton } from '@kn/ui';
import { type ComponentType, type ReactNode, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { FIRST_PARTY_OWNERS, type ModuleLoader, type ModuleRef } from '../boot/bundles.ts';
import { isolatedBlock } from '../boot/isolated/IsolatedBlock.tsx';
import type { IsolatedRef, IsolatedRefs } from '../boot/isolated/refs.ts';
import { nodeTypes, propStrings } from '../pages/viewBlocks.ts';
import { WithRecordActions } from '../router/recordActions.tsx';
import { type ModuleHost, useShell } from '../shell/context.tsx';
import { ModuleUnavailable } from './ModuleUnavailable.tsx';

/** What a module block's component gets: the runtime's props without the record form's controls. */
export type ModuleComponentProps = Omit<ViewComponentProps, 'form'>;

type ValueSchema = ViewRegistryEntry['props'];

const NO_REFS: readonly ModuleRef[] = [];
const noSubscription = (): (() => void) => () => undefined;

/** The accepted refs, re-read on each change: a component that reads them re-renders. */
export function useModuleRefs(loader: ModuleLoader | undefined): readonly ModuleRef[] {
  return useSyncExternalStore(loader?.subscribe ?? noSubscription, () => loader?.refs() ?? NO_REFS);
}

const NO_ISOLATED: readonly IsolatedRef[] = [];

/** The accepted isolated refs (kn-dev spec p4/14 C10), re-read on each change. */
export function useIsolatedRefs(refs: IsolatedRefs | undefined): readonly IsolatedRef[] {
  return useSyncExternalStore(refs?.subscribe ?? noSubscription, () => refs?.refs() ?? NO_ISOLATED);
}

/** Whether `key`'s first segment is a first-party owner (`kn`, `shell`, `core`). */
export function isFirstPartyKey(key: string): boolean {
  return FIRST_PARTY_OWNERS.has(key.split('.')[0] ?? '');
}

type BlockState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready'; readonly Component: ComponentType<ModuleComponentProps> }
  | { readonly kind: 'failed' };

/** The component of one module key under one ref: it loads the code on its first render. */
function moduleBlock(host: ModuleHost, ref: ModuleRef, key: string): ComponentType<ViewComponentProps> {
  const pinned = JSON.stringify(ref);
  // biome-ignore lint/correctness/noComponentHookFactories: one component per ref is the remount rule (C8): `blockFor` caches it, so an unchanged ref keeps it.
  function ModuleBlock({ form: _form, ...props }: ViewComponentProps): ReactNode {
    const [state, setState] = useState<BlockState>({ kind: 'loading' });
    const [retrying, setRetrying] = useState(false);
    useEffect(() => {
      let live = true;
      host.loader.loadModule(key).then(
        (value) => live && setState({ kind: 'ready', Component: value as ComponentType<ModuleComponentProps> }),
        () => live && setState({ kind: 'failed' }),
      );
      return () => {
        live = false;
      };
    }, []);
    const retry = (): void => {
      setRetrying(true);
      void host.recheck().then(() => {
        const now = host.loader.refFor(key);
        if (now !== undefined && JSON.stringify(now) === pinned) {
          host.reload();
        }
        // A changed or departed ref remounts this node through the registry.
        setRetrying(false);
      });
    };
    switch (state.kind) {
      case 'loading':
        return <Skeleton testId={`${props.testId}-module-loading`} className="h-6 w-full" />;
      case 'failed':
        return <ModuleUnavailable testId={props.testId} onRetry={retry} retrying={retrying} />;
      case 'ready':
        return <state.Component {...props} />;
    }
  }
  return ModuleBlock;
}

function Unavailable({ testId }: ViewComponentProps): ReactNode {
  return <ModuleUnavailable testId={testId} />;
}

/** Each loader's components by ref and key: an unchanged ref keeps its component, so nothing remounts. */
const BLOCKS = new WeakMap<ModuleLoader, Map<string, ComponentType<ViewComponentProps>>>();

function blockFor(host: ModuleHost, ref: ModuleRef, key: string): ComponentType<ViewComponentProps> {
  let byRef = BLOCKS.get(host.loader);
  if (byRef === undefined) {
    byRef = new Map();
    BLOCKS.set(host.loader, byRef);
  }
  const id = `${JSON.stringify(ref)}\n${key}`;
  let component = byRef.get(id);
  if (component === undefined) {
    component = moduleBlock(host, ref, key);
    byRef.set(id, component);
  }
  return component;
}

/** Each isolated store's components by ref and key, as `blockFor`. */
const FRAMES = new WeakMap<IsolatedRefs, Map<string, ComponentType<ViewComponentProps>>>();

function isolatedFor(
  host: ModuleHost,
  refs: IsolatedRefs,
  ref: IsolatedRef,
  key: string,
): ComponentType<ViewComponentProps> {
  let byRef = FRAMES.get(refs);
  if (byRef === undefined) {
    byRef = new Map();
    FRAMES.set(refs, byRef);
  }
  const id = `${JSON.stringify(ref)}\n${key}`;
  let component = byRef.get(id);
  if (component === undefined) {
    component = isolatedBlock(host, refs, ref, key);
    byRef.set(id, component);
  }
  return component;
}

interface NodeShape {
  readonly type?: unknown;
  readonly componentVersion?: unknown;
  readonly props?: unknown;
  readonly slots?: unknown;
  readonly events?: unknown;
}

/** Every component node of `type` in a tree, at any depth of any slot. */
function nodesOf(nodes: unknown, type: string, found: NodeShape[] = []): NodeShape[] {
  if (!Array.isArray(nodes)) {
    return found;
  }
  for (const node of nodes as readonly NodeShape[]) {
    if (node.type === type) {
      found.push(node);
    }
    for (const slot of Object.values((node.slots ?? {}) as Readonly<Record<string, unknown>>)) {
      nodesOf(slot, type, found);
    }
  }
  return found;
}

const namesOf = (value: unknown): string[] =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? Object.keys(value) : [];

/**
 * A key no ref exposes: an entry that admits the node as the view holds it, so the runtime renders
 * the status, not a contract error. The server validated the view (spec p2/29): such a key names a
 * module component whose install cannot run now.
 */
function unavailableEntry(key: string, nodes: unknown): ViewRegistryEntry {
  const found = nodesOf(nodes, key);
  const version = found.map((node) => node.componentVersion).find((value) => typeof value === 'string');
  const props = [...new Set(found.flatMap((node) => namesOf(node.props)))];
  return {
    key,
    version: typeof version === 'string' ? version : '1.0.0',
    props: {
      type: 'object',
      additionalProperties: false,
      properties: Object.fromEntries(props.map((name) => [name, { 'x-kn-bindable': true }])),
    } as ValueSchema,
    slots: [...new Set(found.flatMap((node) => namesOf(node.slots)))].map((name) => ({ name, multiple: true })),
    events: [...new Set(found.flatMap((node) => namesOf(node.events)))],
    bundle: null,
    Component: Unavailable,
  };
}

/**
 * `base` (the compiled table, plus a setup view's first-party blocks) with an entry for each module
 * key `nodes` names. A key `base` holds is never a module's (resolution order), and a first-party
 * key `base` lacks stays out (the runtime's unsupported placeholder).
 */
export function withModuleBlocks(base: ViewRegistry, nodes: unknown, host: ModuleHost | undefined): ViewRegistry {
  if (host === undefined) {
    return base;
  }
  const extra: ViewRegistryEntry[] = [];
  for (const key of nodeTypes(nodes)) {
    if (base.has(key) || isFirstPartyKey(key)) {
      continue;
    }
    const ref = host.loader.refFor(key);
    const expose = ref?.exposes[key];
    // Step (3) holds both kinds of ref (kn-dev spec p4/14 C10): IL6 keeps a module id in one of them.
    const isolated = ref === undefined ? host.isolated?.refFor(key) : undefined;
    const isolatedExpose = isolated?.exposes[key];
    if (host.isolated !== undefined && isolated !== undefined && isolatedExpose !== undefined) {
      extra.push({
        key,
        version: isolatedExpose.contract.version,
        props: isolatedExpose.contract.props as ValueSchema,
        slots: [],
        events: isolatedExpose.contract.events,
        bundle: null,
        Component: isolatedFor(host, host.isolated, isolated, key),
      });
    } else if (ref !== undefined && expose?.kind === 'block') {
      extra.push({
        key,
        version: expose.contract.version,
        props: expose.contract.props as ValueSchema,
        slots: expose.contract.slots,
        events: expose.contract.events,
        bundle: null,
        Component: blockFor(host, ref, key),
      });
    } else {
      extra.push(unavailableEntry(key, nodes));
    }
  }
  return extra.length === 0 ? base : new Map([...base, ...extra.map((entry) => [entry.key, entry] as const)]);
}

let compiled: ViewRegistry | null = null;
const compiledTable = (): ViewRegistry => {
  compiled ??= createViewRegistry();
  return compiled;
};

/** The registry a view's runtime gets: `base` (default the compiled table) with its module keys. */
export function useModuleRegistry(view: AdmittedView, base?: ViewRegistry): ViewRegistry {
  const { modules } = useShell();
  const refs = useModuleRefs(modules?.loader);
  const isolated = useIsolatedRefs(modules?.isolated);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `refs` and `isolated` are what a manifest re-read changes.
  return useMemo(
    () => withModuleBlocks(base ?? compiledTable(), view.definition.nodes, modules),
    [base, view, modules, refs, isolated],
  );
}

/** The module action keys among the strings a view's props hold (`kn.record-detail`'s `actions`). */
export function moduleActionKeys(view: AdmittedView): readonly string[] {
  return [...propStrings(view.definition.nodes)].filter((key) => !isFirstPartyKey(key)).sort();
}

/**
 * A view's runtime with its module keys resolved: `children` gets the registry, and the module
 * record actions its props name join the blocks provider's.
 */
export function ModuleViewBlocks({
  view,
  base,
  children,
}: {
  readonly view: AdmittedView;
  readonly base?: ViewRegistry | undefined;
  readonly children: (registry: ViewRegistry) => ReactNode;
}): ReactNode {
  const registry = useModuleRegistry(view, base);
  const keys = useMemo(() => moduleActionKeys(view), [view]);
  return (
    <WithRecordActions actions={{}} moduleKeys={keys}>
      {children(registry)}
    </WithRecordActions>
  );
}
