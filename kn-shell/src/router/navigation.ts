// Navigation by route name (spec p1/11 → Router → Links): `href` and `navigate` take a route
// name and its parameters, never a path. The blocks get the same object (`BlocksNavigation`).
import type { RouteParams as BlockRouteParams, BlocksNavigation } from '@kn/blocks';
import { useMemo } from 'react';
import { useLocation, useMatches, useNavigate, useParams } from 'react-router';
import type { UiRouteRow } from '../boot/loads.ts';
import { useShell } from '../shell/context.tsx';
import { homeRoute, mayOpen, type RouteParams, type RouteTable, workspaceHref } from './table.ts';
import { parseTarget, type RouteTarget } from './targets.ts';

/** What a route of the tree carries in its `handle`. */
export interface RouteHandle {
  readonly row?: UiRouteRow;
  /** The not-found route (`*`). */
  readonly notFound?: true;
}

export interface ShellNavigation extends BlocksNavigation {
  /** `true` when the route exists (enabled) in this workspace. */
  has(route: string): boolean;
  /** As `BlocksNavigation.navigate`; `query` is added to the URL. */
  navigate(
    route: string,
    params?: BlockRouteParams,
    options?: { readonly replace?: boolean; readonly query?: Readonly<Record<string, string>> | undefined },
  ): void;
}

/**
 * The route of one record (spec p1/11 → Page components; `BlocksNavigation.recordRoute`): a
 * `view` route the caller may open whose literal `collection` parameter is that collection and
 * whose path takes `:id` (a module's or tenant's own record page, kn-dev spec p6/06 C17), else a
 * `kn.record-detail` route whose `collection` is that collection by name, else one that binds
 * `collection` from its path; among each, the current area's first.
 */
export function recordRouteFor(
  table: RouteTable,
  held: Readonly<Record<string, boolean>>,
  collection: string,
  area: string | null,
): { readonly route: string; readonly params: BlockRouteParams } | null {
  const views: UiRouteRow[] = [];
  const named: UiRouteRow[] = [];
  const bound: UiRouteRow[] = [];
  for (const row of table.rows) {
    if (!mayOpen(row, held)) {
      continue;
    }
    const target = parseTarget(row.target);
    if (target.kind === 'view') {
      if (target.params.collection === collection && /(^|\/):id(\/|$)/.test(row.path)) {
        views.push(row);
      }
      continue;
    }
    if (target.kind !== 'component' || target.ref !== 'kn.record-detail') {
      continue;
    }
    const value = target.params.collection;
    if (value === collection) {
      named.push(row);
    } else if (typeof value === 'object' && value !== null && (value as { $route?: unknown }).$route === 'collection') {
      bound.push(row);
    }
  }
  const sameAreaFirst = (rows: UiRouteRow[]): UiRouteRow[] =>
    [...rows].sort((a, b) => Number(b.area === area) - Number(a.area === area));
  const view = sameAreaFirst(views)[0];
  if (view !== undefined) {
    return { route: view.name, params: {} };
  }
  const row = sameAreaFirst(named)[0] ?? sameAreaFirst(bound)[0];
  return row === undefined ? null : { route: row.name, params: { collection } };
}

/** The `external` target of a route, or null: a link to it opens the URL directly (spec p2/33 R14). */
export function externalTarget(
  table: RouteTable,
  route: string,
): Extract<RouteTarget, { readonly kind: 'external' }> | null {
  const row = table.get(route);
  const target = row === undefined ? null : parseTarget(row.target);
  return target?.kind === 'external' ? target : null;
}

/** The current route row (the deepest match that carries one), or undefined. */
export function useCurrentRow(): UiRouteRow | undefined {
  const matches = useMatches();
  for (let i = matches.length - 1; i >= 0; i -= 1) {
    const row = (matches[i]?.handle as RouteHandle | undefined)?.row;
    if (row !== undefined) {
      return row;
    }
  }
  return undefined;
}

/** The current route and exactly its path parameters, or null off the route table. */
export function useCurrentPage(): { readonly route: string; readonly params: BlockRouteParams } | null {
  const row = useCurrentRow();
  const matched = useParams();
  return useMemo(() => {
    if (row === undefined) {
      return null;
    }
    const names = row.path.split('/').flatMap((part) => (part.startsWith(':') ? [part.slice(1)] : []));
    const params = Object.fromEntries(
      names.flatMap((name) => {
        const value = matched[name];
        return value === undefined ? [] : [[name, value]];
      }),
    );
    return { route: row.name, params };
  }, [row, matched]);
}

export function useShellNavigation(): ShellNavigation {
  const navigate = useNavigate();
  const { search: currentQuery } = useLocation();
  const { routes, workspace, permissions, navigation: pageNavigation } = useShell();
  const area = useCurrentRow()?.area ?? null;
  const page = useCurrentPage();
  return useMemo<ShellNavigation>(() => {
    const path = (route: string, params?: RouteParams): string | null =>
      typeof route === 'string' ? routes.path(route, params) : null;
    // The web host's way out (kn-dev spec ops/ui-portability R23): a tab without an opener, or a
    // full load of this page. The caller has checked the URL.
    const openExternal: BlocksNavigation['openExternal'] = ({ url, newTab, replace }) => {
      if (newTab) {
        window.open(url, '_blank', 'noopener');
      } else if (replace === true) {
        pageNavigation.replace(url);
      } else {
        pageNavigation.assign(url);
      }
    };
    return {
      has: (route) => routes.get(route) !== undefined,
      href: (route, params) => {
        const external = externalTarget(routes, route);
        if (external !== null) {
          return external.url;
        }
        const found = path(route, params);
        return found === null ? '#' : workspaceHref(workspace.slug, found);
      },
      navigate: (route, params, options) => {
        const external = externalTarget(routes, route);
        if (external !== null) {
          openExternal({ url: external.url, newTab: external.newTab, replace: true });
          return;
        }
        const found = path(route, params);
        if (found === null) {
          console.warn(`navigation: no route '${String(route)}' with these parameters`);
          return;
        }
        const search = new URLSearchParams(options?.query ?? {}).toString();
        void navigate(search === '' ? found : `${found}?${search}`, options?.replace === true ? { replace: true } : {});
      },
      // `BlocksNavigation.recordRoute` answers one record: its params carry the `id` too, so a
      // block's reference link (`FieldValue`, `RelatedList`) resolves (kn-dev spec p3/12 C12).
      recordRoute: (collection, id) => {
        const found = recordRouteFor(routes, permissions.systemPermissions, collection, area);
        return found === null ? null : { route: found.route, params: { ...found.params, id } };
      },
      openExternal,
      current: () => page,
      query: (name) => new URLSearchParams(currentQuery).get(name),
    };
  }, [navigate, routes, workspace.slug, permissions, area, page, pageNavigation, currentQuery]);
}

/** The route a link home opens (kn-dev spec p8/35 R3), or null when the caller has none. */
export function useHomeRoute(): string | null {
  const { home, routes } = useShell();
  return homeRoute(routes, home);
}

/** One route by name: its href, a way to go there, and whether it exists. */
export function useRoute(
  name: string,
  params?: RouteParams,
): { readonly href: string; readonly exists: boolean; navigate(options?: { readonly replace?: boolean }): void } {
  const navigation = useShellNavigation();
  const blockParams = params as BlockRouteParams | undefined;
  return {
    href: navigation.href(name, blockParams),
    exists: navigation.has(name),
    navigate: (options) => navigation.navigate(name, blockParams, options),
  };
}
