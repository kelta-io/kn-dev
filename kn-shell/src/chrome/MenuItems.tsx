// The one renderer of a menu's items (spec p2/22 → One renderer): links by route name, groups as
// disclosure buttons, a link's count badge (kn-dev spec p3/12 C10). In a frame's rail the sidebar
// layout draws icons only, and a group opens its links in a popover (kn-dev spec p8/36 R4). The
// chromes keep only their layout. Test ids: `nav-item-<key>`, `nav-group-<key>`, `nav-count-<key>`.
import type { UiMenuItems, UiMenuItemsItem } from '@kn/sdk';
import type { MenuArea, MenuItemsProps, MenuRegion } from '@kn/shell-api/setup';
import { cn, Icon, Popover, Tooltip } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { externalTarget, useCurrentPage, useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { useFrame } from './framePlace.ts';
import { useGroupOpen } from './frameState.tsx';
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
  bar: 'block whitespace-nowrap rounded-md px-3 py-1.5 text-sm hover:bg-accent',
  sidebar: 'kn-nav-item',
  rail: 'kn-nav-item kn-nav-item-rail',
} as const;

type Look = keyof typeof LINK;

/** What every entry of one list needs to know. */
interface ListContext {
  readonly look: Look;
  readonly area: MenuArea;
  readonly openGroups: 'all' | 'current';
  /** The link that leads to the current page: the page itself, else the nearest page above it. */
  readonly current: string | null;
  readonly page: string | null;
  readonly counted: (key: string) => boolean;
  readonly onSelect: () => void;
}

/** The start of an entry: its icon, or in a list with icons the space of one, so labels align. */
function Glyph({ item, look, aligned }: { item: UiMenuItemsItem; look: Look; aligned: boolean }): ReactNode {
  if (item.icon !== undefined) {
    return <Icon name={item.icon} className="shrink-0" />;
  }
  if (look === 'rail') {
    return (
      <span aria-hidden className="font-medium">
        {[...(item.label ?? item.key)][0]?.toUpperCase()}
      </span>
    );
  }
  return look === 'sidebar' && aligned ? <span aria-hidden data-nav-space className="size-4 shrink-0" /> : null;
}

function Named({ look, label, children }: { look: Look; label: string; children: ReactNode }): ReactNode {
  return look === 'rail' ? <Tooltip content={label}>{children}</Tooltip> : children;
}

