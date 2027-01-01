/**
 * A report inside another page (kn-dev spec p11/07 R1): a session of the shared core of its own, drawn by
 * the report page's renderer. Its own chunk, loaded when the report comes near the screen (`NearReport`):
 * it holds `CoreView`, so no page that only names a report carries the view registry.
 */
import { Button, ErrorMessage, useT } from '@kn/ui';
import type { OpenTarget } from '@kn/ui-core';
import { type ReactNode, useEffect, useState } from 'react';
import { CoreView } from '../view-runtime/CoreView.tsx';

/** The reader can no longer open it: the block around it decides what that looks like. */
function Gone({ onGone }: { readonly onGone: () => void }): ReactNode {
  useEffect(onGone, [onGone]);
  return null;
}

export function EmbeddedReport({
  target,
  loading,
  onGone,
}: {
  readonly target: OpenTarget;
  readonly loading: ReactNode;
  readonly onGone: () => void;
}): ReactNode {
  const t = useT();
  const [again, setAgain] = useState(0);
  return (
    <CoreView
      // Another report, other values or a refresh is another session.
      key={`${again}:${JSON.stringify(target)}`}
      target={target}
      loading={loading}
      failed={({ code }) =>
        code === 'VIEW_NOT_FOUND' ? (
          <Gone onGone={onGone} />
        ) : (
          <ErrorMessage title={t('blocks.report.embed.failed')}>
            <Button variant="secondary" size="sm" onClick={() => setAgain((count) => count + 1)}>
              {t('blocks.view.retry')}
            </Button>
          </ErrorMessage>
        )
      }
    />
  );
}
