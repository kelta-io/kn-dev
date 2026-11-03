// A field as the field dialog edits it (spec p1/11 → Collection wizard, Collection detail), and
// the client checks both screens share. Which types are references or text comes from the
// `field-types` catalog's `renderer` (spec p1/03), never from a list of type keys.
import type { JsonApiResource, PicklistOptions } from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';

export interface FieldDraft {
  readonly name: string;
  readonly displayName: string;
  /** A `field-types` key. */
  readonly type: string;
  readonly required: boolean;
  /** The target collection's name, for a reference type. */
  readonly referenceTarget: string;
  readonly picklist?: PicklistOptions;
}

export type FieldDraftKey = keyof FieldDraft;
export type FieldDraftErrors = Partial<Record<FieldDraftKey, string>>;

export const EMPTY_FIELD: FieldDraft = { name: '', displayName: '', type: '', required: false, referenceTarget: '' };

/** Spec 07: a field's API name. */
export const FIELD_NAME_PATTERN = /^[a-zA-Z][a-zA-Z0-9_]*$/;

export type FieldTypes = ReadonlyMap<string, FieldTypeEntry>;

export const isReferenceType = (types: FieldTypes | undefined, type: string): boolean =>
  types?.get(type)?.renderer === 'reference';

export const isPicklistType = (types: FieldTypes | undefined, type: string): boolean =>
  ['picklist', 'multi_picklist'].includes(types?.get(type)?.renderer ?? '');

export const picklistOf = (draft: FieldDraft, types: FieldTypes | undefined): PicklistOptions | undefined =>
  isPicklistType(types, draft.type) ? (draft.picklist ?? { values: [] }) : undefined;

/** The types a display field may have: the text renderers (spec p1/11 finding 20: STRING, TEXT). */
export const isTextType = (types: FieldTypes | undefined, type: string): boolean => {
  const renderer = types?.get(type)?.renderer;
  return renderer === 'text' || renderer === 'textarea';
};

export const typeLabel = (types: FieldTypes | undefined, type: string): string => types?.get(type)?.displayName ?? type;

/** Message keys of what is missing or malformed, by field. */
export function checkDraft(draft: FieldDraft, types: FieldTypes | undefined): FieldDraftErrors {
  const errors: FieldDraftErrors = {};
  if (draft.name === '') {
    errors.name = 'core.field.error.required';
  } else if (!FIELD_NAME_PATTERN.test(draft.name)) {
    errors.name = 'core.field.error.namePattern';
  }
  if (draft.displayName.trim() === '') {
    errors.displayName = 'core.field.error.required';
  }
  if (draft.type === '') {
    errors.type = 'core.field.error.required';
  }
  if (isReferenceType(types, draft.type) && draft.referenceTarget === '') {
    errors.referenceTarget = 'core.field.error.required';
  }
  const picklist = picklistOf(draft, types);
  if (picklist !== undefined) {
    const values = picklist.values ?? [];
    const seen = new Set<string>();
    if (
      picklist.global === '' ||
      values.some((option) => {
        const duplicate = seen.has(option.value);
        seen.add(option.value);
        return (
          duplicate ||
          Array.from(option.value).length === 0 ||
          Array.from(option.value).length > 255 ||
          (option.label !== undefined &&
            (Array.from(option.label).length === 0 || Array.from(option.label).length > 255)) ||
          (option.color !== undefined && !/^#[0-9a-fA-F]{6}$/.test(option.color))
        );
      })
    )
      errors.picklist = 'core.picklist.invalid';
  }
  return errors;
}

/** A `fields` record as a draft (the collection detail's edit). The type is `fieldType` (spec p2/40). */
export function toDraft(resource: JsonApiResource): FieldDraft {
  const a = resource.attributes;
  return {
    name: typeof a.name === 'string' ? a.name : '',
    displayName: typeof a.displayName === 'string' ? a.displayName : '',
    type: typeof a.fieldType === 'string' ? a.fieldType : '',
    required: a.required === true,
    ...(a.picklist !== null && typeof a.picklist === 'object' ? { picklist: a.picklist as PicklistOptions } : {}),
    referenceTarget: typeof a.referenceTarget === 'string' ? a.referenceTarget : '',
  };
}
