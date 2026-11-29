// @vitest-environment node
/**
 * The core draws its texts through the host's `Locale` (kn-dev spec p2/46 R11, R33): the stat
 * fixture replayed on the committed WASM with `intlLocale('en-US')` instead of the fixture locale.
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, it } from 'vitest';
import { loadUiCore } from './index.ts';
import { intlLocale } from './locale.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const bytes = readFileSync(path.resolve(here, '../wasm/kn_ui_core_wasm_bg.wasm'));

interface Fixture {
  catalog: unknown;
  manifest: unknown;
  context: Record<string, unknown>;
  steps: { now?: string; input: unknown }[];
}

it('a stat formats through Intl, never the fixture locale', async () => {
  const fixture = JSON.parse(
    readFileSync(path.resolve(here, 'render-conformance/models/kn.stat.json'), 'utf8'),
  ) as Fixture;
  const context = { ...fixture.context, locale: 'en-US' };
  const core = await loadUiCore(fixture.catalog, fixture.manifest, context, bytes, intlLocale('en-US'));
  let out = '';
  for (const step of fixture.steps) {
    out += core.handle(JSON.stringify(step.input), step.now);
  }
  expect(out).not.toContain('⟦');
  expect(out).toContain('€1,235');
});
