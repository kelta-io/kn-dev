// The route tree from the tenant's `ui-routes` rows (spec p1/11 → Router → Build): each enabled
// row is a route `{id: name, path, lazy}` under the layout route of its `chrome`; static
// segments rank above `:param` segments (React Router's ranking); the shell's own paths come
// first and a final `*` renders the not-found page. Nothing here names a tenant's route: the
// tree is the data.
//
// A route that needs a UI bundle (spec p2/09a → Router integration) loads it on its first render:
// a chrome a bundle exposes is a layout route that loads it, and a row whose page or one of whose
// `params` keys a bundle exposes loads those first. A failed load shows `bundle-unavailable` in
// place; every other route is unaffected.
import type { RecordAction } from '@kn/blocks';
import { type ComponentType, createContext, type ReactNode, useCallback, useEffect, useState } from 'react';
import { Navigate, type RouteObject, useLocation, useParams } from 'react-router';
import type { ExposeKind } from '../boot/bundles.ts';
import type { UiRouteRow } from '../boot/loads.ts';
import { BareChromeFrame } from '../chrome/parts.tsx';
import { BundleUnavailable, Loading, NotFound, UnknownComponent } from '../pages/status.tsx';
import { useShell } from '../shell/context.tsx';
import { useManifestRecheck } from './manifest.ts';
import { type RouteHandle, useShellNavigation } from './navigation.ts';
import type { PageProps } from './params.ts';
import { isRebuilt } from './rebuild.ts';
import { WithRecordActions } from './recordActions.tsx';
import { homeRoute, mayOpen, type RouteTable } from './table.ts';
import { parseTarget, type RouteTarget, resolveBindings, VIEW_PAGE, type ViewTargetProps } from './targets.ts';

export type PageComponent = ComponentType<PageProps>;
/** A page component key's loader (wrapped in `lazyWithReload`). */
export type PageLoader = () => Promise<PageComponent>;
export type PageRegistry = Readonly<Record<string, PageLoader>>;

/** The shell's own chromes; any other `chrome` value is a bundle's, or else `app`. */
export type Chrome = 'app' | 'none';

/** The bundles' keys, as the router reads them (the loader, or a fake in tests). */
export interface BundleKeys {
  /** The kind of `key` when a bundle exposes it. */
  kindOf(key: string): ExposeKind | undefined;
  load(key: string): Promise<unknown>;
}

export const NO_BUNDLES: BundleKeys = {
  kindOf: () => undefined,
  load: (key) => Promise.reject(new Error(`no bundle exposes ${key}`)),
};

export interface BuildOptions {
  readonly registry: PageRegistry;
  readonly bundles: BundleKeys;
  /** The layout element of each shell chrome (each renders an `<Outlet />` in its `main`). */
  readonly layouts: Readonly<Record<Chrome, ReactNode>>;
  /** The root element (`ShellRoot`): providers and the route announcer. */
  readonly root: ReactNode;
  readonly error: ReactNode;
  /** A full page load of the current URL: the shell's own paths belong to boot. */
  readonly shellPath: ReactNode;
}

/** Only a setup row may name bundle code (kn-dev spec p2/41 → How admin code stays out, item 5). */
const isSetupRow = (row: UiRouteRow): boolean => row.area === 'setup';

/**
 * The layout group of a row: a shell chrome, a chrome a bundle exposes, else `app`. A row of any
 * other area than `setup` never gets a bundle's chrome, whatever a SQL edit wrote (p2/41).
 */
export function chromeOf(row: UiRouteRow, bundles: BundleKeys): string {
  const chrome = row.chrome ?? 'app';
  if (chrome === 'app' || chrome === 'none') {
    return chrome;
  }
  return isSetupRow(row) && bundles.kindOf(chrome) === 'chrome' ? chrome : 'app';
}

/** The bundles' keys, for a bundle's chrome that loads its own blocks (the setup host). */
export const BundleKeysContext = createContext<BundleKeys>(NO_BUNDLES);

/** Every string at any depth of `value`. */
function strings(value: unknown, out: string[] = []): string[] {
  if (typeof value === 'string') {
    out.push(value);
  } else if (Array.isArray(value)) {
    for (const item of value) {
      strings(item, out);
    }
  } else if (typeof value === 'object' && value !== null) {
    for (const item of Object.values(value)) {
      strings(item, out);
    }
  }
  return out;
}

