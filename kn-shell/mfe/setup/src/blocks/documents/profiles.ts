// The profiles of the block tree an editor edits (kn-dev spec p8/45 R25, R26): which blocks and
// inlines a PDF template, a designed form and a mail take, which members they drop, and where the
// blocks are in the item. The contract's list is kn-protocol's `schemas/documents/profiles.json`;
// `profiles.test.ts` holds this one to it.
import { BLOCK_TYPES, INLINE_TYPES, type JsonObject, type Path } from './model.ts';

export interface BlockListPlace {
  readonly path: Path;
  /** The list's name, a message key. */
  readonly label: string;
}

export interface Profile {
  readonly name: 'document' | 'form' | 'email';
  /** The member the page, the style and the blocks are in; empty for the item itself. */
  readonly root: Path;
  /** The lists at the top, in the order they are drawn. */
  readonly lists: readonly BlockListPlace[];
  /** The list an addition goes to before another is chosen. */
  readonly main: Path;
  readonly blocks: readonly string[];
  readonly inlines: readonly string[];
  /** Blocks and inlines that may stand in `main` only: a header and a footer repeat. */
  readonly mainOnly: readonly string[];
  /** Members of a shared block or inline this profile does not have. */
  readonly drop: Readonly<Record<string, readonly string[]>>;
  readonly headingLevels: readonly number[];
  /** Whether the blocks are laid on pages with a size and margins. */
  readonly paper: boolean;
  /** What a new block or inline of its own, or of another shape than a document's, starts as. */
  readonly starts: Readonly<Record<string, JsonObject>>;
}

const region = (root: Path, name: 'header' | 'body' | 'footer'): BlockListPlace => ({
  path: [...root, name],
  label: `setup.documents.region.${name}`,
});

export const DOCUMENT_PROFILE: Profile = {
  name: 'document',
  root: [],
  lists: [region([], 'header'), region([], 'body'), region([], 'footer')],
  main: ['body'],
  blocks: BLOCK_TYPES,
  inlines: INLINE_TYPES,
  mainOnly: [],
  drop: {},
  headingLevels: [1, 2, 3],
  paper: true,
  starts: {},
};

/** A form's layout (kn-dev spec p6/18 R13, R14): nothing of a record, and the answer boxes. */
export const FORM_PROFILE: Profile = {
  name: 'form',
  root: ['layout'],
  lists: [region(['layout'], 'header'), region(['layout'], 'body'), region(['layout'], 'footer')],
  main: ['layout', 'body'],
  blocks: [
    'heading',
    'paragraph',
    'list',
    'columns',
    'grid',
    'image',
    'spacer',
    'divider',
    'pageBreak',
    'answer',
    'signature',
    'signedOn',
  ],
  inlines: ['text', 'pageNumber', 'pageCount', 'lineBreak', 'leader', 'answerMark', 'statement'],
  mainOnly: ['answer', 'signature', 'signedOn', 'answerMark', 'statement'],
  drop: { text: ['link'] },
  headingLevels: [1, 2, 3],
  paper: true,
  starts: {
    answer: { type: 'answer', field: '', height: 7, border: 'box' },
    signature: { type: 'signature', height: 15 },
    signedOn: { type: 'signedOn', height: 7 },
    answerMark: { type: 'answerMark', field: '' },
  },
};

/** A mail's body (kn-dev spec p8/45 R28): no style, no page and no loop. */
export const EMAIL_PROFILE: Profile = {
  name: 'email',
  root: ['body'],
  lists: [{ path: ['body', 'blocks'], label: 'setup.mail.blocks' }],
  main: ['body', 'blocks'],
  blocks: ['heading', 'paragraph', 'list', 'button', 'image', 'logo', 'divider', 'if'],
  inlines: ['text', 'variable', 'link', 'lineBreak'],
  mainOnly: [],
  drop: { text: ['link', 'color', 'size'], heading: ['align'], paragraph: ['align'] },
  headingLevels: [1, 2],
  paper: false,
  starts: {
    button: { type: 'button', label: '', href: '' },
    image: { type: 'image', src: '', alt: '' },
    // biome-ignore lint/suspicious/noThenProperty: `then` is the stored format's member (message-body.v1).
    if: { type: 'if', when: { variable: '' }, then: [] },
    link: { type: 'link', text: '', href: '' },
    variable: { type: 'variable', name: '' },
  },
};

/** Whether `profile`'s blocks or inlines of `type` have `member`. */
export const has = (profile: Profile, type: string, member: string): boolean =>
  !(profile.drop[type] ?? []).includes(member);

/** Whether a block or inline of `type` may stand in the list at `path`. */
export function mayStand(profile: Profile, type: string, path: Path): boolean {
  if (!profile.mainOnly.includes(type)) return true;
  return profile.main.every((key, index) => path[index] === key);
}
