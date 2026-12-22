// `shell.app-home` (spec p1/11 → Home, R28; p8/27 R1): the page a tenant's route override may still
// target. The default home is the seeded view `core.home`, which the core draws on web and Apple.
// This component draws nothing below the chrome, with one visually hidden `h1`, so a navigation
// still has a heading to move focus to and announce.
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