/**
 * The bundle keys a row needs (spec → Router integration): its `chrome`, its `target.ref` and any
 * string at any depth of its `target.params`, each when a bundle exposes it. A row whose `area` is
 * not `setup` needs none: the shell refuses at run time what the server should already have refused
 * (kn-dev spec p2/41 → How admin code stays out, item 5).
 */
export function bundleKeysOf(row: UiRouteRow, bundles: BundleKeys): string[] {
  if (!isSetupRow(row)) {
    return [];
  }
  const target = parseTarget(row.target);
  const ref = target.kind === 'external' ? '' : target.ref;
  const candidates = [row.chrome ?? '', ref, ...(target.kind === 'component' ? strings(target.params) : [])];
  return [...new Set(candidates.filter((key) => key !== '' && bundles.kindOf(key) !== undefined))];
}

type Load<T> =
  | { readonly state: 'loading' }
  | { readonly state: 'ready'; readonly value: T }
  | { readonly state: 'failed'; readonly retry: () => void };

/** Runs `load` once per `attempt`; Retry runs it again without a reload (spec D8). */
function useLoad<T>(load: () => Promise<T>): Load<T> {
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{ readonly attempt: number; readonly value?: T; readonly failed?: true }>({
    attempt: -1,
  });
  useEffect(() => {
    let live = true;
    load().then(
      (value) => live && setResult({ attempt, value }),
      () => live && setResult({ attempt, failed: true }),
    );
    return () => {
      live = false;
    };
  }, [load, attempt]);
  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  if (result.attempt !== attempt) {
    return { state: 'loading' };
  }
  return result.failed === true ? { state: 'failed', retry } : { state: 'ready', value: result.value as T };
}

/** A chrome a bundle exposes: loads it, in the `none` chrome until it renders or fails. */
function BundleChrome({ chrome, bundles }: { readonly chrome: string; readonly bundles: BundleKeys }): ReactNode {
  const load = useCallback(async () => (await bundles.load(chrome)) as ComponentType, [bundles, chrome]);
  const loaded = useLoad(load);
  if (loaded.state === 'ready') {
    const Chrome = loaded.value;
    return (
      <BundleKeysContext.Provider value={bundles}>
        <Chrome />
      </BundleKeysContext.Provider>
    );
  }
  return (
    <BareChromeFrame>
      {loaded.state === 'loading' ? <Loading /> : <BundleUnavailable onRetry={loaded.retry} />}
    </BareChromeFrame>
  );
}

interface Loaded {
  readonly Page: PageComponent | null;
  readonly actions: Readonly<Record<string, RecordAction>>;
}

/** A row that needs a bundle: nothing loads for a row the caller may not open. */
function BundledRowPage(props: Parameters<typeof BundledRowLoad>[0]): ReactNode {
  const { permissions } = useShell();
  return mayOpen(props.row, permissions.systemPermissions) ? <BundledRowLoad {...props} /> : <NotFound />;
}

/** Loads a row's page and its actions, then renders it like `RowPage`. */
function BundledRowLoad({
  row,
  params,
  componentKey,
  loadPage,
  actionKeys,
  bundles,
}: {
  readonly row: UiRouteRow;
  readonly params: Readonly<Record<string, unknown>>;
  readonly componentKey: string;
  readonly loadPage: PageLoader | undefined;
  readonly actionKeys: readonly string[];
  readonly bundles: BundleKeys;
}): ReactNode {
  const { addMessages } = useShell();
  const load = useCallback(async (): Promise<Loaded> => {
    const [Page, ...actions] = await Promise.all([
      loadPage === undefined ? Promise.resolve(null) : loadPage(),
      ...actionKeys.map(async (key) => {
        const action = (await bundles.load(key)) as RecordAction & { readonly messages?: Record<string, string> };
        if (action.messages !== undefined) {
          addMessages(action.messages);
        }
        return [key, action] as const;
      }),
    ]);
    return { Page, actions: Object.fromEntries(actions) };
  }, [loadPage, actionKeys, bundles, addMessages]);
  const loaded = useLoad(load);
  if (loaded.state === 'loading') {
    return <Loading />;
  }
  if (loaded.state === 'failed') {
    return <BundleUnavailable onRetry={loaded.retry} />;
  }
  return (
    <WithRecordActions actions={loaded.value.actions}>
      <RowPage row={row} params={params} Page={loaded.value.Page} componentKey={componentKey} />
    </WithRecordActions>
  );
}

