/** The view app's registry (kn-dev spec p8/08 R9): `@kn/blocks`' table for the kept keys only. */
import { createViewRegistry as blocksRegistry } from '@kn/blocks/view-runtime';
import { describe, expect, it } from 'vitest';
import { coreCatalog } from './catalog.ts';
import { EXCLUDED_KEYS } from './excluded.ts';
import { createViewRegistry, NODES, PRIMITIVES, VIEW_COMPONENT_KEYS } from './registry.tsx';

describe('the view app registry', () => {
  it('has one entry per kept key and none of the excluded ones', () => {
    const registry = createViewRegistry();
    const kept = coreCatalog().map((entry) => entry.key);
    expect([...registry.keys()]).toEqual(kept);
    expect(VIEW_COMPONENT_KEYS).toEqual(kept);
    for (const key of EXCLUDED_KEYS) expect(registry.has(key), key).toBe(false);
    expect(Object.keys(NODES).filter((key) => Object.hasOwn(PRIMITIVES, key))).toEqual([]);
  });

  it("draws each kept key as @kn/blocks' own registry does", () => {
    const own = createViewRegistry();
    const theirs = blocksRegistry();
    for (const [key, entry] of own) {
      const blocks = theirs.get(key);
      expect(blocks, key).toBeDefined();
      if (Object.hasOwn(NODES, key)) expect(entry.Component, key).toBe(blocks?.Component);
      expect(entry.role, key).toBe(blocks?.role);
      expect(entry.children, key).toBe(blocks?.children);
      expect(entry.version, key).toBe(blocks?.version);
    }
  });
});
