import { type CollectionSchemaField, type FormulaEnvironmentFieldSchema, fetchAllPages } from '@kn/sdk';
import { type FieldTypeEntry, useApi, useCollectionDefinition } from '@kn/sdk/react';
import {
  Button,
  Checkbox,
  Combobox,
  type ComboboxOption,
  Field,
  type FieldAria,
  Input,
  Label,
  NativeSelect,
  Skeleton,
  Textarea,
  useT,
} from '@kn/ui';
import { lazy, type ReactNode, Suspense, useState } from 'react';
import { useBlocks } from './context.tsx';
import { FieldBinder } from './field-binder/LazyFieldBinder.tsx';
import type { FieldSample } from './field-binder/sample.ts';
import type { ScopeLevel } from './field-binder/scope.ts';
import { fieldLabel, type Renderer } from './fields.ts';
import { FormulaEditor } from './formula/LazyFormulaEditor.tsx';
import type { FormulaUsedBy } from './formula/surfaces.ts';
import { useRenderers } from './hooks.ts';
import { bindingOf, branchOf, branchStart, filterOf } from './schema-form/fieldRefs.ts';
import { useTemplateKeys } from './templates.ts';

// `kn.icon-picker` and the icon set load with the first form that holds an icon member (kn-dev
// spec p8/14 R13): neither joins the static closure of a shared facade (kn-shell's budget B5).
const IconPicker = lazy(async () => ({ default: (await import('./icon-picker/IconPicker.tsx')).IconPicker }));

/** The part of JSON Schema and spec p2/08's `x-kn-*` vocabulary a generated form reads. */
export interface FormSchema {
  readonly type?: string | readonly string[];
  readonly title?: string;
  readonly description?: string;
  readonly enum?: readonly unknown[];
  readonly default?: unknown;
  readonly properties?: Readonly<Record<string, FormSchema>>;
  readonly required?: readonly string[];
  readonly items?: FormSchema;
  readonly 'x-kn-order'?: number;
  readonly 'x-kn-widget'?: string;
  readonly const?: unknown;
  readonly oneOf?: readonly FormSchema[];
  readonly propertyNames?: FormSchema;
  readonly additionalProperties?: boolean | FormSchema;
  readonly maxItems?: number;
  readonly uniqueItems?: boolean;
  readonly 'x-kn-ref'?: { readonly type: string; readonly by?: string; readonly within?: unknown };
  /** A `field-names` or `field-map` widget lists the fields of the collection this sibling member names. */
  readonly 'x-kn-collection-from'?: string;
  /**
   * A `field-map` whose entries also take `{"$record": <field>}`, a field of the collection this
   * attribute of the config item names (kn-dev spec p8/40 R31).
   */
  readonly 'x-kn-record-from'?: string;
  /** A `template-variables` widget lists the variables of the template this sibling member names. */
  readonly 'x-kn-template-from'?: string;
  /** The member holds an icon name: `kn.icon-picker` edits it (kn-dev spec p8/14 R13). */
  readonly 'x-kn-icon'?: boolean;
  readonly [keyword: string]: unknown;
}

/** One rendered field, for a host that wraps it (a binding toggle, an inline diagnostic). */
export interface FormField {
  /** The prop's name. */
  readonly name: string;
  /** The JSON pointer of the value, from the form's root. */
  readonly pointer: string;
  readonly schema: FormSchema;
  readonly label: string;
  readonly required: boolean;
  readonly value: unknown;
  /** Sets the value; `undefined` removes the key. */
  onChange(value: unknown): void;
  /** The generated control, with its label, description and error. */
  readonly control: ReactNode;
}

export interface JsonSchemaFormProps {
  readonly reorderableArrays?: boolean | undefined;
  readonly schema: FormSchema;
  readonly value: Readonly<Record<string, unknown>>;
  readonly onChange: (value: Readonly<Record<string, unknown>>) => void;
  /** Field errors by JSON pointer. */
  readonly errors?: Readonly<Record<string, string>> | undefined;
  /** Prefixes every control id, so two forms can share a page. */
  readonly idPrefix: string;
  readonly disabled?: boolean | undefined;
  readonly renderField?: ((field: FormField) => ReactNode) | undefined;
  /** What a `formula.boolean` widget checks against: the collection the formula runs on. */
  readonly formula?: FormulaContext | undefined;
  /**
   * The collection whose fields a `field-names` or `field-map` widget lists (a trigger config
   * form: the trigger's collection). A widget with `x-kn-collection-from` reads its sibling instead.
   */
  readonly collection?: string | undefined;
  /**
   * Whose fields a value names (kn-dev spec p8/40 R2, R4): the collection of the enclosing record
   * block or form for `"record"` and `within: "self"`, the view's data sources, a config item's
   * other attributes for `within: {attribute}`, and a record the surface already holds.
   */
  readonly record?: string | undefined;
  readonly sources?: Readonly<Record<string, unknown>> | undefined;
  readonly attributes?: Readonly<Record<string, unknown>> | undefined;
  readonly sample?: FieldSample | undefined;
}