/**
 * The row's page, or not-found when the caller may not open it (spec p2/09a C3): the server
 * already left such rows out, so this second check covers a table that is stale.
 */
function RowPage({
  row,
  params,
  Page,
  componentKey,
}: {
  readonly row: UiRouteRow;
  readonly params: Readonly<Record<string, unknown>>;
  readonly Page: PageComponent | null;
  readonly componentKey: string;
}): ReactNode {
  const { permissions } = useShell();
  const pathParams = useParams();
  if (!mayOpen(row, permissions.systemPermissions)) {
    return <NotFound />;
  }
  if (Page === null) {
    return <UnknownComponent componentKey={componentKey} route={row.name} />;
  }
  const props = resolveBindings(params, pathParams) as PageProps;
  // Other parameters, another page: a block keeps no state from the previous collection.
  return <Page key={JSON.stringify(props)} {...props} />;
}

/** `redirect`: `Navigate replace` to the named route, carrying path parameters of the same name. */
function RedirectPage({ row, to }: { readonly row: UiRouteRow; readonly to: string }): ReactNode {
  const { permissions, routes } = useShell();
  const pathParams = useParams();
  if (!mayOpen(row, permissions.systemPermissions)) {
    return <NotFound />;
  }
  const path = routes.path(to, pathParams);
  // Absent from the caller's table: never name a route the caller may not know (spec p2/33 R31).
  if (path === null) {
    return <NotFound />;
  }
  return <Navigate replace to={path} />;
}

/**
 * `auth/home`, the fallback after sign-in (kn-dev spec p5/10 C15): opens the manifest's `home`
 * route in place of this history entry, or the not-found page when `home` is null or not in the
 * caller's table.
 */
export function HomePage(): ReactNode {
  const { home, routes } = useShell();
  const path = home === null ? null : routes.path(home);
  return path === null ? <NotFound /> : <Navigate replace to={path} />;
}

/**
 * The workspace root (kn-dev spec p8/35 R2): the caller's home in place of this history entry. The
 * `/` row's own redirect is only for a caller with no home; with no row either, not-found.
 */
function RootPage({ row, to }: { readonly row?: UiRouteRow; readonly to?: string }): ReactNode {
  const { home, routes } = useShell();
  const route = home === null ? null : homeRoute(routes, home);
  const path = route === null ? null : routes.path(route);
  if (path !== null) {
    return <Navigate replace to={path} />;
  }
  return row === undefined || to === undefined ? <UnmatchedPage /> : <RedirectPage row={row} to={to} />;
}

/** `external`: leaves the app in place of this history entry (spec p2/33 R14). */
function ExternalPage({ row, url }: { readonly row: UiRouteRow; readonly url: string }): ReactNode {
  const { permissions } = useShell();
  const { openExternal } = useShellNavigation();
  const open = mayOpen(row, permissions.systemPermissions);
  useEffect(() => {
    if (open) {
      openExternal({ url, newTab: false, replace: true });
    }
  }, [open, openExternal, url]);
  return open ? <Loading /> : <NotFound />;
}

/**
 * The `*` route: one re-read of the manifest first, since a route saved a moment ago may be behind
 * a missed event (spec p2/33 R27). A table that just changed is already current.
 */
function UnmatchedPage(): ReactNode {
  const recheck = useManifestRecheck();
  const location = useLocation();
  const [settled, setSettled] = useState<string | null>(null);
  const current = recheck === null || isRebuilt(location.state);
  useEffect(() => {
    if (current) {
      return undefined;
    }
    let live = true;
    void recheck().then(() => live && setSettled(location.key));
    return () => {
      live = false;
    };
  }, [current, recheck, location.key]);
  return current || settled === location.key ? <NotFound /> : <Loading />;
}

