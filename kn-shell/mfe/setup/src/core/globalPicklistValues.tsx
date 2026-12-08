// `core.global-picklists.values` (kn-dev spec p8/14 R28): a global picklist's `values` in
// `kn.config-editor` as the picklist rows a field's own values use, Add countries included, in
// place of its JSON text. A `FieldEditor` for the editor's `fieldEditors`: it edits the form's
// control value (a `JSON` field's is its text), and the record form's save sends it, so the
// server's refusals show at the field as any field error.
import type { FieldEditorProps } from '@kn/blocks';
import type { PicklistOptions } from '@kn/sdk';
import type { ReactNode } from 'react';
import { PicklistRows } from './PicklistEditor.tsx';

type Option = NonNullable<PicklistOptions['values']>[number];

/** A JSON control value (its text, or the array itself) as the rows; text that is no array is none. */
function rowsOf(value: unknown): Option[] {
  let parsed = value;
  if (typeof value === 'string') {
    if (value.trim() === '') return [];
    try {
      parsed = JSON.parse(value) as unknown;
    } catch {
      return [];
    }
  }
  if (!Array.isArray(parsed)) return [];
  return parsed.filter(
    (row): row is Option =>
      typeof row === 'object' && row !== null && typeof (row as { value?: unknown }).value === 'string',
  );
}

export function GlobalPicklistValuesEditor({ value, onChange, onBlur, disabled }: FieldEditorProps): ReactNode {
  return (
    <fieldset className="flex flex-col gap-3" disabled={disabled} data-testid="global-picklist-values">
      <PicklistRows
        values={rowsOf(value)}
        onChange={(next) => {
          onChange(JSON.stringify(next, null, 2));
          onBlur();
        }}
      />
    </fieldset>
  );
}
