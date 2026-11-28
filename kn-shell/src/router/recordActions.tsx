// The record actions a page adds to the blocks provider: a bundled row's own (`build.tsx`), the
// ones a setup view's props name (`pages/viewBlocks.ts`, kn-dev spec p2/41), and the module actions
// among `moduleKeys` (kn-dev spec p4/08 C10; a security path: key-to-ref resolution), so
// `kn.record-detail` finds each by its key in `useBlocks().recordActions`.
//
// Every place that renders a record detail or a bundled or slot component adds its own strings
// through `ModuleRecordActions`: a route's or slot's params, a detail's `actions`, a view's props.
//
// A module action resolves only through a ref of the tenant's manifest whose `moduleId` is its
// key's first segment and that exposes it as an `action`, never over a key the provider already
// holds (a first-party action wins). Its code loads when the page that names it renders; an action
// that fails to load is left out of the menu, and the rest of the page works.
import { type BlocksContextValue, BlocksProvider, type RecordAction, useBlocks } from '@kn/blocks';
import { type ReactNode, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import type { ModuleLoader, ModuleRef } from '../boot/bundles.ts';
import { type ModuleHost, useShell } from '../shell/context.tsx';

const NO_KEYS: readonly string[] = [];
const NO_REFS: readonly ModuleRef[] = [];
const noSubscription = (): (() => void) => () => undefined;

/** The module actions among `keys` that `held` does not already have, each loaded once its page renders. */
export function useModuleActions(
  keys: readonly string[],
  held: Readonly<Record<string, RecordAction>>,
  host: ModuleHost | undefined,
): Readonly<Record<string, RecordAction>> {
  const loader: ModuleLoader | undefined = host?.loader;
  const refs = useSyncExternalStore(loader?.subscribe ?? noSubscription, () => loader?.refs() ?? NO_REFS);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `refs` is what a manifest re-read changes.
  const wanted = useMemo(
    () =>
      loader === undefined
        ? ''
        : keys
            .filter((key) => !Object.hasOwn(held, key) && loader.refFor(key)?.exposes[key]?.kind === 'action')
            .join(' '),
    [keys, held, loader, refs],
  );
  const [loaded, setLoaded] = useState<{ readonly wanted: string; readonly actions: Record<string, RecordAction> }>({
    wanted: '',
    actions: {},
  });
  useEffect(() => {
    if (loader === undefined || wanted === '') {
      return;
    }
    let live = true;
    const names = wanted.split(' ');
    void Promise.all(
      names.map((key) =>
        loader.loadModule(key).then(
          (action) => [key, action as RecordAction] as const,
          () => null,
        ),
      ),
    ).then((results) => {
      if (live) {
        setLoaded({ wanted, actions: Object.fromEntries(results.filter((entry) => entry !== null)) });
      }
    });
    return () => {
      live = false;
    };
  }, [loader, wanted]);
  return loaded.wanted === wanted ? loaded.actions : {};
}

/**
 * `children` with `actions`, and the module actions among `moduleKeys`, added to the provider's
 * record actions; none adds no provider.
 */
export function WithRecordActions({
  actions,
  moduleKeys = NO_KEYS,
  children,
}: {
  readonly actions: Readonly<Record<string, RecordAction>>;
  readonly moduleKeys?: readonly string[];
  readonly children: ReactNode;
}): ReactNode {
  const blocks: BlocksContextValue = useBlocks();
  const { modules } = useShell();
  const held = useMemo(() => ({ ...blocks.recordActions, ...actions }), [blocks.recordActions, actions]);
  const fromModules = useModuleActions(moduleKeys, held, modules);
  if (Object.keys(actions).length === 0 && Object.keys(fromModules).length === 0) {
    return children;
  }
  return (
    <BlocksProvider
      navigation={blocks.navigation}
      permissions={blocks.permissions}
      recordActions={{ ...fromModules, ...held }}
      fallbacks={blocks.fallbacks}
      settings={blocks.settings}
      userId={blocks.userId}
      realtime={blocks.realtime}
      files={blocks.files}
    >
      {children}
    </BlocksProvider>
  );
}

/** Every string at any depth of `value`, sorted and once each: the keys a page might name as actions. */
export function actionKeysIn(value: unknown): readonly string[] {
  const found = new Set<string>();
  const walk = (item: unknown): void => {
    if (typeof item === 'string') {
      found.add(item);
    } else if (Array.isArray(item)) {
      item.forEach(walk);
    } else if (typeof item === 'object' && item !== null) {
      Object.values(item).forEach(walk);
    }
  };
  walk(value);
  return [...found].sort();
}

const NO_ACTIONS: Readonly<Record<string, RecordAction>> = {};

/**
 * `children` with the module record actions `source` names (a route's or slot's params, a record
 * detail's `actions`) added to the provider (kn-dev spec p4/08 C10).
 */
export function ModuleRecordActions({
  source,
  children,
}: {
  readonly source: unknown;
  readonly children: ReactNode;
}): ReactNode {
  const keys = actionKeysIn(source);
  const joined = keys.join(' ');
  // biome-ignore lint/correctness/useExhaustiveDependencies: `joined` is the keys' identity.
  const stable = useMemo(() => keys, [joined]);
  return (
    <WithRecordActions actions={NO_ACTIONS} moduleKeys={stable}>
      {children}
    </WithRecordActions>
  );
}
