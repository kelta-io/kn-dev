// A mail template as its editor handles it (kn-dev spec p8/45 R28-R39), pure: the variables a block
// may name, a variable's rename through the blocks, what a preview is asked with, and how many
// pictures from the network a mail's HTML would load.
import { isObject, type Json, type JsonObject } from '../documents/model.ts';

/** The names every mail has (R29). */
export const RESERVED = ['tenant.name', 'tenant.brand.name', 'tenant.appUrl', 'recipient.email'] as const;
const RESERVED_ROOTS: readonly string[] = ['tenant', 'recipient'];

export const VARIABLE_TYPES = ['text', 'uri', 'number', 'integer', 'boolean'] as const;
/** What a variable holds, as the editor names it; `other` is a list or a group, which no block prints. */
export type VariableType = (typeof VARIABLE_TYPES)[number] | 'other';

/** The one type a variable's schema has beside null. */
export function typeOf(schema: Json | undefined): VariableType {
  if (!isObject(schema)) return 'other';
  const types = (Array.isArray(schema.type) ? (schema.type as readonly Json[]) : [schema.type]).filter(
    (type) => type !== 'null',
  );
  if (types.length !== 1) return 'other';
  switch (types[0]) {
    case 'string':
      return schema.format === 'uri' ? 'uri' : 'text';
    case 'number':
    case 'integer':
    case 'boolean':
      return types[0];
    default:
      return 'other';
  }
}

/** A variable's schema as another type: its words and its secrecy stay, its limits go. */
export function withType(schema: Json | undefined, type: VariableType): JsonObject {
  const old = isObject(schema) ? schema : {};
  const kept = Object.fromEntries(
    ['title', 'description', 'x-kn-secret'].flatMap((member) => {
      const value = old[member];
      return value === undefined ? [] : [[member, value]];
    }),
  );
  if (type === 'uri') return { ...kept, type: 'string', format: 'uri' };
  return { ...kept, type: type === 'text' ? 'string' : type };
}

export const propertiesOf = (variables: Json | undefined): JsonObject =>
  isObject(variables) && isObject(variables.properties) ? variables.properties : {};

const requiredOf = (variables: JsonObject): readonly Json[] =>
  Array.isArray(variables.required) ? (variables.required as readonly Json[]) : [];

export const isRequired = (variables: Json | undefined, name: string): boolean =>
  isObject(variables) && requiredOf(variables).includes(name);

/** The names a block may print or test: the declared ones that are one value, then every mail's. */
export const printable = (variables: Json | undefined): readonly string[] => [
  ...Object.entries(propertiesOf(variables)).flatMap(([name, schema]) => (typeOf(schema) === 'other' ? [] : [name])),
  ...RESERVED,
];

/** The names a link may lead to (R32). */
export const addresses = (variables: Json | undefined): readonly string[] => [
  ...Object.entries(propertiesOf(variables)).flatMap(([name, schema]) =>
    ['text', 'uri'].includes(typeOf(schema)) ? [name] : [],
  ),
  'tenant.appUrl',
];

/** Whether a variable may be called `name` beside `taken`. */
export const isFreeName = (name: string, taken: readonly string[]): boolean =>
  /^[a-zA-Z_][a-zA-Z0-9_]*$/.test(name) && !RESERVED_ROOTS.includes(name) && !taken.includes(name);

export function newName(taken: readonly string[]): string {
  for (let n = 1; ; n += 1) {
    const name = n === 1 ? 'variable' : `variable${n}`;
    if (!taken.includes(name)) return name;
  }
}

const withVariables = (item: JsonObject, next: JsonObject): JsonObject => ({
  ...item,
  variables: { ...(isObject(item.variables) ? item.variables : { type: 'object' }), ...next },
});

/** The variable `name` with another schema, added when it is new; undefined takes it away. */
export function setVariable(item: JsonObject, name: string, schema: JsonObject | undefined): JsonObject {
  const { [name]: _gone, ...others } = propertiesOf(item.variables);
  if (schema !== undefined) {
    return withVariables(item, { properties: { ...propertiesOf(item.variables), [name]: schema } });
  }
  const required = isObject(item.variables) ? requiredOf(item.variables).filter((entry) => entry !== name) : [];
  return withVariables(item, { properties: others, required });
}

