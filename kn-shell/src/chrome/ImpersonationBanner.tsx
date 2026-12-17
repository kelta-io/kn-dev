// The impersonation banner (kn-dev spec p10/14 R50): on every page while the caller's token is an
// impersonation. Code, not a tenant row, like safe mode's banner, so no tenant can hide it. The end
// action is the opening tab's; a tab that did not open it shows the banner without one.
import { Button, useT } from '@kn/ui';
import { type ReactNode, useSyncExternalStore } from 'react';
import { currentImpersonation, minutesLeft, subscribeImpersonation } from '../auth/impersonation.ts';
import { useShell } from '../shell/context.tsx';

/** Props: the end action, given by the tab that opened the impersonation. */
export interface ImpersonationBannerProps {
  readonly onEnd?: () => void;
  readonly now?: () => Date;
}

/** `role="status"` while `/api/me` says the caller is acted as by a staff user. */
export function ImpersonationBanner({ onEnd, now = () => new Date() }: ImpersonationBannerProps): ReactNode {
  const t = useT();
  const { principal, endImpersonation } = useShell();
  const open = useSyncExternalStore(subscribeImpersonation, currentImpersonation);
  const staff = principal.impersonation;
  if (staff === undefined) {
    return null;
  }
  // The end action is the opening tab's: only it holds the token (R50).
  const end = onEnd ?? (open === null ? undefined : () => void endImpersonation());
  const name = open?.targetName ?? principal.displayName ?? principal.email ?? '';
  return (
    <div
      data-testid="impersonation-banner"
      role="status"
      className="flex flex-wrap items-center justify-between gap-3 border-border border-b bg-muted px-4 py-2 text-fg text-sm"
    >
      <span>
        {open === null
          ? t('shell.impersonation.banner', { user: name, actor: staff.by ?? '' })
          : t('shell.impersonation.bannerTimed', {
              user: name,
              actor: staff.by ?? '',
              minutes: String(minutesLeft(open, now())),
            })}{' '}
        {staff.mode === 'read-only' ? t('shell.impersonation.readOnly') : t('shell.impersonation.readWrite')}
      </span>
      {end === undefined ? null : (
        <Button testId="impersonation-end" variant="secondary" size="sm" onClick={end}>
          {t('shell.impersonation.end')}
        </Button>
      )}
    </div>
  );
}
