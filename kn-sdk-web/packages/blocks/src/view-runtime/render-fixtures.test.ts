// @vitest-environment node
/**
 * The TS runner of the render fixtures (kn-dev spec p2/46 R54): every file in kn-protocol
 * `ui/conformance/render/` (the symlink `render-conformance`) replayed on today's controller
 * through the test-only stand-in core, each output checked against its schema and the file, and
 * the tree the patches build checked against the core's own. Files marked `runners: ["core"]`
 * need what only the Rust core does (models, block reads) and are skipped here. Deleted with the
 * controller (§7 PR 3).
 *
 * `KN_WRITE_RENDER_FIXTURES=1 pnpm vitest run render-fixtures` rewrites the files from
 * `testing/renderCorpus.ts`.
 */
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import Ajv2020 from 'ajv/dist/2020.js';
import { describe, expect, it } from 'vitest';
import { applyPatch, type JsonObject } from '../testing/renderCore.ts';
import { RENDER_SCRIPTS } from '../testing/renderCorpus.ts';
import { type FixtureFile, record, replay } from '../testing/renderFixtures.ts';

const here = dirname(fileURLToPath(import.meta.url));
const FIXTURES = join(here, 'render-conformance');
const SCHEMAS = join(here, 'render-schemas');
const WRITE = process.env.KN_WRITE_RENDER_FIXTURES === '1';

function files(dir: string, prefix = ''): string[] {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const path = join(dir, name);
      return statSync(path).isDirectory()
        ? files(path, `${prefix}${name}/`)
        : name.endsWith('.json')
          ? [`${prefix}${name}`]
          : [];
    });
}

const ajv = new Ajv2020({ strict: false, allErrors: true });
for (const name of ['ui-theme-tokens', 'render-tree', 'render-patch', 'core-input', 'core-effect', 'render-fixture']) {
  ajv.addSchema(JSON.parse(readFileSync(join(SCHEMAS, `${name}.v1.schema.json`), 'utf8')));
}
const schema = (name: string) => {
  const found = ajv.getSchema(`https://schemas.kelta.io/kn-protocol/schemas/ui/${name}.v1.schema.json`);
  if (found === undefined) throw new Error(name);
  return found;
};

function valid(name: string, value: unknown, where: string): void {
  const validate = schema(name);
  expect(validate(value), `${where}: ${JSON.stringify(validate.errors?.slice(0, 3))}`).toBe(true);
}

if (WRITE) {
  it('writes the render corpus', async () => {
    for (const script of RENDER_SCRIPTS) {
      const file = await record(script);
      const path = join(FIXTURES, `${script.name}.json`);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, `${JSON.stringify(file, null, 2)}\n`);
    }
  });
}

describe("render fixtures on today's controller", () => {
  const names = files(FIXTURES);

  it('has every scripted fixture and no stale one', () => {
    const scripted = RENDER_SCRIPTS.map((script) => `${script.name}.json`).sort();
    const own = names.filter((name) => {
      const file = JSON.parse(readFileSync(join(FIXTURES, name), 'utf8')) as FixtureFile;
      return file.runners === undefined;
    });
    expect(own).toEqual(scripted);
  });

  for (const name of names) {
    const file = JSON.parse(readFileSync(join(FIXTURES, name), 'utf8')) as FixtureFile;
    const run = file.runners === undefined ? it : it.skip;
    run(name, async () => {
      valid('render-fixture', file, name);
      const { outputs, trees } = await replay(file);
      let built: JsonObject | undefined;
      file.steps.forEach((step, index) => {
        const where = `${name} step ${index}${step.note === undefined ? '' : ` (${step.note})`}`;
        const output = outputs[index] as { patches: JsonObject[]; effects: JsonObject[] };
        for (const patch of output.patches) valid('render-patch', patch, where);
        for (const effect of output.effects) valid('core-effect', effect, where);
        expect(output, where).toEqual({ patches: step.expect.patches, effects: step.expect.effects });
        for (const patch of output.patches) built = applyPatch(built ?? {}, patch);
        const tree = trees[index];
        if (tree !== undefined) {
          valid('render-tree', tree, where);
          expect(built, `${where}: the patches build the tree`).toEqual(tree);
        }
        if (step.expect.tree !== undefined) expect(tree, where).toEqual(step.expect.tree);
      });
    });
  }
});
