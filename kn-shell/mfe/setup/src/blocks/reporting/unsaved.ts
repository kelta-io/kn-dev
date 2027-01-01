// What the person changed and has not saved (kn-dev spec p11/07 R24). It is kept beside the page, not in
// it: a saved permission makes the workspace read the page's view again, which mounts the page anew, in
// the middle of the save that caused it. Discarding clears it, and so does a reload of the tab.
import { useCallback, useEffect, useSyncExternalStore } from 'react';

export interface Unsaved {
  /** By control: a box or a switch as a boolean, a limit or the domains as typed. */
  readonly drafts: Readonly<Record<string, boolean | string>>;
  /** What was refused, at its control. */
  readonly errors: Readonly<Record<string, string>>;
  readonly busy: boolean;
  readonly saved: boolean;
}

const NOTHING: Unsaved = { drafts: {}, errors: {}, busy: false, saved: false };
const kept = new Map<string, Unsaved>();
const listeners = new Set<() => void>();

const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export function forgetUnsaved(): void {
  kept.clear();
  for (const listener of listeners) listener();
}

export type Update = (next: (current: Unsaved) => Partial<Unsaved>) => void;

/**
 * `workspace` is its slug. What one person left is never another's: acting as someone, and the end of it,
 * changes who the tab is without a reload.
 */
export function useUnsaved(workspace: string, user: string): readonly [Unsaved, Update] {
  const key = JSON.stringify([workspace, user]);
  const read = useCallback(() => kept.get(key) ?? NOTHING, [key]);
  const state = useSyncExternalStore(subscribe, read);
  const update = useCallback<Update>(
    (next) => {
      const current = read();
      kept.set(key, { ...current, ...next(current) });
      for (const listener of listeners) listener();
    },
    [key, read],
  );
  // A page opened with nothing unsaved says nothing of the last save.
  useEffect(() => {
    const { busy, drafts } = read();
    if (!busy && Object.keys(drafts).length === 0) kept.delete(key);
  }, [key, read]);
  return [state, update];
}
