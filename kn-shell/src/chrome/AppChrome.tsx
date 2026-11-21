// The end-user chrome (`chrome: app`; spec p1/11 → End-user shell, R28; spec p2/22): header with
// the mark, the workspace name, the active `app` menu, the app switcher, the command palette and
// the user menu. The active menu is the one `ui.nav.menu` names, else the first. A choice writes
// the user's own value; a user value that names no visible menu is removed.
import { useApi } from '@kn/sdk/react';
import { Button, Icon, Menu, useT } from '@kn/ui';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { useCurrentRow } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { ChromeSlots } from '../slots/slots.tsx';
import { removeOwnSetting, writeOwnSetting } from '../theme/settings.ts';
import { MenuItems, useRegionItems } from './MenuItems.tsx';
import { appChromeArea } from './menus.ts';
import { Brand, Main, SkipLinks } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const NAV_SETTING = 'ui.nav.menu';

export function AppChrome(): ReactNode {
  const t = useT();
  const api = useApi();
  const { menus, settings } = useShell();
  const stored = settings[NAV_SETTING];
  const [chosen, setChosen] = useState(typeof stored === 'string' ? stored : null);
  const rows = useMemo(() => menus.filter((row) => row.region === 'app'), [menus]);
  const active = rows.find((row) => row.name === chosen) ?? rows[0];
  // Kn-dev spec p5/10: on a `portal` row the chrome shows the portal's items.
  const area = appChromeArea(useCurrentRow()?.area);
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
    <div className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation />
      <header className="sticky top-0 z-20 flex min-h-12 flex-wrap items-center gap-x-3 gap-y-1 md:flex-nowrap border-border border-b bg-surface px-3 py-2 sm:px-4">
        <Brand />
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
                {active?.displayName}
                <Icon name="chevron-down" />
              </Button>
            }
          />
        ) : null}
        <nav
          id="main-navigation"
          aria-label={t('shell.nav.objects')}
          className="order-last min-w-0 basis-full md:order-none md:flex-1"
        >
          <MenuItems items={items} area={area} layout="bar" />
        </nav>
        <CommandPalette items={items} />
        <ChromeSlots slot="shell.header" area="app" />
        <UserMenu area={area} />
      </header>
      <Main />
      <ChromeSlots slot="shell.overlay" area="app" />
    </div>
  );
}