export interface FormulaContext {
  readonly collectionId?: string | undefined;
  /** The collection's name, where the caller knows it. */
  readonly collection?: string | undefined;
  /** The surface the formulas are for (kn-dev spec p8/40 R53). */
  readonly usedBy?: FormulaUsedBy | undefined;
  /** Absent: the served definition of `collection`. */
  readonly fieldSchema?: FormulaEnvironmentFieldSchema | undefined;
}

/** The controls of values that name fields: a chunk of their own, out of the end-user graph (p8/40 R38). */
const fieldRefControls = () => import('./schema-form/FieldRefControls.tsx');
const FieldRefControl = lazy(async () => ({ default: (await fieldRefControls()).FieldRefControl }));
const FilterControl = lazy(async () => ({ default: (await fieldRefControls()).FilterControl }));
const SortKeysControl = lazy(async () => ({ default: (await fieldRefControls()).SortKeysControl }));

const NO_FIELDS: FormulaContext = {};

interface Context
  extends Pick<
    JsonSchemaFormProps,
    | 'errors'
    | 'idPrefix'
    | 'disabled'
    | 'renderField'
    | 'formula'
    | 'collection'
    | 'reorderableArrays'
    | 'record'
    | 'sources'
    | 'attributes'
    | 'sample'
  > {
  /** The objects around the value, innermost first. */
  readonly levels: readonly ScopeLevel[];
  /** The template key a `template-variables` widget reads: its `x-kn-template-from` sibling's plain value. */
  readonly template?: string | undefined;
}

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const typeOf = (schema: FormSchema): string | undefined =>
  Array.isArray(schema.type) ? schema.type.find((type) => type !== 'null') : (schema.type as string | undefined);

const escaped = (name: string): string => name.replaceAll('~', '~0').replaceAll('/', '~1');

/** `x-kn-order` first, then by name: a stable order that needs no order on every prop. */
function ordered(schema: FormSchema): readonly (readonly [string, FormSchema])[] {
  // A constant is not the person's to write: choosing its `oneOf` branch sets it.
  const members = Object.entries(schema.properties ?? {}).filter(([, member]) => member.const === undefined);
  return members.sort(
    ([a, left], [b, right]) =>
      (left['x-kn-order'] ?? Number.MAX_SAFE_INTEGER) - (right['x-kn-order'] ?? Number.MAX_SAFE_INTEGER) ||
      (a < b ? -1 : 1),
  );
}

/** The default as a hint: shown, never written (spec p2/35 R5). */
const hint = (schema: FormSchema): string | undefined =>
  schema.default === undefined || isRecord(schema.default) ? undefined : String(schema.default);

function RefControl({
  schema,
  value,
  onChange,
  aria,
  disabled,
}: {
  readonly schema: FormSchema;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
}): ReactNode {
  const api = useApi();
  const type = schema['x-kn-ref']?.type ?? '';
  const search = async (query: string, signal: AbortSignal): Promise<readonly ComboboxOption[]> => {
    const rows = await fetchAllPages<{ readonly attributes: Readonly<Record<string, unknown>> }>(
      api,
      `/api/${encodeURIComponent(type)}`,
      { 'page[size]': 200 },
      { signal },
    );
    const needle = query.toLowerCase();
    return rows
      .map(({ attributes }) => String(attributes.name ?? attributes.key ?? ''))
      .filter((key) => key !== '' && key.toLowerCase().includes(needle))
      .sort()
      .map((key) => ({ value: key, label: key }));
  };
  return (
    <Combobox
      {...aria}
      value={typeof value === 'string' ? value : null}
      selectedLabel={typeof value === 'string' ? value : null}
      search={search}
      onChange={(next) => onChange(next ?? undefined)}
      disabled={disabled}
    />
  );
}

/** A value with no form of its own, as JSON text. Text that does not parse stays, with an error. */
function JsonControl({
  value,
  onChange,
  aria,
  disabled,
  invalid,
}: {
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
  readonly invalid: (bad: boolean) => void;
}): ReactNode {
  const [text, setText] = useState(value === undefined ? '' : JSON.stringify(value, null, 2));
  return (
    <Textarea
      {...aria}
      value={text}
      disabled={disabled}
      onChange={(event) => {
        const next = event.target.value;
        setText(next);
        if (next.trim() === '') {
          invalid(false);
          onChange(undefined);
          return;
        }
        try {
          const parsed: unknown = JSON.parse(next);
          invalid(false);
          onChange(parsed);
        } catch {
          invalid(true);
        }
      }}
    />
  );
}

