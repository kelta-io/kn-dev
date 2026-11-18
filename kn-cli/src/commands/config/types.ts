/**
 * The tenant's config types (kn-dev spec p5/20 C10, C11): read on every run, never cached, so a
 * type a package installs is a command on the next run.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { getJson } from '../../http/api.ts';

export interface ConfigType {
  name: string;
  displayName: string;
  package: string | null;
  readOnly: boolean;
  naturalKey: string[];
  naturalKeySeparator: string;
  displayField: string | null;
}

interface Resource {
  id?: unknown;
  attributes?: Record<string, unknown>;
}

const TYPES = '/api/admin/config/types';

export function typePath(name: string): string {
  return `${TYPES}/${encodeURIComponent(name)}`;
}

function stringOf(value: unknown): string | null {
  return typeof value === 'string' ? value : null;
}

function typeOf(resource: Resource): ConfigType {
  const a = resource.attributes ?? {};
  const name = stringOf(a.name);
  if (name === null) throw new CliError('INVALID_RESPONSE', `GET ${TYPES} holds a type without a name`);
  return {
    name,
    displayName: stringOf(a.displayName) ?? name,
    package: stringOf(a.package),
    readOnly: a.readOnly === true,
    naturalKey: Array.isArray(a.naturalKey) ? a.naturalKey.filter((k): k is string => typeof k === 'string') : [],
    naturalKeySeparator: stringOf(a.naturalKeySeparator) ?? '.',
    displayField: stringOf(a.displayField),
  };
}

export async function readTypes(ctx: Context, connection: Connection): Promise<ConfigType[]> {
  const document = await getJson<{ data?: unknown }>(ctx.rt, connection, ctx.verbose, TYPES);
  if (!Array.isArray(document.data)) throw new CliError('INVALID_RESPONSE', `GET ${TYPES} holds no list`);
  return (document.data as Resource[]).map(typeOf);
}

/** The `schema` attribute of one type (C12, C19). */
export async function readSchema(ctx: Context, connection: Connection, type: ConfigType): Promise<unknown> {
  const path = typePath(type.name);
  const document = await getJson<{ data?: Resource }>(ctx.rt, connection, ctx.verbose, path);
  const schema = document.data?.attributes?.schema;
  if (typeof schema !== 'object' || schema === null)
    throw new CliError('INVALID_RESPONSE', `GET ${path} holds no schema`);
  return schema;
}

/** C10: one row per type. */
export function typesResult(types: readonly ConfigType[]): Result {
  const rows = types.map((t) => ({
    name: t.name,
    displayName: t.displayName,
    package: t.package,
    readOnly: t.readOnly,
    naturalKey: t.naturalKey.join(t.naturalKeySeparator),
  }));
  const text =
    rows.length === 0
      ? 'No config types.'
      : rows
          .map(
            (r) =>
              `${r.name}\t${r.displayName}\t${r.package ?? '-'}\t${r.readOnly ? 'read-only' : 'writable'}\t${r.naturalKey}`,
          )
          .join('\n');
  return { data: rows, text };
}
