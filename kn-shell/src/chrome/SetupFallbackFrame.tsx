// The setup fallback frame (kn-dev spec p2/41 → The setup chrome, R24): what the setup host mounts
// when the chrome view `core.chrome.setup` is missing, unpublished, unparsable, cannot be read, or
// committed without exactly one outlet. It is code, so a setup screen always renders: the one frame
// (kn-dev spec p8/36) with the brand, p2/22's last-resort items, the user menu, the safe-mode link for an eligible caller,
// and the outlet. It reads no `ui-views` row.
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { Frame, FrameMenu } from './Frame.tsx';
import { regionItems } from './menus.ts';
import { Brand } from './parts.tsx';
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
    <Frame
      area="setup"
      label={t('shell.setupFrame.navigation')}
      items={items}
      testId="setup-fallback-frame"
      header={<SafeModeLink />}
      sidebar={
        <>
          <Brand />
          <FrameMenu items={items} area="setup" />
          <UserMenu area="setup" />
        </>
      }
    >
      <ChromeOutlet />
    </Frame>
  );
}
