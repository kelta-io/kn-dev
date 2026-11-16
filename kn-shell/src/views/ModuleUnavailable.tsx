// The status a module node shows when its code cannot run (kn-dev spec p4/08 C10, p4/14 C10, C12):
// `view-node-<id>-module-unavailable`, with Retry (`-module-retry`) only when a retry can help.
import { Button, useT } from '@kn/ui';
import type { ReactNode } from 'react';

export function ModuleUnavailable({
  testId,
  onRetry,
  retrying = false,
}: {
  readonly testId: string;
  readonly onRetry?: () => void;
  readonly retrying?: boolean;
}): ReactNode {
  const t = useT();
  return (
    <div
      role="status"
      data-testid={`${testId}-module-unavailable`}
      className="flex flex-wrap items-center gap-2 rounded border border-border p-2 text-sm text-muted-foreground"
    >
      <span>{t('shell.module.unavailable')}</span>
      {onRetry === undefined ? null : (
        <Button testId={`${testId}-module-retry`} size="sm" variant="secondary" disabled={retrying} onClick={onRetry}>
          {t('shell.module.retry')}
        </Button>
      )}
    </div>
  );
}
