// Config attributes whose schema names fields of a collection or holds a formula (kn-dev spec p8/40
// R4, R31, R32): `kn.config-editor` draws them from the type's own JSON Schema, so a list view's
// columns, a metric's filter or an approval step's condition is picked and checked in place of JSON
// text. No type or attribute is named here: an annotation in the contract is enough.
import {
  type FieldEditor,
  type FieldEditorProps,
  type FormSchema,
  type FormulaUsedBy,
  JsonSchemaForm,
} from '@kn/blocks';
import { type ReactNode, useMemo } from 'react';
import { COLLECTIONS, FORMULA_SURFACES } from '../api.ts';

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

/**
 * `node` with each `$ref` replaced by what it names; the reference's own members win. A reference
 * into itself, or to a document the schema does not hold, is left as it is, and drawn as JSON.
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
      const resolved = inlined(target, document, documents, [...open, key]);
      return { ...(resolved as Json), ...(inlined(own, base, documents, open) as Json) };
    }
  }
  return Object.fromEntries(
    Object.entries(node)
      .filter(([name]) => name !== '$defs')
      .map(([name, value]) => [name, inlined(value, base, documents, open)]),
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

/** The attribute that holds the item's collection, and whether it holds an id or a name. */
function collectionAttribute(properties: Json): { readonly name: string; readonly byId: boolean } | undefined {
  for (const [name, property] of Object.entries(properties)) {
    const ref = isObject(property) ? property['x-kn-ref'] : undefined;
    if (isObject(ref) && ref.type === COLLECTIONS) return { name, byId: ref.by === 'id' };
  }
  return undefined;
}

/** What the config editor draws from the schema: one property per attribute. */
export interface SchemaField {
  readonly schema: FormSchema;
  readonly surface: FormulaUsedBy | undefined;
  readonly collection: { readonly name: string; readonly byId: boolean } | undefined;
}

/** The attributes of `configType` whose values name fields or hold a formula of a known surface. */
export function schemaFieldsOf(configType: string, schema: unknown): Readonly<Record<string, SchemaField>> {
  if (!isObject(schema) || !isObject(schema.properties)) return {};
  const documents = documentsOf(schema);
  const surface = Object.hasOwn(SURFACES, configType) ? SURFACES[configType] : undefined;
  const collection = collectionAttribute(schema.properties);
  const found: Record<string, SchemaField> = {};
  for (const [name, property] of Object.entries(schema.properties)) {
    const whole = inlined(property, schema, documents, []);
    const formula = surface !== undefined && collection !== undefined && some(whole, isFormula);
    if (some(whole, namesField) || formula) {
      found[name] = { schema: whole as FormSchema, surface: formula ? surface : undefined, collection };
    }
  }
  return found;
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
}: FieldEditorProps & { readonly definition: SchemaField }): ReactNode {
  const { name } = field;
  const json = definition.schema['x-kn-field-type'] === 'JSON';
  const { surface, collection } = definition;
  const schema = useMemo<FormSchema>(
    () => ({
      type: 'object',
      properties: { [name]: { ...definition.schema, title: field.displayName ?? name } },
      required: field.required ? [name] : [],
    }),
    [definition.schema, field.displayName, field.required, name],
  );
  const target = text(collection === undefined ? undefined : recordValues[collection.name]);
  const context = collection?.byId ? { collectionId: target } : { collection: target };
  const current = parsed(value, json);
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
      onChange={(next) => {
        const stored = next[name];
        onChange(stored === undefined ? '' : json ? JSON.stringify(stored, null, 2) : (stored as string));
        onBlur();
      }}
    />
  );
}

/** The editor of each field `schemaFieldsOf` found; build it once per type, or the inputs remount. */
export function schemaEditorsOf(configType: string, schema: unknown): Readonly<Record<string, FieldEditor>> {
  return Object.fromEntries(
    Object.entries(schemaFieldsOf(configType, schema)).map(([name, definition]) => {
      const editor: FieldEditor = (props) => <SchemaFieldEditor {...props} definition={definition} />;
      return [name, editor];
    }),
  );
}