function MenuLink({
  item,
  list,
  aligned,
}: {
  readonly item: UiMenuItemsItem;
  readonly list: ListContext;
  readonly aligned: boolean;
}): ReactNode {
  const { look, counted, onSelect } = list;
  const navigation = useShellNavigation();
  const { routes } = useShell();
  const page = useCurrentPage();
  const route = item.route ?? '';
  const external = externalTarget(routes, route);
  const active = page?.route === route && holdsParams(item, page.params);
  const search = new URLSearchParams(item.query ?? {}).toString();
  const href = navigation.href(route, item.params);
  const count = counted(item.key) ? menuCountOf(item) : null;
  const label = item.label ?? item.key;
  return (
    <Named look={look} label={label}>
      <a
        data-testid={`nav-item-${item.key}`}
        href={search === '' || external !== null ? href : `${href}?${search}`}
        {...(external?.newTab === true ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
        {...(active ? { 'aria-current': 'page' as const } : {})}
        className={cn(LINK[look], active ? 'bg-primary/8 font-medium text-primary' : 'text-muted-fg hover:text-fg')}
        onClick={(event) => {
          onSelect();
          if (external === null && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
            event.preventDefault();
            navigation.navigate(route, item.params, { query: item.query });
          }
        }}
      >
        <Glyph item={item} look={look} aligned={aligned} />
        <span className={look === 'rail' ? 'sr-only' : 'truncate'}>{label}</span>
        {/* The space keeps the count a word of its own in the link's name. */}{' '}
        {count === null ? null : <MenuCount itemKey={item.key} count={count} dot={look === 'rail'} />}
      </a>
    </Named>
  );
}

const holdsParams = (item: UiMenuItemsItem, params: Readonly<Record<string, string | undefined>>): boolean =>
  Object.entries(item.params ?? {}).every(([name, value]) => params[name] === value);

/** In the rail a group opens its links in a popover (kn-dev spec p8/36 R4). */
function RailGroup({ item, list }: { readonly item: UiMenuItemsItem; readonly list: ListContext }): ReactNode {
  const [open, setOpen] = useState(false);
  const label = item.label ?? item.key;
  const holds = holdsCurrent(item, list.current);
  const inside: ListContext = {
    ...list,
    look: 'sidebar',
    onSelect: () => {
      setOpen(false);
      list.onSelect();
    },
  };
  return (
    <Tooltip content={label}>
      <span className="grid">
        <Popover
          open={open}
          onOpenChange={setOpen}
          label={label}
          testId={`nav-group-panel-${item.key}`}
          trigger={
            <button
              type="button"
              data-testid={`nav-group-${item.key}`}
              className={cn(LINK.rail, holds ? 'bg-primary/8 text-primary' : 'text-muted-fg hover:text-fg')}
            >
              <Glyph item={item} look="rail" aligned={false} />
              <span className="sr-only">{label}</span>
            </button>
          }
        >
          <p className="px-2.5 pb-1 font-medium text-muted-fg text-xs">{label}</p>
          <Links items={item.children ?? []} list={inside} className="min-w-48" />
        </Popover>
      </span>
    </Tooltip>
  );
}

function MenuGroup({
  item,
  list,
  aligned,
}: {
  readonly item: UiMenuItemsItem;
  readonly list: ListContext;
  readonly aligned: boolean;
}): ReactNode {
  const { look, page, openGroups, area } = list;
  const [barOpen, setBarOpen] = useState(false);
  const [listOpen, toggleList] = useGroupOpen(
    `${area}:${item.key}`,
    openGroups,
    holdsCurrent(item, list.current),
    page,
  );
  const bar = look === 'bar';
  const open = bar ? barOpen : listOpen;
  return (
    <div className="relative">
      <button
        type="button"
        data-testid={`nav-group-${item.key}`}
        aria-expanded={open}
        onClick={() => (bar ? setBarOpen(!barOpen) : toggleList())}
        className={cn(LINK[look], 'w-full text-muted-fg hover:text-fg')}
      >
        <Glyph item={item} look={look} aligned={aligned} />
        <span className="min-w-0 flex-1 truncate text-start">{item.label ?? item.key}</span>
        <Icon name={open ? 'chevron-down' : 'chevron-right'} className="shrink-0" />
      </button>
      {open ? (
        <Links
          items={item.children ?? []}
          list={list}
          className={bar ? 'absolute z-30 min-w-48 rounded-md border border-border bg-surface p-1' : 'ps-3'}
        />
      ) : null}
    </div>
  );
}

function Links({
  items,
  list,
  className,
}: {
  readonly items: UiMenuItems;
  readonly list: ListContext;
  readonly className?: string;
}): ReactNode {
  const aligned = items.some((item) => item.icon !== undefined);
  return (
    <ul className={cn('flex flex-col gap-0.5', className)}>
      {items.map((item) => (
        <li key={item.key}>
          <MenuLink item={item} list={list} aligned={aligned} />
        </li>
      ))}
    </ul>
  );
}

const linksOf = (items: UiMenuItems): UiMenuItemsItem[] => items.flatMap((item) => item.children ?? [item]);

const holdsCurrent = (group: UiMenuItemsItem, current: string | null): boolean =>
  current !== null && (group.children ?? []).some((child) => child.key === current);

/**
 * The key of the link the current page belongs to: its own link, else the one with the longest path
 * above it (a collection's page under Collections), so its group counts as holding the page.
 */
function useCurrentLink(items: UiMenuItems): { readonly current: string | null; readonly page: string | null } {
  const page = useCurrentPage();
  const { routes } = useShell();
  if (page === null) {
    return { current: null, page: null };
  }
  const path = routes.get(page.route)?.path ?? '';
  let best: { readonly key: string; readonly length: number } | null = null;
  for (const item of linksOf(items)) {
    if (item.route === undefined || !holdsParams(item, page.params)) {
      continue;
    }
    if (item.route === page.route) {
      best = { key: item.key, length: Number.POSITIVE_INFINITY };
      break;
    }
    const above = routes.get(item.route)?.path;
    if (above !== undefined && path.startsWith(`${above}/`) && above.length > (best?.length ?? 0)) {
      best = { key: item.key, length: above.length };
    }
  }
  return { current: best?.key ?? null, page: `${page.route}?${JSON.stringify(page.params)}` };
}

export function MenuItems({ items, area, layout, openGroups = 'all' }: MenuItemsProps): ReactNode {
  const element = useRef<HTMLUListElement>(null);
  const counted = useMenuCountSlots(items, element);
  const frame = useFrame();
  const look: Look = layout === 'bar' ? 'bar' : frame?.place === 'rail' ? 'rail' : 'sidebar';
  const list: ListContext = {
    look,
    area,
    openGroups,
    ...useCurrentLink(items),
    counted,
    onSelect: () => frame?.close(),
  };
  const aligned = items.some((item) => item.icon !== undefined);
  // The bar wraps: a tenant with many collections would otherwise run its links under the search
  // and user menu beside it, overlapped (axe target-size; kn-dev gate p2-b10).
  return (
    <ul
      ref={element}
      data-testid={`nav-list-${layout}`}
      className={layout === 'bar' ? 'flex flex-wrap gap-1' : 'flex flex-col gap-0.5'}
    >
      {items.flatMap((item) => {
        if (item.children !== undefined) {
          return [
            <li key={item.key}>
              {look === 'rail' ? (
                <RailGroup item={item} list={list} />
              ) : (
                <MenuGroup item={item} list={list} aligned={aligned} />
              )}
            </li>,
          ];
        }
        return item.route === undefined
          ? []
          : [
              <li key={item.key}>
                <MenuLink item={item} list={list} aligned={aligned} />
              </li>,
            ];
      })}
    </ul>
  );
}
