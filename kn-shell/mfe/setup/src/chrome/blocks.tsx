// The setup chrome's blocks (kn-dev spec p2/41 → The setup chrome). The seeded view
// `core.chrome.setup` arranges them; the setup host mounts it around the router's page. Each block
// renders one part the shell lends through `@kn/shell-api`, so the chrome looks like the app's and
// holds no route, region or label of its own: those are the view's props.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useNavigation, useRouteTable } from '@kn/shell-api';
import {
  Brand,
  ChromeSlots,
  CommandPalette,
  MenuItems,
  type MenuRegion,
  SetupOutlet,
  SkipLinks,
  UserMenu,
  useRegionItems,
} from '@kn/shell-api/setup';
import { Breadcrumb, type BreadcrumbItem, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { setupHome } from './setupHome.ts';

const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

const region = (value: unknown): MenuRegion => (value === 'app' || value === 'user' ? value : 'setup');

/** `kn.setup-frame`: the landmarks and skip links; slots `header`, `sidebar`, `main`. */
export function SetupFrame({ props, slots }: ViewComponentProps): ReactNode {
  const t = useT();
  const [showNav, setShowNav] = useState(false);
  const label = text(props.navigationLabel) ?? t('shell.setup.title');
  return (
    <div data-testid="setup-frame" data-nav-open={showNav} className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation={false} />
      <header className="sticky top-0 z-20 flex min-h-12 flex-wrap items-center gap-3 border-border border-b bg-surface px-3 py-2 sm:gap-4 sm:px-4">
        {slots.sidebar && (
          <button
            type="button"
            className="flow-nav-toggle"
            aria-label={label}
            aria-expanded={showNav}
            onClick={() => setShowNav(!showNav)}
          >
            {'☰'}
          </button>
        )}
        {slots.header}
      </header>
      <div className="flex min-w-0 flex-1">
        {slots.sidebar === undefined ? null : (
          <aside className="hidden w-56 shrink-0 border-border border-r bg-surface lg:block">
            <nav
              aria-label={label}
              className="sticky top-12 flex max-h-[calc(100vh-3rem)] flex-col gap-4 overflow-y-auto p-2"
            >
              {slots.sidebar}
            </nav>
          </aside>
        )}
        {slots.main}
      </div>
    </div>
  );
}

/** `kn.brand`: the theme's logo or the product mark, with the workspace name. */
export function SetupBrand(): ReactNode {
  return <Brand />;
}

/**
 * `kn.setup-breadcrumb`: the home route's title, then the current page's. A `homeRoute` the
 * manifest does not list falls back to the first offered setup route (kn-dev spec p9/13 R1).
 */
export function SetupBreadcrumb({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const routes = useRouteTable();
  const navigation = useNavigation();
  const home = setupHome(text(props.homeRoute) ?? '', routes);
  const row = routes.current;
  const homeTitle = text(props.homeLabel) ?? routes.get(home)?.title ?? t('shell.setup.title');
  const items: BreadcrumbItem[] =
    row === undefined || row.name === home
      ? [{ label: homeTitle }]
      : [
          ...(navigation.has(home)
            ? [{ label: homeTitle, href: navigation.href(home), onNavigate: () => navigation.navigate(home) }]
            : []),
          ...(row.name === 'core.flows.detail' && navigation.has('core.flows')
            ? [
                {
                  label: routes.get('core.flows')?.title ?? row.title ?? row.name,
                  href: navigation.href('core.flows'),
                  onNavigate: () => navigation.navigate('core.flows'),
                },
              ]
            : [{ label: row.title ?? row.name }]),
        ];
  return (
    <div className="min-w-0 flex-1 border-border border-l pl-4">
      <Breadcrumb items={items} />
    </div>
  );
}

/** `kn.shell-slot`: the slot assignments of area `setup` for one chrome slot (p2/34). */
export function SetupShellSlot({ props }: ViewComponentProps): ReactNode {
  return <ChromeSlots slot={props.slot === 'shell.overlay' ? 'shell.overlay' : 'shell.header'} area="setup" />;
}

/** `kn.user-menu`: p2/22's `user` region. */
export function SetupUserMenu(): ReactNode {
  return <UserMenu area="setup" />;
}

/** `kn.setup-menu`: one region's items, through p2/22's one renderer. */
export function SetupMenu({ props }: ViewComponentProps): ReactNode {
  const items = useRegionItems(region(props.region), 'setup');
  return <MenuItems items={items} area="setup" layout={props.layout === 'bar' ? 'bar' : 'sidebar'} />;
}

/** `kn.command-palette`: the search button and the palette over one region's items (p2/22). */
export function SetupCommandPalette({ props }: ViewComponentProps): ReactNode {
  const items = useRegionItems(region(props.region), 'setup');
  return <CommandPalette items={items} />;
}

/** `kn.outlet`: the router's page in `main`, then the `shell.overlay` rows. */
export function SetupPageOutlet(): ReactNode {
  return <SetupOutlet />;
}
