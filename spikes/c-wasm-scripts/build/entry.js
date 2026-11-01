const core = // Kelta Next tenant-script runner core (spike c).
//
// One expression that evaluates to { run(requestJson) -> responseJson }. It is shared, unchanged,
// by the javy entry module (runner/entry.js, inside wasmtime) and the rquickjs fallback, so both
// back ends implement exactly the same contract. It reproduces today's GraalVmScriptExecutor:
//
//   * bindings become plain, enumerable, configurable global properties (GraalJS putMember);
//   * the source runs as a sloppy-mode global script and its completion value is the result
//     (indirect eval = global scope, non-strict, completion value);
//   * the result is converted the way GraalVmScriptExecutor.convertValue does it and then
//     written the way Jackson writes that Java value (NaN/Infinity as strings, -0 as -0.0,
//     out-of-int/long-range numbers as doubles, BigInt as an exact integer when it fits a long);
//   * a thrown value becomes the message GraalJS's PolyglotException.getMessage() produces;
//   * the global surface matches GraalJS (console with GraalJS's method set, print/printErr),
//     and the javy-only capabilities (Javy.IO, TextEncoder/TextDecoder) are removed before tenant
//     code runs.
//
// Response: {"ok":true,"result":<json>} or {"ok":false,"kind":"script"|"execution","message":s}.
// Everything the runner relies on is captured here, before tenant code runs, so a script that
// overwrites JSON, Object.keys or Array.prototype cannot change how its result is reported.
(function (G, writeLog) {
  'use strict';

  const indirectEval = G.eval;
  const jsonStringify = JSON.stringify;
  const jsonParse = JSON.parse;
  const objectKeys = Object.keys;
  const getProto = Object.getPrototypeOf;
  const getOwnDesc = Object.getOwnPropertyDescriptor;
  const defineProp = Object.defineProperty;
  const isArray = Array.isArray;
  const isView = ArrayBuffer.isView;
  const numberIsInteger = Number.isInteger;
  const toStringTag = Function.prototype.call.bind(Object.prototype.toString);
  const numberValueOf = Function.prototype.call.bind(Number.prototype.valueOf);
  const stringValueOf = Function.prototype.call.bind(String.prototype.valueOf);
  const booleanValueOf = Function.prototype.call.bind(Boolean.prototype.valueOf);
  const bigintValueOf = Function.prototype.call.bind(BigInt.prototype.valueOf);
  const symbolToString = Function.prototype.call.bind(Symbol.prototype.toString);
  const symbolValueOf = Function.prototype.call.bind(Symbol.prototype.valueOf);
  const wellFormed = Function.prototype.call.bind(String.prototype.toWellFormed);
  // Lone surrogates become U+FFFD: the response is UTF-8 JSON, which cannot carry them.
  const jsonString = (s) => jsonStringify(wellFormed(s));
  const StringCtor = String;
  const NumberCtor = Number;
  const ErrorProto = Error.prototype;
  const DataViewCtor = DataView;
  const LONG_MIN = -9223372036854775808;
  const LONG_LIMIT = 9223372036854775808; // 2^63, exclusive
  const LONG_MIN_N = -(2n ** 63n);
  const LONG_LIMIT_N = 2n ** 63n;
  const MAX_DEPTH = 1000; // keep in sync with MAX_RESULT_DEPTH in kn-script-api
  const CYCLE = {};

  // ---- global surface: what GraalJS offers a script, minus what it cannot use ---------------
  function noop() {}
  function logger(level) {
    return function () {
      let line = level;
      for (let i = 0; i < arguments.length; i++) {
        let a = arguments[i];
        try {
          a = typeof a === 'string' ? a : jsonStringify(a);
        } catch (_) {
          a = StringCtor(a);
        }
        line += ' ' + a;
      }
      writeLog(line + '\n');
    };
  }
  const consoleObj = {
    log: logger('log'), info: logger('info'), warn: logger('warn'), error: logger('error'),
    debug: logger('debug'), dir: logger('dir'), assert: function (c) { if (!c) writeLog('assert\n'); },
    clear: noop, count: noop, countReset: noop, group: noop, groupCollapsed: noop,
    groupEnd: noop, time: noop, timeEnd: noop, timeLog: noop,
  };

  function defineGlobal(name, value) {
    defineProp(G, name, { value: value, writable: true, enumerable: false, configurable: true });
  }

  // ---- en-US defaults for the locale methods (QuickJS has no Intl) ---------------------------
  // GraalJS formats with ICU in the JVM default locale (en-US in the worker image). The common
  // no-argument calls are reproduced exactly; any other locale or an options object falls back
  // to QuickJS's locale-less output (a documented divergence; see RESULT.md).
  const DateProto = Date.prototype;
  const NumberProto = Number.prototype;
  const dateToString = Function.prototype.call.bind(DateProto.toString);
  const dateToTimeString = Function.prototype.call.bind(DateProto.toTimeString);
  const dateGetTime = Function.prototype.call.bind(DateProto.getTime);
  const qjsDateToLocaleString = DateProto.toLocaleString;
  const qjsDateToLocaleDateString = DateProto.toLocaleDateString;
  const qjsDateToLocaleTimeString = DateProto.toLocaleTimeString;
  const qjsNumberToLocaleString = NumberProto.toLocaleString;
  const reflectApply = Reflect.apply;
  const NNBSP = ' ';

  function isEnUsDefault(locales, options) {
    return options === undefined &&
      (locales === undefined || locales === 'en-US' || locales === 'en');
  }
  function utcParts(d) {
    const t = dateGetTime(d); // throws TypeError on a non-Date receiver, as ICU's path does
    if (t !== t) return null;
    const x = new Date(t);
    return { y: x.getUTCFullYear(), mo: x.getUTCMonth() + 1, d: x.getUTCDate(),
      h: x.getUTCHours(), mi: x.getUTCMinutes(), s: x.getUTCSeconds() };
  }
  function two(n) { return n < 10 ? '0' + n : '' + n; }
  function enUsDate(p) { return p.mo + '/' + p.d + '/' + p.y; }
  function enUsTime(p) {
    const h12 = p.h % 12 === 0 ? 12 : p.h % 12;
    return h12 + ':' + two(p.mi) + ':' + two(p.s) + NNBSP + (p.h < 12 ? 'AM' : 'PM');
  }
  // ICU's default decimal format: shortest round-trip digits, at most 3 fraction digits rounded
  // half-up on that decimal string, "," grouping, sign kept on negative zero.
  function enUsNumber(x) {
    if (x !== x) return 'NaN';
    const neg = x < 0 || (x === 0 && 1 / x < 0);
    if (x === Infinity || x === -Infinity) return (neg ? '-' : '') + '∞';
    let str = StringCtor(neg ? -x : x);
    let exp = 0;
    const e = str.indexOf('e');
    if (e >= 0) { exp = NumberCtor(str.slice(e + 1)); str = str.slice(0, e); }
    const dot = str.indexOf('.');
    let digits = dot >= 0 ? str.slice(0, dot) + str.slice(dot + 1) : str;
    let point = (dot >= 0 ? dot : str.length) + exp; // digits[0..point) is the integer part
    while (point <= 0) { digits = '0' + digits; point++; }
    while (digits.length < point) digits += '0';
    let intPart = digits.slice(0, point);
    let frac = digits.slice(point);
    if (frac.length > 3) {
      const up = frac.charCodeAt(3) >= 53; // '5'
      frac = frac.slice(0, 3);
      if (up) {
        const all = (intPart + frac).split('');
        let i = all.length - 1;
        while (i >= 0 && all[i] === '9') { all[i] = '0'; i--; }
        if (i < 0) all.unshift('1'); else all[i] = StringCtor.fromCharCode(all[i].charCodeAt(0) + 1);
        const joined = all.join('');
        intPart = joined.slice(0, joined.length - 3);
        frac = joined.slice(joined.length - 3);
      }
    }
    while (frac.length > 0 && frac[frac.length - 1] === '0') frac = frac.slice(0, -1);
    intPart = intPart.replace(/^0+(?=\d)/, '');
    let grouped = '';
    for (let i = 0; i < intPart.length; i++) {
      if (i > 0 && (intPart.length - i) % 3 === 0) grouped += ',';
      grouped += intPart[i];
    }
    return (neg ? '-' : '') + grouped + (frac ? '.' + frac : '');
  }
  function method(name, fn) {
    // Same shape as a built-in method: non-enumerable, and the name a script would see.
    defineProp(fn, 'name', { value: name, configurable: true });
    return { value: fn, writable: true, enumerable: false, configurable: true };
  }
  function patchLocaleDefaults() {
    defineProp(DateProto, 'toString', method('toString', function () {
      const s = dateToString(this);
      return s.slice(-8) === 'GMT+0000' ? s + ' (GMT)' : s;
    }));
    defineProp(DateProto, 'toTimeString', method('toTimeString', function () {
      const s = dateToTimeString(this);
      return s.slice(-8) === 'GMT+0000' ? s + ' (GMT)' : s;
    }));
    defineProp(DateProto, 'toLocaleString', method('toLocaleString', function (l, o) {
      if (!isEnUsDefault(l, o)) return reflectApply(qjsDateToLocaleString, this, arguments);
      const p = utcParts(this);
      return p ? enUsDate(p) + ', ' + enUsTime(p) : 'Invalid Date';
    }));
    defineProp(DateProto, 'toLocaleDateString', method('toLocaleDateString', function (l, o) {
      if (!isEnUsDefault(l, o)) return reflectApply(qjsDateToLocaleDateString, this, arguments);
      const p = utcParts(this);
      return p ? enUsDate(p) : 'Invalid Date';
    }));
    defineProp(DateProto, 'toLocaleTimeString', method('toLocaleTimeString', function (l, o) {
      if (!isEnUsDefault(l, o)) return reflectApply(qjsDateToLocaleTimeString, this, arguments);
      const p = utcParts(this);
      return p ? enUsTime(p) : 'Invalid Date';
    }));
    defineProp(NumberProto, 'toLocaleString', method('toLocaleString', function (l, o) {
      if (!isEnUsDefault(l, o)) return reflectApply(qjsNumberToLocaleString, this, arguments);
      return enUsNumber(numberValueOf(this));
    }));
  }

  function prepareGlobals(bindings) {
    defineGlobal('console', consoleObj);
    defineGlobal('print', logger('print'));
    defineGlobal('printErr', logger('printErr'));
    // Engine/host-specific extras GraalJS does not have. Javy's I/O object is a capability
    // (raw stdin/stdout): a script that could reach it could forge its own result.
    // The rest are harmless but absent from GraalJS; removing them keeps both back ends and
    // today's engine reporting the same global surface.
    const remove = ['Javy', 'TextEncoder', 'TextDecoder', 'performance', 'queueMicrotask', 'btoa',
      'atob'];
    const own = Object.getOwnPropertyNames(G);
    for (let i = 0; i < own.length; i++) if (own[i].slice(0, 7) === '__javy_') remove.push(own[i]);
    for (let i = 0; i < remove.length; i++) {
      try { delete G[remove[i]]; } catch (_) { /* non-configurable: leave it */ }
    }
    patchLocaleDefaults();
    const keys = objectKeys(bindings);
    for (let i = 0; i < keys.length; i++) {
      defineProp(G, keys[i], { value: bindings[keys[i]], writable: true, enumerable: true,
        configurable: true });
    }
  }

  // ---- result conversion: GraalVmScriptExecutor.convertValue + Jackson ----------------------
  function numberText(x) {
    if (x !== x) return '"NaN"';
    if (x === Infinity) return '"Infinity"';
    if (x === -Infinity) return '"-Infinity"';
    if (x === 0 && 1 / x < 0) return '-0.0';
    // Integral values that fit a Java int/long are written as integers by Jackson; everything
    // else is a double. JS prints both forms with the same numeric value.
    return StringCtor(x);
  }

  function bigintText(b) {
    if (b >= LONG_MIN_N && b < LONG_LIMIT_N) return StringCtor(b);
    return numberText(NumberCtor(b));
  }

  function boxedText(v) {
    // GraalJS reports wrapper objects as their primitive (isNumber/isString/isBoolean).
    const tag = toStringTag(v);
    try {
      if (tag === '[object Number]') return numberText(numberValueOf(v));
      if (tag === '[object String]') return jsonString(stringValueOf(v));
      if (tag === '[object Boolean]') return booleanValueOf(v) ? 'true' : 'false';
      if (tag === '[object BigInt]') return bigintText(bigintValueOf(v));
      if (tag === '[object Symbol]') return jsonString(symbolToString(symbolValueOf(v)));
    } catch (_) {
      // a forged Symbol.toStringTag: not a real wrapper
    }
    return null;
  }

  function hasArrayElements(v) {
    if (isArray(v)) return true;
    if (isView(v) && !(v instanceof DataViewCtor)) return true;
    return toStringTag(v) === '[object Arguments]';
  }

  function toJsonText(v, stack, depth) {
    if (v === null || v === undefined) return 'null';
    const t = typeof v;
    if (t === 'boolean') return v ? 'true' : 'false';
    if (t === 'number') return numberText(v);
    if (t === 'string') return jsonString(v);
    if (t === 'bigint') return bigintText(v);
    if (t === 'symbol') return jsonString(symbolToString(v));
    const boxed = boxedText(v);
    if (boxed !== null) return boxed;
    // Java recursion on a cyclic (or absurdly deep) value ends in StackOverflowError, which the
    // executor reports as "Execution error: null".
    if (depth > MAX_DEPTH) throw CYCLE;
    for (let i = 0; i < stack.length; i++) if (stack[i] === v) throw CYCLE;
    stack[stack.length] = v;
    let out;
    if (hasArrayElements(v)) {
      out = '[';
      const n = v.length;
      for (let i = 0; i < n; i++) {
        if (i > 0) out += ',';
        out += toJsonText(v[i], stack, depth + 1);
      }
      out += ']';
    } else {
      out = '{';
      const keys = objectKeys(v);
      for (let i = 0; i < keys.length; i++) {
        if (i > 0) out += ',';
        out += jsonString(keys[i]) + ':' + toJsonText(v[keys[i]], stack, depth + 1);
      }
      out += '}';
    }
    stack.length = stack.length - 1;
    return out;
  }

  // ---- thrown value -> PolyglotException.getMessage() (GraalJS 25 rules) --------------------
  function dataProp(o, key) {
    // Looks a property up the prototype chain without running getters (GraalJS reads it
    // "without side effects"). Returns [value, holder] or null.
    let cur = o;
    for (let guard = 0; cur !== null && guard < 1000; guard++) {
      const d = getOwnDesc(cur, key);
      if (d !== undefined) return 'value' in d ? [d.value, cur] : null;
      cur = getProto(cur);
    }
    return null;
  }

  function thrownMessage(e) {
    if (e === null || (typeof e !== 'object' && typeof e !== 'function')) {
      return typeof e === 'symbol' ? symbolToString(e) : StringCtor(e);
    }
    let name = null;
    const n = dataProp(e, 'name');
    if (n !== null && typeof n[0] === 'string' && n[0] !== '' && n[1] !== ErrorProto) {
      name = n[0];
    } else {
      const c = dataProp(e, 'constructor');
      const ctor = c === null ? undefined : c[0];
      if (typeof ctor === 'function') {
        const cn = dataProp(ctor, 'name');
        if (cn !== null && typeof cn[0] === 'string' && cn[0] !== '' && cn[0] !== 'Object') {
          name = cn[0];
        }
      }
      if (name === null) name = 'Error';
    }
    const m = dataProp(e, 'message');
    const message = m !== null && typeof m[0] === 'string' ? m[0] : '';
    // QuickJS's name for the string-length limit GraalJS reports as a RangeError.
    if (name === 'InternalError' && message === 'string too long') {
      return 'RangeError: Invalid string length';
    }
    // The most common runtime errors differ from GraalJS only in capitalization.
    if (name === 'TypeError' && /^cannot (read|set) property /.test(message)) {
      return name + ': C' + message.slice(1);
    }
    if (name === 'RangeError' && message === 'invalid array length') {
      return 'RangeError: Invalid array length';
    }
    return message === '' ? name : name + ': ' + message;
  }

  // ---- entry ---------------------------------------------------------------------------------
  const DateCtor = Date;
  const dateParse = Date.parse;
  // DATETIME values arrive as ISO-8601 strings at the listed JSON Pointers; GraalJS shows a
  // java.time.Instant as a Date (getTime, instanceof Date, comparison), so rebuild one.
  function reviveDates(bindings, pointers) {
    for (let i = 0; i < (pointers ? pointers.length : 0); i++) {
      const parts = pointers[i].split('/').slice(1)
        .map((p) => p.replace(/~1/g, '/').replace(/~0/g, '~'));
      let parent = bindings;
      for (let j = 0; j < parts.length - 1 && parent != null; j++) parent = parent[parts[j]];
      const key = parts[parts.length - 1];
      if (parent != null && typeof parent[key] === 'string') {
        parent[key] = new DateCtor(dateParse(parent[key]));
      }
    }
    return bindings;
  }

  // Math.random: xoshiro128** seeded per invocation by the host (see runner_request_json).
  // Not cryptographic, like GraalJS's and every engine's Math.random.
  const imul = Math.imul;
  function rotl(x, k) { return (x << k) | (x >>> (32 - k)); }
  function reseedRandom(seed) {
    if (!isArray(seed) || seed.length !== 4) return;
    let a = seed[0] | 0, b = seed[1] | 0, c = seed[2] | 0, d = seed[3] | 0;
    if ((a | b | c | d) === 0) a = 1;
    function next() {
      const r = imul(rotl(imul(b, 5), 7), 9) >>> 0;
      const t = b << 9;
      c ^= a; d ^= b; b ^= c; a ^= d; c ^= t; d = rotl(d, 11);
      return r;
    }
    defineProp(Math, 'random', method('random', function () {
      return ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992; // 53 bits
    }));
  }

  // Two phases, because GraalJS drains the promise job queue inside `eval` before the result
  // is converted: start() evaluates the script, the host then runs every pending job, and
  // finish() converts the completion value. Errors thrown inside jobs are swallowed, as today.
  let state = null;

  function scriptError(e) {
    let message;
    try { message = thrownMessage(e); } catch (_) { message = 'Error'; }
    return { ok: false, kind: 'script', message: wellFormed(message) };
  }

  function start(requestJson) {
    const req = jsonParse(requestJson);
    reseedRandom(req.seed);
    prepareGlobals(reviveDates(req.bindings || {}, req.datePaths));
    try {
      state = { ok: true, value: indirectEval(req.source) };
    } catch (e) {
      state = scriptError(e);
    }
  }

  function finish() {
    const s = state;
    state = null;
    if (s === null) return jsonStringify({ ok: false, kind: 'execution', message: 'no script ran' });
    if (!s.ok) return jsonStringify(s);
    try {
      return '{"ok":true,"result":' + toJsonText(s.value, [], 0) + '}';
    } catch (e) {
      if (e === CYCLE) return jsonStringify({ ok: false, kind: 'execution', message: 'null' });
      // A getter or proxy trap threw while the result was being read: GraalVM surfaces that
      // as a PolyglotException from convertResult, i.e. a script error.
      return jsonStringify(scriptError(e));
    }
  }

  return { start: start, finish: finish };
})
;
// javy entry: stdin carries the request JSON, stdout the response JSON, stderr the script's
// console output. `core` (runner/core.js) is prepended by scripts/build-engine.sh.
// The response is written before javy drains the promise job queue (it does so after the
// top level returns), so a job cannot change the result. GraalJS drains jobs first; closing
// that needs a custom javy plugin that drains between start() and finish() (see RESULT.md).
// A javy WIT export (`finish`) does not work: javy re-evaluates the module per export call.
const io = (typeof Javy.IO === 'object' && Javy.IO) ? Javy.IO : Javy;
const readSync = io.readSync;
const writeSync = io.writeSync;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function readAll(fd) {
  const chunks = [];
  let total = 0;
  for (;;) {
    const buf = new Uint8Array(16384);
    const n = readSync(fd, buf);
    if (n <= 0) break;
    chunks.push(buf.subarray(0, n));
    total += n;
  }
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) { out.set(c, off); off += c.length; }
  return out;
}

function writeAll(fd, bytes) {
  let off = 0;
  while (off < bytes.length) {
    const n = writeSync(fd, bytes.subarray(off));
    if (n <= 0) break;
    off += n;
  }
}

const api = core(globalThis, (s) => writeAll(2, encoder.encode(s)));
api.start(decoder.decode(readAll(0)));
writeAll(1, encoder.encode(api.finish()));
