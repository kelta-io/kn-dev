// The `shell.view` page (spec p2/29, kn-dev spec p2/46): a declarative view through the shared
// core. The core reads, admits, watches and re-admits the view (R37, R40); this page only opens
// its session with the route's parameters and gives it a registry. A generic `/app/views/:view`
// row gives it `name`; a `view` target gives it `name` and `target`. The session's key is the
// tenant, the principal, the route, its parameters and the view: any change of those is a new
// session with nothing in it.
import { CoreView, memoryDrafts, ViewDraftContext, ViewNotFound } from '@kn/blocks/view-runtime';
import type { ViewBlocksProps } from '@kn/shell-api/setup';
import type { TreeStore } from '@kn/ui-core';
import { createContext, type ReactNode, useContext, useEffect, useMemo, useState } from 'react';
import { useMatches, useParams, useSearchParams } from 'react-router';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { PreviewOutletContext } from '../chrome/setupOutlet.tsx';
import { useAddressWriter } from '../router/address.ts';
import { type PageProps, text } from '../router/params.ts';
import { WithRecordActions } from '../router/recordActions.tsx';
import type { ViewBlockLoader, ViewTargetProps } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import { ViewRouteSlots } from '../slots/slots.tsx';
import { withShellBlocks } from '../views/shellBlocks.tsx';
import { setupRegistry, useSetupActions } from './viewBlocks.ts';

/**
 * The view's top-level nodes as the route slots read them (spec p2/34 R19). A closed session keeps
 * the last nodes: an assigned page slot replaces the view, which closes it, and the slot must not
 * fall back to the view it replaced. A new route or view is a new host (its key).
 */
function useTopNodes(store: TreeStore | null): readonly unknown[] {
  const [nodes, setNodes] = useState<readonly unknown[]>([]);
  useEffect(() => {
    if (store === null) return;
    let last = '';
    const read = () => {
      // A page's own nodes are in the frames the core gave them (kn-dev spec p8/35 R7).
      const ids = (store.node('$root')?.slots.children ?? []).flatMap((id) =>
        id.startsWith('$page.') ? (store.node(id)?.slots.children ?? []) : [id],
      );
      const top = ids.map((id) => {
        const node = store.node(id);
        return { type: node?.key, props: node?.props ?? {} };
      });
      const json = JSON.stringify(top);
      if (json !== last) {
        last = json;
        setNodes(top);
      }
    };
    read();
    return store.subscribeAll(read);
  }, [store]);
  return nodes;
}

// Only a mounted Setup route can lend its admitted bundle loader to the draft designer.
const SetupLoader = createContext<ViewBlockLoader | null>(null);

/** The builder's preview registry (`ViewBlocks` of `@kn/shell-api/setup`): a setup draft gets the setup blocks. */
export function DraftViewBlocks({ area, base, children }: ViewBlocksProps): ReactNode {
  const blocks = useContext(SetupLoader);
  const { addMessages } = useShell();
  if (area !== 'setup' || blocks === null) {
    return children(withShellBlocks(base));
  }
  return (
    <PreviewOutletContext.Provider value={true}>
      {children(setupRegistry(blocks, addMessages))}
    </PreviewOutletContext.Provider>
  );
}

interface ViewHostProps {
  readonly name: string;
  readonly routeParams: Readonly<Record<string, string | boolean>>;
  readonly setupRoute: boolean;
  /** Shown in place of the view when the caller has none; default the not-found page. */
  readonly notFound?: ReactNode;
  readonly blocks: ViewBlockLoader | undefined;
  /** The page's own session: it has the address (kn-dev spec p8/28 R14a). */
  readonly addressed?: boolean | undefined;
  /** The view is the whole page, so the core frames it (kn-dev spec p8/35 R7); default `addressed`. */
  readonly page?: boolean | undefined;
}

/** The address's query as one string per parameter, as `URLSearchParams.get` reads it. */
export function useAddressQuery(): Readonly<Record<string, string>> {
  const [search] = useSearchParams();
  return Object.fromEntries([...search.keys()].map((name) => [name, search.get(name) ?? '']));
}

