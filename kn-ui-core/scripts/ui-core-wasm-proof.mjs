/**
 * The WASM runner of the render fixtures and the proof of the built files (kn-dev spec p2/46 R4,
 * R54, R55, R56). Usage: node kn-ui-core/scripts/ui-core-wasm-proof.mjs <out dir> <commit>.
 * It replays every kn-protocol `ui/conformance/render/**` file on the built module, checks the size
 * budget, makes sure the proof altered no file, and writes `manifest.json`.
 */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { brotliCompressSync, constants } from 'node:zlib';

const MIB = 1024 * 1024;
const BUDGET = { wasmBytes: 3.5 * MIB, wasmBrotliBytes: 1.2 * MIB, glueBytes: 40 * 1024 };

const directory = path.resolve(process.argv[2]);
const sourceCommit = process.argv[3];
assert.match(sourceCommit, /^[0-9a-f]{40}$/);
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const names = (await readdir(directory)).filter((name) => /\.(?:wasm|js|ts)$/.test(name)).sort();
assert.deepEqual(names, [
  'kn_ui_core_wasm.d.ts',
  'kn_ui_core_wasm.js',
  'kn_ui_core_wasm_bg.wasm',
  'kn_ui_core_wasm_bg.wasm.d.ts',
]);
const hashes = async () =>
  Object.fromEntries(
    await Promise.all(
      names.map(async (name) => [
        name,
        createHash('sha256')
          .update(await readFile(path.join(directory, name)))
          .digest('hex'),
      ]),
    ),
  );
const before = await hashes();

const wasm = await readFile(path.join(directory, 'kn_ui_core_wasm_bg.wasm'));
const glue = await readFile(path.join(directory, 'kn_ui_core_wasm.js'));
const brotli = brotliCompressSync(wasm, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }).byteLength;
assert.ok(wasm.byteLength <= BUDGET.wasmBytes, `the WASM is ${wasm.byteLength} bytes, over ${BUDGET.wasmBytes}`);
assert.ok(brotli <= BUDGET.wasmBrotliBytes, `the WASM is ${brotli} bytes brotli, over ${BUDGET.wasmBrotliBytes}`);
assert.ok(glue.byteLength <= BUDGET.glueBytes, `the glue is ${glue.byteLength} bytes, over ${BUDGET.glueBytes}`);

const module = await import(pathToFileURL(path.join(directory, 'kn_ui_core_wasm.js')).href);
await module.default({ module_or_path: wasm });

async function fixtures(dir) {
  const out = [];
  for (const entry of (await readdir(dir, { withFileTypes: true })).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...(await fixtures(full)));
    else if (entry.name.endsWith('.json')) out.push(full);
  }
  return out;
}

const corpus = path.join(root, 'kn-protocol/ui/conformance/render');
const files = await fixtures(corpus);
let steps = 0;
for (const file of files) {
  const fixture = JSON.parse(await readFile(file, 'utf8'));
  const name = path.relative(corpus, file);
  const core = new module.UiCore(
    JSON.stringify(fixture.catalog),
    JSON.stringify(fixture.manifest),
    JSON.stringify(fixture.context),
  );
  fixture.steps.forEach((step, index) => {
    const output = JSON.parse(core.handle(JSON.stringify(step.input), step.now ?? undefined));
    assert.deepEqual(
      output,
      { patches: step.expect.patches, effects: step.expect.effects },
      `${name} step ${index} (${step.note ?? ''})`,
    );
    steps += 1;
  });
  core.free();
}
assert.ok(files.length > 0, 'no render fixture found');
assert.deepEqual(await hashes(), before, 'the proof must not alter the files it tested');

await writeFile(
  path.join(directory, 'manifest.json'),
  `${JSON.stringify(
    {
      sourceCommit,
      rustc: execFileSync('rustc', ['--version'], { encoding: 'utf8' }).trim(),
      wasmBindgen: execFileSync('wasm-bindgen', ['--version'], { encoding: 'utf8' }).trim(),
      files: before,
      wasmBytes: wasm.byteLength,
      wasmBrotliBytes: brotli,
      glueBytes: glue.byteLength,
      renderFixtures: files.length,
      renderSteps: steps,
    },
    null,
    2,
  )}\n`,
);
console.log(`Verified the UI core WASM: ${files.length} fixtures, ${steps} steps, ${wasm.byteLength} bytes (${brotli} brotli)`);
