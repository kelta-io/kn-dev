// Runs vectors/*.vectors.json from Node 22 against an engine.
//   node run-vectors.mjs wasm     → the kn-formula WASM build (honours `rust` overrides)
//   node run-vectors.mjs ts-ref   → the reference @kelta/formula bundle (original expectations)
// Exit code 1 on any failure. Writes out/<engine>-vectors.json.
import { readFileSync, readdirSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { wire, exprOf } from './run-vectors-lib.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
const engineName = process.argv[2] ?? 'wasm';
const only = process.argv[3];

const DEFAULT_NOW = '2026-01-15T12:00:00Z';

const impls = {
  double_first: (args) => Number(args[0]) * 2,
  const_custom: () => 'CUSTOM',
};

async function wasmEngine() {
  const m = await import('./kn-formula.mjs');
  const mk = (opts = {}) => new m.FormulaEvaluator(opts);
  return {
    overrides: true,
    isFormulaError: (e) => e instanceof m.FormulaException,
    withEnv(c) {
      const env = c.env ?? {};
      return mk({ now: Date.parse(env.now ?? DEFAULT_NOW), timeZone: env.tz ?? 'UTC' });
    },
    session(opts, c) {
      const env = c.env ?? {};
      return mk({
        cacheMaxSize: opts.cacheMaxSize,
        now: Date.parse(env.now ?? DEFAULT_NOW),
        timeZone: env.tz ?? 'UTC',
        functions: (opts.functions ?? []).map((f) => ({ name: f.name, execute: impls[f.impl] })),
      });
    },
    register: (ev, name, impl) => ev.registerFunction({ name, execute: impls[impl] }),
    coerce: (fn, input) => (fn === 'toDouble' ? m.toDouble(input) : m.toBoolean(input)),
    call: (ev, fn, args) => ev.callBuiltin(fn, args),
    builtins: () => m.builtinNames(),
    evalAst: (ev, ast, ctx) => ev.evaluateAst(ast, ctx),
    refsAst: (ev, ast) => ev.extractFieldRefsFromAst(ast),
  };
}

async function tsRefEngine() {
  const m = await import(resolve(root, 'oracle/ts/out/ref-formula.mjs'));
  return {
    overrides: false,
    isFormulaError: (e) => e instanceof m.FormulaException,
    withEnv: () => new m.FormulaEvaluator(),
    session(opts) {
      return new m.FormulaEvaluator({
        cacheMaxSize: opts.cacheMaxSize,
        functions: (opts.functions ?? []).map((f) => ({ name: f.name, execute: impls[f.impl] })),
      });
    },
    register: (ev, name, impl) => ev.registerFunction({ name, execute: impls[impl] }),
    coerce: (fn, input) => (fn === 'toDouble' ? m.toDouble(input) : m.toBoolean(input)),
    call: (_ev, fn, args) => {
      const f = m.ALL_BUILTINS.find((b) => b.name === fn);
      return f.execute(args, { fieldValues: {}, functions: m.buildBuiltinMap() });
    },
    builtins: () => m.ALL_BUILTINS.map((b) => b.name),
    evalAst: (_ev, ast, ctx) => m.evaluateAst(ast, { fieldValues: ctx, functions: m.buildBuiltinMap() }),
    refsAst: (_ev, ast) => [...m.extractFieldRefs(ast)],
  };
}

const numEq = (a, b) => typeof a === 'number' && typeof b === 'number' && Math.abs(a - b) <= 1e-9 * Math.max(1, Math.abs(b));
function deepEq(a, b) {
  if (typeof b === 'number') return numEq(a, b);
  if (Array.isArray(b)) return Array.isArray(a) && a.length === b.length && a.every((x, i) => deepEq(x, b[i]));
  if (b && typeof b === 'object') {
    if (!a || typeof a !== 'object' || Array.isArray(a)) return false;
    const ka = Object.keys(a);
    return ka.length === Object.keys(b).length && Object.keys(b).every((k) => deepEq(a[k], b[k]));
  }
  return a === b;
}
function partialEq(a, b) {
  if (Array.isArray(b)) return Array.isArray(a) && a.length === b.length && a.every((x, i) => partialEq(x, b[i]));
  if (b && typeof b === 'object') return !!a && typeof a === 'object' && Object.keys(b).every((k) => partialEq(a[k], b[k]));
  return deepEq(a, b);
}

function check(engine, run, expect) {
  let v;
  try {
    v = run();
  } catch (e) {
    if (!expect.throws) return `unexpected error: ${e?.name}: ${e?.message}`;
    if (!engine.isFormulaError(e)) return `threw ${e?.name} (not FormulaException): ${e?.message}`;
    if (expect.positionGt !== undefined && !(e.position > expect.positionGt)) return `position ${e.position} not > ${expect.positionGt}`;
    return null;
  }
  if (expect.throws) return `expected an error, got ${JSON.stringify(v)}`;
  if ('value' in expect && !deepEq(v === undefined ? null : v, expect.value)) return `got ${JSON.stringify(v)}, expected ${JSON.stringify(expect.value)}`;
  if ('approx' in expect && !numEq(v, expect.approx)) return `got ${JSON.stringify(v)}, expected ≈${expect.approx}`;
  if (expect.type && typeof v !== expect.type) return `got type ${typeof v}, expected ${expect.type}`;
  if (expect.match && !new RegExp(expect.match).test(String(v))) return `${JSON.stringify(v)} does not match /${expect.match}/`;
  if (expect.ast && !deepEq(v, expect.ast)) return `AST ${JSON.stringify(v)} != ${JSON.stringify(expect.ast)}`;
  if (expect.astMatch && !partialEq(v, expect.astMatch)) return `AST ${JSON.stringify(v)} does not match ${JSON.stringify(expect.astMatch)}`;
  if (expect.refs) {
    const got = expect.sorted ? [...v].sort() : v;
    if (!deepEq(got, expect.refs)) return `refs ${JSON.stringify(got)} != ${JSON.stringify(expect.refs)}`;
  }
  if (expect.names && !deepEq(v, expect.names)) return `names ${JSON.stringify(v)} != ${JSON.stringify(expect.names)}`;
  return null;
}

function runSession(engine, c, spec) {
  const opts = spec.options ?? c.options ?? {};
  let ev;
  try {
    ev = engine.session(opts, c);
    if (spec.expectConstruct) return spec.expectConstruct.throws ? 'expected construction to fail' : null;
  } catch (e) {
    if (spec.expectConstruct?.throws && engine.isFormulaError(e)) return null;
    return `construct failed: ${e?.message}`;
  }
  for (const s of spec.steps ?? []) {
    switch (s.do) {
      case 'evaluate': {
        const r = check(engine, () => ev.evaluate(s.expr, wire(s.ctx ?? {})), s.expect ?? {});
        if (r) return r;
        break;
      }
      case 'cacheSize':
        if (ev.cacheSize() !== s.expect) return `cacheSize ${ev.cacheSize()} != ${s.expect}`;
        break;
      case 'evict':
        ev.evict(s.expr);
        break;
      case 'clearCache':
        ev.clearCache();
        break;
      case 'register':
        engine.register(ev, s.name, s.impl);
        break;
      default:
        return `unknown step ${s.do}`;
    }
  }
  return null;
}

function runCase(engine, c0, expect, spec) {
  const c = { ...c0, expr: exprOf(c0) };
  const ev = engine.withEnv(c);
  const ctx = wire(c.ctx ?? {});
  switch (c.op) {
    case 'eval':
      return check(engine, () => ev.evaluate(c.expr, ctx), expect);
    case 'evalBool':
      return check(engine, () => ev.evaluateBoolean(c.expr, ctx), expect);
    case 'validate':
      return check(engine, () => (ev.validate(c.expr), null), expect);
    case 'parse':
      return check(engine, () => ev.parse(c.expr), expect);
    case 'refs':
      return check(engine, () => ev.extractFieldRefs(c.expr), expect);
    case 'evalAst':
      return check(engine, () => engine.evalAst(ev, c.ast, ctx), expect);
    case 'refsAst':
      return check(engine, () => engine.refsAst(ev, c.ast), expect);
    case 'coerce':
      return check(engine, () => engine.coerce(c.fn, c.undefinedInput ? undefined : wire(c.input)), expect);
    case 'call': {
      const args = wire(c.args).map((a, i) => ((c.undefinedArgs ?? []).includes(i) ? undefined : a));
      return check(engine, () => engine.call(ev, c.fn, args), expect);
    }
    case 'builtins':
      return check(engine, () => engine.builtins(), expect);
    case 'session':
      return runSession(engine, c, spec);
    default:
      return `unknown op ${c.op}`;
  }
}

const engine = engineName === 'ts-ref' ? await tsRefEngine() : await wasmEngine();
const files = readdirSync(resolve(root, 'vectors')).filter((f) => f.endsWith('.vectors.json') && (!only || f.includes(only))).sort();
const summary = {};
let failed = 0;
for (const f of files) {
  const doc = JSON.parse(readFileSync(resolve(root, 'vectors', f), 'utf8'));
  const t = { total: 0, verbatim: 0, byDecision: {}, failed: [] };
  for (const c of doc.cases) {
    if (engineName === 'ts-ref' && c.engines && !c.engines.includes('ts-ref')) continue;
    const useRust = engine.overrides && c.rust;
    const spec = useRust ? c.rust : c;
    const expect = (useRust ? c.rust.expect : undefined) ?? c.expect ?? {};
    t.total++;
    let err;
    try {
      err = runCase(engine, c, expect, spec);
    } catch (e) {
      err = `harness error: ${e?.stack ?? e}`;
    }
    if (err) t.failed.push(`${c.id}: ${err}`);
    else if (useRust && c.rust.decision) t.byDecision[c.rust.decision] = (t.byDecision[c.rust.decision] ?? 0) + 1;
    else t.verbatim++;
  }
  failed += t.failed.length;
  summary[f] = t;
  const dec = Object.values(t.byDecision).reduce((a, b) => a + b, 0);
  console.log(`[${engineName}] ${f}: ${t.total} vectors, ${t.verbatim} pass verbatim, ${dec} pass under a decision ${JSON.stringify(t.byDecision)}, ${t.failed.length} FAIL`);
  for (const e of t.failed) console.log(`  FAIL ${e}`);
}
mkdirSync(resolve(root, 'out'), { recursive: true });
writeFileSync(resolve(root, `out/${engineName}-vectors.json`), JSON.stringify(summary, null, 2));
process.exit(failed ? 1 : 0);
