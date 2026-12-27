// The end-user chrome (`chrome: app`; spec p1/11 → End-user shell, R28; spec p2/22): the one frame
// (`Frame.tsx`, kn-dev spec p8/36) around the brand and app switcher, search, New, the active `app`
// menu, the header slot, the `bar` links and the user menu. The active menu is the one
// `ui.nav.menu` names, else the first. A choice writes the user's own value; a user value that
// names no visible menu is removed.
import { useApi } from '@kn/sdk/react';
import { Button, Icon, Menu, Tooltip, useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import type { UiMenuRow } from '../boot/loads.ts';
import { homeHierarchy } from '../pages/hierarchyMode.ts';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { useCurrentRow } from '../router/navigation.ts';
import { parseTarget } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import { ChromeSlots } from '../slots/slots.tsx';
import { removeOwnSetting, writeOwnSetting } from '../theme/settings.ts';
import { BarMenu } from './BarMenu.tsx';
import { Frame, FrameMenu } from './Frame.tsx';
import { useIconOnly } from './framePlace.ts';
import { useRegionItems } from './MenuItems.tsx';
import { appChromeArea } from './menus.ts';
import { NewMenu } from './NewMenu.tsx';
import { Brand, Main } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const HierarchyFrame = lazy(() => import('../pages/HierarchyPage.tsx').then((m) => ({ default: m.HierarchyFrame })));
const NAV_SETTING = 'ui.nav.menu';

/** The app switcher: shown with more than one `app` menu. */
function MenuSwitcher({
  rows,
  active,
  choose,
}: {
  readonly rows: readonly UiMenuRow[];
  readonly active: UiMenuRow | undefined;
  readonly choose: (name: string) => void;
}): ReactNode {
  const t = useT();
  const iconOnly = useIconOnly();
  if (rows.length < 2) {
    return null;
  }
  const name = active?.displayName ?? '';
  const button = (
    <Button
      variant="ghost"
      size="sm"
      testId="menu-switcher"
      aria-label={`${t('shell.nav.switcher')}: ${name}`}
      className={iconOnly ? 'px-0' : 'justify-between'}
    >
      {iconOnly ? <Icon name="layout-grid" /> : <span className="truncate">{name}</span>}
      {iconOnly ? null : <Icon name="chevron-down" />}
    </Button>
  );
  const menu = (
    <Menu
      align="start"
      items={rows.map((row) => ({
        key: row.name,
        label: row.displayName,
        testId: `menu-switcher-${row.name}`,
        onSelect: () => choose(row.name),
      }))}
      trigger={button}
    />
  );
  return iconOnly ? (
    <Tooltip content={name}>
      <span className="grid">{menu}</span>
    </Tooltip>
  ) : (
    menu
  );
}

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
  // The home route's `hierarchy: tree` keeps its hierarchy beside every app page (spec p2/22).
  const hierarchy = area === 'app' ? homeHierarchy(parseTarget(routes.get('core.app.home')?.target)) : null;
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
    <>
      <Frame
        area={area}
        label={t('shell.nav.objects')}
        items={items}
        testId="app-frame"
        sidebar={
          <>
            <Brand />
            <MenuSwitcher rows={rows} active={active} choose={choose} />
            <CommandPalette items={items} />
            {area === 'app' ? <NewMenu /> : null}
            <FrameMenu items={items} area={area} />
            <ChromeSlots slot="shell.header" area="app" />
            <BarMenu area={area} />
            <UserMenu area={area} />
          </>
        }
      >
        {hierarchy ? (
          <Suspense fallback={null}>
            <HierarchyFrame key={workspace.slug} tree={hierarchy}>
              <Main />
            </HierarchyFrame>
          </Suspense>
        ) : (
          <Main />
        )}
      </Frame>
      <ChromeSlots slot="shell.overlay" area="app" />
    </>
  );
}
