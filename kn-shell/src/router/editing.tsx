// What a page that is edited as a whole gets from the shell (kn-dev spec p11/04 R4): drafts kept in the
// tab, which sign-out clears, and the question before they are left behind.
import type { BlocksEditing, LeavingProps } from '@kn/blocks';
import { AlertDialog, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import { useBlocker } from 'react-router';
import { draftPrefix, readKey, removeKey } from '../auth/keys.ts';

function Leaving({ when, description, asked: waiting = false, onAnswer }: LeavingProps): ReactNode {
  const t = useT();
  const asked = useRef(when);
  asked.current = when;
  const blocker = useBlocker(({ currentLocation, nextLocation }) =>
    currentLocation.pathname === nextLocation.pathname ? false : asked.current(),
  );
  useEffect(() => {
    const onUnload = (event: BeforeUnloadEvent): void => {
      if (asked.current()) event.preventDefault();
    };
    window.addEventListener('beforeunload', onUnload);
    return () => window.removeEventListener('beforeunload', onUnload);
  }, []);
  return (
    <AlertDialog
      testId="kn-unsaved"
      open={waiting || blocker.state === 'blocked'}
      onOpenChange={(open) => {
        if (open) return;
        onAnswer?.(false);
        blocker.reset?.();
      }}
      title={t('blocks.unsaved.title')}
      description={description ?? t('blocks.unsaved.leaving')}
      confirmLabel={t('blocks.unsaved.discard')}
      cancelLabel={t('blocks.unsaved.keep')}
      tone="danger"
      onConfirm={() => {
        onAnswer?.(true);
        blocker.proceed?.();
      }}
    />
  );
}

/** `storage` is the tab's; `timeZone` is the one the person reads dates in. */
export function shellEditing(slug: string, storage: Storage, timeZone?: string): BlocksEditing {
  const name = (key: string): string => `${draftPrefix(slug)}${key}`;
  return {
    drafts: {
      getItem: (key) => readKey(storage, name(key)),
      // A refusal is the writer's to see: it may keep the draft in memory.
      setItem: (key, value) => storage.setItem(name(key), value),
      removeItem: (key) => removeKey(storage, name(key)),
    },
    Leaving,
    ...(timeZone === undefined ? {} : { timeZone }),
  };
}
