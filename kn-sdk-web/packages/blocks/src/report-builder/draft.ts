// What is being written (kn-dev spec p11/04 R3, R4): the report's title, description and definition, and
// what the tab kept of a report never saved.
import type { DraftStorage } from '../context.tsx';
import { draftKey, readDraft } from '../design/session.ts';
import type { Report } from './types.ts';

/** What a save sends, and a version holds. */
export interface Written {
  readonly title: string;
  readonly description: string | null;
  readonly definition: Report;
}

/** A draft's name among the workspace's drafts of this tab; `null` for a report not saved yet. */
export const reportKey = (report: string | null, user: string): string => draftKey('report', report ?? 'new', user);

/** The report this tab kept and never saved, if any. */
export function keptNew(storage: DraftStorage | null, user: string): Written | null {
  const one = readDraft<Written>(storage, reportKey(null, user))?.changes;
  return one !== undefined &&
    typeof one.title === 'string' &&
    (one.description === null || typeof one.description === 'string') &&
    Array.isArray((one.definition as Partial<Report> | null | undefined)?.datasets)
    ? (one as Written)
    : null;
}
