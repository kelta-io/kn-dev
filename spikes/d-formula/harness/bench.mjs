// Node 22 throughput + large-expression parse time over bench/workloads.json.
//   node bench.mjs wasm     → kn-formula WASM (through the @kn/formula JS wrapper)
//   node bench.mjs ts-ref   → the reference @kelta/formula bundle
// Writes out/bench-<engine>.json.
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
const engine = process.argv[2] ?? 'wasm';
const doc = JSON.parse(readFileSync(resolve(root, 'bench/workloads.json'), 'utf8'));
const NOW = Date.parse('2026-01-15T12:00:00Z');
const BUDGET_MS = 1500;
let sink;

function nsPerOp(f) {
  const warm = performance.now();
  while (performance.now() - warm < BUDGET_MS / 4) sink = f();
  let n = 0;
  const start = performance.now();
  for (;;) {
    for (let i = 0; i < 64; i++) sink = f();
    n += 64;
    const el = performance.now() - start;
    if (el >= BUDGET_MS) return (el * 1e6) / n;
  }
}
function medianMs(reps, f) {
  const t = [];
  for (let i = 0; i < reps; i++) {
    const s = performance.now();
    try {
      sink = f();
    } catch (e) {
      return `throws ${e?.name ?? e}`;
    }
    t.push(performance.now() - s);
  }
  t.sort((a, b) => a - b);
  return t[reps >> 1];
}
const exprOf = (w) => (w.exprParts ? w.exprParts.map(([s, n]) => s.repeat(n)).join('') : w.expr);
const fmt = (x) => (typeof x === 'number' ? x.toFixed(x < 10 ? 3 : 0) : x);

const out = {};
if (engine === 'wasm') {
  const kn = await import('./kn-formula.mjs');
  const ev = new kn.FormulaEvaluator({ now: NOW, timeZone: 'UTC' });
  console.log(['eval', 'evaluate ns', 'compiled ns', 'many/rec ns', 'evalObject ns', 'runObject ns', 'cold compile ns', 'result'].join('\t'));
  for (const w of doc.eval) {
    const result = ev.evaluate(w.expr, w.ctx);
    const evaluateNs = nsPerOp(() => ev.evaluate(w.expr, w.ctx));
    const c = ev.compile(w.expr);
    const compiledNs = nsPerOp(() => c.evaluate(w.ctx));
    const records = Array.from({ length: 1000 }, () => w.ctx);
    const manyNs = nsPerOp(() => ev.evaluateMany(w.expr, records)) / records.length;
    const objectResult = ev.evaluateObject(w.expr, w.ctx);
    if (JSON.stringify(objectResult) !== JSON.stringify(result)) throw new Error(`${w.id}: object boundary ${objectResult} != ${result}`);
    const evalObjectNs = nsPerOp(() => ev.evaluateObject(w.expr, w.ctx));
    const runObjectNs = nsPerOp(() => c.evaluateObject(w.ctx));
    // A wide record: 50 fields, the formula still reads only its own (UI forms carry whole records).
    const wide = { ...Object.fromEntries(Array.from({ length: 50 }, (_, i) => [`extra_${i}`, `value ${i} `.repeat(4)])), ...w.ctx };
    const wideJsonNs = nsPerOp(() => c.evaluate(wide));
    const wideObjectNs = nsPerOp(() => c.evaluateObject(wide));
    const coldNs = nsPerOp(() => (ev.engine.clearCache(), ev.engine.compile(w.expr).free()));
    console.log([w.id, fmt(evaluateNs), fmt(compiledNs), fmt(manyNs), fmt(evalObjectNs), fmt(runObjectNs), fmt(coldNs), JSON.stringify(result)].join('\t'));
    console.log(`  50-field record: compiled JSON ${fmt(wideJsonNs)} ns, compiled object ${fmt(runObjectNs === 0 ? 0 : wideObjectNs)} ns`);
    out[w.id] = { evaluateNs, compiledNs, manyPerRecordNs: manyNs, evalObjectNs, runObjectNs, wide50JsonNs: wideJsonNs, wide50ObjectNs: wideObjectNs, coldCompileNs: coldNs, result };
  }
  console.log(['\nparse', 'chars', 'parse→AST JSON ms', 'parse+compile ms'].join('\t'));
  for (const w of doc.parse) {
    const e = exprOf(w);
    // parse() also serialises the @kelta/formula AST to JSON (depth-limited); compile() is the real path.
    const parseMs = medianMs(21, () => ev.engine.parse(e));
    const compileMs = medianMs(21, () => (ev.engine.clearCache(), ev.engine.compile(e).free()));
    console.log([w.id, e.length, fmt(parseMs), fmt(compileMs)].join('\t'));
    out[w.id] = { chars: e.length, parseMs, parseCompileMs: compileMs };
  }
} else {
  const ref = await import(resolve(root, 'oracle/ts/out/ref-formula.mjs'));
  const ev = new ref.FormulaEvaluator();
  console.log(['eval', 'evaluate ns', 'cold parse+eval ns', 'result'].join('\t'));
  for (const w of doc.eval) {
    const result = ev.evaluate(w.expr, w.ctx);
    const evaluateNs = nsPerOp(() => ev.evaluate(w.expr, w.ctx));
    const coldNs = nsPerOp(() => (ev.clearCache(), ev.evaluate(w.expr, w.ctx)));
    console.log([w.id, fmt(evaluateNs), fmt(coldNs), JSON.stringify(result)].join('\t'));
    out[w.id] = { evaluateNs, coldParseEvalNs: coldNs, result };
  }
  console.log(['\nparse', 'chars', 'parse ms'].join('\t'));
  for (const w of doc.parse) {
    const e = exprOf(w);
    const parseMs = medianMs(21, () => ev.parse(e));
    console.log([w.id, e.length, fmt(parseMs)].join('\t'));
    out[w.id] = { chars: e.length, parseMs };
  }
}
mkdirSync(resolve(root, 'out'), { recursive: true });
writeFileSync(resolve(root, `out/bench-${engine}.json`), JSON.stringify(out, null, 2));
