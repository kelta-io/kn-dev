// The designer's draft (kn-dev spec p3/13 C6 g, C11, D9): the working copy of one flow's
// attributes, its undo and redo (100 steps), and its copy among the workspace's drafts of this tab
// (by flow and user), offered back after a reload; Save, Discard and sign-out clear it.
import type { BlocksEditing } from '@kn/blocks';
import type { JsonObject, Positions } from './document.ts';

type DraftStorage = NonNullable<BlocksEditing['drafts']>;

/** The attributes the designer edits (C10, C13), and the canvas positions (C5). */
export interface Draft {
  readonly attributes: JsonObject;
  readonly positions: Positions;
}

export const UNDO_DEPTH = 100;

/** The attributes a save may send (flows.v1): everything but `name` and the server's own. */
export const EDITABLE = [
  'displayName',
  'description',
  'trigger',
  'runAs',
  'inputSchema',
  'outputSchema',
  'definition',
  'stepLogging',
  'timeoutSeconds',
  'retentionDays',
] as const;

/** Canonical JSON: keys sorted, so two equal drafts compare equal whatever their key order. */
export function canonical(value: unknown): string {
  if (Array.isArray(value)) {
    return `[${value.map(canonical).join(',')}]`;
  }
  if (typeof value === 'object' && value !== null) {
    return `{${Object.keys(value)
      .sort()
      .filter((key) => (value as Record<string, unknown>)[key] !== undefined)
      .map((key) => `${JSON.stringify(key)}:${canonical((value as Record<string, unknown>)[key])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

export const sameDraft = (left: Draft, right: Draft): boolean => canonical(left) === canonical(right);

/** The attributes of `draft` that differ from `saved` (C11: one PATCH with the changed ones). */
export function changedAttributes(draft: JsonObject, saved: JsonObject): JsonObject {
  return Object.fromEntries(
    EDITABLE.filter((name) => canonical(draft[name] ?? null) !== canonical(saved[name] ?? null)).map((name) => [
      name,
      draft[name] ?? null,
    ]),
  );
}

export interface History {
  readonly past: readonly Draft[];
  readonly present: Draft;
  readonly future: readonly Draft[];
  /** The field the last change typed in: the next change in the same field joins its step. */
  readonly typing?: string | undefined;
}

export const historyOf = (present: Draft): History => ({ past: [], present, future: [] });

/**
 * A change of the draft: undoable, clears redo; an unchanged draft is not a step. Changes typed in
 * one field (`typing`, the field's key) are one step until another change comes in between.
 */
export function change(history: History, next: Draft, typing?: string): History {
  if (sameDraft(history.present, next)) {
    return history;
  }
  if (typing !== undefined && typing === history.typing) {
    return { past: history.past, present: next, future: [], typing };
  }
  return { past: [...history.past, history.present].slice(-UNDO_DEPTH), present: next, future: [], typing };
}

export function undo(history: History): History {
  const previous = history.past[history.past.length - 1];
  return previous === undefined
    ? history
    : { past: history.past.slice(0, -1), present: previous, future: [history.present, ...history.future] };
}

export function redo(history: History): History {
  const [next, ...future] = history.future;
  return next === undefined
    ? history
    : { past: [...history.past, history.present].slice(-UNDO_DEPTH), present: next, future };
}

/**
 * The name of one flow's draft for one user (D9) among the workspace's drafts of this tab
 * (`BlocksEditing.drafts`), which sign-out clears.
 */
export const draftKey = (flowId: string, user: string): string => `flow:${flowId}:${user}`;

interface Stored {
  readonly draft: Draft;
  /** The ETag of the version the draft was made from. */
  readonly etag: string | null;
}

/** Keeps the draft in the tab (C11); a storage failure is silent: the draft is still in memory. */
export function storeDraft(storage: DraftStorage | null, key: string, draft: Draft, etag: string | null): void {
  try {
    storage?.setItem(key, JSON.stringify({ draft, etag } satisfies Stored));
  } catch {
    // Quota or a blocked storage: the draft is only in memory.
  }
}

/** The stored draft, read leniently: anything malformed is no draft. */
export function readDraft(storage: DraftStorage | null, key: string): Stored | null {
  try {
    const raw = storage?.getItem(key);
    if (raw === null || raw === undefined) {
      return null;
    }
    const value: unknown = JSON.parse(raw);
    if (typeof value !== 'object' || value === null) {
      return null;
    }
    const { draft, etag } = value as { draft?: unknown; etag?: unknown };
    if (typeof draft !== 'object' || draft === null) {
      return null;
    }
    const { attributes, positions } = draft as { attributes?: unknown; positions?: unknown };
    if (typeof attributes !== 'object' || attributes === null || typeof positions !== 'object' || positions === null) {
      return null;
    }
    return {
      draft: { attributes: attributes as JsonObject, positions: positions as Positions },
      etag: typeof etag === 'string' ? etag : null,
    };
  } catch {
    return null;
  }
}

export function clearDraft(storage: DraftStorage | null, key: string): void {
  try {
    storage?.removeItem(key);
  } catch {
    // Nothing to clear.
  }
}
