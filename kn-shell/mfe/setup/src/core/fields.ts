// A field as the field dialog edits it (spec p1/11 → Collection wizard, Collection detail), and
// the client checks both screens share. Which types are references or text comes from the
// `field-types` catalog's `renderer` (spec p1/03), never from a list of type keys.
import { displayOf, displayProblem, type FieldDisplay, fitDisplay } from '@kn/blocks';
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
  readonly rollup?: RollupDraft;
  readonly autoNumber?: AutoNumberDraft;
  /** A BOOLEAN formula: when it is false the field does not apply (kn-dev spec p8/13). Empty: always applies. */
  readonly applicableWhen?: string;
  /** How the value shows (kn-dev spec p8/14 R17, kn-protocol `field-display.v1`). None: as the type shows it. */
  readonly display?: FieldDisplay;
}

/** A rollup's configuration (spec p2/27). `filter` is kept as stored: the dialog has no filter control. */
export interface RollupDraft {
  readonly childCollection: string;
  readonly relationshipField: string;
  readonly function: string;
  readonly field?: string;
  readonly filter?: readonly unknown[];
}

/** An auto-number's configuration (spec p2/27). */
export interface AutoNumberDraft {
  readonly prefix?: string;
  readonly padding: number;
  readonly startValue: number;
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

/**
 * Spec p2/27: rollup and auto-number types carry their own configuration, so these keys are
 * kn-core's code constants, as `FORMULA` is. Their catalog `renderer` says how a value displays
 * (a number, a date, text), which is not what the dialog needs to know.
 */
const ROLLUP_TYPES: ReadonlySet<string> = new Set(['ROLLUP_SUMMARY', 'ROLLUP_SUMMARY_DATE', 'ROLLUP_SUMMARY_DATETIME']);
const AUTO_NUMBER_TYPE = 'AUTO_NUMBER';
export const ROLLUP_FUNCTIONS = ['COUNT', 'SUM', 'AVG', 'MIN', 'MAX'] as const;
const NEW_ROLLUP: RollupDraft = { childCollection: '', relationshipField: '', function: 'COUNT' };
const NEW_AUTO_NUMBER: AutoNumberDraft = { padding: 6, startValue: 1 };

export const isRollupType = (type: string): boolean => ROLLUP_TYPES.has(type);

export const isAutoNumberType = (type: string): boolean => type === AUTO_NUMBER_TYPE;

export const rollupOf = (draft: FieldDraft): RollupDraft | undefined =>
  isRollupType(draft.type) ? (draft.rollup ?? NEW_ROLLUP) : undefined;

export const autoNumberOf = (draft: FieldDraft): AutoNumberDraft | undefined =>
  isAutoNumberType(draft.type) ? (draft.autoNumber ?? NEW_AUTO_NUMBER) : undefined;

/** A type whose value the platform writes, so the field is never required of a client. */
export const isDerivedType = (types: FieldTypes | undefined, type: string): boolean =>
  isFormulaType(types, type) || isRollupType(type) || isAutoNumberType(type);

/**
 * The field's display as it is sent: cut to what the type takes (a new field's type may have
 * changed after the display was set), none when nothing is left (kn-dev spec p8/14 R18).
 */
export const displayFor = (draft: FieldDraft, types: FieldTypes | undefined): FieldDisplay | undefined =>
  fitDisplay(draft.display, draft.type, formulaOf(draft, types)?.returnType) ?? undefined;

/** The field's condition as it is sent: none on a derived type, and none when blank (kn-dev spec p8/13 R5). */
export const conditionOf = (draft: FieldDraft, types: FieldTypes | undefined): string | undefined => {
  const condition = draft.applicableWhen?.trim() ?? '';
  return isDerivedType(types, draft.type) || condition === '' ? undefined : condition;
};

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  value !== null && typeof value === 'object' && !Array.isArray(value);

function storedRollup(value: unknown): RollupDraft | undefined {
  if (!isObject(value)) return undefined;
  const { childCollection, relationshipField, function: aggregate, field, filter } = value;
  if (typeof childCollection !== 'string' || typeof relationshipField !== 'string' || typeof aggregate !== 'string') {
    return undefined;
  }
  return {
    childCollection,
    relationshipField,
    function: aggregate,
    ...(typeof field === 'string' ? { field } : {}),
    ...(Array.isArray(filter) ? { filter } : {}),
  };
}

function storedAutoNumber(value: unknown): AutoNumberDraft | undefined {
  if (!isObject(value)) return undefined;
  const { prefix, padding, startValue } = value;
  return {
    ...(typeof prefix === 'string' ? { prefix } : {}),
    padding: typeof padding === 'number' ? padding : NEW_AUTO_NUMBER.padding,
    startValue: typeof startValue === 'number' ? startValue : NEW_AUTO_NUMBER.startValue,
  };
}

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
  const rollup = rollupOf(draft);
  if (
    rollup !== undefined &&
    (rollup.childCollection === '' ||
      rollup.relationshipField === '' ||
      (rollup.function !== 'COUNT' && (rollup.field ?? '') === ''))
  ) {
    errors.rollup = 'core.field.error.required';
  }
  const autoNumber = autoNumberOf(draft);
  if (
    autoNumber !== undefined &&
    (!Number.isInteger(autoNumber.padding) ||
      autoNumber.padding < 1 ||
      autoNumber.padding > 10 ||
      !Number.isInteger(autoNumber.startValue) ||
      autoNumber.startValue < 0)
  ) {
    errors.autoNumber = 'core.field.error.autoNumber';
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
  if (displayProblem(displayFor(draft, types)) !== null) errors.display = 'core.field.error.display';
  return errors;
}

/** A `fields` record as a draft (the collection detail's edit). The type is `fieldType` (spec p2/40). */
export function toDraft(resource: JsonApiResource): FieldDraft {
  const a = resource.attributes;
  const formula = storedFormula(a.formula);
  const rollup = storedRollup(a.rollup);
  const autoNumber = storedAutoNumber(a.autoNumber);
  const display = displayOf(a.display);
  return {
    name: typeof a.name === 'string' ? a.name : '',
    displayName: typeof a.displayName === 'string' ? a.displayName : '',
    type: typeof a.fieldType === 'string' ? a.fieldType : '',
    required: a.required === true,
    ...(formula === undefined ? {} : { formula }),
    ...(rollup === undefined ? {} : { rollup }),
    ...(autoNumber === undefined ? {} : { autoNumber }),
    ...(a.picklist !== null && typeof a.picklist === 'object' ? { picklist: a.picklist as PicklistOptions } : {}),
    referenceTarget: typeof a.referenceTarget === 'string' ? a.referenceTarget : '',
    ...(typeof a.applicableWhen === 'string' && a.applicableWhen !== '' ? { applicableWhen: a.applicableWhen } : {}),
    ...(display === null ? {} : { display }),
  };
}
