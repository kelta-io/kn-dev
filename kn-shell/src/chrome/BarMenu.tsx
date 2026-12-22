// The `bar` region (kn-dev spec p8/27 R14, R15): the rows' links as icon buttons in the app header,
// at most five in all, enabled links only. A link's `count` is its badge, read by `MenuCount` on
// its own, outside the `ui.menus.max-counts` registry so the Views menu cannot crowd it out.
import type { UiMenuItemsItem } from '@kn/sdk';
import type { MenuArea } from '@kn/shell-api/setup';
import { cn, Icon } from '@kn/ui';
import type { ReactNode } from 'react';
import { externalTarget, useCurrentPage, useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { MenuCount, menuCountOf } from './MenuCount.tsx';
import { inArea } from './menus.ts';

/** The most links the bar draws. */
export const BAR_MAX = 5;

/** The bar's links: every `bar` row's items for `area`, links with a known route only, the first five. */
export function useBarItems(area: MenuArea): UiMenuItemsItem[] {
  const { menus, routes } = useShell();
  const navigation = useShellNavigation();
  return menus
    .filter((row) => row.region === 'bar')
    .flatMap((row) => inArea(row.items ?? [], area))
    .filter((item) => item.route !== undefined && item.children === undefined && navigation.has(item.route))
    .slice(0, BAR_MAX)
    .map((item) => ({
      ...item,
      label: item.label ?? (item.route === undefined ? undefined : routes.get(item.route)?.title) ?? item.key,
    }));
}

export function BarMenu({ area }: { readonly area: MenuArea }): ReactNode {
  const navigation = useShellNavigation();
  const { routes } = useShell();
  const page = useCurrentPage();
  const items = useBarItems(area);
  if (items.length === 0) {
    return null;
  }
  return (
    <ul data-testid="bar-list" className="m-0 flex list-none items-center gap-1 p-0">
      {items.map((item) => {
        const route = item.route ?? '';
        const href = navigation.href(route, item.params);
        const external = externalTarget(routes, route);
        const count = menuCountOf(item);
        const active = page?.route === route;
        return (
          <li key={item.key}>
            <a
              data-testid={`bar-item-${item.key}`}
              href={href}
              aria-label={item.label ?? item.key}
              {...(active ? { 'aria-current': 'page' as const } : {})}
              className={cn(
                'relative inline-flex min-h-8 min-w-8 items-center justify-center rounded-md px-2 text-sm hover:bg-accent',
                active ? 'text-primary' : 'text-muted-fg hover:text-fg',
              )}
              onClick={(event) => {
                if (external === null && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
                  event.preventDefault();
                  navigation.navigate(route, item.params, { query: item.query });
                }
              }}
            >
              <Icon name={item.icon ?? 'bell'} />
              {count === null ? null : <MenuCount itemKey={item.key} count={count} />}
            </a>
          </li>
        );
      })}
    </ul>
  );
}
