// A field as the field dialog edits it (spec p1/11 → Collection wizard, Collection detail), and
// the client checks both screens share. Which types are references or text comes from the
// `field-types` catalog's `renderer` (spec p1/03), never from a list of type keys.
import type { FormulaDefinition, FormulaEnvironmentFieldSchema, JsonApiResource, PicklistOptions } from '@kn/sdk';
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
  readonly formula?: FormulaDefinition;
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

/** Formula metadata belongs only to catalog types using the computed editor. */
export const isFormulaType = (types: FieldTypes | undefined, type: string): boolean =>
  types?.get(type)?.renderer === 'formula';

export const formulaOf = (draft: FieldDraft, types: FieldTypes | undefined): FormulaDefinition | undefined =>
  isFormulaType(types, draft.type) ? (draft.formula ?? { expression: '', returnType: 'TEXT' }) : undefined;

function storedFormula(value: unknown): FormulaDefinition | undefined {
  if (value === null || typeof value !== 'object') return undefined;
  const { expression, returnType } = value as Record<string, unknown>;
  return typeof expression === 'string' &&
    (returnType === 'TEXT' || returnType === 'NUMBER' || returnType === 'BOOLEAN')
    ? { expression, returnType }
    : undefined;
}

/** Native/WASM input types come from storage semantics, never a display formatter. */
export function formulaSchema(
  fields: readonly FieldDraft[],
  types: FieldTypes | undefined,
): FormulaEnvironmentFieldSchema {
  const schema: FormulaEnvironmentFieldSchema = {};
  for (const field of fields) {
    const formula = formulaOf(field, types);
    if (formula !== undefined) {
      schema[field.name] = { type: formula.returnType, nullable: true };
      continue;
    }
    const entry = types?.get(field.type);
    if (!entry) continue;
    const storage = 'storageType' in entry ? entry.storageType : undefined;
    const many = 'many' in entry && entry.many === true;
    let type: FormulaEnvironmentFieldSchema[string]['type'];
    if (many) type = 'JSON';
    else
      switch (storage) {
        case 'string':
        case 'text':
        case 'uuid':
        case 'reference':
          type = 'TEXT';
          break;
        case 'integer':
        case 'float':
        case 'decimal':
          type = 'NUMBER';
          break;
        case 'boolean':
          type = 'BOOLEAN';
          break;
        case 'date':
          type = 'DATE';
          break;
        case 'datetime':
          type = 'DATETIME';
          break;
        case 'json':
        case 'bytes':
        case 'vector':
          type = 'JSON';
          break;
        default:
          continue; // Missing/stale metadata cannot select a guessed browser input type.
      }
    schema[field.name] = { type, nullable: !field.required };
  }
  return schema;
}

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
  const formula = formulaOf(draft, types);
  if (formula !== undefined && formula.expression.trim() === '') errors.formula = 'core.field.error.required';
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
  const formula = storedFormula(a.formula);
  return {
    name: typeof a.name === 'string' ? a.name : '',
    displayName: typeof a.displayName === 'string' ? a.displayName : '',
    type: typeof a.fieldType === 'string' ? a.fieldType : '',
    required: a.required === true,
    ...(formula === undefined ? {} : { formula }),
    ...(a.picklist !== null && typeof a.picklist === 'object' ? { picklist: a.picklist as PicklistOptions } : {}),
    referenceTarget: typeof a.referenceTarget === 'string' ? a.referenceTarget : '',
  };
}
