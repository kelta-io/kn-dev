// `core.fields.display` (kn-dev spec p8/14 R27): a `fields` item's `display` in `kn.config-editor`
// through `@kn/blocks`' `FieldDisplayEditor`, in place of its JSON text. A `FieldEditor` for the
// editor's `fieldEditors`: the type is the form's `fieldType`, a FORMULA's return type its
// `formula`'s; it edits the form's control value (a `JSON` field's is its text), and the record
// form's save sends it, so the server's refusals show at the field as any field error.
import { displayOf, FieldDisplayEditor, type FieldEditorProps } from '@kn/blocks';
import type { FormulaEnvironmentFieldSchema } from '@kn/sdk';
import type { ReactNode } from 'react';

const NO_SCHEMA: FormulaEnvironmentFieldSchema = {};

/** A JSON control value (its text, or the object itself) as an object; null otherwise. */
function parsed(value: unknown): unknown {
  if (typeof value !== 'string') return value;
  if (value.trim() === '') return null;
  try {
    return JSON.parse(value) as unknown;
  } catch {
    return null;
  }
}

export function FieldDisplayFieldEditor({
  value,
  onChange,
  onBlur,
  error,
  disabled,
  recordValues,
}: FieldEditorProps): ReactNode {
  const fieldType = typeof recordValues.fieldType === 'string' ? recordValues.fieldType : '';
  const formula = displayOf(parsed(recordValues.formula));
  const returnType =
    formula !== null && typeof (formula as { returnType?: unknown }).returnType === 'string'
      ? (formula as { returnType: string }).returnType
      : undefined;
  const collectionId = typeof recordValues.collectionId === 'string' ? recordValues.collectionId : undefined;
  return (
    <FieldDisplayEditor
      value={displayOf(parsed(value))}
      onChange={(next) => {
        onChange(next === null ? '' : JSON.stringify(next, null, 2));
        onBlur();
      }}
      fieldType={fieldType}
      returnType={returnType}
      {...(collectionId === undefined ? {} : { collectionId })}
      fieldSchema={NO_SCHEMA}
      disabled={disabled}
      error={error}
      testId="field-display-field-editor"
    />
  );
}
