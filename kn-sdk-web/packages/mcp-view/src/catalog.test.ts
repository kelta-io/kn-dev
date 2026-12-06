/** The view app's catalog (kn-dev spec p8/08 R9, R3). */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { COMPILED, canonicalJson, catalogRecords, coreCatalog } from './catalog.ts';
import { EXCLUDED, EXCLUDED_KEYS } from './excluded.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const built = readFileSync(path.resolve(here, '../built/catalog.json'), 'utf8');
const protocol = readFileSync(path.resolve(here, '../../../../kn-protocol/ui/mcp-view/catalog.json'), 'utf8');

describe('the view app catalog', () => {
  it('catalog.json is the runtime catalog minus the excluded list', () => {
    const runtime = COMPILED.filter(
      (entry) => entry.bundle !== 'setup' && (entry.renderers === null || entry.renderers.includes('web')),
    ).map((entry) => entry.key);
    const expected = runtime.filter((key) => !EXCLUDED_KEYS.includes(key));
    const records = JSON.parse(built) as { key: string }[];
    expect(records.map((record) => record.key)).toEqual(expected);
    expect(coreCatalog().map((entry) => entry.key)).toEqual(expected);
    expect(built).toBe(canonicalJson(catalogRecords()));
    expect(protocol).toBe(built);
  });

  it('kn.record-detail is kept', () => {
    // Kn-dev spec p8/10 R16: the read-only session draws the record page and its child blocks.
    const keys = coreCatalog().map((entry) => entry.key);
    for (const key of [
      'kn.record-detail',
      'kn.record-header',
      'kn.record-section',
      'kn.record-field',
      'kn.related-list',
    ]) {
      expect(keys, key).toContain(key);
    }
    expect(EXCLUDED_KEYS).not.toContain('kn.record-detail');
  });

  it('kn.record-list is kept', () => {
    // Kn-dev spec p8/17 R18: the read-only session draws the list (R17).
    expect(coreCatalog().map((entry) => entry.key)).toContain('kn.record-list');
    expect(EXCLUDED_KEYS).not.toContain('kn.record-list');
    const records = JSON.parse(protocol) as { key: string }[];
    expect(records.map((record) => record.key)).toContain('kn.record-list');
  });

  it('every excluded key exists', () => {
    const keys = new Set(COMPILED.map((entry) => entry.key));
    for (const key of EXCLUDED_KEYS) expect(keys.has(key), key).toBe(true);
    for (const reason of Object.values(EXCLUDED)) expect(reason.length).toBeGreaterThan(0);
  });

  it('every entry parses as a components record (Descriptor::from_record)', () => {
    const compiled = new Map(COMPILED.map((entry) => [entry.key, entry]));
    for (const record of JSON.parse(built) as Record<string, unknown>[]) {
      const source = compiled.get(record.key as string);
      expect(source, String(record.key)).toBeDefined();
      expect(typeof record.version).toBe('string');
      expect(record.placements).toEqual(['view']);
      expect(record.propsSchema).toEqual(source?.props);
      expect(record.events).toEqual(source?.events.map((name) => ({ name })));
      for (const slot of record.slots as { name: unknown; multiple: unknown }[]) {
        expect(typeof slot.name).toBe('string');
        expect(typeof slot.multiple).toBe('boolean');
      }
      expect(record.renderers).toContain('web');
      expect(record).not.toHaveProperty('bundle');
    }
  });
});
