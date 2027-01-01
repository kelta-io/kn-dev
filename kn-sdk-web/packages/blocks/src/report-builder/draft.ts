// What is being written (kn-dev spec p11/04 R3, R4): the report's title, description and definition, its
// undo steps, and its copy in the tab, offered back after a reload.
import type { DraftStorage } from '../context.tsx';
import { commit, type EditHistory, startHistory } from '../design/history.ts';

export type { DraftStorage };

import type { Report } from './types.ts';

/** What a save sends, and a version holds. */
export interface Written {
  readonly title: string;
  readonly description: string | null;
  readonly definition: Report;
}

/** Undo's steps (R4). */
export const UNDO_STEPS = 100;

export type History = EditHistory<Written>;
export const startWriting = (written: Written): History => startHistory(written);

/** One more step; `whole` never joins what was typed just before. */
export const write = (history: History, next: Written, now: number, whole: boolean): History =>
  commit(history, next, now, whole, UNDO_STEPS);

/** JSON with its members in order, so two equal definitions compare equal however they were written. */
export function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (typeof value === 'object' && value !== null) {
    return `{${Object.entries(value)
      .filter(([, one]) => one !== undefined)
      .sort(([left], [right]) => (left < right ? -1 : 1))
      .map(([name, one]) => `${JSON.stringify(name)}:${canonical(one)}`)
      .join(',')}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

export const sameWritten = (left: Written, right: Written): boolean => canonical(left) === canonical(right);

/** What the tab keeps: what was written, and the version of the report it began from. */
export interface Kept {
  readonly written: Written;
  /** What the server had when the edit began; `null` for a report not saved yet. */
  readonly base: Written | null;
  readonly etag: string | null;
}

/** A draft's name among the workspace's drafts of this tab (`BlocksEditing.drafts`). */
export const draftKey = (report: string | null, user: string): string => `report:${report ?? 'new'}:${user}`;

/** Keeps the draft in the tab; a storage that refuses it leaves it in memory only. */
export function keepDraft(storage: DraftStorage | null, key: string, kept: Kept): void {
  try {
    storage?.setItem(key, JSON.stringify(kept));
  } catch {
    // Full or off: the draft is only in memory.
  }
}

const isWritten = (value: unknown): value is Written => {
  const one = value as Partial<Written> | null;
  return (
    typeof one === 'object' &&
    one !== null &&
    typeof one.title === 'string' &&
    (one.description === null || typeof one.description === 'string') &&
    Array.isArray((one.definition as Partial<Report> | null | undefined)?.datasets)
  );
};

/** The draft a tab kept; anything else under its key is none. */
export function readDraft(storage: DraftStorage | null, key: string): Kept | null {
  try {
    const value: unknown = JSON.parse(storage?.getItem(key) ?? 'null');
    if (typeof value !== 'object' || value === null) return null;
    const { written, base, etag } = value as Partial<Kept>;
    if (!isWritten(written) || !(base === null || isWritten(base))) return null;
    return { written, base, etag: typeof etag === 'string' ? etag : null };
  } catch {
    return null;
  }
}

export function dropDraft(storage: DraftStorage | null, key: string): void {
  try {
    storage?.removeItem(key);
  } catch {
    // Nothing to drop.
  }
}
