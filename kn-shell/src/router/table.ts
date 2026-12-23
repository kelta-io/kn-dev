// The tenant's route table (spec p1/11 → Router): the enabled `ui-routes` rows, ordered by
// `sortOrder`, then `name`. Pages reach each other by route name; this module turns a name and
// its parameters into a path, so no page spells one (Router → Links).
import type { UiRouteRow } from '../boot/loads.ts';
import { parseTarget } from './targets.ts';

export type RouteParams = Readonly<Record<string, string | undefined>>;

export interface RouteTable {
  /** Enabled rows, by `sortOrder`, then `name`. */
  readonly rows: readonly UiRouteRow[];
  get(name: string): UiRouteRow | undefined;
  /** The path of a route under the workspace (`/collections/x`), or null (unknown name, missing parameter). */
  path(name: string, params?: RouteParams): string | null;
}

export function byOrderThenName<T extends { readonly sortOrder: number; readonly name: string }>(a: T, b: T): number {
  return a.sortOrder - b.sortOrder || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
}

/** Fills each `:param` segment from `params`; a missing parameter gives null. Extra params are ignored. */
export function fillPath(pattern: string, params: RouteParams = {}): string | null {
  const segments = pattern.split('/').filter((segment) => segment !== '');
  const filled: string[] = [];
  for (const segment of segments) {
    if (segment.startsWith(':')) {
      const value = params[segment.slice(1)];
      if (value === undefined || value === '') {
        return null;
      }
      filled.push(encodeURIComponent(value));
    } else {
      filled.push(segment);
    }
  }
  return `/${filled.join('/')}`;
}

export function createRouteTable(rows: readonly UiRouteRow[]): RouteTable {
  const enabled = rows.filter((row) => row.enabled).sort(byOrderThenName);
  const byName = new Map(enabled.map((row) => [row.name, row]));
  return {
    rows: enabled,
    get: (name) => byName.get(name),
    path: (name, params) => {
      const row = byName.get(name);
      return row === undefined ? null : fillPath(row.path, params);
    },
  };
}

/** The app's own home, for a caller whose manifest names none (spec p1/11). */
const FALLBACK_HOME = 'core.app.home';

/** The route `name` ends at after its redirects, or null: absent, a loop, or a path with parameters. */
function landing(table: RouteTable, name: string): string | null {
  const seen = new Set<string>();
  let row = table.get(name);
  while (row !== undefined && !seen.has(row.name)) {
    seen.add(row.name);
    const target = parseTarget(row.target);
    if (target.kind !== 'redirect') {
      return table.path(row.name) === null ? null : row.name;
    }
    row = table.get(target.ref);
  }
  return null;
}

/**
 * The one route every way home opens (kn-dev spec p8/35 R3): where the manifest's `home` lands
 * after its redirects, so no link points at a redirect and the workspace root cannot redirect to
 * itself; else `core.app.home`; else null.
 */
export function homeRoute(table: RouteTable, home: string | null): string | null {
  const found = home === null ? null : landing(table, home);
  return found ?? (table.get(FALLBACK_HOME) === undefined ? null : FALLBACK_HOME);
}

/** Any-of (spec p1/11 → Router → Permission): no list, or one permission of it held as `true`. */
export function mayOpen(row: Pick<UiRouteRow, 'permissions'>, held: Readonly<Record<string, boolean>>): boolean {
  return row.permissions.length === 0 || row.permissions.some((name) => held[name] === true);
}

/** The browser href of a path under the workspace (`/{slug}` + path; the root is `/{slug}`). */
export function workspaceHref(slug: string, path: string): string {
  const root = `/${encodeURIComponent(slug)}`;
  return path === '/' ? root : `${root}${path}`;
}
