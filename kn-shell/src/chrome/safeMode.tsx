// Safe mode's two pieces of chrome (kn-dev spec p2/41 → Recovery → Safe mode): the banner on every
// page while the tab is in it, and the "Open safe mode" link on not-found, `view-error` and the
// setup fallback frame for a caller the manifest calls eligible. Both are code, so a tenant whose
// rows are broken still has them.
import { Button, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useShell } from '../shell/context.tsx';

/** `role="status"` on every page while safe mode is on, with Exit. */
export function SafeModeBanner(): ReactNode {
  const t = useT();
  const { exitSafeMode } = useShell();
  return (
    <div
      data-testid="safe-mode-banner"
      role="status"
      className="flex flex-wrap items-center justify-between gap-3 border-border border-b bg-muted px-4 py-2 text-fg text-sm"
    >
      <span>{t('shell.safeMode.banner')}</span>
      <Button testId="safe-mode-exit" variant="secondary" size="sm" onClick={exitSafeMode}>
        {t('shell.safeMode.exit')}
      </Button>
    </div>
  );
}

/** Loads the current page in safe mode; nothing for an ineligible caller or a tab already in it. */
export function SafeModeLink(): ReactNode {
  const t = useT();
  const { safeMode, safeModeAvailable, enterSafeMode } = useShell();
  if (safeMode || !safeModeAvailable) {
    return null;
  }
  return (
    <Button testId="open-safe-mode" variant="link" size="sm" onClick={enterSafeMode}>
      {t('shell.safeMode.open')}
    </Button>
  );
}
