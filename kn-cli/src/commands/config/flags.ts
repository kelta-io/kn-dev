/**
 * Generated flags (kn-dev spec p5/20 C12): one `--<kebab-name> <value>` per top-level scalar
 * property of a type's schema that is not `readOnly`, parsed by the property's type before any
 * write request. A name whose flag would equal a fixed or global option gets none: set it with
 * `-f`. Arrays and objects are set with `-f` too.
 */
import { CliError } from '../../errors.ts';

export type ScalarType = 'string' | 'integer' | 'number' | 'boolean';

export interface GeneratedFlag {
  /** The top-level property. */
  property: string;
  /** `--display-name`. */
  flag: string;
  type: ScalarType;
  /** The allowed values, when the schema has an `enum`. */
  values: readonly unknown[] | null;
}

/** The fixed options of `apply` and `delete`, and the program's global ones. */
export const FIXED_FLAGS: ReadonlySet<string> = new Set([
  '--file',
  '--yes',
  '--dry-run',
  '--allow-destructive',
  '--show-values',
  '--environment',
  '--unset',
  '--help',
  '--profile',
  '--output',
  '--verbose',
  '--version',
]);

const SCALARS: ReadonlySet<string> = new Set(['string', 'integer', 'number', 'boolean']);
const NAME = /^[a-z][A-Za-z0-9]*$/;
const INTEGER = /^-?(0|[1-9][0-9]*)$/;
const NUMBER = /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?$/;

export function kebab(name: string): string {
  return name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
}

/** A property schema's one scalar type (`["string", "null"]` counts as `string`), or null. */
function scalarOf(schema: Record<string, unknown>): ScalarType | null {
  const declared = schema.type;
  const types = Array.isArray(declared) ? declared.filter((t) => t !== 'null') : [declared];
  if (types.length !== 1 || typeof types[0] !== 'string' || !SCALARS.has(types[0])) return null;
  return types[0] as ScalarType;
}

export function flagsOf(schema: unknown): GeneratedFlag[] {
  if (typeof schema !== 'object' || schema === null) return [];
  const properties = (schema as { properties?: unknown }).properties;
  if (typeof properties !== 'object' || properties === null) return [];
  const flags: GeneratedFlag[] = [];
  for (const [property, raw] of Object.entries(properties as Record<string, unknown>)) {
    if (!NAME.test(property) || typeof raw !== 'object' || raw === null) continue;
    const definition = raw as Record<string, unknown>;
    if (definition.readOnly === true) continue;
    const type = scalarOf(definition);
    if (type === null) continue;
    const flag = `--${kebab(property)}`;
    if (FIXED_FLAGS.has(flag)) continue;
    flags.push({ property, flag, type, values: Array.isArray(definition.enum) ? definition.enum : null });
  }
  return flags.sort((a, b) => (a.flag < b.flag ? -1 : a.flag > b.flag ? 1 : 0));
}

/** A flag's value by its property's type; `INVALID_ARGUMENTS` when it does not parse. */
export function parseFlag(flag: GeneratedFlag, raw: string): unknown {
  let value: unknown;
  switch (flag.type) {
    case 'integer':
      if (!INTEGER.test(raw)) throw new CliError('INVALID_ARGUMENTS', `${flag.flag} takes an integer`);
      value = Number(raw);
      if (!Number.isSafeInteger(value)) throw new CliError('INVALID_ARGUMENTS', `${flag.flag} is out of range`);
      break;
    case 'number':
      if (!NUMBER.test(raw)) throw new CliError('INVALID_ARGUMENTS', `${flag.flag} takes a number`);
      value = Number(raw);
      break;
    case 'boolean':
      if (raw !== 'true' && raw !== 'false')
        throw new CliError('INVALID_ARGUMENTS', `${flag.flag} takes true or false`);
      value = raw === 'true';
      break;
    default:
      value = raw;
  }
  if (flag.values !== null && !flag.values.some((allowed) => allowed === value)) {
    throw new CliError(
      'INVALID_ARGUMENTS',
      `${flag.flag} is one of ${flag.values.map((v) => JSON.stringify(v)).join(', ')}`,
    );
  }
  return value;
}

/** The edits of one command line: properties set, then properties removed. */
export interface Edits {
  set: ReadonlyMap<string, unknown>;
  unset: readonly string[];
}

export function hasEdits(edits: Edits): boolean {
  return edits.set.size > 0 || edits.unset.length > 0;
}

/** The base item with the edits applied; `--unset` removes a top-level property (spec p2/31 R12). */
export function applyEdits(base: Record<string, unknown>, edits: Edits): Record<string, unknown> {
  const item: Record<string, unknown> = { ...base };
  for (const [property, value] of edits.set) item[property] = value;
  for (const property of edits.unset) delete item[property];
  return item;
}

/** The JSON pointers an edit may change: the edited properties and everything under them. */
export function editedPointers(edits: Edits): string[] {
  const pointerOf = (name: string) => `/${name.replaceAll('~', '~0').replaceAll('/', '~1')}`;
  return [...edits.set.keys(), ...edits.unset].map(pointerOf);
}
