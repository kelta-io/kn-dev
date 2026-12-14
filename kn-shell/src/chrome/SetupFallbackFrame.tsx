// The setup fallback frame (kn-dev spec p2/41 → The setup chrome, R24): what the setup host mounts
// when the chrome view `core.chrome.setup` is missing, unpublished, unparsable, cannot be read, or
// committed without exactly one outlet. It is code, so a setup screen always renders: skip links,
// the brand, p2/22's last-resort items, the user menu, the safe-mode link for an eligible caller,
// and the outlet. It reads no `ui-views` row.
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { MenuItems } from './MenuItems.tsx';
import { regionItems } from './menus.ts';
import { Brand, SkipLinks } from './parts.tsx';
import { SafeModeLink } from './safeMode.tsx';
import { setupEntry } from './setupEntry.ts';
import { ChromeOutlet } from './setupOutlet.tsx';
import { UserMenu } from './UserMenu.tsx';

export function SetupFallbackFrame(): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
  const { routes, setupCategories } = useShell();
  // The last resort only: the tenant's `setup` menu row may be what broke. Below the root the hub
  // is not offered, so it opens the first offered setup route (kn-dev spec p9/13 R1).
  const setupRoute = setupEntry(routes.rows, setupCategories);
  const items = regionItems('setup', undefined, 'setup', navigation.has, setupRoute).map((item) =>
    item.route === undefined ? item : { ...item, label: routes.get(item.route)?.title ?? item.key },
  );
  return (
    <div data-testid="setup-fallback-frame" className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation />
      <header className="sticky top-0 z-20 flex min-h-12 flex-wrap items-center gap-3 border-border border-b bg-surface px-3 py-2 sm:gap-4 sm:px-4">
        <Brand />
        <div className="min-w-0 flex-1" />
        <SafeModeLink />
        <UserMenu area="setup" />
      </header>
      <div className="flex min-w-0 flex-1">
        <nav
          id="main-navigation"
          aria-label={t('shell.setupFrame.navigation')}
          className="w-56 shrink-0 border-border border-r bg-surface p-2"
        >
          <MenuItems items={items} area="setup" layout="sidebar" />
        </nav>
        <ChromeOutlet />
      </div>
    </div>
  );
}
