/**
 * `kelta config seed pull <collection> [--filter <name=value>] [--out <dir>]` (kn-dev spec p10/11
 * R8): reads the published rows of a seed-exportable collection from the live tenant and writes
 * them as seed files of a bundle (spec p2/36 R13): `seed/<collection>/k~<encoded-key>.json`, one file
 * per published set and one per item of it, relationships by seed key. Read-only: it sends only
 * `GET`s and never overwrites a file (`FILE_EXISTS`). Today the one exportable collection is
 * `field-definition-sets` (its items travel with it).
 *
 * A seed key is `[a-z0-9][a-z0-9_-]*` (spec p2/36): a name's upper-case letter `X` is written `_x`
 * and its `_` is `__`, so two names never share a key. A set's key is
 * `<collection>-<field>-<selector-hash>-v<version>`; an item's is `<set key>-<item key>`.
 */
import { closeSync, mkdirSync, openSync, writeSync } from 'node:fs';
import path from 'node:path';

import type { Connection } from '../../auth/session.ts';
import { type Context, PRINTED, type Result } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { pagingOf, readList } from '../shared/lists.ts';
import type { Resource } from '../shared/request.ts';
import { canonicalPretty } from './canonical.ts';

export const SETS = 'field-definition-sets';
export const ITEMS = 'field-definitions';
/** The collections `seed pull` exports. */
export const EXPORTABLE = [SETS] as const;

/** A name as a seed-key part: `X` is `_x`, `_` is `__`; anything outside `[a-z0-9-]` is refused. */
export function keyPart(name: string): string {
  let out = '';
  for (const c of name) {
    if (c === '_') out += '__';
    else if (c >= 'A' && c <= 'Z') out += `_${c.toLowerCase()}`;
    else if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c === '-') out += c;
    else throw new CliError('INVALID_RESPONSE', `'${name}' cannot be part of a seed key`);
  }
  return out;
}

/** The file name of a seed key: p2/20's encoding (lower-case ASCII, digits, `_` and `-` as they are). */
export function encodedKey(key: string): string {
  return `k~${key}`;
}

export interface SeedFile {
  /** `seed/<collection>/k~<encoded-key>.json`, relative to the output directory. */
  file: string;
  content: Record<string, unknown>;
}

const DROPPED = new Set([
  'createdAt',
  'createdBy',
  'updatedAt',
  'updatedBy',
  'orgNode',
  'selectorHash',
  'version',
  'publishedAt',
  'publishedBy',
]);

function text(resource: Resource, name: string): string {
  const value = resource.attributes?.[name];
  if (typeof value !== 'string' || value === '') {
    throw new CliError('INVALID_RESPONSE', `${resource.type}/${resource.id} has no ${name}`);
  }
  return value;
}

function relatedId(resource: Resource, name: string): string {
  const data = resource.relationships?.[name]?.data as { id?: unknown } | null | undefined;
  if (typeof data?.id !== 'string')
    throw new CliError('INVALID_RESPONSE', `${resource.type}/${resource.id} has no ${name}`);
  return data.id;
}

function attributesOf(resource: Resource): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(resource.attributes ?? {})) {
    if (!DROPPED.has(name) && value !== null && value !== undefined) out[name] = value;
  }
  return out;
}

/**
 * The seed files of `sets` (published rows) and their `items`: pure, so a golden test covers it.
 * `fieldNames` maps a field id to `<collection>.<field>` (its `fields` row's names).
 */