function ScalarControl({
  schema,
  value,
  onChange,
  aria,
  disabled,
  invalid,
  formula,
}: {
  readonly schema: FormSchema;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
  readonly invalid: (bad: boolean) => void;
  readonly formula: FormulaContext | undefined;
}): ReactNode {
  const t = useT();
  const type = typeOf(schema);
  if (schema['x-kn-widget'] === 'formula.boolean') {
    const { collectionId, collection, usedBy, fieldSchema } = formula ?? NO_FIELDS;
    return (
      <FormulaEditor
        {...(collectionId === undefined ? {} : { collectionId })}
        collection={collection}
        usedBy={usedBy}
        value={{ expression: typeof value === 'string' ? value : '', returnType: 'BOOLEAN' }}
        onChange={(next) => onChange(next.expression === '' ? undefined : next.expression)}
        fieldSchema={fieldSchema}
        returnTypeFixed
        disabled={disabled}
      />
    );
  }
  if (schema['x-kn-icon'] === true && type === 'string') {
    return (
      <Suspense fallback={<Skeleton className="h-9 w-40" />}>
        <IconPicker
          {...aria}
          value={typeof value === 'string' && value !== '' ? value : null}
          onChange={(next) => onChange(next ?? undefined)}
          disabled={disabled}
        />
      </Suspense>
    );
  }
  if (schema['x-kn-ref'] !== undefined) {
    return <RefControl schema={schema} value={value} onChange={onChange} aria={aria} disabled={disabled} />;
  }
  if (schema.enum !== undefined) {
    return (
      <NativeSelect
        {...aria}
        value={value === undefined ? '' : String(value)}
        disabled={disabled}
        onChange={(event) => {
          const chosen = schema.enum?.find((option) => String(option) === event.target.value);
          onChange(chosen);
        }}
      >
        <option value="">{hint(schema) ?? t('blocks.schemaForm.none')}</option>
        {schema.enum.map((option) => (
          <option key={String(option)} value={String(option)}>
            {String(option)}
          </option>
        ))}
      </NativeSelect>
    );
  }
  if (type === 'boolean') {
    return (
      <Checkbox
        {...aria}
        checked={value === true}
        disabled={disabled}
        onCheckedChange={(checked) => onChange(checked === true)}
      />
    );
  }
  if (type === 'number' || type === 'integer') {
    return (
      <Input
        {...aria}
        type="number"
        value={typeof value === 'number' ? String(value) : ''}
        placeholder={hint(schema)}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value === '' ? undefined : Number(event.target.value))}
      />
    );
  }
  if (type === 'string') {
    const shared = {
      ...aria,
      value: typeof value === 'string' ? value : '',
      placeholder: hint(schema),
      disabled,
    };
    return schema['x-kn-widget'] === 'textarea' ? (
      <Textarea
        {...shared}
        onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)}
      />
    ) : (
      <Input {...shared} onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)} />
    );
  }
  return <JsonControl value={value} onChange={onChange} aria={aria} disabled={disabled} invalid={invalid} />;
}

/** The widgets that list the context collection's fields (spec p3/13 C10). */
type FieldsWidget = 'field-names' | 'field-map';

const isFieldsWidget = (widget: unknown): widget is FieldsWidget => widget === 'field-names' || widget === 'field-map';

/** The name a sibling holds: only a plain, non-empty string; a dynamic `.$` value names none. */
function siblingName(siblings: Readonly<Record<string, unknown>>, from: string): string | undefined {
  const named = Object.hasOwn(siblings, from) ? siblings[from] : undefined;
  return typeof named === 'string' && named !== '' ? named : undefined;
}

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

/** A group of controls labelled by its `Field`'s label. */
function groupAria(aria: FieldAria): Readonly<Record<string, string | true>> {
  return {
    id: aria.id,
    'aria-labelledby': `${aria.id}-label`,
    ...(aria['aria-describedby'] === undefined ? {} : { 'aria-describedby': aria['aria-describedby'] }),
    ...(aria['aria-invalid'] === undefined ? {} : { 'aria-invalid': true }),
  };
}

/** `field-names`: a checkbox per field, in definition order; a chosen name the collection lacks stays, to be removed. */
function FieldNamesControl({
  fields,
  value,
  onChange,
  aria,
  disabled,
}: {
  readonly fields: readonly CollectionSchemaField[];
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
}): ReactNode {
  const chosen = Array.isArray(value) ? value.filter((name): name is string => typeof name === 'string') : [];
  const options = [
    ...fields.map((field) => ({ name: field.name, label: fieldLabel(field) })),
    ...chosen.filter((name) => !fields.some((field) => field.name === name)).map((name) => ({ name, label: name })),
  ];
  const toggle = (name: string, on: boolean) => {
    const next = options
      .map((option) => option.name)
      .filter((option) => (option === name ? on : chosen.includes(option)));
    onChange(next.length === 0 ? undefined : next);
  };
  return (
    <fieldset {...groupAria(aria)} className="m-0 grid min-w-0 gap-1 border-0 p-0">
      {options.map((option) => {
        const id = `${aria.id}-${option.name}`;
        return (
          <div key={option.name} className="flex items-center gap-2">
            <Checkbox
              id={id}
              checked={chosen.includes(option.name)}
              disabled={disabled}
              onCheckedChange={(checked) => toggle(option.name, checked === true)}
            />
            <Label htmlFor={id} className="font-normal">
              {option.label}
            </Label>
          </div>
        );
      })}
    </fieldset>
  );
}

