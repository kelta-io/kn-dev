// The way into setup (kn-dev spec p9/13 R1). The setup hub `core.setup` is not offered below the
// root (its stats read root collections), so wherever the shell links to it, a hub the manifest
// does not list falls back to the first `setup` route the manifest does list: by category
// (`sortOrder`, then name), then the route's own `sortOrder` and name. Only a route the hub would
// list counts (it names a category); one that needs a path parameter cannot be opened bare. No route name but the hub's is named here:
// the fallback is generic.

/** The setup hub the user menu and the setup menu's last resort link to (spec p2/09a R4). */
export const SETUP_HUB = 'core.setup';

interface Row {
  readonly name: string;
  readonly path: string;
  readonly area: string | null;
  readonly setupCategory: string | null;
  readonly sortOrder: number;
}

interface Category {
  readonly name: string;
  readonly sortOrder: number;
}

const byOrderThenName = (a: { sortOrder: number; name: string }, b: { sortOrder: number; name: string }): number =>
  a.sortOrder - b.sortOrder || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

/**
 * The route a link to `hub` opens: `hub` when the manifest lists it, else the first offered setup
 * route by category then `sortOrder`, else null (the caller has no setup).
 */
export function setupEntry(
  rows: readonly Row[],
  categories: readonly Category[],
  hub: string = SETUP_HUB,
): string | null {
  if (rows.some((row) => row.name === hub)) {
    return hub;
  }
  const rank = new Map([...categories].sort(byOrderThenName).map((category, index) => [category.name, index]));
  const rankOf = (row: Row): number =>
    row.setupCategory === null ? Number.MAX_SAFE_INTEGER : (rank.get(row.setupCategory) ?? Number.MAX_SAFE_INTEGER);
  const offered = rows
    .filter((row) => row.area === 'setup' && row.setupCategory !== null && !row.path.includes(':'))
    .sort((a, b) => rankOf(a) - rankOf(b) || byOrderThenName(a, b));
  return offered[0]?.name ?? null;
}