/** A `view` target is the page `shell.view` with the view's name: one path to the gate (spec p2/29). */
function pageTarget(row: UiRouteRow, bundles: BundleKeys): Exclude<RouteTarget, { readonly kind: 'view' }> {
  const target = parseTarget(row.target);
  if (target.kind !== 'view') {
    return target;
  }
  const setup = row.area === 'setup';
  const props: ViewTargetProps = { params: target.params, setup, ...(setup ? { blocks: bundles } : {}) };
  return { kind: 'component', ref: VIEW_PAGE, params: { name: target.ref, target: props } };
}

function rowRoute(row: UiRouteRow, registry: PageRegistry, bundles: BundleKeys): RouteObject {
  const handle: RouteHandle = { row };
  const where = row.path === '/' ? { index: true as const } : { path: row.path.slice(1) };
  const target = pageTarget(row, bundles);
  if (target.kind === 'redirect') {
    const Redirect = row.path === '/' ? RootPage : RedirectPage;
    return { id: row.name, handle, ...where, element: <Redirect row={row} to={target.ref} /> };
  }
  if (target.kind === 'external') {
    return { id: row.name, handle, ...where, element: <ExternalPage row={row} url={target.url} /> };
  }
  const bundled =
    target.kind === 'component' &&
    bundleKeysOf(row, bundles).includes(target.ref) &&
    bundles.kindOf(target.ref) === 'page';
  const load =
    target.kind !== 'component'
      ? undefined
      : bundled
        ? async () => (await bundles.load(target.ref)) as PageComponent
        : Object.hasOwn(registry, target.ref)
          ? registry[target.ref]
          : undefined;
  const actionKeys = bundleKeysOf(row, bundles).filter((key) => bundles.kindOf(key) === 'action');
  if (target.kind === 'component' && (bundled || actionKeys.length > 0)) {
    return {
      id: row.name,
      handle,
      ...where,
      element: (
        <BundledRowPage
          row={row}
          params={target.params}
          componentKey={target.ref}
          loadPage={load}
          actionKeys={actionKeys}
          bundles={bundles}
        />
      ),
    };
  }
  if (target.kind !== 'component' || load === undefined) {
    return {
      id: row.name,
      handle,
      ...where,
      element: <RowPage row={row} params={{}} Page={null} componentKey={target.ref} />,
    };
  }
  return {
    id: row.name,
    handle,
    ...where,
    lazy: async () => {
      const Page = await load();
      return {
        element: <RowPage row={row} params={target.params} Page={Page} componentKey={target.ref} />,
      };
    },
  };
}

// Layout and shell route ids start with `#`: a route row's name never does.
export function buildRoutes(table: RouteTable, options: BuildOptions): RouteObject[] {
  const children = new Map<string, RouteObject[]>([
    ['app', []],
    ['none', []],
  ]);
  for (const row of table.rows) {
    const chrome = chromeOf(row, options.bundles);
    const group = children.get(chrome) ?? [];
    group.push(rowRoute(row, options.registry, options.bundles));
    children.set(chrome, group);
  }
  const notFound: RouteHandle = { notFound: true };
  // A caller whose table has no `/` row (a portal user's) still has a home there (spec p8/35 R2).
  if (!table.rows.some((row) => row.path === '/')) {
    children.get('app')?.push({ id: '#root', index: true, handle: notFound, element: <RootPage /> });
  }
  children.get('app')?.push({ id: '#not-found', path: '*', handle: notFound, element: <UnmatchedPage /> });
  const layout = (chrome: string): ReactNode =>
    chrome === 'app' || chrome === 'none' ? (
      options.layouts[chrome]
    ) : (
      <BundleChrome chrome={chrome} bundles={options.bundles} />
    );
  return [
    {
      id: '#shell',
      element: options.root,
      errorElement: options.error,
      hydrateFallbackElement: <Loading />,
      children: [
        { id: '#login', path: 'login', element: options.shellPath },
        { id: '#callback', path: 'auth/callback', element: options.shellPath },
        { id: '#home', path: 'auth/home', element: <HomePage /> },
        ...[...children].map(([chrome, routes]) => ({
          id: `#chrome-${chrome}`,
          element: layout(chrome),
          children: routes,
        })),
      ],
    },
  ];
}