/** The field a `{"$record": <field>}` token reads, or undefined when the value is not one. */
const tokenField = (value: unknown): string | undefined =>
  isRecord(value) && Object.keys(value).length === 1 && typeof value.$record === 'string' ? value.$record : undefined;

/** One `field-map` entry: its field's control, and remove. Emptying the value keeps the key, as `null`. */
function FieldMapEntry({
  id,
  label,
  schema,
  record,
  value,
  onChange,
  onRemove,
  disabled,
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
}): ReactNode {
  const t = useT();
  const [unparsed, setUnparsed] = useState(false);
  const token = record === undefined ? undefined : tokenField(value);
  const reads =
    record === undefined ? null : (
      <FieldBinder
        id={token === undefined ? undefined : id}
        label={t('blocks.schemaForm.recordField', { label })}
        collection={record}
        value={token}
        disabled={disabled}
        onChange={(name) => onChange(typeof name === 'string' ? { $record: name } : null)}
      />
    );
  if (token !== undefined) {
    return (
      <div className="flex items-end gap-2">
        <div className="grid min-w-0 flex-1 gap-1">
          <span className="font-medium text-sm">{label}</span>
          {reads}
        </div>
        <Button variant="secondary" size="sm" disabled={disabled} onClick={onRemove}>
          {t('blocks.schemaForm.remove', { label })}
        </Button>
      </div>
    );
  }
  return (
    <div className="flex items-end gap-2">
      <Field
        id={id}
        label={label}
        error={unparsed ? t('blocks.schemaForm.invalidJson') : undefined}
        className="min-w-0 flex-1"
      >
        {(aria) => (
          <ScalarControl
            schema={schema}
            value={value}
            onChange={(next) => onChange(next === undefined ? null : next)}
            aria={aria}
            disabled={disabled}
            invalid={setUnparsed}
            formula={undefined}
          />
        )}
      </Field>
      {reads}
      <Button variant="secondary" size="sm" disabled={disabled} onClick={onRemove}>
        {t('blocks.schemaForm.remove', { label })}
      </Button>
    </div>
  );
}

