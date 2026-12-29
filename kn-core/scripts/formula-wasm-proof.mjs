/** Verify exactly the generated WASM/JS files that will be retained for consumer packaging. */
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFile, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const directory = path.resolve(process.argv[2]);
const sourceCommit = process.argv[3];
assert.match(sourceCommit, /^[0-9a-f]{40}$/);
assert.equal(execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim(), sourceCommit);
const names = (await readdir(directory)).filter((name) => /\.(?:wasm|js|ts)$/.test(name)).sort();
assert.deepEqual(names, [
  'core_formula_wasm.d.ts',
  'core_formula_wasm.js',
  'core_formula_wasm_bg.wasm',
  'core_formula_wasm_bg.wasm.d.ts',
]);
const hashes = async () => Object.fromEntries(await Promise.all(names.map(async (name) => [
  name, createHash('sha256').update(await readFile(path.join(directory, name))).digest('hex'),
])));
const before = await hashes();
const wasm = await readFile(path.join(directory, 'core_formula_wasm_bg.wasm'));
async function fresh(tag) {
  const url = pathToFileURL(path.join(directory, 'core_formula_wasm.js'));
  url.searchParams.set('proof', tag);
  const module = await import(url.href);
  await module.default({ module_or_path: wasm });
  return new module.FormulaRuntime();
}
const diagnostics = await fresh('fixed-self-test');
const report = JSON.parse(diagnostics.selfTest());
assert.equal(report.passed, true, JSON.stringify(report));
assert.equal(report.failureCount, 0);
assert.deepEqual(report.diagnostics, []);
assert.deepEqual(report.files.map(({ file, total, passed }) => ({ file, total, passed })), [
  { file: 'java-unit.vectors.json', total: 44, passed: 44 },
  { file: 'probes.vectors.json', total: 91, passed: 91 },
  { file: 'shared-parity.vectors.json', total: 201, passed: 201 },
  { file: 'ts-unit.vectors.json', total: 138, passed: 138 },
]);
const metadata = JSON.parse(diagnostics.metadata());
assert.equal(typeof metadata.engineVersion, 'string');
assert.ok(metadata.engineVersion.length > 0);
assert.notEqual(metadata.tzdbVersion, 'unknown');
diagnostics.free();

