// Undo and redo over any value a builder edits (kn-dev specs p2/35 R11, p11/04 R4). Pure.

/** The steps undo keeps, and the window that merges edits into one (kn-dev spec p8/45 R2). */
export const UNDO_DEPTH = 100;
export const COALESCE_MS = 400;

export interface EditHistory<T> {
  readonly present: T;
  readonly past: readonly T[];
  readonly future: readonly T[];
  /** When the newest step was made, for the coalescing window. */
  readonly at: number;
}

export const startHistory = <T>(present: T): EditHistory<T> => ({
  present,
  past: [],
  future: [],
  at: Number.NEGATIVE_INFINITY,
});

/**
 * Records an edit. Within the window it replaces the newest step, so a word typed is one undo. A
 * `whole` edit (a block added, moved, copied or removed) is always a step of its own: it joins no
 * edit before it, and none after joins it.
 */
export function commit<T>(
  history: EditHistory<T>,
  next: T,
  now: number,
  whole = false,
  depth = UNDO_DEPTH,
): EditHistory<T> {
  if (next === history.present) {
    return history;
  }
  if (!whole && now - history.at < COALESCE_MS) {
    return { ...history, present: next, future: [], at: now };
  }
  return {
    present: next,
    past: [...history.past, history.present].slice(-depth),
    future: [],
    at: whole ? Number.NEGATIVE_INFINITY : now,
  };
}

export function undo<T>(history: EditHistory<T>): EditHistory<T> {
  const previous = history.past.at(-1);
  return previous === undefined
    ? history
    : {
        present: previous,
        past: history.past.slice(0, -1),
        future: [history.present, ...history.future],
        at: Number.NEGATIVE_INFINITY,
      };
}

export function redo<T>(history: EditHistory<T>): EditHistory<T> {
  const [next, ...future] = history.future;
  return next === undefined
    ? history
    : { present: next, past: [...history.past, history.present], future, at: Number.NEGATIVE_INFINITY };
}
