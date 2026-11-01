// The route tree from the tenant's `ui-routes` rows (spec p1/11 → Router → Build): each enabled
// row is a route `{id: name, path, lazy}` under the layout route of its `chrome`; static
// segments rank above `:param` segments (React Router's ranking); the shell's own paths come
// first and a final `*` renders the not-found page. Nothing here names a tenant's route: the
// tree is the data.
import { type ComponentType, type ReactNode, useEffect } from 'react';
import { Navigate, type RouteObject, useParams } from 'react-router';
import type { UiRouteRow } from '../boot/loads.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import { Loading, NotFound, UnknownComponent } from '../pages/status.tsx';
import { recordSetupVisit } from '../setup/shortcuts.ts';
import { useShell } from '../shell/context.tsx';
import type { RouteHandle } from './navigation.ts';
import type { PageProps } from './params.ts';
import { mayOpen, type RouteTable } from './table.ts';
import { parseTarget, resolveBindings } from './targets.ts';

export type PageComponent = ComponentType<PageProps>;
/** A page component key's loader (wrapped in `lazyWithReload`). */
export type PageLoader = () => Promise<PageComponent>;
export type PageRegistry = Readonly<Record<string, PageLoader>>;

export type Chrome = 'app' | 'setup' | 'none';

export interface BuildOptions {
  readonly registry: PageRegistry;
  /** The layout element of each `chrome` (each renders an `<Outlet />` in its `main`). */
  readonly layouts: Readonly<Record<Chrome, ReactNode>>;
  /** The root element (`ShellRoot`): providers and the route announcer. */
  readonly root: ReactNode;
  readonly error: ReactNode;
  /** A full page load of the current URL: the shell's own paths belong to boot. */
  readonly shellPath: ReactNode;
}

function chromeOf(row: UiRouteRow): Chrome {
  return row.chrome === 'setup' || row.chrome === 'none' ? row.chrome : 'app';
}

/** The row's page: access denied in place without a listed permission (C6), else its component. */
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
  const { permissions, localStorage } = useShell();
  const pathParams = useParams();
  const allowed = mayOpen(row, permissions.systemPermissions);
  useEffect(() => {
    if (allowed && row.setupCategory !== null) {
      recordSetupVisit(localStorage, row.name);
    }
  }, [allowed, row, localStorage]);
  if (!allowed) {
    return <AccessDeniedRoute />;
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
    return <AccessDeniedRoute />;
  }
  const path = routes.path(to, pathParams);
  if (path === null) {
    return <UnknownComponent componentKey={to} route={row.name} />;
  }
  return <Navigate replace to={path} />;
}

function rowRoute(row: UiRouteRow, registry: PageRegistry): RouteObject {
  const handle: RouteHandle = { row };
  const where = row.path === '/' ? { index: true as const } : { path: row.path.slice(1) };
  const target = parseTarget(row.target);
  if (target.kind === 'redirect') {
    return { id: row.name, handle, ...where, element: <RedirectPage row={row} to={target.ref} /> };
  }
  const load = target.kind === 'component' && Object.hasOwn(registry, target.ref) ? registry[target.ref] : undefined;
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
      return { element: <RowPage row={row} params={target.params} Page={Page} componentKey={target.ref} /> };
    },
  };
}

// Layout and shell route ids start with `#`: a route row's name never does.
export function buildRoutes(table: RouteTable, options: BuildOptions): RouteObject[] {
  const children: Record<Chrome, RouteObject[]> = { app: [], setup: [], none: [] };
  for (const row of table.rows) {
    children[chromeOf(row)].push(rowRoute(row, options.registry));
  }
  const notFound: RouteHandle = { notFound: true };
  children.app.push({ id: '#not-found', path: '*', handle: notFound, element: <NotFound /> });
  return [
    {
      id: '#shell',
      element: options.root,
      errorElement: options.error,
      hydrateFallbackElement: <Loading />,
      children: [
        { id: '#login', path: 'login', element: options.shellPath },
        { id: '#callback', path: 'auth/callback', element: options.shellPath },
        { id: '#chrome-app', element: options.layouts.app, children: children.app },
        { id: '#chrome-setup', element: options.layouts.setup, children: children.setup },
        { id: '#chrome-none', element: options.layouts.none, children: children.none },
      ],
    },
  ];
}