const runtime = await fresh('ordinary-opaque-boundary');
assert.deepEqual(JSON.parse(runtime.metadata()), metadata);
const limits = { maxExpressionBytes: 65536, maxNesting: 512, maxEvaluationSteps: 1000000, maxOutputBytes: 1048576 };
const environment = { now: '2026-11-03T00:30:00.123Z', tz: 'America/New_York' };
function result(text) {
  const parsed = JSON.parse(text);
  assert.equal(parsed.ok, true, text);
  return parsed.value;
}
function evaluate(expression) {
  const { handle } = result(runtime.compile(expression, 'null', JSON.stringify(limits)));
  const value = result(runtime.evaluate(handle, '{}', JSON.stringify(environment), JSON.stringify(limits)));
  assert.equal(runtime.dispose(handle), true);
  return value;
}
assert.equal(evaluate('0.1 + 0.2'), 0.3);
assert.equal(evaluate('1234567890123456'), '1234567890123456');
assert.equal(evaluate('ROUND(-2.5, 0)'), -3);
assert.equal(evaluate('TEXT(null)'), 'null');
assert.equal(evaluate('TODAY()'), '2026-11-02');
assert.equal(evaluate('NOW()'), environment.now);
const compiled = result(runtime.compile('Amount + 1', JSON.stringify({ Amount: { type: 'NUMBER', nullable: false } }), JSON.stringify(limits)));
assert.equal(result(runtime.evaluate(compiled.handle, JSON.stringify({ Amount: '9007199254740993' }), JSON.stringify(environment), JSON.stringify(limits))), '9007199254740994');
assert.equal(runtime.dispose(compiled.handle), true);
assert.equal(JSON.parse(runtime.evaluate(compiled.handle, '{}', JSON.stringify(environment), JSON.stringify(limits))).error.code, 'TYPE');
// Public object transport preserves lazy own-data reads, without accessor/prototype calls.
const hidden = {};
let getterCalls = 0;
Object.defineProperty(hidden, 'Hidden', { enumerable: true, get() { getterCalls += 1; throw new Error('secret-record-value'); } });
function objectHandle(expression, schema = null) {
  return result(runtime.compile(expression, JSON.stringify(schema), JSON.stringify(limits))).handle;
}
const guarded = objectHandle('IF(true,1,LEN(TEXT(Hidden)))', { Hidden: { type: 'JSON', nullable: true } });
assert.equal(result(runtime.evaluateObject(guarded, hidden, JSON.stringify(environment), JSON.stringify(limits))), 1);
assert.equal(getterCalls, 0);
const actual = objectHandle('TEXT(Hidden)');
const rejected = JSON.parse(runtime.evaluateObject(actual, hidden, JSON.stringify(environment), JSON.stringify(limits)));
assert.equal(rejected.error.code, 'TYPE');
assert.equal(getterCalls, 0);
assert.ok(!JSON.stringify(rejected).includes('secret-record-value'));
const inherited = Object.create(hidden);
assert.equal(result(runtime.evaluateObject(actual, inherited, JSON.stringify(environment), JSON.stringify(limits))), 'null');
assert.equal(getterCalls, 0);
const huge = { Hidden: new Array(4294967295) };
assert.equal(result(runtime.evaluateObject(guarded, huge, JSON.stringify(environment), JSON.stringify(limits))), 1);
assert.equal(JSON.parse(runtime.evaluateObject(actual, huge, JSON.stringify(environment), JSON.stringify(limits))).error.code, 'LIMIT');
const throwingProxy = new Proxy({}, { getOwnPropertyDescriptor() { throw new Error('secret-record-value'); } });
const proxyRejected = JSON.parse(runtime.evaluateObject(actual, throwingProxy, JSON.stringify(environment), JSON.stringify(limits)));
assert.equal(proxyRejected.error.code, 'TYPE');
assert.ok(!JSON.stringify(proxyRejected).includes('secret-record-value'));
const cyclic = {}; cyclic.self = cyclic;
const payload = objectHandle('TEXT(Payload)');
assert.equal(JSON.parse(runtime.evaluateObject(payload, { Payload: cyclic }, JSON.stringify(environment), JSON.stringify(limits))).error.code, 'TYPE');
assert.equal(result(runtime.evaluateObject(payload, { Payload: { z: [1, '𝄞'], a: true } }, JSON.stringify(environment), JSON.stringify(limits))), '{"a":true,"z":[1,"𝄞"]}');
assert.equal(result(runtime.evaluate(payload, '{"Payload":{"n":1.0,"big":1e+100}}', JSON.stringify(environment), JSON.stringify(limits))), '{"big":1e100,"n":1}');
assert.equal(result(runtime.evaluateObject(payload, { Payload: { n: 1, big: 1e100 } }, JSON.stringify(environment), JSON.stringify(limits))), '{"big":1e100,"n":1}');
let toJsonCalls = 0;
const nonData = { toJSON() { toJsonCalls += 1; return 'secret-record-value'; } };
assert.equal(JSON.parse(runtime.evaluateObject(payload, { Payload: nonData }, JSON.stringify(environment), JSON.stringify(limits))).error.code, 'TYPE');
assert.equal(toJsonCalls, 0);
const numericObject = objectHandle('Amount + 1', { Amount: { type: 'NUMBER', nullable: false } });
assert.equal(result(runtime.evaluateObject(numericObject, { Amount: '9007199254740993' }, JSON.stringify(environment), JSON.stringify(limits))), '9007199254740994');
const primitive = objectHandle('Amount', { Amount: { type: 'NUMBER', nullable: false } });
const tiny = JSON.stringify({ ...limits, maxEvaluationSteps: 2 });
assert.equal(result(runtime.evaluateObject(primitive, { Amount: 1 }, JSON.stringify(environment), tiny)), 1);
assert.equal(result(runtime.evaluate(primitive, '{"Amount":1.0}', JSON.stringify(environment), tiny)), 1);
assert.equal(JSON.parse(runtime.evaluateObject(primitive, {}, JSON.stringify(environment), JSON.stringify(limits))).error.code, 'TYPE');
assert.equal(runtime.dispose(primitive), true);
for (const handle of [guarded, actual, payload, numericObject]) assert.equal(runtime.dispose(handle), true);
runtime.free();
assert.deepEqual(await hashes(), before, 'proof must not rebuild, strip or alter tested package files');
await writeFile(path.join(directory, 'conformance.json'), `${JSON.stringify(report, null, 2)}\n`);
await writeFile(path.join(directory, 'manifest.json'), `${JSON.stringify({
  sourceCommit,
  ...metadata,
  rustc: execFileSync('rustc', ['--version'], { encoding: 'utf8' }).trim(),
  wasmBindgen: execFileSync('wasm-bindgen', ['--version'], { encoding: 'utf8' }).trim(),
  files: before,
  wasmBytes: wasm.byteLength,
  totalVectors: report.files.reduce((sum, file) => sum + file.total, 0),
}, null, 2)}\n`);
console.log(`Verified exact WASM artifact: ${sourceCommit}, ${report.files.reduce((sum, file) => sum + file.total, 0)} vectors, ${wasm.byteLength} bytes`);
