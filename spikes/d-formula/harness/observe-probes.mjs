// Records what each engine actually does on every divergence probe, and merges in the Java
// oracle's observations (out/probes-observed-java.json, written by oracle/java/run.sh probes).
//   node observe-probes.mjs            → out/probes-observed.json + out/divergence-probes.md
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { wire, exprOf } from './run-vectors-lib.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
const probes = JSON.parse(readFileSync(resolve(root, 'vectors/probes.vectors.json'), 'utf8')).cases;

const ref = await import(resolve(root, 'oracle/ts/out/ref-formula.mjs'));
const kn = await import('./kn-formula.mjs');

const short = (s) => (s.length > 60 ? `${s.slice(0, 57)}…` : s);

function observe(run, isFormula) {
  try {
    const v = run();
    const shown = typeof v === 'function' ? `function ${String(v).slice(0, 30)}` : v === undefined ? 'undefined' : JSON.stringify(v);
    return { ok: true, type: typeof v, value: short(shown) };
  } catch (e) {
    return { ok: false, error: e?.name ?? String(e), message: short(String(e?.message ?? '')), formulaException: isFormula(e) };
  }
}

function runOn(ev, c) {
  const expr = exprOf(c);
  const ctx = wire(c.ctx ?? {});
  if (c.op === 'validate') return () => (ev.validate(expr), 'valid');
  if (c.op === 'evalBool') return () => ev.evaluateBoolean(expr, ctx);
  return () => ev.evaluate(expr, ctx);
}

const out = {};
for (const c of probes) {
  const env = c.env ?? {};
  const tsEv = new ref.FormulaEvaluator();
  const knEv = new kn.FormulaEvaluator({ now: Date.parse(env.now ?? '2026-01-15T12:00:00Z'), timeZone: env.tz ?? 'UTC' });
  out[c.id] = {
    divergence: c.divergence,
    expr: c.exprParts ? `<generated: ${c.exprParts.map(([t, n]) => `${JSON.stringify(t)}×${n}`).join(' + ')}>` : c.expr,
    ctx: c.ctx,
    ts: observe(runOn(tsEv, c), (e) => e instanceof ref.FormulaException),
    rust: observe(runOn(knEv, c), (e) => e instanceof kn.FormulaException),
  };
}

const javaFile = resolve(root, 'out/probes-observed-java.json');
const java = existsSync(javaFile) ? JSON.parse(readFileSync(javaFile, 'utf8')) : {};
for (const [id, o] of Object.entries(out)) {
  const j = java[id];
  if (!j) continue;
  o.java = j.ok
    ? { ok: true, type: j.javaType, value: short(String(j.value)) }
    : { ok: false, error: j.error, message: short(String(j.message ?? '')), formulaException: j.formulaException };
}
writeFileSync(resolve(root, 'out/probes-observed.json'), JSON.stringify(out, null, 2));

const cell = (o) => {
  if (!o) return '—';
  if (o.ok) return `\`${o.value}\``.replace(/\|/g, '\\|');
  const kind = o.formulaException ? 'FormulaException' : `**${o.error}**`;
  return `throws ${kind}`;
};
const lines = ['| probe | expression | TS reference | Java reference | kn-formula (WASM) |', '|---|---|---|---|---|'];
for (const [id, o] of Object.entries(out)) {
  const expr = `\`${String(o.expr).replace(/\|/g, '\\|')}\``;
  const ctx = o.ctx && Object.keys(o.ctx).length ? ` with ${JSON.stringify(o.ctx).replace(/\|/g, '\\|')}` : '';
  lines.push(`| ${id.replace('probe.', '')} | ${expr}${ctx} | ${cell(o.ts)} | ${cell(o.java)} | ${cell(o.rust)} |`);
}
writeFileSync(resolve(root, 'out/divergence-probes.md'), lines.join('\n') + '\n');
console.log(`observed ${Object.keys(out).length} probes (java: ${Object.keys(java).length})`);