export function setRequired(item: JsonObject, name: string, on: boolean): JsonObject {
  const now = isObject(item.variables) ? requiredOf(item.variables) : [];
  return withVariables(item, { required: [...now.filter((entry) => entry !== name), ...(on ? [name] : [])] });
}

/** What a body's tree holds a name in: a `variable` inline's `name`, and every `{variable}`. */
function renamed(value: Json, from: string, to: string): Json {
  if (Array.isArray(value)) return (value as readonly Json[]).map((entry) => renamed(entry, from, to));
  if (!isObject(value)) return value;
  return Object.fromEntries(
    Object.entries(value).map(([member, entry]) => [
      member,
      entry === from && (member === 'variable' || (member === 'name' && value.type === 'variable'))
        ? to
        : entry === undefined
          ? entry
          : renamed(entry, from, to),
    ]),
  ) as JsonObject;
}

/** A variable under another name, in its place, and in every block that names it. Written sources stay. */
export function renameVariable(item: JsonObject, from: string, to: string): JsonObject {
  const properties = Object.fromEntries(
    Object.entries(propertiesOf(item.variables)).map(([name, schema]) => [name === from ? to : name, schema]),
  ) as JsonObject;
  const required = isObject(item.variables)
    ? requiredOf(item.variables).map((entry) => (entry === from ? to : entry))
    : [];
  const next = withVariables(item, { properties, ...(required.length === 0 ? {} : { required }) });
  return isObject(item.body) ? { ...next, body: renamed(item.body, from, to) } : next;
}

/** Whether the mail is made from blocks (R27). */
export const isDesigned = (item: JsonObject): boolean => isObject(item.body);

export const blocksOf = (item: JsonObject): readonly Json[] =>
  isObject(item.body) && Array.isArray(item.body.blocks) ? (item.body.blocks as readonly Json[]) : [];

/** The same mail as its author goes on with it in HTML (R39). */
export const asHtml = (item: JsonObject, source: { readonly html: string; readonly text: string }): JsonObject => ({
  ...item,
  body: null,
  html: source.html,
  text: source.text,
});

/** An empty mail of blocks: HTML cannot be read back (R39). */
export const asBlocks = (item: JsonObject): JsonObject => ({ ...item, body: { blocks: [] }, html: null, text: null });

/** What the preview route takes of a template, or null while there is nothing to draw. */
export function previewed(item: JsonObject): JsonObject | null {
  const parts = Object.fromEntries(
    (['subject', 'body', 'html', 'text', 'variables'] as const).flatMap((member) => {
      const value = item[member];
      return value === undefined || value === null ? [] : [[member, value]];
    }),
  ) as JsonObject;
  if (isDesigned(item)) return blocksOf(item).length === 0 ? null : parts;
  return typeof item.html === 'string' && item.html !== '' ? parts : null;
}

/** The values given that the template still has a variable for. */
export const valuesFor = (variables: Json | undefined, values: JsonObject): JsonObject =>
  Object.fromEntries(Object.entries(values).filter(([name]) => name in propertiesOf(variables)));

const ENTITIES: readonly (readonly [RegExp, string])[] = [
  [/&#x0*2f;|&#0*47;|&sol;/gi, '/'],
  [/&#x0*3a;|&#0*58;|&colon;/gi, ':'],
];
const REMOTE = /\b(?:src|srcset|background)\s*=\s*["']?\s*(?:https:)?\/\/|url\(\s*(?:["']|&quot;)?\s*(?:https:)?\/\//gi;

/**
 * How many pictures `html` would load from the network if its reader let it: a count for the words
 * beside Load images. The frame's own policy is what blocks them, whatever this finds.
 */
export function remoteImages(html: string): number {
  const plain = ENTITIES.reduce((text, [entity, character]) => text.replace(entity, character), html);
  return plain.match(REMOTE)?.length ?? 0;
}