/** `field-map`: an object keyed by field names; add a field the map lacks, edit or remove an entry. */
function FieldMapControl({
  label,
  collection,
  record,
  fields,
  value,
  onChange,
  aria,
  disabled,
}: {
  readonly label: string;
  readonly collection: string;
  readonly record: string | undefined;
  readonly fields: readonly CollectionSchemaField[];
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly aria: FieldAria;
  readonly disabled: boolean;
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

/**
 * A `field-names` or `field-map` value over the context collection's fields. Without a collection,
 * or when its definition cannot be read, the value is JSON text and the field says why.
 */
function CollectionFieldsField({
  widget,
  id,
  label,
  schema,
  required,
  error,
  value,
  onChange,
  collection,
  record,
  disabled,
}: {
  readonly widget: FieldsWidget;
  readonly id: string;
  readonly label: string;
  readonly schema: FormSchema;
  readonly required: boolean;
  readonly error: string | undefined;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly collection: string | undefined;
  readonly record: string | undefined;
  readonly disabled: boolean;
}): ReactNode {
  const t = useT();
  const [unparsed, setUnparsed] = useState(false);
  const definition = useCollectionDefinition(collection ?? '', { enabled: collection !== undefined });
  const { ready } = useRenderers();
  const fields = collection === undefined ? undefined : definition.data?.fields;
  const note =
    collection === undefined
      ? t('blocks.schemaForm.noCollection')
      : definition.isError
        ? t('blocks.schemaForm.fieldsUnavailable', { collection })
        : undefined;
  const description = [schema.description, note].filter((part) => part !== undefined && part !== '').join(' ');
  const loading = collection !== undefined && (definition.isPending || (widget === 'field-map' && !ready));
  return (
    <Field
      id={id}
      label={label}
      description={description === '' ? undefined : description}
      required={required}
      error={unparsed ? t('blocks.schemaForm.invalidJson') : error}
    >
      {(aria) =>
        loading ? (
          <Skeleton className="h-9 w-full" />
        ) : fields === undefined ? (
          <JsonControl value={value} onChange={onChange} aria={aria} disabled={disabled} invalid={setUnparsed} />
        ) : widget === 'field-names' ? (
          <FieldNamesControl fields={fields} value={value} onChange={onChange} aria={aria} disabled={disabled} />
        ) : (
          <FieldMapControl
            label={label}
            collection={collection ?? ''}
            record={record}
            fields={fields}
            value={value}
            onChange={onChange}
            aria={aria}
            disabled={disabled}
          />
        )
      }
    </Field>
  );
}

/** The message-templates config collection the template widgets read (kn-dev spec p2/07). */
const TEMPLATES = 'message-templates';

/**
 * `template-key` (kn-dev spec p3/10 C15): one option per template key, labelled with the name of
 * the variant the tenant's default locale chooses, and a link that opens a new template in a new
 * tab; the keys are read again when the window is focused. A key the tenant lacks stays, so the
 * author sees it. When the templates cannot be read, the key is plain text and the field says why.
 */
function TemplateKeyField({
  id,
  label,
  schema,
  required,
  error,
  value,
  onChange,
  disabled,
}: {
  readonly id: string;
  readonly label: string;
  readonly schema: FormSchema;
  readonly required: boolean;
  readonly error: string | undefined;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly disabled: boolean;
}): ReactNode {
  const t = useT();
  const { navigation } = useBlocks();
  const templates = useTemplateKeys(true);
  const keys = templates.data;
  const chosen = typeof value === 'string' ? value : '';
  const note = templates.isError ? t('blocks.schemaForm.templateKeysUnavailable') : undefined;
  const description = [schema.description, note].filter((part) => part !== undefined && part !== '').join(' ');
  return (
    <Field
      id={id}
      label={label}
      description={description === '' ? undefined : description}
      required={required}
      error={error}
    >
      {(aria) =>
        templates.isPending ? (
          <Skeleton className="h-9 w-full" />
        ) : keys === undefined ? (
          <Input
            {...aria}
            value={chosen}
            disabled={disabled}
            onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)}
          />
        ) : (
          <div className="flex items-center gap-2">
            <NativeSelect
              {...aria}
              className="min-w-0 flex-1"
              value={chosen}
              disabled={disabled}
              onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)}
            >
              <option value="">{t('blocks.schemaForm.chooseTemplate')}</option>
              {chosen !== '' && !keys.has(chosen) ? <option value={chosen}>{chosen}</option> : null}
              {[...keys].map(([key, variant]) => (
                <option key={key} value={key}>
                  {variant === undefined || variant.name === '' ? key : variant.name}
                </option>
              ))}
            </NativeSelect>
            <Button asChild variant="secondary" size="sm">
              <a
                href={navigation.href('core.config.new', { collection: TEMPLATES })}
                target="_blank"
                rel="noopener noreferrer"
              >
                {t('blocks.schemaForm.newTemplate')}
              </a>
            </Button>
          </div>
        )
      }
    </Field>
  );
}

/**
 * `template-variables` (kn-dev spec p3/10 C15): one generated field per variable of the variant the
 * default locale chooses for the key its `x-kn-template-from` sibling names, with that variant's
 * schema and `required`; a host's `renderField` wraps each. A dynamic or absent key, a key without
 * such a variant, or templates that cannot be read leave the variables as a JSON object editor,
 * and the field says why.
 */
function TemplateVariablesField({
  label,
  schema,
  required,
  value,
  onChange,
  pointer,
  context,
}: {
  readonly label: string;
  readonly schema: FormSchema;
  readonly required: boolean;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly pointer: string;
  readonly context: Context;
}): ReactNode {
  const t = useT();
  const [unparsed, setUnparsed] = useState(false);
  const key = context.template;
  const templates = useTemplateKeys(key !== undefined);
  const variables = key === undefined ? undefined : templates.data?.get(key)?.variables;
  const id = `${context.idPrefix}${pointer.replaceAll('/', '-')}`;
  if (isRecord(variables)) {
    const variant = variables as FormSchema;
    return (
      <fieldset className="grid gap-2">
        <legend className="text-sm font-medium">{label}</legend>
        {Object.keys(variant.properties ?? {}).length === 0 ? (
          <p className="text-sm text-muted-fg">{t('blocks.schemaForm.noVariables', { key: key ?? '' })}</p>
        ) : (
          <Fields
            schema={variant}
            value={isRecord(value) ? value : {}}
            pointer={pointer}
            context={{ ...context, template: undefined }}
            onChange={(next) => onChange(Object.keys(next).length === 0 ? undefined : next)}
          />
        )}
      </fieldset>
    );
  }
  const note =
    key === undefined
      ? t('blocks.schemaForm.noTemplate')
      : templates.isError
        ? t('blocks.schemaForm.templateVariablesUnavailable')
        : templates.isPending
          ? undefined
          : t('blocks.schemaForm.noVariant', { key });
  const description = [schema.description, note].filter((part) => part !== undefined && part !== '').join(' ');
  return (
    <Field
      id={id}
      label={label}
      description={description === '' ? undefined : description}
      required={required}
      error={unparsed ? t('blocks.schemaForm.invalidJson') : context.errors?.[pointer]}
    >
      {(aria) =>
        key !== undefined && templates.isPending ? (
          <Skeleton className="h-9 w-full" />
        ) : (
          <JsonControl
            value={value}
            onChange={onChange}
            aria={aria}
            disabled={context.disabled === true}
            invalid={setUnparsed}
          />
        )
      }
    </Field>
  );
}

