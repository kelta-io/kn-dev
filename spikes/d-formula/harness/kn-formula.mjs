// Sketch of the @kn/formula JS surface over the WASM engine: the @kelta/formula API, backed by
// the same Rust crate the server runs. Values cross the boundary as JSON text.
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const pkgDir = resolve(here, process.env.WASM_PKG ?? '../out/wasm/node');
const require = createRequire(import.meta.url);
export const wasm = require(`${pkgDir}/kn_formula_wasm.js`);

export class FormulaException extends Error {
  constructor(message, position, kind) {
    super(message);
    this.name = 'FormulaException';
    this.position = position;
    this.kind = kind;
  }
}

function call(f) {
  try {
    return f();
  } catch (e) {
    if (e && e.name === 'FormulaException') throw new FormulaException(e.message, e.position, e.kind);
    throw e;
  }
}

const ctx = (fieldValues) => JSON.stringify(fieldValues ?? {});
// KN_BOUNDARY=object runs evaluate() / compiled.evaluate() through the object boundary.
const OBJECT = process.env.KN_BOUNDARY === 'object';

export class FormulaEvaluator {
  constructor(opts = {}) {
    this.engine = new wasm.Engine(opts.cacheMaxSize ?? 1000);
    if (opts.now !== undefined || opts.timeZone !== undefined) {
      this.setClock(opts.now ?? Date.now(), opts.timeZone ?? 'UTC');
    } else {
      this.setClock(Date.now(), 'UTC');
    }
    for (const fn of opts.functions ?? []) this.registerFunction(fn);
  }
  setClock(nowMs, timeZone) {
    call(() => this.engine.setClock(nowMs, timeZone));
  }
  registerFunction(fn) {
    call(() => this.engine.registerFunction(fn.name, fn.minArgs ?? 0, (...args) => fn.execute(args)));
  }
  parse(expression) {
    return JSON.parse(call(() => this.engine.parse(expression)));
  }
  evaluate(expression, fieldValues) {
    if (OBJECT) return call(() => this.engine.evaluateObject(expression, fieldValues ?? {}));
    return JSON.parse(call(() => this.engine.evaluate(expression, ctx(fieldValues))));
  }
  evaluateObject(expression, fieldValues) {
    return call(() => this.engine.evaluateObject(expression, fieldValues ?? {}));
  }
  evaluateBoolean(expression, fieldValues) {
    return call(() => this.engine.evaluateBoolean(expression, ctx(fieldValues)));
  }
  evaluateMany(expression, records) {
    return JSON.parse(call(() => this.engine.evaluateMany(expression, JSON.stringify(records))));
  }
  compile(expression) {
    const c = call(() => this.engine.compile(expression));
    return {
      evaluate: (fieldValues) =>
        OBJECT ? call(() => this.engine.runObject(c, fieldValues ?? {})) : JSON.parse(call(() => this.engine.run(c, ctx(fieldValues)))),
      evaluateObject: (fieldValues) => call(() => this.engine.runObject(c, fieldValues ?? {})),
    };
  }
  validate(expression) {
    call(() => this.engine.validate(expression));
  }
  extractFieldRefs(expression) {
    return JSON.parse(call(() => this.engine.extractFieldRefs(expression)));
  }
  evaluateAst(ast, fieldValues) {
    return JSON.parse(call(() => this.engine.evaluateAst(JSON.stringify(ast), ctx(fieldValues))));
  }
  extractFieldRefsFromAst(ast) {
    return JSON.parse(call(() => this.engine.extractFieldRefsFromAst(JSON.stringify(ast))));
  }
  callBuiltin(name, args) {
    return JSON.parse(call(() => this.engine.callBuiltin(name, JSON.stringify(args.map((a) => a ?? null)))));
  }
  evict(expression) {
    this.engine.evict(expression);
  }
  clearCache() {
    this.engine.clearCache();
  }
  cacheSize() {
    return this.engine.cacheSize();
  }
}

export const toDouble = (v) => JSON.parse(call(() => wasm.toDouble(JSON.stringify(v ?? null))));
export const toBoolean = (v) => call(() => wasm.toBoolean(JSON.stringify(v ?? null)));
export const builtinNames = () => JSON.parse(wasm.builtinNames());
