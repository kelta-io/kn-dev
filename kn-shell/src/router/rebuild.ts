// The router's routes swapped in place (spec p2/33 R29). A new router would remount the whole tree,
// so the one router takes the new tree and a replace of the current URL applies it. React keeps
// what has the same element at the same place: a row whose target and chrome did not change stays
// mounted, with its inputs, focus and scroll. A changed target or chrome remounts, a renamed path
// moves the URL, and a row the caller lost falls to the `*` route.
//
// `_internalSetRoutes` is React Router's own way to do this (its HMR uses it), and it is not public
// API: `src/router/rebuild.test.tsx › rebuild_keeps_mounted_page` guards it across upgrades.
import type { createBrowserRouter, RouteObject } from 'react-router';
import type { RouteHandle } from './navigation.ts';
import type { RouteTable } from './table.ts';

type DataRouter = ReturnType<typeof createBrowserRouter>;

/** The location-state key of a replace made by a rebuild. */
const REBUILT = 'knRebuilt';

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null;

/** `true` when this location came from a rebuild, not from a navigation. */
export function isRebuilt(state: unknown): boolean {
  return isObject(state) && state[REBUILT] === true;
}

/** The URL of the current row in the new table, or the current one when it has no row there. */
function nextPath(router: DataRouter, table: RouteTable, basename: string): string {
  const { location, matches } = router.state;
  const handles = matches.map((match) => match.route.handle as RouteHandle | undefined);
  const row = handles.findLast((handle) => handle?.row !== undefined)?.row;
  const moved = row === undefined ? null : table.path(row.name, matches.at(-1)?.params);
  if (moved !== null) {
    return moved;
  }
  return inside(location.pathname, basename);
}

/**
 * Loads the `lazy` of every route of the new tree whose id is mounted now. The navigation that
 * applies the tree does not load a route it already matched, and a matched route that still has
 * `lazy` makes React Router render the root's fallback: the chrome and the page would remount.
 */
async function resolveMounted(routes: RouteObject[], mounted: ReadonlySet<string>): Promise<void> {
  for (const route of routes) {
    if (route.id !== undefined && mounted.has(route.id) && typeof route.lazy === 'function') {
      const loaded = await route.lazy();
      delete route.lazy;
      Object.assign(route, loaded);
    }
    if (route.children !== undefined) {
      await resolveMounted(route.children, mounted);
    }
  }
}

/** The path inside the basename. */
function inside(pathname: string, basename: string): string {
  const path = basename === '/' ? pathname : pathname.slice(basename.length);
  return path === '' ? '/' : path;
}

export async function swapRoutes(
  router: DataRouter,
  routes: RouteObject[],
  table: RouteTable,
  basename: string,
): Promise<void> {
  // Load what is mounted until no navigation moved the page meanwhile: the target is read only
  // after the last await, so a navigation made while this ran (a wizard opening the record it just
  // created, whose write changed the manifest) is never replaced by the page it left.
  let mounted: string | undefined;
  for (;;) {
    const ids = router.state.matches.map((match) => match.route.id);
    const key = ids.join('\n');
    if (key === mounted) break;
    mounted = key;
    await resolveMounted(routes, new Set(ids));
  }
  // A navigation still loading goes on, in the new tree: it is the user's, so it keeps its own
  // state, and the route effects still move focus and announce it.
  const pending = router.state.navigation.location;
  if (pending !== undefined) {
    router._internalSetRoutes(routes);
    await router.navigate(`${inside(pending.pathname, basename)}${pending.search}${pending.hash}`, {
      state: pending.state,
    });
    return;
  }
  const { location } = router.state;
  const path = nextPath(router, table, basename);
  const state = { ...(isObject(location.state) ? location.state : {}), [REBUILT]: true };
  router._internalSetRoutes(routes);
  await router.navigate(`${path}${location.search}`, { replace: true, state });
  // A move to the same hash skips loading, and every route of the new tree is unloaded.
  if (location.hash !== '') {
    await router.navigate(`${path}${location.search}${location.hash}`, { replace: true, state });
  }
}
