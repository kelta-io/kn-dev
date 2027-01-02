// The test ids of the parts editors share (kn-dev spec p8/45): what `@kn/blocks/design` draws of an
// edit session and of a page preview.
import type { SetupDescriptor } from './types.ts';

type Parts = NonNullable<SetupDescriptor['testIds']>['parts'];

/** Undo, redo, the kept draft's offer and the answer to a conflict. */
export const EDIT_SESSION_PARTS = [
  { id: 'kn-edit-undo', description: 'Takes back the last edit.' },
  { id: 'kn-edit-redo', description: 'Brings back the edit undone last.' },
  { id: 'kn-edit-unkept', description: 'Says that this tab keeps no draft.' },
  { id: 'kn-edit-draft', description: 'Offers the changes this tab kept.' },
  { id: 'kn-edit-draft-restore', description: 'Puts the kept changes back.' },
  { id: 'kn-edit-draft-discard', description: 'Drops the kept changes.' },
  { id: 'kn-edit-conflict', description: 'Says that somebody saved another version meanwhile.' },
  { id: 'kn-edit-conflict-theirs', description: 'Takes their version; undo brings mine back.' },
  { id: 'kn-edit-conflict-mine', description: 'Saves my changes over their version.' },
  { id: 'kn-edit-conflict-keep', description: 'Goes back to editing, with nothing saved.' },
] as const satisfies Parts;

/** The pictures of pages, whose ids start with `prefix`. */
export const pagePreviewParts = (prefix: string) =>
  [
    { id: `${prefix}-where`, description: 'Which pages are shown, of how many, or that they are being drawn.' },
    { id: `${prefix}-back`, description: 'Shows the earlier pages.' },
    { id: `${prefix}-next`, description: 'Shows the later pages.' },
    { id: `${prefix}-pages`, description: 'The pictures of the pages.' },
    { id: `${prefix}-page`, description: 'One picture.' },
    { id: `${prefix}-again`, description: 'Asks again after a failure.' },
  ] as const satisfies Parts;
