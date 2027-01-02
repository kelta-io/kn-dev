// Config attributes `kn.config-editor` draws from the type's own JSON Schema (kn-dev spec p8/43
// R1–R6): a choice, a reference by key, a structured value, a value whose schema another item holds
// (a job's parameters), and p8/40 R4, R31 and R32's field names and formulas. What has no schema
// keeps the record form's own control. No type or attribute is named here: the contract is enough.
import {
  type FieldEditor,
  type FieldEditorProps,
  type FormSchema,
  type FormulaUsedBy,
  JsonSchemaForm,
  keptMembers,
  referenceKey,
  useReferenceItems,
} from '@kn/blocks';
import { useMessages } from '@kn/shell-api/setup';
import { Field, Skeleton, Textarea, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { COLLECTIONS, FORMULA_SURFACES } from '../api.ts';
import { SETUP_MESSAGES } from '../i18n.ts';

const SURFACES: Readonly<Record<string, FormulaUsedBy>> = FORMULA_SURFACES;

type Json = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

/** Every document of the schema by its `$id`: itself and the ones embedded in `$defs`. */
function documentsOf(schema: Json): ReadonlyMap<string, Json> {
  const found = new Map<string, Json>();
  const visit = (value: unknown) => {
    if (Array.isArray(value)) for (const item of value) visit(item);
    if (!isObject(value)) return;
    if (typeof value.$id === 'string') found.set(value.$id, value);
    for (const member of Object.values(value)) visit(member);
  };
  visit(schema);
  return found;
}

function pointed(document: Json, pointer: string): unknown {
  let at: unknown = document;
  for (const part of pointer.split('/').slice(1)) {
    const name = decodeURIComponent(part).replaceAll('~1', '/').replaceAll('~0', '~');
    at = Array.isArray(at) ? at[Number(name)] : isObject(at) && Object.hasOwn(at, name) ? at[name] : undefined;
  }
  return at;
}

/** Whether a document refers back to its own root, as a schema for schemas does. */
function refersToItself(document: Json): boolean {
  const own = new Set<unknown>(['#', document.$id, `${String(document.$id)}#`]);
  // The root may itself be a reference, such as `#/$defs/schema`.
  if (typeof document.$ref === 'string' && document.$ref.startsWith('#/')) own.add(document.$ref);
  const visit = (value: unknown): boolean =>
    Array.isArray(value)
      ? value.some(visit)
      : isObject(value) && (own.has(value.$ref) || Object.values(value).some(visit));
  // A document embedded in `$defs` has a root of its own.
  const { $ref: _root, $defs, ...rest } = document;
  const parts = isObject($defs) ? Object.values($defs).filter((part) => !isObject(part) || part.$id === undefined) : [];
  return visit([rest, parts]);
}

/** `anyOf` and `oneOf` with a `null` and one other shape: that shape, which may be `null`. */
function withNull(node: Json): Json {
  for (const keyword of ['anyOf', 'oneOf']) {
    const shapes = node[keyword];
    if (!Array.isArray(shapes) || shapes.length !== 2) continue;
    const other = shapes.find((shape) => isObject(shape) && shape.type !== 'null');
    if (!isObject(other) || typeof other.type !== 'string' || !shapes.some((shape) => shape?.type === 'null')) continue;
    const { [keyword]: _shapes, ...own } = node;
    return { ...other, type: [other.type, 'null'], ...own };
  }
  return node;
}

/**
 * `node` with each `$ref` replaced by what it names; the reference's own members win. A reference
 * into itself, or to a document the schema does not hold, is left as it is, and drawn as JSON; one
 * to a document that refers to its own root, and names no field, keeps only its words, and is JSON
 * text (p8/43 R4).
 */
function inlined(node: unknown, root: Json, documents: ReadonlyMap<string, Json>, open: readonly string[]): unknown {
  if (Array.isArray(node)) return node.map((item) => inlined(item, root, documents, open));
  if (!isObject(node)) return node;
  const base = typeof node.$id === 'string' ? node : root;
  const ref = node.$ref;
  if (typeof ref === 'string') {
    const [address = '', pointer = ''] = ref.split('#', 2);
    const document = address === '' ? base : documents.get(address);
    const key = `${String(document?.$id ?? '')}#${pointer}`;
    const target = document === undefined || open.includes(key) ? undefined : pointed(document, pointer);
    if (document !== undefined && isObject(target)) {
      const { $ref: _ref, ...own } = node;
      if (pointer === '' && refersToItself(document) && !some(document, (at) => namesField(at) || isFormula(at))) {
        const { title, description } = document;
        return { title, description, ...(inlined(own, base, documents, open) as Json) };
      }
      const resolved = inlined(target, document, documents, [...open, key]);
      return { ...(resolved as Json), ...(inlined(own, base, documents, open) as Json) };
    }
  }
  return withNull(
    Object.fromEntries(
      Object.entries(node)
        .filter(([name]) => name !== '$defs')
        .map(([name, value]) => [name, inlined(value, base, documents, open)]),
    ),
  );
}

const some = (value: unknown, test: (node: Json) => boolean): boolean =>
  Array.isArray(value)
    ? value.some((item) => some(item, test))
    : isObject(value) && (test(value) || Object.values(value).some((member) => some(member, test)));

const namesField = (node: Json): boolean => {
  const ref = node['x-kn-ref'];
  return isObject(ref) && ref.type === 'fields' && ref.by !== 'id' && ref.within !== undefined;
};
const isFormula = (node: Json): boolean => node['x-kn-widget'] === 'formula.boolean';

/** A choice, or a reference by key, in a field of text (R1, R2). */
const isPicked = (node: Json): boolean => {
  const ref = node['x-kn-ref'];
  return (
    node['x-kn-field-type'] === 'STRING' &&
    ((Array.isArray(node.enum) && node.enum.length > 0) ||
      (isObject(ref) && ref.by === 'key' && ref.within === undefined))
  );
};
/** A schema `JsonSchemaForm` draws as more than one box of JSON text (R3). */
const hasShape = (node: Json): boolean =>
  isObject(node.properties) ||
  isObject(node.items) ||
  Array.isArray(node.oneOf) ||
  Array.isArray(node.enum) ||
  ['string', 'number', 'integer', 'boolean'].includes(String(node.type));

/** The attribute that holds the item's collection, and whether it holds an id or a name. */
function collectionAttribute(properties: Json): { readonly name: string; readonly byId: boolean } | undefined {
  for (const [name, property] of Object.entries(properties)) {
    const ref = isObject(property) ? property['x-kn-ref'] : undefined;
    if (isObject(ref) && ref.type === COLLECTIONS) return { name, byId: ref.by === 'id' };
  }
  return undefined;
}

/** Where a value's schema is: at `pointer` in the item of `type` that the attribute `field` names (R5). */
interface SchemaSource {
  readonly field: string;
  readonly label: string;
  readonly type: string;
  readonly byId: boolean;
  readonly pointer: string;
}

function sourceOf(property: unknown, properties: Json): SchemaSource | undefined {
  const from = isObject(property) ? property['x-kn-schema-from'] : undefined;
  const field = isObject(from) ? text(from.ref) : undefined;
  const pointer = isObject(from) ? text(from.pointer) : undefined;
  const named = field === undefined ? undefined : properties[field];
  const ref = isObject(named) ? named['x-kn-ref'] : undefined;
  const type = isObject(ref) ? text(ref.type) : undefined;
  if (!isObject(named) || field === undefined || pointer === undefined || type === undefined) return undefined;
  return { field, label: text(named.title) ?? field, type, byId: isObject(ref) && ref.by === 'id', pointer };
}

/** What the config editor draws from the schema: one property per attribute. */
export interface SchemaField {
  readonly schema: FormSchema;
  readonly surface: FormulaUsedBy | undefined;
  readonly collection: { readonly name: string; readonly byId: boolean } | undefined;
  /** The schema is another item's: `schema` holds only the attribute's own words. */
  readonly from?: SchemaSource | undefined;
}

/** The attributes of `configType` the editor draws from its schema, by name. */
export function schemaFieldsOf(configType: string, schema: unknown): Readonly<Record<string, SchemaField>> {
  if (!isObject(schema) || !isObject(schema.properties)) return {};
  const documents = documentsOf(schema);
  const surface = Object.hasOwn(SURFACES, configType) ? SURFACES[configType] : undefined;
  const collection = collectionAttribute(schema.properties);
  const found: Record<string, SchemaField> = {};
  for (const [name, property] of Object.entries(schema.properties)) {
    const whole = inlined(property, schema, documents, []);
    if (!isObject(whole) || whole.readOnly === true) continue;
    const json = whole['x-kn-field-type'] === 'JSON';
    const from = json ? sourceOf(property, schema.properties) : undefined;
    const formula = surface !== undefined && collection !== undefined && some(whole, isFormula);
    if (from !== undefined || isPicked(whole) || (json && hasShape(whole)) || some(whole, namesField) || formula) {
      found[name] = { schema: whole as FormSchema, surface: formula ? surface : undefined, collection, from };
    }
  }
  return found;
}

/**
 * The starting values of a new item: `{}` for a required structure of members, which the form
 * could otherwise not send while its members are all optional or blank.
 */
export function schemaStartsOf(configType: string, schema: unknown): Readonly<Record<string, unknown>> {
  const required = isObject(schema) && Array.isArray(schema.required) ? schema.required : [];
  return Object.fromEntries(
    Object.entries(schemaFieldsOf(configType, schema))
      .filter(
        ([name, { schema: one }]) =>
          required.includes(name) &&
          one.default === undefined &&
          one['x-kn-field-type'] === 'JSON' &&
          (one.type === 'object' || one.oneOf?.every((branch) => branch.type === 'object') === true),
      )
      .map(([name]) => [name, {}]),
  );
}

/** A `JSON` field's control value is its text; any other field's is the value. */
function parsed(value: unknown, json: boolean): unknown {
  if (value === null || value === '') return undefined;
  if (!json || typeof value !== 'string') return value;
  try {
    return JSON.parse(value) as unknown;
  } catch {
    return value;
  }
}

/**
 * What a field holds while a member's JSON text does not parse (R4): no JSON, so the record form
 * refuses it with its own message and sends nothing.
 */
const UNPARSED = '{';

type EditorProps = FieldEditorProps & { readonly definition: SchemaField };

function SchemaFieldEditor({
  definition,
  id,
  field,
  value,
  onChange,
  onBlur,
  error,
  disabled,
  recordValues,
}: EditorProps): ReactNode {
  const { name } = field;
  const json = definition.schema['x-kn-field-type'] === 'JSON';
  const { surface, collection } = definition;
  const schema = useMemo<FormSchema>(() => {
    // The record form has set a create's defaults, so an empty choice is none, not the default.
    const { default: _default, ...own } = definition.schema;
    return {
      type: 'object',
      properties: { [name]: { ...own, title: field.displayName ?? name } },
      required: field.required ? [name] : [],
    };
  }, [definition.schema, field.displayName, field.required, name]);
  const target = text(collection === undefined ? undefined : recordValues[collection.name]);
  const context = collection?.byId ? { collectionId: target } : { collection: target };
  // The last value without the text that does not parse, and the members whose text it is.
  const [held, setHeld] = useState<unknown>(undefined);
  const last = useRef<unknown>(undefined);
  const unparsed = useRef(new Set<string>());
  const current = value === UNPARSED ? held : parsed(value, json);
  if (value !== UNPARSED) last.current = current;
  const store = (next: unknown): void => {
    last.current = next;
    setHeld(next);
    if (unparsed.current.size > 0) onChange(UNPARSED);
    else if (next === undefined) onChange('');
    else onChange(json ? JSON.stringify(next, null, 2) : (next as string));
    onBlur();
  };
  return (
    <JsonSchemaForm
      schema={schema}
      idPrefix={id.endsWith(`-${name}`) ? id.slice(0, -name.length - 1) : id}
      value={current === undefined ? {} : { [name]: current }}
      attributes={recordValues}
      record={text(recordValues.name)}
      collection={target}
      formula={surface === undefined ? undefined : { ...context, usedBy: surface }}
      errors={error === undefined ? undefined : { [`/${name}`]: error }}
      disabled={disabled}
      reorderableArrays
      onChange={(next) => store(next[name])}
      onUnparsed={(pointer, bad) => {
        const before = unparsed.current.size;
        if (bad) unparsed.current.add(pointer);
        else unparsed.current.delete(pointer);
        if (before === 0 || unparsed.current.size === 0) store(last.current);
      }}
    />
  );
}

/** A field whose schema the item another field names holds (R5), such as a job's parameters. */
function SchemaFromEditor({ source, ...props }: EditorProps & { readonly source: SchemaSource }): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const { definition, id, field, value, onChange, onBlur, error, disabled, recordValues } = props;
  const chosen = text(recordValues[source.field]);
  const items = useQuery({ ...useReferenceItems(source.type), enabled: chosen !== undefined });
  const item = items.data?.find((one) => (source.byId ? one.id : referenceKey(one)) === chosen);
  const schema = useMemo(() => {
    const own = item === undefined ? undefined : pointed(item.attributes, source.pointer);
    return isObject(own) ? (inlined(own, own, documentsOf(own), []) as FormSchema) : undefined;
  }, [item, source.pointer]);
  // Another item was chosen: the members its schema also has are kept, the others go.
  const drawn = useRef(chosen);
  useEffect(() => {
    if (schema === undefined || drawn.current === chosen) return;
    drawn.current = chosen;
    const current = parsed(value, true);
    if (!isObject(current)) return;
    const kept = keptMembers(current, schema);
    if (Object.keys(kept).length < Object.keys(current).length) onChange(JSON.stringify(kept, null, 2));
  });
  const words = useMemo<SchemaField>(
    () => ({
      ...definition,
      schema: { ...schema, description: definition.schema.description ?? '', 'x-kn-field-type': 'JSON' },
    }),
    [definition, schema],
  );
  const label = field.displayName ?? field.name;
  const note =
    chosen === undefined
      ? t('core.config.chooseFirst', { field: source.label })
      : schema !== undefined && schema.type === 'object' && Object.keys(schema.properties ?? {}).length === 0
        ? t('core.config.nothingToSet')
        : undefined;
  if (note !== undefined) {
    return (
      <fieldset className="grid gap-1">
        <legend className="font-medium text-sm">{label}</legend>
        <p className="m-0 text-muted-fg text-sm">{note}</p>
        {error === undefined ? null : (
          <p role="alert" className="m-0 text-danger text-xs">
            {error}
          </p>
        )}
      </fieldset>
    );
  }
  if (items.isPending) return <Skeleton className="h-9 w-full" />;
  if (schema !== undefined && hasShape(schema)) return <SchemaFieldEditor key={chosen} {...props} definition={words} />;
  return (
    <Field
      id={id}
      label={label}
      description={[field.description, t('core.config.schemaUnavailable', { field: label })].filter(Boolean).join(' ')}
      error={error}
      required={field.required}
    >
      {(aria) => (
        <Textarea
          {...aria}
          rows={6}
          spellCheck={false}
          className="font-mono text-xs"
          value={typeof value === 'string' ? value : ''}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
          onBlur={onBlur}
        />
      )}
    </Field>
  );
}

/** The editor of each field `schemaFieldsOf` found; build it once per type, or the inputs remount. */
export function schemaEditorsOf(configType: string, schema: unknown): Readonly<Record<string, FieldEditor>> {
  return Object.fromEntries(
    Object.entries(schemaFieldsOf(configType, schema)).map(([name, definition]) => {
      const { from } = definition;
      const editor: FieldEditor = (props) =>
        from === undefined ? (
          <SchemaFieldEditor {...props} definition={definition} />
        ) : (
          <SchemaFromEditor {...props} definition={definition} source={from} />
        );
      return [name, editor];
    }),
  );
}
