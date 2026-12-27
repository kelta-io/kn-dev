// The `bar` region (kn-dev spec p8/27 R14, R15): the rows' links, at most five in all, enabled links
// only: rows with their label in the sidebar, icon buttons in the rail and the top bar (kn-dev spec
// p8/36 R1, R4, R5). A link's `count` is its badge, read by `MenuCount` on
// its own, outside the `ui.menus.max-counts` registry so the app menu cannot crowd it out.
import type { UiMenuItemsItem } from '@kn/sdk';
import type { MenuArea } from '@kn/shell-api/setup';
import { cn, Icon, Tooltip } from '@kn/ui';
import type { ReactNode } from 'react';
import { externalTarget, useCurrentPage, useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { useFrame, useIconOnly } from './framePlace.ts';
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
  const frame = useFrame();
  const iconOnly = useIconOnly();
  if (items.length === 0 || frame?.covered === true) {
    return null;
  }
  return (
    <ul
      data-testid="bar-list"
      className={cn(
        'm-0 flex list-none p-0',
        frame?.place === 'bar' || frame === null ? 'items-center gap-1' : 'flex-col gap-0.5',
      )}
    >
      {items.map((item) => {
        const route = item.route ?? '';
        const href = navigation.href(route, item.params);
        const external = externalTarget(routes, route);
        const count = menuCountOf(item);
        const active = page?.route === route;
        const label = item.label ?? item.key;
        const link = (
          <a
            data-testid={`bar-item-${item.key}`}
            href={href}
            {...(active ? { 'aria-current': 'page' as const } : {})}
            className={cn(
              'kn-nav-item',
              iconOnly ? 'kn-nav-item-rail' : null,
              active ? 'bg-primary/8 text-primary' : 'text-muted-fg hover:text-fg',
            )}
            onClick={(event) => {
              if (external === null && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
                event.preventDefault();
                navigation.navigate(route, item.params, { query: item.query });
              }
            }}
          >
            <Icon name={item.icon ?? 'bell'} className="shrink-0" />
            <span className={iconOnly ? 'sr-only' : 'truncate'}>{label}</span>{' '}
            {count === null ? null : <MenuCount itemKey={item.key} count={count} dot={frame?.place === 'rail'} />}
          </a>
        );
        return <li key={item.key}>{iconOnly ? <Tooltip content={label}>{link}</Tooltip> : link}</li>;
      })}
    </ul>
  );
}