function ViewHost({ name, routeParams, setupRoute, notFound, blocks, addressed, page }: ViewHostProps): ReactNode {
  const query = useAddressQuery();
  const writeAddress = useAddressWriter();
  const { addMessages } = useShell();
  const [store, setStore] = useState<TreeStore | null>(null);
  // A setup block's draft lives with this host, so it survives the view's close (spec p2/41).
  const [drafts] = useState(memoryDrafts);
  const setup = setupRoute && blocks !== undefined;
  const registry = useMemo(
    () => (setup && blocks !== undefined ? setupRegistry(blocks, addMessages) : withShellBlocks()),
    [setup, blocks, addMessages],
  );
  const actions = useSetupActions(store, setup ? blocks : undefined);
  const nodes = useTopNodes(store);
  // `$route` reads strings; a flag such as `slots` is the shell's.
  const params = Object.fromEntries(
    Object.entries(routeParams).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
  );
  const view = (
    <CoreView
      target={addressed === true ? { view: name, params, query } : { view: name, params }}
      options={{ area: setupRoute ? 'setup' : 'app', page: page ?? addressed === true }}
      registry={registry}
      notFound={notFound}
      refused={<SafeModeLink />}
      onStore={setStore}
      onQuery={addressed === true ? writeAddress : undefined}
    />
  );
  const content = setup ? (
    <SetupLoader.Provider value={blocks ?? null}>
      <ViewDraftContext.Provider value={drafts}>
        <WithRecordActions actions={actions}>{view}</WithRecordActions>
      </ViewDraftContext.Provider>
    </SetupLoader.Provider>
  ) : (
    view
  );
  // A route that asks for slots gives them to the view's record block (spec p2/34 R19).
  return routeParams.slots === true ? <ViewRouteSlots nodes={nodes}>{content}</ViewRouteSlots> : content;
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
  notFound,
  blocks,
  addressed,
  page,
}: Pick<ViewHostProps, 'name' | 'setupRoute' | 'notFound' | 'addressed' | 'page'> & {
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
      setupRoute={setupRoute}
      notFound={notFound}
      blocks={blocks}
      addressed={addressed}
      page={page}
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
      blocks={target?.blocks}
      addressed
    />
  );
}

/** A slot assignment's view (spec p2/34): a view of area `setup` opens only for a row of area `setup`. */
export function SlotView({
  name,
  area,
  notFound,
  params,
  addressed,
  page,
}: {
  readonly addressed?: boolean;
  readonly page?: boolean;
  readonly name: string;
  readonly params?: Readonly<Record<string, string>>;
  readonly area: string;
  readonly notFound?: ReactNode;
}): ReactNode {
  return (
    <MountedView
      name={name}
      params={params}
      setupRoute={area === 'setup'}
      notFound={notFound}
      addressed={addressed}
      page={page}
    />
  );
}

/**
 * The default record page (kn-dev spec ops/ui-ledger R23): a collection without a `detail.page`
 * view of its own opens the core's `recordPage` target, which reads the collection's definition and
 * builds the page of it (one copy, the core's, for every renderer, and the page builder's start).
 * Its route's routes and record actions reach it as any record page's (the core's page
 * fallbacks). `fallback` (the standalone page) shows when the definition is not found, cannot be
 * read or the core cannot open the page.
 */
export function DefaultRecordView({
  collection,
  id,
  fallback,
}: {
  readonly collection: string;
  readonly id: string;
  readonly fallback: ReactNode;
}): ReactNode {
  const registry = useMemo(() => withShellBlocks(), []);
  const query = useAddressQuery();
  const writeAddress = useAddressWriter();
  return (
    <CoreView
      key={JSON.stringify([collection, id])}
      target={{ recordPage: { collection }, area: 'app', params: { collection, id }, query }}
      onQuery={writeAddress}
      options={{ area: 'app', page: true }}
      registry={registry}
      notFound={fallback}
      refused={<SafeModeLink />}
      failed={() => fallback}
    />
  );
}
