// The one renderer of a menu's items (spec p2/22 → One renderer): links by route name, groups as
// disclosure buttons, a link's count badge (kn-dev spec p3/12 C10). The chromes keep only their
// layout. Test ids: `nav-item-<key>`, `nav-group-<key>`, `nav-count-<key>`.
import type { UiMenuItems, UiMenuItemsItem } from '@kn/sdk';
import type { MenuArea, MenuItemsProps, MenuRegion } from '@kn/shell-api/setup';
import { cn, Icon } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { externalTarget, useCurrentPage, useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { MenuCount, menuCountOf, useMenuCountSlots } from './MenuCount.tsx';
import { regionItems } from './menus.ts';
import { setupEntry } from './setupEntry.ts';

/** A region's items for the area. The `app` region takes the row `name`, else its first. */
export function useRegionItems(region: MenuRegion, area: MenuArea, name?: string | null): UiMenuItems {
  const { menus, routes, setupCategories } = useShell();
  const navigation = useShellNavigation();
  const rows = menus.filter((row) => row.region === region);
  const row = rows.find((candidate) => candidate.name === name) ?? rows[0];
  const setupRoute = setupEntry(routes.rows, setupCategories);
  return regionItems(region, row?.items, area, navigation.has, setupRoute).map((item) =>
    item.label === undefined && item.route !== undefined
      ? { ...item, label: routes.get(item.route)?.title ?? item.key }
      : item,
  );
}

const LINK = {
  bar: 'kn-app-nav-item block whitespace-nowrap rounded-md px-3 py-1.5 text-sm hover:bg-accent',
  sidebar: 'flex items-center gap-2 rounded-sm px-2.5 py-1.5 text-sm transition-colors hover:bg-muted',
} as const;

type Counted = (key: string) => boolean;

function MenuLink({
  item,
  layout,
  counted,
  onSelect,
}: {
  readonly item: UiMenuItemsItem;
  readonly layout: MenuItemsProps['layout'];
  readonly counted: Counted;
  readonly onSelect?: (() => void) | undefined;
}): ReactNode {
  const navigation = useShellNavigation();
  const { routes } = useShell();
  const page = useCurrentPage();
  const route = item.route ?? '';
  const external = externalTarget(routes, route);
  const active =
    page?.route === route && Object.entries(item.params ?? {}).every(([name, value]) => page.params[name] === value);
  const search = new URLSearchParams(item.query ?? {}).toString();
  const href = navigation.href(route, item.params);
  const count = counted(item.key) ? menuCountOf(item) : null;
  return (
    <a
      data-testid={`nav-item-${item.key}`}
      href={search === '' || external !== null ? href : `${href}?${search}`}
      {...(external?.newTab === true ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
      {...(active ? { 'aria-current': 'page' as const } : {})}
      className={cn(LINK[layout], active ? 'bg-primary/10 font-medium text-primary' : 'text-muted-fg hover:text-fg')}
      onClick={(event) => {
        onSelect?.();
        if (external === null && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
          event.preventDefault();
          navigation.navigate(route, item.params, { query: item.query });
        }
      }}
    >
      {item.icon === undefined ? null : <Icon name={item.icon} className="shrink-0" />}
      <span className="truncate">{item.label ?? item.key}</span>
      {count === null ? null : <MenuCount itemKey={item.key} count={count} />}
    </a>
  );
}

function MenuGroup({
  item,
  layout,
  counted,
  onSelect,
}: {
  readonly item: UiMenuItemsItem;
  readonly layout: MenuItemsProps['layout'];
  readonly counted: Counted;
  readonly onSelect?: (() => void) | undefined;
}): ReactNode {
  const [open, setOpen] = useState(layout === 'sidebar');
  return (
    <div className="relative">
      <button
        type="button"
        data-testid={`nav-group-${item.key}`}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className={cn(LINK[layout], 'w-full text-muted-fg hover:text-fg')}
      >
        {item.label ?? item.key}
      </button>
      {open ? (
        <ul
          className={cn(
            'flex flex-col gap-1',
            layout === 'bar' ? 'absolute z-30 min-w-48 rounded-md border border-border bg-surface p-1' : 'ml-2',
          )}
        >
          {(item.children ?? []).map((child) => (
            <li key={child.key}>
              <MenuLink item={child} layout={layout} counted={counted} onSelect={onSelect} />
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

export function MenuItems({ items, layout, onSelect }: MenuItemsProps & { onSelect?: () => void }): ReactNode {
  const list = useRef<HTMLUListElement>(null);
  const counted = useMenuCountSlots(items, list);
  // The bar wraps: a tenant with many collections would otherwise run its links under the search
  // and user menu beside it, overlapped (axe target-size; kn-dev gate p2-b10).
  return (
    <ul
      ref={list}
      data-testid={`nav-list-${layout}`}
      className={layout === 'bar' ? 'flex flex-wrap gap-1' : 'flex flex-col gap-1'}
    >
      {items.flatMap((item) => {
        if (item.children !== undefined) {
          return [
            <li key={item.key}>
              <MenuGroup item={item} layout={layout} counted={counted} onSelect={onSelect} />
            </li>,
          ];
        }
        return item.route === undefined
          ? []
          : [
              <li key={item.key}>
                <MenuLink item={item} layout={layout} counted={counted} onSelect={onSelect} />
              </li>,
            ];
      })}
    </ul>
  );
}