export function seedFiles(
  sets: readonly Resource[],
  items: readonly Resource[],
  fieldNames: ReadonlyMap<string, string>,
): SeedFile[] {
  const files: SeedFile[] = [];
  const keyOf = new Map<string, string>();
  for (const set of sets) {
    if (set.attributes?.status !== 'published' && set.attributes?.status !== 'retired') continue;
    const field = fieldNames.get(relatedId(set, 'field'));
    if (field === undefined)
      throw new CliError('INVALID_RESPONSE', `${SETS}/${set.id}: its field is not in the answer`);
    const [collection, name] = field.split('.') as [string, string];
    const key = `${keyPart(collection)}-${keyPart(name)}-${keyPart(text(set, 'selectorHash'))}-v${String(set.attributes?.version)}`;
    keyOf.set(set.id, key);
    files.push({
      file: `seed/${SETS}/${encodedKey(key)}.json`,
      content: {
        key,
        attributes: attributesOf(set),
        relationships: { field: { collection: 'fields', key: field } },
      },
    });
  }
  for (const item of items) {
    const setKey = keyOf.get(relatedId(item, 'set'));
    if (setKey === undefined) continue;
    const key = `${setKey}-${keyPart(text(item, 'key'))}`;
    files.push({
      file: `seed/${ITEMS}/${encodedKey(key)}.json`,
      content: { key, attributes: attributesOf(item), relationships: { set: { collection: SETS, key: setKey } } },
    });
  }
  return files.sort((a, b) => (a.file < b.file ? -1 : a.file > b.file ? 1 : 0));
}

function writeNew(file: string, content: string): void {
  mkdirSync(path.dirname(file), { recursive: true });
  let fd: number;
  try {
    fd = openSync(file, 'wx', 0o644);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'EEXIST') throw new CliError('FILE_EXISTS', `${file} exists; pass a new --out`);
    throw new CliError('INVALID_ARGUMENTS', `${file} cannot be created (${code ?? 'error'})`);
  }
  try {
    writeSync(fd, content);
  } finally {
    closeSync(fd);
  }
}

export interface SeedPullOptions {
  collection: string;
  filters: readonly string[];
  out: string;
}

export async function runSeedPull(ctx: Context, connection: Connection, options: SeedPullOptions): Promise<Result> {
  if (!(EXPORTABLE as readonly string[]).includes(options.collection)) {
    throw new CliError(
      'INVALID_ARGUMENTS',
      `'${options.collection}' has no seed export; one of ${EXPORTABLE.join(', ')}`,
    );
  }
  const paging = pagingOf({ all: true });
  const query = new URLSearchParams({ 'filter[status][in]': 'published,retired', sort: 'createdAt' });
  for (const filter of options.filters) {
    const at = filter.indexOf('=');
    if (at < 1) throw new CliError('INVALID_ARGUMENTS', `--filter is <name>=<value>, not '${filter}'`);
    query.set(`filter[${filter.slice(0, at)}]`, filter.slice(at + 1));
  }
  query.set('include', 'field,field.collection');
  const sets = await readList(ctx, connection, `/api/${SETS}`, query, paging);
  const included = (sets.document as { included?: Resource[] }).included ?? [];
  const collections = new Map(included.filter((r) => r.type === 'collections').map((r) => [r.id, r]));
  const fieldNames = new Map<string, string>();
  for (const resource of included) {
    if (resource.type !== 'fields') continue;
    const owner = collections.get(relatedId(resource, 'collection'));
    if (owner === undefined) throw new CliError('INVALID_RESPONSE', `fields/${resource.id}: its collection is missing`);
    fieldNames.set(resource.id, `${text(owner, 'name')}.${text(resource, 'name')}`);
  }
  const items: Resource[] = [];
  const ids = sets.data.map((s) => s.id);
  for (let at = 0; at < ids.length; at += 50) {
    const page = await readList(
      ctx,
      connection,
      `/api/${ITEMS}`,
      new URLSearchParams({ 'filter[set][in]': ids.slice(at, at + 50).join(','), sort: 'createdAt' }),
      paging,
    );
    items.push(...page.data);
  }
  const files = seedFiles(sets.data, items, fieldNames);
  const root = path.resolve(ctx.rt.process.cwd(), options.out);
  for (const file of files) writeNew(path.join(root, file.file), canonicalPretty(file.content));
  const lines = files.map((f) => f.file);
  ctx.rt.io.out(`${lines.join('\n')}${lines.length === 0 ? 'no published sets' : ''}\n`);
  return PRINTED;
}
