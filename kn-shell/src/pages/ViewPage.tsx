// The `shell.view` page (spec p2/29): a declarative view behind its gate (`realtime/viewGate.ts`).
// A generic `/app/views/:view` row gives it `name`; a `view` target gives it `name` and `target`.
// Everything the host keeps for a view lives in `ViewHost`, whose key is the tenant, the principal,
// the route, its parameters and the view: any change of those is a new host with nothing in it.
// The workspace is one sign-in session: a new sign-in loads the page.
import {
  type AdmittedView,
  createViewRegistry,
  readView,
  ViewError,
  ViewLoading,
  ViewNotFound,
  type ViewRegistry,
  type ViewRegistryEntry,
  ViewRuntime,
} from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { type ReactNode, useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { flushSync } from 'react-dom';
import { useMatches, useParams } from 'react-router';
import { useViewWatch } from '../realtime/provider.tsx';
import { recheckMs, ViewGate } from '../realtime/viewGate.ts';
import { type PageProps, text } from '../router/params.ts';
import type { ViewBlockLoader, ViewTargetProps } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import { BundleUnavailable } from './status.tsx';

const RECHECK_SETTING = 'ui.manifest.recheck-seconds';

/** Every node type of a definition's tree, at any depth of any slot. */
function nodeTypes(nodes: unknown, found: Set<string> = new Set()): Set<string> {
  if (!Array.isArray(nodes)) {
    return found;
  }
  for (const node of nodes as readonly { readonly type?: unknown; readonly slots?: unknown }[]) {
    if (typeof node.type === 'string') {
      found.add(node.type);
    }
    for (const slot of Object.values((node.slots ?? {}) as Readonly<Record<string, unknown>>)) {
      nodeTypes(slot, found);
    }
  }
  return found;
}

/** A block as its bundle exposes it: its registry entry, and the messages it brings. */
type LoadedBlock = ViewRegistryEntry & { readonly messages?: Readonly<Record<string, string>> };

type BlockLoad =
  | { readonly state: 'loading' }
  | { readonly state: 'failed' }
  | { readonly state: 'ready'; readonly registry: ViewRegistry };

/**
 * The registry of a setup view: the compiled table plus the blocks its tree names, each through the
 * bundle loader by hash (spec p2/41). A key no bundle exposes as a block stays out, so the node
 * shows the runtime's placeholder and requests nothing.
 */
function SetupViewBlocks({
  view,
  blocks,
  children,
}: {
  readonly view: AdmittedView;
  readonly blocks: ViewBlockLoader;
  readonly children: (registry: ViewRegistry) => ReactNode;
}): ReactNode {
  const { addMessages } = useShell();
  const keys = useMemo(
    () =>
      [...nodeTypes(view.definition.nodes)]
        .filter((key) => blocks.kindOf(key) === 'block')
        .sort()
        .join(' '),
    [view, blocks],
  );
  const [load, setLoad] = useState<BlockLoad>({ state: 'loading' });
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => {
    setLoad({ state: 'loading' });
    setAttempt((value) => value + 1);
  }, []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `attempt` is what Retry changes.
  useEffect(() => {
    let live = true;
    const wanted = keys === '' ? [] : keys.split(' ');
    Promise.all(wanted.map((key) => blocks.load(key) as Promise<LoadedBlock>)).then(
      (entries) => {
        if (live) {
          for (const entry of entries) {
            if (entry.messages !== undefined) {
              addMessages(entry.messages);
            }
          }
          setLoad({ state: 'ready', registry: createViewRegistry(entries) });
        }
      },
      () => {
        if (live) {
          setLoad({ state: 'failed' });
        }
      },
    );
    return () => {
      live = false;
    };
  }, [keys, blocks, addMessages, attempt]);
  switch (load.state) {
    case 'loading':
      return <ViewLoading />;
    case 'failed':
      return <BundleUnavailable onRetry={retry} />;
    case 'ready':
      return children(load.registry);
  }
}

interface ViewHostProps {
  readonly name: string;
  readonly routeParams: Readonly<Record<string, string | boolean>>;
  readonly principalKey: string;
  readonly setupRoute: boolean;
  readonly refuseSetup: boolean;
  /** Shown in place of the view when the caller has none; default the not-found page. */
  readonly notFound?: ReactNode;
  readonly blocks: ViewBlockLoader | undefined;
}

function ViewHost({
  name,
  routeParams,
  principalKey,
  setupRoute,
  refuseSetup,
  notFound,
  blocks,
}: ViewHostProps): ReactNode {
  const api = useApi();
  const watch = useViewWatch();
  const { settings } = useShell();
  // A setup view's drafts, by node id. Outside the tree, so a close does not lose them.
  const [drafts] = useState(() => new Map<string, Readonly<Record<string, unknown>>>());
  const [gate] = useState(
    () =>
      new ViewGate({
        view: name,
        read: (signal) => readView(api, name, { signal }),
        watch,
        setupRoute,
        refuseSetup,
        recheckMs: recheckMs(settings[RECHECK_SETTING]),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
        flush: flushSync,
        onDenied: () => drafts.clear(),
      }),
  );
  useEffect(() => {
    gate.start();
    return () => gate.stop();
  }, [gate]);
  const state = useSyncExternalStore(gate.subscribe, gate.snapshot);
  switch (state.kind) {
    case 'loading':
      return <ViewLoading />;
    case 'not-found':
      return notFound === undefined ? <ViewNotFound /> : notFound;
    case 'error':
      return <ViewError onRetry={gate.retry} />;
    case 'open': {
      const runtime = (registry?: ViewRegistry) => (
        <ViewRuntime
          view={state.view}
          routeParams={routeParams}
          principalKey={principalKey}
          setupRoute={state.view.area === 'setup'}
          {...(registry === undefined ? {} : { registry })}
          {...(state.view.area === 'setup'
            ? {
                drafts: {
                  read: (node: string) => drafts.get(node),
                  write: (node: string, values: Readonly<Record<string, unknown>>) => drafts.set(node, values),
                },
              }
            : {})}
        />
      );
      return state.view.area === 'setup' && blocks !== undefined ? (
        <SetupViewBlocks view={state.view} blocks={blocks}>
          {runtime}
        </SetupViewBlocks>
      ) : (
        runtime()
      );
    }
  }
}

function definedParams(params: Readonly<Record<string, string | undefined>>): Readonly<Record<string, string>> {
  return Object.fromEntries(
    Object.entries(params).filter((entry): entry is [string, string] => entry[1] !== undefined),
  );
}

function MountedView({
  name,
  params,
  setupRoute,
  refuseSetup,
  notFound,
  blocks,
}: Pick<ViewHostProps, 'name' | 'setupRoute' | 'refuseSetup' | 'notFound'> & {
  readonly params?: ViewTargetProps['params'] | undefined;
  readonly blocks?: ViewBlockLoader | undefined;
}): ReactNode {
  const { principal, workspace } = useShell();
  const pathParams = useParams();
  const routeId = useMatches().at(-1)?.id ?? '';
  const routeParams: Readonly<Record<string, string | boolean>> = { ...params, ...definedParams(pathParams) };
  const principalKey = `${workspace.slug}:${principal.userId ?? ''}`;
  return (
    <ViewHost
      key={JSON.stringify([principalKey, routeId, name, routeParams])}
      name={name}
      routeParams={routeParams}
      principalKey={principalKey}
      setupRoute={setupRoute}
      refuseSetup={refuseSetup}
      notFound={notFound}
      blocks={blocks}
    />
  );
}

export function ViewPage(props: PageProps): ReactNode {
  const name = text(props.name);
  if (name === null) {
    return <ViewNotFound />;
  }
  const target = props.target as ViewTargetProps | undefined;
  return (
    <MountedView
      name={name}
      params={target?.params}
      setupRoute={target?.setup === true}
      refuseSetup={target === undefined}
      blocks={target?.blocks}
    />
  );
}

/** A slot assignment's view (spec p2/34): a view of area `setup` opens only for a row of area `setup`. */
export function SlotView({
  name,
  area,
  notFound,
}: {
  readonly name: string;
  readonly area: string;
  readonly notFound?: ReactNode;
}): ReactNode {
  return <MountedView name={name} setupRoute={area === 'setup'} refuseSetup={area !== 'setup'} notFound={notFound} />;
}
