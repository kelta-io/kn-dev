/** `field-map`: an object keyed by field names, each with a value or a field of a record (kn-dev spec p8/40 R31). */
import type { CollectionSchemaField } from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import { Button, Field, type FieldAria, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { FieldBinder } from '../field-binder/LazyFieldBinder.tsx';
import { fieldLabel, type Renderer } from '../fields.ts';
import { useRenderers } from '../hooks.ts';
import type { FormSchema } from '../JsonSchemaForm.tsx';
import { groupAria } from './fieldRefs.ts';

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** Fields a `field-map` may write: none the server maintains, computes or keeps read-only. */
const writable = (field: CollectionSchemaField): boolean =>
  !field.systemMaintained && field.computed !== true && field.readOnly !== true;

/** The generated control of one `field-map` entry, by the field type's renderer. */
function entrySchema(
  field: CollectionSchemaField,
  renderer: Renderer,
  storage: FieldTypeEntry['storageType'],
): FormSchema {
  switch (renderer) {
    case 'checkbox':
      return { type: 'boolean' };
    case 'integer':
      return { type: 'integer' };
    case 'number':
    case 'percent':
      return storage === 'decimal' ? { type: 'string' } : { type: 'number' };
    case 'picklist': {
      const values = field.picklist?.values?.map((option) => option.value);
      return values === undefined || field.picklist?.restricted === false
        ? { type: 'string' }
        : { type: 'string', enum: values };
    }
    case 'textarea':
      return { type: 'string', 'x-kn-widget': 'textarea' };
    // A rich-text-v1 document (kn-dev spec ops/ui-portability R25), not a string: it is mapped as JSON.
    case 'rich_text':
    case 'multi_picklist':
    case 'json':
    case 'money':
    case 'geolocation':
      return {};
    default:
      return { type: 'string' };
  }
}

/** What the form draws an entry's own value with. */
export interface LiteralProps {
  readonly schema: FormSchema;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
  readonly invalid: (invalid: boolean) => void;
}

/** The field a `{"$record": <field>}` token reads, or undefined when the value is not one. */
const tokenField = (value: unknown): string | undefined =>
  isRecord(value) && Object.keys(value).length === 1 && typeof value.$record === 'string' ? value.$record : undefined;

/**
 * One entry: its field's control, or a field of the record, and remove. Emptying the value keeps the
 * key, as `null`. The picker keeps its place in both states, so choosing or clearing a field keeps focus.
 */
function FieldMapEntry({
  id,
  label,
  schema,
  record,
  value,
  onChange,
  onRemove,
  disabled,
  literal,
}: {
  readonly id: string;
  readonly label: string;
  readonly schema: FormSchema;
  /** The collection whose field the entry may read instead of holding a value. */
  readonly record: string | undefined;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly onRemove: () => void;
  readonly disabled: boolean;
  readonly literal: (props: LiteralProps) => ReactNode;
}): ReactNode {
  const t = useT();
  const [unparsed, setUnparsed] = useState(false);
  const token = record === undefined ? undefined : tokenField(value);
  return (
    <div className="flex items-end gap-2">
      {token === undefined ? (
        <Field
          id={id}
          label={label}
          error={unparsed ? t('blocks.schemaForm.invalidJson') : undefined}
          className="min-w-0 flex-1"
        >
          {(aria) =>
            literal({
              schema,
              value,
              onChange: (next) => onChange(next === undefined ? null : next),
              aria,
              disabled,
              invalid: setUnparsed,
            })
          }
        </Field>
      ) : (
        <span className="min-w-0 flex-1 self-center font-medium text-sm">{label}</span>
      )}
      {record === undefined ? null : (
        <div className="grid min-w-0 flex-1 gap-1">
          <span aria-hidden="true" className="text-muted-fg text-sm">
            {t('blocks.schemaForm.fromRecord')}
          </span>
          <FieldBinder
            label={t('blocks.schemaForm.recordField', { label })}
            collection={record}
            value={token}
            disabled={disabled}
            onChange={(name) => onChange(typeof name === 'string' ? { $record: name } : null)}
          />
        </div>
      )}
      <Button variant="secondary" size="sm" disabled={disabled} onClick={onRemove}>
        {t('blocks.schemaForm.remove', { label })}
      </Button>
    </div>
  );
}

/** `field-map`: an object keyed by field names; add a field the map lacks, edit or remove an entry. */
export function FieldMapControl({
  label,
  collection,
  record,
  fields,
  value,
  onChange,
  aria,
  disabled,
  literal,
}: {
  readonly label: string;
  readonly collection: string;
  readonly record: string | undefined;
  readonly fields: readonly CollectionSchemaField[];
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
  readonly literal: (props: LiteralProps) => ReactNode;
}): ReactNode {
  const t = useT();
  const { rendererOf, storageTypeOf } = useRenderers();
  const entries = isRecord(value) ? value : {};
  const set = (next: Readonly<Record<string, unknown>>) => onChange(Object.keys(next).length === 0 ? undefined : next);
  const absent = fields.filter((field) => writable(field) && !Object.hasOwn(entries, field.name));
  return (
    <fieldset {...groupAria(aria)} className="m-0 grid min-w-0 gap-2 border-0 p-0">
      {Object.entries(entries).map(([name, entry]) => {
        const field = fields.find((candidate) => candidate.name === name);
        const entryLabel = field === undefined ? name : fieldLabel(field);
        return (
          <FieldMapEntry
            key={name}
            id={`${aria.id}-${name}`}
            label={entryLabel}
            record={record}
            literal={literal}
            schema={field === undefined ? {} : entrySchema(field, rendererOf(field), storageTypeOf(field))}
            value={entry}
            disabled={disabled}
            onChange={(next) => set({ ...entries, [name]: next })}
            onRemove={() => {
              const { [name]: _removed, ...rest } = entries;
              set(rest);
            }}
          />
        );
      })}
      {absent.length === 0 ? null : (
        <FieldBinder
          label={t('blocks.schemaForm.addField', { label })}
          collection={collection}
          fields={absent}
          value={undefined}
          disabled={disabled}
          onChange={(name) => {
            const field = absent.find((candidate) => candidate.name === name);
            if (field !== undefined) {
              set({ ...entries, [field.name]: rendererOf(field) === 'checkbox' ? false : null });
            }
          }}
        />
      )}
    </fieldset>
  );
}
