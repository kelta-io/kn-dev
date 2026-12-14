// `kn.setup-breadcrumb`'s home (kn-dev spec p9/13 R1): the view's `homeRoute` (the hub) when the
// manifest lists it, else the first `setup` route the manifest lists, by category (`sortOrder`,
// then name), then the route's own `sortOrder` and name; only a route the hub lists counts (it
// names a category), never one that needs a path parameter. Below the root the hub is not offered, so this is the way home there. The shell's
// own links to the hub use the same rule (`src/chrome/setupEntry.ts`; `src/**` and `mfe/**` import
// nothing of each other, B7).
import type { RouteTable } from '@kn/shell-api';

type Ordered = { readonly sortOrder: number; readonly name: string };

const byOrderThenName = (a: Ordered, b: Ordered): number =>
  a.sortOrder - b.sortOrder || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

export function setupHome(home: string, routes: Pick<RouteTable, 'rows' | 'setupCategories'>): string {
  if (home === '' || routes.rows.some((row) => row.name === home)) {
    return home;
  }
  const rank = new Map(
    [...routes.setupCategories].sort(byOrderThenName).map((category, index) => [category.name, index]),
  );
  const last = Number.MAX_SAFE_INTEGER;
  const rankOf = (category: string | null): number => (category === null ? last : (rank.get(category) ?? last));
  const first = routes.rows
    .filter((row) => row.area === 'setup' && row.setupCategory !== null && !row.path.includes(':'))
    .sort((a, b) => rankOf(a.setupCategory) - rankOf(b.setupCategory) || byOrderThenName(a, b))[0];
  return first?.name ?? home;
}
