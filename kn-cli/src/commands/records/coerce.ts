/**
 * Field values (kn-dev spec p5/21 C9, C11): a `--set <field>=<value>` coerced by the field's type,
 * and the write's attributes and relationships. The CLI copies no validation rule: required
 * fields, patterns, enums and the rest are the server's.
 */
import { CliError } from '../../errors.ts';
import { type Definition, type FieldDescriptor, fieldOrFail, isSecret } from './definition.ts';

const INTEGER = /^-?(0|[1-9]\d*)$/;
const NUMBER = /^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/;
/** A money amount's text (spec p10/03 R4): digits and one point, no exponent, no `+`. */
const AMOUNT = /^-?\d+(\.\d+)?$/;
const CURRENCY_CODE = /^[A-Z]{3}$/;

function invalid(field: FieldDescriptor, raw: string, what: string): CliError {
  return new CliError('INVALID_VALUE', `${field.name} is ${field.type}: '${raw}' is not ${what}`);
}

/**
 * A money cell is `"<amount> <CODE>"` (`12.50 USD`); a fixed-currency field also takes the bare
 * amount (spec p10/03 R37). The amount stays text, as written: the server checks its digits
 * against the currency's exponent (R6), the CLI keeps no currency table.
 */
function money(field: FieldDescriptor, raw: string): { amount: string; currency: string } {
  const [amount = '', code, ...extra] = raw.trim().split(/\s+/);
  if (!AMOUNT.test(amount) || extra.length > 0) throw invalid(field, raw, "an amount like '12.50 USD'");
  if (code === undefined) {
    if (field.fixedCurrency === undefined) throw invalid(field, raw, "an amount and a currency, like '12.50 USD'");
    return { amount, currency: field.fixedCurrency };
  }
  if (!CURRENCY_CODE.test(code)) throw invalid(field, raw, 'a 3-letter currency code like USD');
  return { amount, currency: code };
}

/** A command-line value as the field's type; the literal `null` is null on every type. */
export function coerce(field: FieldDescriptor, raw: string): unknown {
  if (raw === 'null') return null;
  if (field.isRelationship) return raw;
  switch (field.type) {
    case 'INTEGER':
    case 'LONG': {
      if (!INTEGER.test(raw) || !Number.isSafeInteger(Number(raw))) throw invalid(field, raw, 'an integer');
      return Number(raw);
    }
    case 'MONEY':
      return money(field, raw);
    case 'DOUBLE':
    case 'PERCENT':
      if (!NUMBER.test(raw) || !Number.isFinite(Number(raw))) throw invalid(field, raw, 'a number');
      return Number(raw);
    case 'BOOLEAN':
      if (raw === 'true') return true;
      if (raw === 'false') return false;
      throw invalid(field, raw, 'true or false');
    case 'JSON':
    case 'ARRAY': {
      let value: unknown;
      try {
        value = JSON.parse(raw);
      } catch {
        throw invalid(field, raw, 'JSON');
      }
      if (field.type === 'ARRAY' && !Array.isArray(value)) throw invalid(field, raw, 'a JSON array');
      return value;
    }
    default:
      return raw;
  }
}

/** A field a write may name: in the definition, and not maintained by the platform. */
export function writableField(definition: Definition, name: string): FieldDescriptor {
  const field = fieldOrFail(definition, name);
  if (field.systemMaintained) {
    throw new CliError('FIELD_NOT_WRITABLE', `${definition.name}.${name} is maintained by the platform`);
  }
  return field;
}

export interface WriteBody {
  attributes: Record<string, unknown>;
  relationships: Record<string, { data: { type: string; id: string } | null }>;
}

/** Splits `values` (field name → value) into attributes and relationships. */
export function writeBody(definition: Definition, values: ReadonlyMap<string, unknown>): WriteBody {
  const body: WriteBody = { attributes: {}, relationships: {} };
  for (const [name, value] of values) {
    const field = writableField(definition, name);
    if (field.isRelationship) {
      if (value !== null && typeof value !== 'string') {
        throw new CliError('INVALID_VALUE', `${name} is a reference: its value is an id or null`);
      }
      const target = field.reference?.target ?? name;
      body.relationships[name] = { data: value === null ? null : { type: target, id: value } };
    } else body.attributes[name] = value;
  }
  return body;
}

/**
 * The write's values: `--data`'s object, then each `--set` over it, then `--set-stdin`'s value.
 * A secret field refuses `--set` before anything is sent (C11).
 */
export function collectValues(
  definition: Definition,
  data: Readonly<Record<string, unknown>>,
  sets: ReadonlyArray<[string, string]>,
  stdin: { field: string; value: string } | null,
): Map<string, unknown> {
  const values = new Map<string, unknown>();
  for (const [name, value] of Object.entries(data)) {
    writableField(definition, name);
    values.set(name, value);
  }
  for (const [name, raw] of sets) {
    const field = writableField(definition, name);
    if (isSecret(field)) {
      throw new CliError(
        'SECRET_ON_COMMAND_LINE',
        `${name} is secret: pass it with --set-stdin ${name} or in a --data @file, never as an argument`,
      );
    }
    values.set(name, coerce(field, raw));
  }
  if (stdin !== null) {
    const field = writableField(definition, stdin.field);
    values.set(stdin.field, coerce(field, stdin.value));
  }
  return values;
}
