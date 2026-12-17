import { createHash } from 'node:crypto';
import { readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { ApiClient } from '../http/client.ts';
import { fetchAllPages } from '../pages.ts';
import { canonicalJson } from './canonical.ts';
import type { CollectionSchemaInput } from './generate.ts';

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
/** All collection definitions, keeping the caller-specific schema hashes supplied by core. */
export async function schemasFromApi(client: ApiClient): Promise<CollectionSchemaInput[]> {
  const rows = await fetchAllPages<{ attributes?: unknown }>(client, '/api/collection-definitions', [
    ['fields[collection-definitions]', 'name,schema,schemaHash'],
  ]);
  return rows.map((row) => {
    const attributes = row.attributes;
    if (
      !object(attributes) ||
      typeof attributes.name !== 'string' ||
      !object(attributes.schema) ||
      typeof attributes.schemaHash !== 'string'
    )
      throw new TypeError('Invalid collection definition schema');
    return { name: attributes.name, schema: attributes.schema, schemaHash: attributes.schemaHash };
  });
}
/** Read all schema documents in one directory; filenames never become collection names. */
export async function schemasFromDir(directory: string): Promise<CollectionSchemaInput[]> {
  const names = (await readdir(directory)).filter((name) => name.endsWith('.schema.json')).sort();
  return Promise.all(
    names.map(async (name) => {
      const source = await readFile(join(directory, name), 'utf8');
      const schema: unknown = JSON.parse(source);
      if (!object(schema) || typeof schema['x-kn-type'] !== 'string')
        throw new TypeError(`Missing x-kn-type in ${name}`);
      return {
        name: schema['x-kn-type'],
        schema,
        schemaHash: createHash('sha256').update(canonicalJson(source)).digest('hex'),
      };
    }),
  );
}

const DEFS = '#/$defs/';
/** `#/components/schemas/<Type>_<name>` back to `#/$defs/<name>` for one collection's `prefix`. */
function rehome(value: unknown, prefix: string): unknown {
  if (Array.isArray(value)) return value.map((item) => rehome(item, prefix));
  if (!object(value)) return value;
  const out: Record<string, unknown> = {};
  for (const [key, child] of Object.entries(value)) {
    out[key] =
      key === '$ref' && typeof child === 'string' && child.startsWith(`#/components/schemas/${prefix}`)
        ? `${DEFS}${child.slice(`#/components/schemas/${prefix}`.length)}`
        : rehome(child, prefix);
  }
  return out;
}
/**
 * The collection schemas of a tenant OpenAPI document (`GET /api/openapi.json`, kn-dev spec p10/15
 * R24): the same inputs as {@link schemasFromApi}, so the generated types are the same. Each
 * collection's `<Type>Attributes` schema carries its `x-kn-type`, `x-kn-schema-hash` and the
 * relationship properties the attributes leave out.
 */
export function schemasFromOpenApiDocument(document: unknown): CollectionSchemaInput[] {
  const schemas = object(document) && object(document.components) ? document.components.schemas : undefined;
  if (!object(schemas)) throw new TypeError('The OpenAPI document has no components.schemas');
  const inputs: CollectionSchemaInput[] = [];
  for (const [key, value] of Object.entries(schemas)) {
    if (!object(value) || typeof value['x-kn-type'] !== 'string') continue;
    const hash = value['x-kn-schema-hash'];
    if (typeof hash !== 'string') throw new TypeError(`Missing x-kn-schema-hash in ${key}`);
    const prefix = `${key.slice(0, -'Attributes'.length)}_`;
    const defs: Record<string, unknown> = {};
    for (const [name, def] of Object.entries(schemas))
      if (name.startsWith(prefix)) defs[name.slice(prefix.length)] = rehome(def, prefix);
    const properties = {
      ...(object(value.properties) ? value.properties : {}),
      ...(object(value['x-kn-relationship-properties']) ? value['x-kn-relationship-properties'] : {}),
    };
    const { 'x-kn-relationship-properties': _relationships, 'x-kn-schema-hash': _hash, ...rest } = value;
    void _relationships;
    void _hash;
    inputs.push({
      name: value['x-kn-type'],
      schema: rehome(
        { ...rest, properties, ...(Object.keys(defs).length > 0 ? { $defs: defs } : {}) },
        prefix,
      ) as Record<string, unknown>,
      schemaHash: hash,
    });
  }
  return inputs.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}
/** The tenant OpenAPI document of `client`'s workspace, as collection schemas. */
export async function schemasFromOpenApi(client: ApiClient): Promise<CollectionSchemaInput[]> {
  // The document is not JSON:API: it answers `application/vnd.oai.openapi+json;version=3.1.0`, so
  // it is a file read, whose `2xx` media type is checked.
  const answer = await client.download('/api/openapi.json', { accept: 'application/vnd.oai.openapi+json' });
  let document: unknown;
  try {
    document = JSON.parse(await answer.blob.text());
  } catch {
    throw new TypeError('The OpenAPI document is not JSON');
  }
  return schemasFromOpenApiDocument(document);
}