/** A branch with nothing to write: a constant, or an object of them. */
const isConstant = (branch: FormSchema): boolean =>
  branch.const !== undefined || (branch.properties !== undefined && ordered(branch).length === 0);

/** A `oneOf`: which branch the value is in, then that branch's own control (kn-dev spec p8/40 R31). */
function BranchField({
  name,
  label,
  schema,
  branches,
  required,
  value,
  onChange,
  pointer,
  context,
}: {
  readonly name: string;
  readonly label: string;
  readonly schema: FormSchema;
  readonly branches: readonly FormSchema[];
  readonly required: boolean;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly pointer: string;
  readonly context: Context;
}): ReactNode {
  const t = useT();
  const kind = context.attributes?.kind;
  const [chosen, setChosen] = useState<number | null>(null);
  const titled = branches.some((branch) => branch.title === kind);
  const at = (titled ? null : chosen) ?? branchOf(branches, value, kind);
  const branch = at === null ? undefined : branches[at];
  // Untitled branches are told apart by the members each requires.
  const nameOf = (one: FormSchema): string =>
    one.title ?? (one.const !== undefined ? String(one.const) : (one.required?.join(', ') ?? typeOf(one) ?? ''));
  const id = `${context.idPrefix}${pointer.replaceAll('/', '-')}-branch`;
  // A value in no branch stays as it is stored: the server says what is wrong with it.
  const foreign = value !== undefined && branch === undefined;
  return (
    <div className="grid gap-2">
      {titled ? null : (
        <Field id={id} label={label} description={schema.description} required={required}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={at === null ? '' : String(at)}
              disabled={context.disabled === true}
              onChange={(event) => {
                const next = event.target.value === '' ? null : Number(event.target.value);
                setChosen(next);
                const start = next === null ? undefined : branches[next];
                onChange(start === undefined ? undefined : branchStart(start));
              }}
            >
              <option value="">{t('blocks.schemaForm.none')}</option>
              {branches.map((one, index) => (
                <option key={nameOf(one)} value={String(index)}>
                  {nameOf(one)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {(branch === undefined && !foreign) || (branch !== undefined && isConstant(branch)) ? null : (
        <ValueField
          name={name}
          label={branch?.title === undefined || titled ? label : branch.title}
          schema={branch ?? {}}
          required={required}
          value={value}
          onChange={onChange}
          pointer={pointer}
          context={{ ...context, renderField: undefined }}
        />
      )}
    </div>
  );
}

function ArrayControl({
  label,
  schema,
  value,
  onChange,
  pointer,
  context,
}: {
  readonly label: string;
  readonly schema: FormSchema;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly pointer: string;
  readonly context: Context;
}): ReactNode {
  const t = useT();
  const items = Array.isArray(value) ? (value as readonly unknown[]) : [];
  const item = schema.items ?? {};
  const set = (next: readonly unknown[]) => onChange(next.length === 0 ? undefined : next);
  return (
    <fieldset className="grid gap-2">
      <legend className="text-sm font-medium">{label}</legend>
      {items.map((entry, index) => {
        const at = `${pointer}/${index}`;
        const itemLabel = `${label} ${index + 1}`;
        return (
          // Items have no identity of their own; a row's place is what the error pointer names.
          // biome-ignore lint/suspicious/noArrayIndexKey: see above.
          <div key={index} className="grid gap-1">
            <ValueField
              name={String(index)}
              label={itemLabel}
              schema={item}
              required={false}
              value={entry}
              pointer={at}
              context={{ ...context, renderField: undefined }}
              onChange={(next) => set(items.map((old, place) => (place === index ? next : old)))}
            />
            {context.reorderableArrays && (
              <div className="flex gap-1">
                {([-1, 1] as const).map((offset) => {
                  const target = index + offset;
                  return (
                    <Button
                      key={offset}
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={context.disabled || target < 0 || target >= items.length}
                      onClick={() => {
                        const reordered = [...items];
                        reordered.splice(index, 1);
                        reordered.splice(target, 0, entry);
                        set(reordered);
                      }}
                    >
                      {t(offset < 0 ? 'blocks.schemaForm.moveUp' : 'blocks.schemaForm.moveDown', { label: itemLabel })}
                    </Button>
                  );
                })}
              </div>
            )}
            <Button
              variant="secondary"
              size="sm"
              disabled={context.disabled}
              onClick={() => set(items.filter((_, place) => place !== index))}
            >
              {t('blocks.schemaForm.remove', { label: itemLabel })}
            </Button>
          </div>
        );
      })}
      <Button
        variant="secondary"
        size="sm"
        disabled={context.disabled}
        onClick={() => set([...items, typeOf(item) === 'object' ? {} : ''])}
      >
        {t('blocks.schemaForm.add', { label })}
      </Button>
    </fieldset>
  );
}

function ValueField({
  name,
  label,
  schema,
  required,
  value,
  onChange,
  pointer,
  context,
}: {
  readonly name: string;
  readonly label: string;
  readonly schema: FormSchema;
  readonly required: boolean;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly pointer: string;
  readonly context: Context;
}): ReactNode {
  const t = useT();
  const [unparsed, setUnparsed] = useState(false);
  const type = typeOf(schema);
  const disabled = context.disabled === true;
  const widget = schema['x-kn-widget'];
  const id = `${context.idPrefix}${pointer.replaceAll('/', '-')}`;
  const binding = bindingOf(schema, context);
  const listed = type === 'array' ? bindingOf(schema.items, context) : undefined;
  const filter = binding === undefined && listed === undefined ? filterOf(schema, context) : undefined;
  /** What the form cannot take apart, as JSON text. */
  const field = (children: (aria: FieldAria) => ReactNode): ReactNode => (
    <Field
      id={id}
      label={label}
      description={schema.description}
      required={required}
      error={unparsed ? t('blocks.schemaForm.invalidJson') : context.errors?.[pointer]}
    >
      {children}
    </Field>
  );
  const json = (aria: FieldAria): ReactNode => (
    <JsonControl value={value} onChange={onChange} aria={aria} disabled={disabled} invalid={setUnparsed} />
  );
  let control: ReactNode;
  if (binding !== undefined) {
    control = field((aria) => (
      <FieldRefControl
        binding={binding}
        value={value}
        onChange={onChange}
        label={label}
        aria={aria}
        disabled={disabled}
        sample={context.sample}
      />
    ));
  } else if (listed !== undefined) {
    // A list that holds something else, such as a binding, stays as it is stored (R8).
    control = field((aria) =>
      value !== undefined && !Array.isArray(value) ? (
        json(aria)
      ) : widget === 'sort-keys' ? (
        <SortKeysControl
          binding={listed}
          value={value}
          onChange={onChange}
          label={label}
          aria={aria}
          disabled={disabled}
          maxItems={schema.maxItems}
        />
      ) : (
        <FieldRefControl
          multiple
          binding={listed}
          value={value}
          onChange={onChange}
          label={label}
          aria={aria}
          disabled={disabled}
          sample={context.sample}
          maxItems={schema.maxItems}
          uniqueItems={schema.uniqueItems}
        />
      ),
    );
  } else if (filter !== undefined) {
    const problems = Object.entries(context.errors ?? {}).filter(
      ([at]) => at === pointer || at.startsWith(`${pointer}/`),
    );
    control = (
      <fieldset className="grid gap-2">
        <legend className="text-sm font-medium">{label}</legend>
        {schema.description === undefined ? null : <p className="m-0 text-muted-fg text-sm">{schema.description}</p>}
        <FilterControl
          binding={filter.binding}
          shape={filter.shape}
          value={value}
          onChange={onChange}
          disabled={disabled}
          fallback={field(json)}
        />
        {problems.map(([at, problem]) => (
          <p key={at} role="alert" className="m-0 text-danger text-sm">
            {problem}
          </p>
        ))}
      </fieldset>
    );
  } else if (schema.oneOf !== undefined) {
    control = (
      <BranchField
        name={name}
        label={label}
        schema={schema}
        branches={schema.oneOf}
        required={required}
        value={value}
        onChange={onChange}
        pointer={pointer}
        context={context}
      />
    );
  } else if (widget === 'template-key') {
    control = (
      <TemplateKeyField
        id={id}
        label={label}
        schema={schema}
        required={required}
        error={context.errors?.[pointer]}
        value={value}
        onChange={onChange}
        disabled={disabled}
      />
    );
  } else if (widget === 'template-variables') {
    control = (
      <TemplateVariablesField
        label={label}
        schema={schema}
        required={required}
        value={value}
        onChange={onChange}
        pointer={pointer}
        context={context}
      />
    );
  } else if (isFieldsWidget(widget)) {
    control = (
      <CollectionFieldsField
        widget={widget}
        id={id}
        label={label}
        schema={schema}
        required={required}
        error={context.errors?.[pointer]}
        value={value}
        onChange={onChange}
        collection={context.collection}
        record={recordFrom(schema, context)}
        disabled={disabled}
      />
    );
  } else if (type === 'object' && schema.properties !== undefined) {
    control = (
      <fieldset className="grid gap-2">
        <legend className="text-sm font-medium">{label}</legend>
        <Fields
          schema={schema}
          value={isRecord(value) ? value : {}}
          pointer={pointer}
          context={context}
          onChange={(next) => onChange(Object.keys(next).length === 0 ? undefined : next)}
        />
      </fieldset>
    );
  } else if (type === 'array') {
    control = (
      <ArrayControl
        label={label}
        schema={schema}
        value={value}
        onChange={onChange}
        pointer={pointer}
        context={context}
      />
    );
  } else {
    control = field((aria) => (
      <ScalarControl
        schema={schema}
        value={value}
        onChange={onChange}
        aria={aria}
        disabled={disabled}
        invalid={setUnparsed}
        formula={context.formula}
      />
    ));
  }
  if (binding !== undefined || listed !== undefined || filter !== undefined) {
    control = <Suspense fallback={<Skeleton className="h-9 w-full" />}>{control}</Suspense>;
  }
  return context.renderField === undefined
    ? control
    : context.renderField({ name, pointer, schema, label, required, value, onChange, control });
}

/** The collection `x-kn-record-from` names: an attribute's name, or the id of its relationship. */
function recordFrom(schema: FormSchema, context: Context): string | undefined {
  const from = schema['x-kn-record-from'];
  const held = typeof from === 'string' ? context.attributes?.[from] : undefined;
  const named = isRecord(held) ? held.id : held;
  return typeof named === 'string' && named !== '' ? named : undefined;
}

/** A property's context: the collection and template its `x-kn-*-from` siblings name. */
function withSiblings(context: Context, property: FormSchema, siblings: Readonly<Record<string, unknown>>): Context {
  const collection = property['x-kn-collection-from'];
  const template = property['x-kn-template-from'];
  return {
    ...context,
    ...(typeof collection === 'string' ? { collection: siblingName(siblings, collection) } : {}),
    ...(typeof template === 'string' ? { template: siblingName(siblings, template) } : {}),
  };
}

function Fields({
  schema,
  value,
  onChange,
  pointer,
  context,
}: {
  readonly schema: FormSchema;
  readonly value: Readonly<Record<string, unknown>>;
  readonly onChange: (value: Readonly<Record<string, unknown>>) => void;
  readonly pointer: string;
  readonly context: Context;
}): ReactNode {
  const levels = [{ properties: schema.properties ?? {}, values: value }, ...context.levels];
  return ordered(schema).map(([name, property]) => {
    return (
      <ValueField
        key={name}
        name={name}
        label={property.title ?? name}
        schema={property}
        required={schema.required?.includes(name) === true}
        value={Object.hasOwn(value, name) ? value[name] : undefined}
        pointer={`${pointer}/${escaped(name)}`}
        context={{ ...withSiblings(context, property, value), levels }}
        onChange={(next) => {
          const { [name]: _old, ...rest } = value;
          onChange(next === undefined ? rest : { ...rest, [name]: next });
        }}
      />
    );
  });
}

/**
 * A form generated from a JSON Schema and p2/08's `x-kn-*` vocabulary (spec p2/19 R3, p2/35 R5):
 * `x-kn-order`, `x-kn-widget` (`textarea`, `formula.boolean`, and spec p3/13 C10's `field-names`, a
 * string array of the context collection's field names, and `field-map`, an object keyed by them
 * with one generated control per field), spec p3/10 C15's `template-key`, a select of the tenant's
 * template keys, and `template-variables`, one field per variable of the template its
 * `x-kn-template-from` sibling names), `x-kn-ref` pickers by natural key, nested objects and
 * lists, a choice of branch for a `oneOf`, a filter as rows, the field binder for a value that
 * names a field (`x-kn-field`, or `x-kn-ref` to `fields` with `within`; kn-dev spec p8/40 R2–R4),
 * `sort-keys`, a list of field names with `-` before one that sorts descending, and `kn.icon-picker` for a string marked `x-kn-icon` (kn-dev spec p8/14 R13, lazily). The
 * context collection is `collection`, or the plain string value of the sibling member a
 * widget's `x-kn-collection-from` names; without one the widget is JSON text. A
 * required value is marked; a default is shown, not written; an emptied value removes its key.
 * The server's validator stays the authority: the form holds no rule of its own, and shows
 * `errors` at their pointers.
 */
export function JsonSchemaForm({
  schema,
  value,
  onChange,
  errors,
  idPrefix,
  disabled,
  renderField,
  formula,
  collection,
  record,
  sources,
  attributes,
  sample,
  reorderableArrays,
}: JsonSchemaFormProps): ReactNode {
  return (
    <div className="grid gap-3">
      <Fields
        schema={schema}
        value={value}
        onChange={onChange}
        pointer=""
        context={{
          errors,
          idPrefix,
          disabled,
          renderField,
          formula,
          collection,
          reorderableArrays,
          record,
          sources,
          attributes,
          sample,
          levels: [],
        }}
      />
    </div>
  );
}
