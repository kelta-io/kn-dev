// "Discard unsaved changes?" (kn-dev spec p8/36 R17, the question of p8/28 R8) before leaving a
// changed field: for another field, Add, another tab or another page.
import { AlertDialog, useT } from '@kn/ui';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { useBlocker } from 'react-router';

export interface Discard {
  /** Says whether there are changes to lose. */
  readonly setChanged: (changed: boolean) => void;
  /** Runs `leave` now, or after the user discards the changes. */
  readonly guard: (leave: () => void) => void;
  readonly dialog: ReactNode;
}

/** `description` says what is lost, a changed field by default; `onDiscard` runs when the person discards it. */
export function useDiscard(description?: string, onDiscard?: () => void): Discard {
  const t = useT();
  const changed = useRef(false);
  const [leave, setLeave] = useState<{ readonly run: () => void } | null>(null);
  const blocker = useBlocker(useCallback(() => changed.current, []));
  const setChanged = useCallback((next: boolean) => {
    changed.current = next;
  }, []);
  const guard = useCallback((run: () => void) => {
    if (changed.current) setLeave({ run });
    else run();
  }, []);
  useEffect(() => {
    const onUnload = (event: BeforeUnloadEvent): void => {
      if (changed.current) event.preventDefault();
    };
    window.addEventListener('beforeunload', onUnload);
    return () => window.removeEventListener('beforeunload', onUnload);
  }, []);
  const blocked = blocker.state === 'blocked';
  return {
    setChanged,
    guard,
    dialog: (
      <AlertDialog
        open={leave !== null || blocked}
        onOpenChange={(open) => {
          if (!open) {
            setLeave(null);
            if (blocked) blocker.reset();
          }
        }}
        title={t('blocks.unsaved.title')}
        description={description ?? t('core.field.discardDescription')}
        confirmLabel={t('blocks.unsaved.discard')}
        cancelLabel={t('blocks.unsaved.keep')}
        tone="danger"
        onConfirm={() => {
          changed.current = false;
          onDiscard?.();
          leave?.run();
          setLeave(null);
          if (blocked) blocker.proceed();
        }}
      />
    ),
  };
}
