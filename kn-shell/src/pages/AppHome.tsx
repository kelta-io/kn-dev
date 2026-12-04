// The default end-user home (`shell.app-home`; spec p1/11 → Home, R28): nothing but the chrome.
// What a user sees on their home is the tenant's to define: retarget `core.app.home` (or
// `core.app`) to a view, and place blocks in it, such as `kn.favorites` and `kn.recent-items`
// (`src/views/`). The page keeps one visually hidden `h1`, so a navigation still has a heading to
// move focus to and announce.
import { Page, useT } from '@kn/ui';
import type { ReactNode } from 'react';

export function AppHome(): ReactNode {
  const t = useT();
  return (
    <Page testId="app-home-page">
      <h1 className="sr-only">{t('shell.home.title')}</h1>
    </Page>
  );
}
