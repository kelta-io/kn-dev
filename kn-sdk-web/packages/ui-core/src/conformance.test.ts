// @vitest-environment node
/**
 * The committed WASM on the shared render fixtures (kn-dev spec p2/46 R6, R54): every file of
 * kn-protocol `ui/conformance/render/` replayed through `loadUiCore`, each step's output compared.
 */
import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { loadUiCore } from './index.ts';
import { TreeStore } from './store.ts';
import type { RenderPatch } from './types.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
// kn-protocol `ui/conformance/render/` through the symlink (monorepo/symlinks.txt), so the mirror's export has it.
const corpus = path.resolve(here, 'render-conformance');
const bytes = readFileSync(path.resolve(here, '../wasm/kn_ui_core_wasm_bg.wasm'));

function files(dir: string): string[] {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const full = path.join(dir, name);
      return statSync(full).isDirectory() ? files(full) : name.endsWith('.json') ? [full] : [];
    });
}

interface Fixture {
  catalog: unknown;
  manifest: unknown;
  context: unknown;
  steps: { note?: string; now?: string; input: unknown; expect: { patches: unknown; effects: unknown } }[];
}

describe('render fixtures on the committed WASM', () => {
  const all = files(corpus);
  it('finds the corpus', () => {
    expect(all.length).toBeGreaterThan(0);
  });
  for (const file of all) {
    it(path.relative(corpus, file), async () => {
      const fixture = JSON.parse(readFileSync(file, 'utf8')) as Fixture;
      const core = await loadUiCore(fixture.catalog, fixture.manifest, fixture.context, bytes);
      const stores = new Map<string, TreeStore>();
      for (const [index, step] of fixture.steps.entries()) {
        const output = JSON.parse(core.handle(JSON.stringify(step.input), step.now));
        expect(output, `step ${index} (${step.note ?? ''})`).toEqual({
          patches: step.expect.patches,
          effects: step.expect.effects,
        });
        // The store's tree, built from the patches alone, is the core's own (R31).
        for (const patch of output.patches as RenderPatch[]) {
          let store = stores.get(patch.session);
          if (store === undefined) {
            store = new TreeStore(patch.session);
            stores.set(patch.session, store);
          }
          store.apply(patch);
          expect(store.tree(), `step ${index}: the store's tree of ${patch.session}`).toEqual(
            JSON.parse(core.tree(patch.session) as string),
          );
        }
      }
      core.free?.();
    });
  }
});
