/** Conservative schema-domain arithmetic, not an export/path codec or runtime exporter.
 * Run against actual generated Next schemas; reject unbounded/cyclic future key domains.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export function auditKeyDomains(schemas) {
  const byType = new Map(schemas.map(schema => [schema['x-kn-type'], schema]));
  if (byType.size !== schemas.length || byType.has(undefined)) throw new Error('duplicate/missing config type');
  const memo = new Map();
  const bound = (type, visiting = new Set()) => {
    if (memo.has(type)) return memo.get(type);
    if (visiting.has(type)) throw new Error('cyclic natural-key domain');
    const schema = byType.get(type);
    if (!schema) throw new Error('unresolved natural-key target');
    const keys = schema['x-kn-natural-key'];
    if (!Array.isArray(keys) || !keys.length) throw new Error('missing natural key');
    const next = new Set([...visiting, type]);
    let bytes = 0;
    for (const key of keys) {
      const field = schema.properties?.[key];
      if (!field || field.type !== 'string') throw new Error('non-string/unbounded natural-key part');
      if (field['x-kn-ref']?.scope === 'tenant') {
        // Stored UUID length cannot bound the recursively exported natural key.
        bytes += bound(field['x-kn-ref'].type, next);
      } else if (Number.isSafeInteger(field.maxLength) && field.maxLength >= 0) {
        // Four UTF8 bytes/scalar, each percent byte at most three output bytes.
        bytes += field.maxLength * 12;
      } else if (Array.isArray(field.enum) && field.enum.every(value => typeof value === 'string')) {
        bytes += Math.max(...field.enum.map(value => Buffer.byteLength(value, 'utf8') * 3));
      } else throw new Error('unbounded/unresolved natural-key part');
    }
    const separator = schema['x-kn-natural-key-separator'];
    if (typeof separator !== 'string') throw new Error('missing natural-key separator');
    bytes += (keys.length - 1) * Buffer.byteLength(separator, 'utf8') * 3;
    if (!Number.isSafeInteger(bytes)) throw new Error('key-bound overflow');
    memo.set(type, bytes);
    return bytes;
  };
  return schemas.map(schema => {
    const type = schema['x-kn-type'];
    if (!/^[a-z][a-z0-9-]{0,62}$/.test(type) || /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/.test(type)) throw new Error('nonportable type');
    const encodedKeyBytes = bound(type);
    // A maximal chunk can leave at most two unused bytes before a three-byte atom.
    const chunks = Math.max(1, Math.ceil(encodedKeyBytes / 178));
    const pathBytes = type.length + 1 + encodedKeyBytes + (chunks === 1 ? 7 : 3 * chunks + 9);
    if (chunks > 64 || pathBytes > 8192) throw new Error('registered key exceeds format bounds');
    return { type, encodedKeyBytes, conservativeChunks: chunks, conservativePathBytes: pathBytes };
  }).sort((a, b) => a.type < b.type ? -1 : a.type > b.type ? 1 : 0);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const directory = process.argv[2];
  if (!directory) throw new Error('usage: node export-key-domain-audit.mjs <actual generated schema directory>');
  const schemas = readdirSync(directory).filter(name => name.endsWith('.schema.json'))
    .map(name => JSON.parse(readFileSync(join(directory, name), 'utf8')));
  if (!schemas.length) throw new Error('no generated schemas');
  console.log(JSON.stringify(auditKeyDomains(schemas), null, 2));
}
