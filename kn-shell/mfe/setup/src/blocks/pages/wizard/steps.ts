// The collection wizard's rules (spec p1/11 → Collection wizard, R18, C9): the name derived from
// the display name, each step's client checks, the display-field choice, the one `collection-definitions` body
// (spec 07 C20) and where a refused definition's errors go.
import type { ApiError } from '@kn/sdk';
import {
  autoNumberOf,
  conditionOf,
  displayFor,
  type FieldDraft,
  type FieldTypes,
  formulaOf,
  isDerivedType,
  isReferenceType,
  isTextType,
  picklistOf,
} from '../../../core/fields.ts';

export interface Basics {
  readonly displayName: string;
  readonly name: string;
  /** The name was typed: it no longer follows the display name. */
  readonly nameEdited: boolean;
  readonly description: string;
  readonly active: boolean;
  /** What the collection's record pages take (kn-dev spec p8/25 R9); a new one takes notes and tasks. */
  readonly composer?: readonly ComposerType[];
  /** Offer the collection in the app header's New menu (kn-dev spec p8/27 R10). */
  readonly inNewMenu?: boolean;
}

export type ComposerType = 'note' | 'task';
export const COMPOSER_TYPES: readonly ComposerType[] = ['note', 'task'];

export const EMPTY_BASICS: Basics = {
  displayName: '',
  name: '',
  nameEdited: false,
  description: '',
  active: true,
  composer: COMPOSER_TYPES,
  inNewMenu: true,
};

/** Spec 07: a collection's API name. */
export const COLLECTION_NAME_PATTERN = /^[a-z][a-z0-9_-]*$/;
export const COLLECTION_NAME_MAX = 63;

/** The name a display name suggests: lower case, spaces to `_`, other characters dropped. */
export function deriveName(displayName: string): string {
  return displayName
    .trim()
    .toLowerCase()
    .replace(/\s+/g, '_')
    .replace(/[^a-z0-9_-]/g, '')
    .replace(/^[^a-z]+/, '')
    .slice(0, COLLECTION_NAME_MAX);
}

/** Message keys of the basics step's client checks, by input. */
export function checkBasics(basics: Basics): Partial<Record<'displayName' | 'name', string>> {
  const errors: Partial<Record<'displayName' | 'name', string>> = {};
  if (basics.displayName.trim() === '') {
    errors.displayName = 'core.wizard.error.required';
  }
  if (basics.name === '') {
    errors.name = 'core.wizard.error.required';
  } else if (basics.name.length > COLLECTION_NAME_MAX || !COLLECTION_NAME_PATTERN.test(basics.name)) {
    errors.name = 'core.wizard.error.namePattern';
  }
  return errors;
}

/** The fields a display field may be: the text fields, in the order they were added. */
export function displayFieldOptions(fields: readonly FieldDraft[], types: FieldTypes | undefined): FieldDraft[] {
  return fields.filter((field) => isTextType(types, field.type));
}

/**
 * The display field: the chosen one while it is still a text field, else the first required text
 * field, else the first text field, else none (`''`: the record id is the display value).
 */
export function displayFieldOf(
  chosen: string | null,
  fields: readonly FieldDraft[],
  types: FieldTypes | undefined,
): string {
  const options = displayFieldOptions(fields, types);
  if (chosen !== null && options.some((field) => field.name === chosen)) {
    return chosen;
  }
  return (options.find((field) => field.required) ?? options[0])?.name ?? '';
}

/** `POST /api/collection-definitions` (spec 07 C20, p2/40). */
export function defineBody(
  basics: Basics,
  fields: readonly FieldDraft[],
  displayField: string,
  types: FieldTypes | undefined,
): unknown {
  const description = basics.description.trim();
  return {
    data: {
      type: 'collection-definitions',
      attributes: {
        name: basics.name,
        displayName: basics.displayName.trim(),
        ...(description === '' ? {} : { description }),
        active: basics.active,
        composer: basics.composer ?? COMPOSER_TYPES,
        inNewMenu: basics.inNewMenu ?? true,
        ...(displayField === '' ? {} : { displayField }),
        fields: fields.map((field) => ({
          name: field.name,
          displayName: field.displayName.trim(),
          type: field.type,
          ...(picklistOf(field, types) === undefined ? {} : { picklist: picklistOf(field, types) }),
          required: isDerivedType(types, field.type) ? false : field.required,
          ...(formulaOf(field, types) === undefined ? {} : { formula: formulaOf(field, types) }),
          ...(autoNumberOf(field) === undefined ? {} : { autoNumber: autoNumberOf(field) }),
          ...(conditionOf(field, types) === undefined ? {} : { applicableWhen: conditionOf(field, types) }),
          ...(displayFor(field, types) === undefined ? {} : { display: displayFor(field, types) }),
          ...(isReferenceType(types, field.type) ? { reference: { collection: field.referenceTarget } } : {}),
        })),
      },
    },
  };
}

export interface DefineErrors {
  /** `/data/attributes/<key>` → messages, for the basics step. */
  readonly basics: Readonly<Record<string, string>>;
  /** `/data/attributes/fields/<i>/…` → the row's messages. */
  readonly rows: Readonly<Record<number, string>>;
  /** Everything else, shown on the basics step. */
  readonly summary: readonly string[];
}

export const NO_DEFINE_ERRORS: DefineErrors = { basics: {}, rows: {}, summary: [] };

const ATTRIBUTES = '/data/attributes/';
const FIELD_ROW = /^\/data\/attributes\/fields\/(\d+)(\/|$)/;
const BASICS_KEYS = new Set(['name', 'displayName', 'description', 'active', 'composer', 'inNewMenu']);

const join = (current: string | undefined, message: string): string =>
  current === undefined ? message : `${current} ${message}`;

/** Where each error of a refused definition goes (spec: basics, field row `i`, or the summary). */
export function defineErrors(error: ApiError, fallback: string): DefineErrors {
  const basics: Record<string, string> = {};
  const rows: Record<number, string> = {};
  const summary: string[] = [];
  for (const e of error.errors) {
    const message = e.detail ?? e.title ?? fallback;
    const pointer = e.source?.pointer ?? '';
    const row = FIELD_ROW.exec(pointer);
    const key = pointer.startsWith(ATTRIBUTES) ? pointer.slice(ATTRIBUTES.length) : '';
    if (row?.[1] !== undefined) {
      const index = Number(row[1]);
      rows[index] = join(rows[index], message);
    } else if (BASICS_KEYS.has(key)) {
      basics[key] = join(basics[key], message);
    } else {
      summary.push(message);
    }
  }
  if (error.errors.length === 0) {
    summary.push(error.detail ?? fallback);
  }
  return { basics, rows, summary };
}
