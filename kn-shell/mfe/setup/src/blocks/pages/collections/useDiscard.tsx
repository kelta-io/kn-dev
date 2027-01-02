// "Discard unsaved changes?" (kn-dev spec p8/36 R17, the question of p8/28 R8) before leaving a
// changed field: for another field, Add, another tab or another page. The question is the shell's
// one (`BlocksEditing.Leaving`, p8/45 R5); `guard` has it asked for a step inside the page too.
import { useBlocks } from '@kn/blocks';
import { useT } from '@kn/ui';
import { type ReactNode, useCallback, useRef, useState } from 'react';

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
  const Leaving = useBlocks().editing?.Leaving;
  const changed = useRef(false);
  const [leave, setLeave] = useState<{ readonly run: () => void } | null>(null);
  const setChanged = useCallback((next: boolean) => {
    changed.current = next;
  }, []);
  const guard = useCallback((run: () => void) => {
    if (changed.current) setLeave({ run });
    else run();
  }, []);
  return {
    setChanged,
    guard,
    dialog:
      Leaving === undefined ? null : (
        <Leaving
          when={() => changed.current}
          description={description ?? t('core.field.discardDescription')}
          asked={leave !== null}
          onAnswer={(discard) => {
            if (discard) {
              changed.current = false;
              onDiscard?.();
              leave?.run();
            }
            setLeave(null);
          }}
        />
      ),
  };
}
