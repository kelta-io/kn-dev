// The end-user chrome (`chrome: app`; spec p1/11 → End-user shell, R28; spec p2/22): header with
// the mark, the workspace name, the active `app` menu, the app switcher, the command palette and
// the user menu. The Views button shows the sum of its links' counts (kn-dev spec p3/12 C10). The
// active menu is the one `ui.nav.menu` names, else the first. A choice writes
// the user's own value; a user value that names no visible menu is removed.
import { useApi } from '@kn/sdk/react';
import { Button, Icon, Menu, Popover, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { lazy, type ReactNode, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import { homeHierarchy } from '../pages/hierarchyMode.ts';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { useCurrentRow } from '../router/navigation.ts';
import { parseTarget } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import { ChromeSlots } from '../slots/slots.tsx';
import { removeOwnSetting, writeOwnSetting } from '../theme/settings.ts';
import { MenuCountsProvider, MenuCountTotal } from './MenuCount.tsx';
import { MenuItems, useRegionItems } from './MenuItems.tsx';
import { appChromeArea } from './menus.ts';
import { Brand, Main, SkipLinks } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const HierarchyFrame = lazy(() => import('../pages/HierarchyPage.tsx').then((m) => ({ default: m.HierarchyFrame })));
const APPEARANCE = 'ui.theme.appearance';
const NAV_SETTING = 'ui.nav.menu';

export function AppChrome(): ReactNode {
  const t = useT();
  const api = useApi();
  const { menus, settings, workspace, routes } = useShell();
  const stored = settings[NAV_SETTING];
  const [chosen, setChosen] = useState(typeof stored === 'string' ? stored : null);
  const rows = useMemo(() => menus.filter((row) => row.region === 'app'), [menus]);
  const active = rows.find((row) => row.name === chosen) ?? rows[0];
  // Kn-dev spec p5/10: on a `portal` row the chrome shows the portal's items.
  const area = appChromeArea(useCurrentRow()?.area);
  const appearance = useQuery({
    queryKey: ['effective-setting', APPEARANCE],
    enabled: area === 'app' && APPEARANCE in settings,
    initialData: settings[APPEARANCE] ?? 'default',
    staleTime: Number.POSITIVE_INFINITY,
    refetchOnMount: 'always',
    refetchOnWindowFocus: 'always',
    queryFn: async ({ signal }) => {
      const response = await api.get<{ data: { attributes: { value: string } } }>(`/api/me/settings/${APPEARANCE}`, {
        signal,
      });
      return response.data.data.attributes.value;
    },
  });
  const slate = area === 'app' && appearance.data === 'slate';
  // The home route's `hierarchy: tree` keeps its hierarchy beside every app page (spec p2/22).
  const hierarchy = area === 'app' ? homeHierarchy(parseTarget(routes.get('core.app.home')?.target)) : null;
  const [showViews, setShowViews] = useState(false);
  const items = useRegionItems('app', area, active?.name);
  // A choice made in this page replaces the stored value: it is never removed as stale.
  const choiceMade = useRef(false);
  useEffect(() => {
    if (typeof stored !== 'string' || choiceMade.current) {
      return;
    }
    const names = new Set(rows.map((row) => row.name));
    if (names.has(stored)) {
      return;
    }
    removeOwnSetting(api, NAV_SETTING, (value) => typeof value !== 'string' || !names.has(value)).catch(
      () => undefined,
    );
  }, [api, stored, rows]);
  const choose = (name: string) => {
    choiceMade.current = true;
    setChosen(name);
    writeOwnSetting(api, NAV_SETTING, name).catch(() => undefined);
  };
  return (
    <div data-ui-style={slate ? 'slate' : undefined} className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation />
      <header className="kn-app-bar sticky top-0 z-20 flex min-h-12 items-center gap-1 sm:gap-3 border-border border-b bg-surface px-3 py-2 sm:px-4">
        <div className="shrink-0 max-sm:[&_a>span]:sr-only">
          <Brand />
        </div>
        {rows.length > 1 ? (
          <Menu
            items={rows.map((row) => ({
              key: row.name,
              label: row.displayName,
              testId: `menu-switcher-${row.name}`,
              onSelect: () => choose(row.name),
            }))}
            trigger={
              <Button variant="ghost" size="sm" testId="menu-switcher" aria-label={t('shell.nav.switcher')}>
                <span className="max-w-28 truncate">{active?.displayName}</span>
                <Icon name="chevron-down" />
              </Button>
            }
          />
        ) : null}
        <nav id="main-navigation" aria-label={t('shell.nav.objects')} className="kn-app-nav min-w-fit flex-1">
          {/* The links' counts are read while the popover is closed; their sum is the button's badge
              (kn-dev spec p3/12 C10, Craig 2026-11-23). */}
          <MenuCountsProvider items={items}>
            <Popover
              open={showViews}
              onOpenChange={setShowViews}
              testId="nav-views-panel"
              trigger={
                <Button size="sm" variant="ghost" testId="nav-views">
                  {t('shell.nav.views')} <MenuCountTotal testId="nav-views-count" /> <Icon name="chevron-down" />
                </Button>
              }
            >
              <div className="max-h-[60vh] min-w-48 max-w-[80vw] overflow-y-auto">
                <MenuItems items={items} area={area} layout="sidebar" onSelect={() => setShowViews(false)} />
              </div>
            </Popover>
          </MenuCountsProvider>
        </nav>
        <CommandPalette items={items} />
        <ChromeSlots slot="shell.header" area="app" />
        <UserMenu area={area} />
      </header>
      {hierarchy ? (
        <Suspense fallback={null}>
          <HierarchyFrame key={workspace.slug} collection={hierarchy.collection} title={hierarchy.title}>
            <Main />
          </HierarchyFrame>
        </Suspense>
      ) : (
        <Main />
      )}
      <ChromeSlots slot="shell.overlay" area="app" />
    </div>
  );
}
