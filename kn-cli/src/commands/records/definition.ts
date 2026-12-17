/**
 * A collection's definition as the caller reads it (kn-dev spec p5/21 C9): one
 * `GET /api/collection-definitions/{name}` per run, no cache. An unknown collection, or one the
 * caller cannot see, is the server's `404` (exit 4). Hidden fields are not in it, so a command
 * cannot name them.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { callOne } from '../shared/request.ts';
import { segment } from '../shared/segments.ts';

export interface FieldDescriptor {
  name: string;
  type: string;
  required: boolean;
  isRelationship: boolean;
  systemMaintained: boolean;
  writeOnly?: boolean;
  classification?: string | null;
  enum?: unknown[];
  reference?: { target: string };
  /** A `MONEY` field's fixed currency code (spec p10/03 R2): its cell may be a bare amount. */
  fixedCurrency?: string;
}

export interface Definition {
  name: string;
  displayField: string | null;
  readOnly: boolean;
  kind: string;
  fields: FieldDescriptor[];
}

/** The four audit fields a user collection's list starts with (spec p1/07 C16). */
export const AUDIT_FIELDS = new Set(['createdAt', 'createdBy', 'updatedAt', 'updatedBy']);

function fieldOf(raw: unknown): FieldDescriptor | null {
  if (typeof raw !== 'object' || raw === null) return null;
  const f = raw as Record<string, unknown>;
  if (typeof f.name !== 'string' || typeof f.type !== 'string') return null;
  const field: FieldDescriptor = {
    name: f.name,
    type: f.type,
    required: f.required === true,
    isRelationship: f.isRelationship === true,
    systemMaintained: f.systemMaintained === true,
  };
  if (f.writeOnly === true) field.writeOnly = true;
  if (typeof f.classification === 'string' || f.classification === null) field.classification = f.classification;
  if (Array.isArray(f.enum)) field.enum = f.enum;
  const reference = f.reference as { target?: unknown } | undefined;
  if (typeof reference?.target === 'string') field.reference = { target: reference.target };
  const currency = (f.money as { currency?: { mode?: unknown; code?: unknown } } | undefined)?.currency;
  if (currency?.mode === 'fixed' && typeof currency.code === 'string') field.fixedCurrency = currency.code;
  return field;
}

export async function readDefinition(ctx: Context, connection: Connection, name: string): Promise<Definition> {
  const path = `/api/collection-definitions/${segment(name, 'collection name')}`;
  const query = new URLSearchParams({ 'fields[collection-definitions]': 'name,fields,displayField,readOnly,kind' });
  const doc = await callOne(ctx, connection, { method: 'GET', path, query });
  const a = doc.data.attributes ?? {};
  if (!Array.isArray(a.fields)) throw new CliError('INVALID_RESPONSE', `the definition of ${name} has no fields`);
  return {
    name: typeof a.name === 'string' ? a.name : name,
    displayField: typeof a.displayField === 'string' ? a.displayField : null,
    readOnly: a.readOnly === true,
    kind: typeof a.kind === 'string' ? a.kind : 'data',
    fields: a.fields.map(fieldOf).filter((f): f is FieldDescriptor => f !== null),
  };
}

function distance(a: string, b: string): number {
  const row = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i += 1) {
    let previous = row[0] as number;
    row[0] = i;
    for (let j = 1; j <= b.length; j += 1) {
      const kept = row[j] as number;
      row[j] = Math.min(
        (row[j] as number) + 1,
        (row[j - 1] as number) + 1,
        previous + (a[i - 1]?.toLowerCase() === b[j - 1]?.toLowerCase() ? 0 : 1),
      );
      previous = kept;
    }
  }
  return row[b.length] as number;
}

/** Up to three names nearest to `name`. */
export function nearest(name: string, names: readonly string[]): string[] {
  return names
    .map((candidate) => ({ candidate, d: distance(name, candidate) }))
    .filter(({ d }) => d <= Math.max(2, Math.floor(name.length / 3)))
    .sort((x, y) => x.d - y.d || (x.candidate < y.candidate ? -1 : 1))
    .slice(0, 3)
    .map(({ candidate }) => candidate);
}

export function unknownField(name: string, names: readonly string[], where: string): CliError {
  const near = nearest(name, names);
  const hint = near.length === 0 ? '' : `; did you mean ${near.join(', ')}?`;
  return new CliError('UNKNOWN_FIELD', `${where} has no field '${name}'${hint}`);
}

export function fieldOrFail(definition: Definition, name: string): FieldDescriptor {
  const field = definition.fields.find((f) => f.name === name);
  if (field === undefined) {
    throw unknownField(
      name,
      definition.fields.map((f) => f.name),
      definition.name,
    );
  }
  return field;
}

/** C11: a value that must not go on the command line. */
export function isSecret(field: FieldDescriptor): boolean {
  return field.writeOnly === true || field.classification === 'secret';
}
