/**
 * A flow's input (kn-dev spec p5/21 C16): `--input` gives the whole object, `--set <key>=<value>`
 * one top-level property, coerced by that property's JSON Schema `type` in the flow's
 * `inputSchema`. A key the schema lacks is `UNKNOWN_FIELD` when it sets
 * `additionalProperties: false`, else a string. The server checks the input.
 */
import { CliError } from '../../errors.ts';
import { unknownField } from '../records/definition.ts';

export type InputSchema = Record<string, unknown> | null;

function typesOf(property: unknown): string[] {
  const type = (property as { type?: unknown } | undefined)?.type;
  if (typeof type === 'string') return [type];
  if (Array.isArray(type)) return type.filter((t): t is string => typeof t === 'string');
  return [];
}

function invalid(key: string, raw: string, what: string): CliError {
  return new CliError('INVALID_VALUE', `input ${key}: '${raw}' is not ${what}`);
}

/** One `--set` value as the property's type; `null` is null. */
export function coerceInput(schema: InputSchema, key: string, raw: string): unknown {
  const properties = (schema?.properties ?? {}) as Record<string, unknown>;
  if (!Object.hasOwn(properties, key)) {
    if (schema?.additionalProperties === false) throw unknownField(key, Object.keys(properties), "the flow's input");
    return raw;
  }
  if (raw === 'null') return null;
  const type = typesOf(properties[key]).find((t) => t !== 'null');
  switch (type) {
    case 'integer':
      if (!/^-?(0|[1-9]\d*)$/.test(raw) || !Number.isSafeInteger(Number(raw))) throw invalid(key, raw, 'an integer');
      return Number(raw);
    case 'number':
      if (!/^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/.test(raw)) throw invalid(key, raw, 'a number');
      return Number(raw);
    case 'boolean':
      if (raw === 'true') return true;
      if (raw === 'false') return false;
      throw invalid(key, raw, 'true or false');
    case 'object':
    case 'array': {
      let value: unknown;
      try {
        value = JSON.parse(raw);
      } catch {
        throw invalid(key, raw, 'JSON');
      }
      const ok =
        type === 'array' ? Array.isArray(value) : typeof value === 'object' && value !== null && !Array.isArray(value);
      if (!ok) throw invalid(key, raw, `a JSON ${type}`);
      return value;
    }
    default:
      return raw;
  }
}

/** `--set` values merged over `--input`'s object. */
export function buildInput(
  schema: InputSchema,
  base: Readonly<Record<string, unknown>>,
  sets: ReadonlyArray<[string, string]>,
): Record<string, unknown> {
  const input: Record<string, unknown> = { ...base };
  for (const [key, raw] of sets) input[key] = coerceInput(schema, key, raw);
  return input;
}
