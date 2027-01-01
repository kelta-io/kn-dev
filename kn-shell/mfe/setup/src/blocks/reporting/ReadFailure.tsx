// A part of the Reporting page that could not be read (kn-dev spec p11/07 R24): a person who may not
// read its rows is told so in its place, and the other parts still work.
import { isApiError } from '@kn/sdk';
import { ErrorMessage, useT } from '@kn/ui';
import type { ReactNode } from 'react';

export function ReadFailure({
  error,
  denied,
  onRetry,
}: {
  readonly error: unknown;
  /** What to say when the person may not read it. */
  readonly denied: string;
  readonly onRetry: () => void;
}): ReactNode {
  const t = useT();
  if (isApiError(error) && error.status === 403) {
    return <p className="text-muted-fg text-sm">{denied}</p>;
  }
  return (
    <ErrorMessage
      title={t('core.reporting.loadFailed')}
      detail={isApiError(error) ? error.detail : null}
      onRetry={onRetry}
      retryLabel={t('ui.error.retry')}
    />
  );
}
