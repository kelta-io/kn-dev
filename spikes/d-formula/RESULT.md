# Spike (d): one Rust formula engine, native and WASM

**Verdict: PASS.** `kn-formula` is one Rust crate. It passes all 230 `@kelta/formula` test
vectors and all 136 vectors from the Java evaluator's tests, plus 37 Rust ports of the Java
test methods. It passes them natively and as WASM from Node 22, through both WASM boundaries.
There are 0 failures. 4 TS vectors pass under a numbered decision that deliberately departs from
the TS reference (D-03, D-13). Native and WASM run the same crate, so they cannot drift.

The two references do **not** implement the same language. The grammar, the precedence, the
21 functions and the eager evaluation are identical. The semantics differ in 23 places (§3):
number→text, coercion, comparisons, dates and time zones, regex, whitespace, nesting and error
types. The shared parity fixture (92 cases) covers only the core that agrees. In 15 probes Java
throws an error that is not a `FormulaException` (TS: 4; kn-formula: 0) (`ClassCastException`,
`DateTimeParseException`, `PatternSyntaxException`, `StackOverflowError`). Server-side date
formulas are broken in practice (§8).

Re-run everything (about 6 minutes, offline, nothing outside this directory is written):

```bash
cd ~/GitHub/kn-dev/spikes/d-formula
export CARGO_BUILD_JOBS=6 KELTA_REF=<Kelta snapshot root at ef881096>
~/.cargo/bin/cargo test -p kn-formula                       # 37 Java ports + every vector, native
~/.cargo/bin/cargo install wasm-bindgen-cli --version 0.2.130 --root .tools   # once
(cd harness && npm ci) && ./scripts/build-wasm.sh          # WASM build + sizes
(cd harness && node run-vectors.mjs wasm && KN_BOUNDARY=object node run-vectors.mjs wasm)
(cd oracle/ts && npm ci && node build.mjs) && (cd harness && node run-vectors.mjs ts-ref)
./oracle/java/build.sh && ./oracle/java/run.sh vectors $PWD/vectors/{shared-parity,java-unit,ts-unit}.vectors.json
./oracle/java/run.sh probes $PWD/vectors/probes.vectors.json $PWD/out/probes-observed-java.json
(cd harness && TZ=UTC node observe-probes.mjs)             # → out/divergence-probes.md
~/.cargo/bin/cargo run --release -p kn-formula --example bench
(cd harness && node bench.mjs wasm && node bench.mjs ts-ref)
MAIN=Bench ./oracle/java/run.sh $PWD/bench/workloads.json $PWD/out/bench-java-ref.json
```

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`, clippy clean (native and
`wasm32-unknown-unknown`). Libraries: rust_decimal 1.43.0, jiff 0.2.38 (bundled tzdb 2026e),
regex 1.13.1, serde_json 1.0.154, wasm-bindgen 0.2.130, js-sys 0.3.107, binaryen 123
(`wasm-opt`). The references were built from the snapshot without being copied: the TS one
with esbuild 0.25.10, the Java one with javac 25 plus Jackson 3.1.7 and three Spring
annotation stubs. Machine: AMD Ryzen 9 3950X, Node 22.22.0, OpenJDK 25.

## 1. What was built

| Piece | Shape |
|---|---|
| `crates/kn-formula` (~2.4k lines) | Scannerless tokenizer + recursive-descent parser. The grammar levels mirror the references exactly: or → and → cmp (non-associative) → add → mul → unary → primary. The AST is an arena (`Vec<Node>`, u32 ids, post-order), so drop never recurses. A compiler turns it into bytecode and a stack VM runs it. **Neither the compiler nor the VM recurses along an operator chain**, so `1 + 1 + … + 1` with 100 000 terms works. IF/AND/OR/BLANKVALUE/`&&`/`\|\|` are lazy and compile to jumps. Function names and arity are resolved at compile time. |
| Values | `Null`, `Bool`, `Number(Decimal)`, `Text(Arc<str>)`, `Date(civil::Date)`, `DateTime(Timestamp)`, `Json` (lists and maps, opaque). |
| Environment | `Env { now, tz }` is an explicit input. There is no ambient clock or zone anywhere in the crate. |
| Host functions | `Host` trait passed at evaluation time: `NativeHost` holds closures, the WASM side calls JS functions. Built-in names are reserved. |
| Caches | Compiled programs: 1000 by expression text, cleared whole when full, matching the reference tests. Regexes: 256, compiled size capped at 1 MB. |
| Errors | `FormulaError { kind, message, position }`. Kinds: syntax, unknown_function, arity, type, division_by_zero, overflow, invalid_regex, invalid_date, not_boolean, limit, registration. Positions are UTF-16 offsets. No other error type escapes. |
| `crates/kn-formula-wasm` | wasm-bindgen `Engine` offers the `@kelta/formula` surface: evaluate, evaluateBoolean, evaluateMany, compile/run, validate, parse (TS-shaped AST JSON), extractFieldRefs, evaluateAst, callBuiltin, registerFunction, cache controls, toDouble/toBoolean/builtinNames. There are two boundaries: JSON text, and an object boundary that reads only the referenced own properties (§6.2). JS errors carry `name = "FormulaException"`, `kind` and `position`. |
| `harness/kn-formula.mjs` | Sketch of the `@kn/formula` JS wrapper over the WASM. |
| `vectors/*.vectors.json` | The shared conformance data, one vector per reference assertion (§2). |
| `oracle/ts`, `oracle/java` | The two references, built straight from the snapshot. They run the same vectors and record the divergence probes. |
| `bench/workloads.json` | The same workloads for all four engines. |

## 2. Vector results

Every vector came from a reference assertion. Each reference also ran against its own
vectors, which proves the extraction is faithful: the vectors reproduce the reference's own
behaviour.

| File (source) | Vectors | Native | WASM (JSON) | WASM (object) | TS reference | Java reference |
|---|---|---|---|---|---|---|
| `shared-parity` (TS + Java: formula-parity-fixtures.json) | 92 | 92 | 92 | 92 | 92 | 92 |
| `ts-unit` (parser/ast/builtins/evaluator tests, 1 per `expect`) | 138 | 134 + 4 under D-03×2, D-13×2 | same | same | 138 | 11 of 11 run (127 test TS-only API: AST shape, coercion helpers, builtin map) |
| `java-unit` (FormulaEvaluatorTest, 1 per assert) | 44 | 44 | 44 | 44 | 44 | 44 |
| `tests/java_port.rs` (FormulaEvaluatorTest's nested classes as `#[test]`) | 37 | 37 | — | — | — | — |
| `probes` (divergences; expectation = chosen behaviour) | 91 | 91 | 91 | 91 | observed only | observed only |

Per source:

| Source | Native | WASM |
|---|---|---|
| TS (`@kelta/formula`) | 230/230 (226 verbatim, 4 under a decision) | 230/230 |
| Java (server evaluator) | 136/136 vectors + 37/37 ported tests | 136/136 |
| Probes (decisions) | 91/91 | 91/91 |

Mutation check: inverting Number equality in the engine makes the native runner fail. The
runners therefore detect failures; they are not vacuous.

## 3. TS vs Java divergences and the chosen behaviour

**Rule.** Java is authoritative, because the server decides what is stored and enforced. Java
wins unless it crashes, leaks a non-`FormulaException`, or is plainly a bug. In those cases the
better-defined side wins. Where both references are wrong, both are fixed.

Every row has probes in `vectors/probes.vectors.json`, tagged with its `divergence` id. The
observed outcome of every probe on all three engines is in Appendix A.

| ID | Area | TS reference | Java reference | kn-formula | Why |
|---|---|---|---|---|---|
| D-01 | number → text | `TEXT(2+3)` = `"5"`, `"10.5"`, `"12345678"` | `"5.0"`, `"10.50"`, `"1.2345678E7"`; `LEN(2+3)` = 3 | normalized decimal, no exponent: `"5"`, `"10.5"` | Java's form is a `Double.toString` artifact. It makes the UI preview and the stored value disagree today. |
| D-02 | evaluation order | eager: `IF(x=0, 0, 10/x)` throws | eager, throws | **lazy** IF, AND, OR, BLANKVALUE, `&&`, `\|\|` | Guards are the main use of IF. Laziness only turns errors into values. It never changes a non-error result. |
| D-03 | bool → number | `true + 1` = 2, `VALUE(true)` = 1 | FormulaException; `true > 0` → ClassCastException | Type error | Java's intent; no `ClassCastException`. |
| D-04 | text → number | JS `Number()`: `''` → 0, `'0x10'` → 16, `'Infinity'` → null | `Double.parseDouble`: `'5d'` → 5, `'NaN'`, `'Infinity'` | strict decimal literal (sign, fraction, exponent, surrounding whitespace). Anything else, including `''`, is a Type error. | Java on `''`. Neither side's literal quirks (hex, `5d`, NaN). |
| D-05 | big literals | float (`…567891` → `…567000`) | FormulaException beyond `long` | exact up to 28–29 digits; Overflow error beyond | Exact where Java simply failed. |
| D-06 | numeric text vs number | `'10' > 9` true | ClassCastException | coerce the text; non-numeric text is a Type error; bool vs text is a Type error | Java crashes; TS is defined. |
| D-07 | string order | UTF-16 | UTF-16 | UTF-16 | Both references agree. |
| D-08 | date vs ISO text, date vs Instant field | compares | ClassCastException | parse the text or instant, then compare; date vs number is a Type error | Java crashes. |
| D-09 | date = ISO text | true | false | true | Must agree with D-08's `<` and `>`. |
| D-10 | number model | IEEE double | IEEE double | **exact decimal** (rust_decimal, 28 digits): `0.1+0.2=0.3` true, `ROUND(1.005,2)` = 1.01. Regression: `1/3*3=1` false, `TEXT(1/3)` has 28 digits | Money and percentages. The roadmap's pgrx path matches Postgres `numeric`. Division scale is a spec decision (§7). |
| D-11 | REGEX | `^p$`: `'a\|b'` matches `'abc'` (bug); `(?i)` SyntaxError; invalid pattern → SyntaxError | full match (`String.matches`); PatternSyntaxException | full match `^(?:p)$`, linear-time engine (no ReDoS): backreferences and lookaround are rejected, `\d` is Unicode, `(?i)` works, invalid pattern → InvalidRegex error | Java semantics, TS bug fixed. ReDoS safety outweighs backreferences: patterns come from tenants and run on the server. |
| D-12 | `validate` | syntax only (`IF(a)`, `BOGUS(1)` are valid) | syntax only | also checks function names and min arity (extra arguments are still ignored, as in both) | An admin should see the error at save, not at every evaluation. |
| D-13 | overriding built-ins | allowed (`functions: [{name: 'UPPER'}]`) | duplicate bean, fails at boot | registration error | A tenant or module must not change what `UPPER` means on one side only. |
| D-14 | whitespace set | JS: NBSP and em space are whitespace, control characters are not | `trim()` strips controls but not NBSP; `isBlank` ignores NBSP; NBSP inside an expression is a syntax error | the ECMAScript WhiteSpace ∪ LineTerminator set, everywhere (parser, TRIM, ISBLANK, VALUE) | One consistent set; Java's three different sets are accidents. |
| D-15 | identifiers | ASCII `[A-Za-z_][A-Za-z0-9_]*` | Unicode letters | ASCII | Smaller grammar, identical on both sides. The spec should confirm no non-ASCII field names exist. |
| D-16 | nesting and long chains | RangeError at 20 000 parens and on a 100 000-term chain | StackOverflowError (an `Error`: escapes `catch (Exception)` in consumers) | clean Limit error beyond **512** nesting levels; chains run iteratively (100 000 terms → 100000) | Note: 600 nesting levels work in both references and are rejected here (deliberate, §6.4). |
| D-17 | field lookup | `fieldValues[name]`: `constructor`, `toString` resolve to inherited JS members | `Map.get` | own keys only | Java; inherited members are a TS accident. |
| D-18 | `NOW()` | Date → `TEXT` = RFC 3339 UTC with ms (24 chars) | zone-less `LocalDateTime` in the JVM zone (29 chars) | instant; `TEXT` = `YYYY-MM-DDTHH:MM:SS.mmmZ` | An instant is unambiguous; Java's output depends on the pod's zone. |
| D-19 | DATEDIFF arguments | lenient `new Date`: `2026-02-30` rolls to March | only `YYYY-MM-DD` text; Instant → "Cannot convert"; datetime text → DateTimeParseException | date; datetime with zone (its date in the env zone); zone-less datetime (its date); invalid calendar dates are an InvalidDate error; null is an error | Java's intent, with instants supported, which is what DATE fields actually hold (§8). |
| D-20 | negative zero | `0 == -0` true, `TEXT(-0)` = `"0"` | false, `"-0.0"` | true, `"0"` | Java follows `Double.equals`, a bug. |
| D-21 | time zone and clock | ambient: process zone and `Date.now()` | ambient: JVM zone and system clock | explicit `Env { now, tz }` (UTC, `±HH:MM` or IANA). `TODAY()` is the date of `now` in `tz`; instants become dates in `tz`; zone-less text is read in `tz` | The UI (user's browser zone) and the server (pod zone, usually UTC) disagree today around midnight. |
| D-22 | lists and maps | `tags + ''` = `"a,b"`; map comparison throws | `"[a, b]"`; map comparison false | opaque JSON: concatenation gives JSON text `["a","b"]`; comparison is a Type error; `ISBLANK([])` false (as in both) | Neither form is canonical; JSON text is identical on both sides. |
| D-23 | overflow | ≈ `9.9999e+41` | ≈ `9.9999E41` | Overflow error | Decimal range (±7.9e28) is smaller than double's; failing is better than silently losing digits. |

Agreements kept as they are (11 probes): `'x' + null` = `"xnull"`; `null >= 0` true and
`null > 0` false; `5 = '5'` false; `\n` in a string literal is the letter `n` (a backslash
takes the next character); `UPPER('ß')` = `"SS"`; LEN counts UTF-16 units (`LEN('😀')` = 2);
`NOT(` parses as the unary operator; `2--3` = 5 but `- -3` is an error; `1 < 2 < 3` is a
syntax error. These are odd but harmless, and changing them would change stored results.

**Migration risk.** Where kn-formula differs from **Java**, the result of an existing formula
changes: D-01, D-02, D-04 (`'5d'`, NaN), D-05, D-06, D-08, D-09, D-10, D-11 (backreferences,
lookaround, `\d`), D-12, D-14, D-16 (above 512 levels), D-17, D-18, D-19, D-20, D-21, D-22, D-23.
Most of these turn a Java crash or bug into a value. D-01, D-10, D-11 and D-12 can change a
result that works today. §7 item 2 covers how to find them before cutover.

## 4. Engine findings while building

- **A stack overflow in WASM poisons the module instance.** The trap does not restore the
  shadow stack pointer, so every later call on that instance fails. A depth limit is therefore
  required for correctness, not just tidiness. The 512 limit sits well under the measured
  capacity (§6.4).
- **`serde_json::json!` deep-clones interpolated `Value`s** (`to_value(&x)`). Building a nested
  AST JSON with it was O(nodes × depth): 19 ms for a 200-deep IF. Moving owned subtrees fixed it
  (0.18 ms). A `json!` with a nested `Value` inside is a trap worth a lint note in the slice.
- **Debug builds use about 7× more stack per nesting level** (≈4.7 KB vs ≈0.67 KB in release).
  The vector test therefore runs on a 16 MB thread. Release on a default 2 MB thread manages
  3 111 levels.
- **One feature set for both targets.** A named zone or a regex class must resolve on both
  sides or fail on both. Both crates now default to the same set: tzdb bundled, full Unicode
  regex, regex perf. The server and browser builds then read the same tzdb release (2026e).

## 5. Every consumer of the formula language in today's Kelta (snapshot ef881096)

**Server (Java `FormulaEvaluator`, runtime-core `io.kelta.runtime.formula`)**

| Consumer | Where | Call | On error |
|---|---|---|---|
| FORMULA field read path | `runtime-core/.../query/DefaultQueryEngine.java:1026, 1059` | `evaluate` | `"#ERROR"` |
| FORMULA field compute on save | `kelta-worker/.../listener/FormulaComputeHook.java:156` (+ `:205` `parse` for dependency order) | `evaluate` | TEXT → `"#ERROR"`, NUMBER and BOOLEAN → null. Catches `RuntimeException` only, so `StackOverflowError` escapes. |
| Formula recompute | `kelta-worker/.../service/FormulaRecomputeService.java:163` | `evaluate` | result discarded |
| Formula change detection | `kelta-worker/.../listener/FieldConfigEventPublisher.java` | string comparison only | — |
| Validation rules | `runtime-core/.../validation/CustomValidationRuleEngine.java:140`, `ValidationRuleEvaluator.java:35` | `evaluateBoolean` | error counts as false: **the rule passes silently**. True → 422 (`GlobalExceptionHandler.java:109`). |
| Validation field refs → rollups to compute | `CustomValidationRuleEngine.java:88`, `DefaultQueryEngine.java:1002` | `parse` + refs | — |
| Flow trigger filter | `runtime-core/.../flow/FlowTriggerEvaluator.java:83` (`filterFormula`) | `evaluateBoolean` | no match, logged as a warning |
| Flow Decision step | `runtime-module-core/.../handlers/DecisionActionHandler.java:67` | `evaluateBoolean` | `ActionResult.failure` |
| Module SPI | `ModuleContext` / `ModuleConfig` / `FlowConfig`; `kelta-worker/.../module/SandboxedModuleClassLoader.java` allow-lists the package | any | module's choice |

**Browser (TS `@kelta/formula`, `kelta-web/packages/formula`)**

| Consumer | Where | Call |
|---|---|---|
| Layout client rules: COMPUTE, DEFAULT, TRANSFORM, VALIDATE, SCRIPT | `kelta-web/packages/components/src/LayoutRenderer/clientRules/RuleEngine.ts` | evaluate |
| Client-side validation (`enforceOnClient`) | `kelta-ui/app/src/components/record/form/useRecordFormModel.ts:271`, `useRecordFormState.ts:183` | evaluateBoolean |
| Layout rules editor (blocks Save) | `kelta-ui/app/src/pages/PageLayoutsPage/RulesEditor.tsx:171, 271, 285, 297` | validate + extractFieldRefs |
| Page builder bindings `{{= expr }}`, `visible`, computed vars | `kelta-ui/app/src/pages/PageBuilderPage/model/resolveBindings.ts:43, 59`, `interpolate.ts`, `widgets/renderTree.tsx:25`, `model/computedVars.ts:96` | evaluate |

**Authoring only (store or display expressions, never evaluate):** FieldEditor,
ValidationRuleEditor, RecordTriggerForm, `FieldExpressionPicker/functions.ts` (the function
catalog), MCP `CreateValidationRuleTool` / `UpdateValidationRuleTool` (the legacy
`expression` is wrapped in `NOT(...)`), CLI `kelta-web/packages/cli/src/commands/validation.ts:79`,
and the example metadata. All docs list the same 21 functions.

**Bugs and dead code found:**

- `kelta-ai/.../handlers/ListValidationRulesHandler.java:61` reads attribute `formula`. The
  field is `errorConditionFormula`, so the AI never sees a rule's formula.
- No server-side check on save. An invalid formula is stored and then fails at every
  evaluation: as `#ERROR`, as a silently passing validation rule, or as a never-firing trigger.
- Dead: `FormulaToSqlTranslator` (no caller), `ValidationRuleEvaluator.validateFormulaSyntax`,
  `WorkflowRuleData.filterFormula`, approval `entryCriteria`.
- `docs/authoring/ui-pages.md:71` (also served by MCP) shows `{{= data.accounts.length > 0 }}`,
  which cannot parse because `.` is not a token.

**Lookalikes that are not this language** (out of scope for `core-formula`): `visibilityRule`
JSON, layout assignment conditions, admin filters, field `defaultValue` (a literal), rollup
filter (an equality map), flow Choice/JSONPath, Cerbos CEL, GraalVM JS record scripts,
MergeFieldRenderer `${}`, `filterLogic` strings, DashboardComponentValidator.

## 6. Measurements

### 6.1 WASM size (`wasm-opt -Oz`; `opt-level = "z"`, LTO, `panic = "abort"`)

| Build (features) | Raw | gzip -9 | brotli -11 |
|---|---|---|---|
| **full: tzdb + Unicode regex + regex perf (default)** | 1 410 951 | **518 463** | 378 264 |
| tzdb + Unicode, no regex perf | 1 162 947 | 421 627 | — |
| tzdb + Unicode-min (`\w \d \s`, case folding) + perf | 1 184 297 | 463 730 | 353 451 |
| Unicode + perf, no tzdb | 1 165 688 | 431 979 | 313 562 |
| Unicode-min + perf, no tzdb | 939 036 | 377 276 | — |
| ASCII regex + perf, no tzdb | 855 739 | 341 293 | — |
| bare (ASCII regex, no perf, no tzdb) | 609 817 | 245 318 | 200 100 |
| full at `opt-level = 3` | 1 600 041 | 586 338 | — |

Plus 27 KB of JS glue (4.8 KB gzip). Marginal gzip cost: tzdb ≈ 87 KB, regex perf ≈ 97 KB,
full Unicode ≈ 91 KB (Unicode-min ≈ 36 KB). Without `unicode-perl`, `\d` does not compile,
so Unicode-min is the floor for regex compatibility. The 245 KB core is mostly rust_decimal,
jiff, serde_json, regex, `core::fmt` and the allocator. A shared browser bundle with Cedar
and the validators pays it once.

### 6.2 Throughput (ns per evaluation; program cached; one record)

| Workload | Native `evaluate` | Native `run`, typed fields | Java ref | WASM `evaluate` (JSON) | WASM `runObject` | WASM O3 `evaluate` | TS ref |
|---|---|---|---|---|---|---|---|
| arith `amount * 1.21 + fee - discount` | 292 | 184 | 46 | 3 761 | 3 765 | 2 426 | 125 |
| branch `IF(AND(…), ROUND(…), BLANKVALUE(…))` | 527 | 292 | 365 | 4 868 | 4 248 | 3 190 | 613 |
| text `CONTAINS(UPPER(name),…) && LEN(TRIM(name)) > 3` | 445 | 415 | 346 | 3 631 | 3 719 | 2 373 | 527 |
| regex `REGEX(email, …)` | 278 | 227 | 514 | 2 788 | 1 970 | 1 969 | 660 |
| date `DATEDIFF(due, created) > 30` | 201 | 170 | 455 | 2 962 | 2 625 | 1 980 | 882 |

- **Batch:** WASM `evaluateMany` costs 1.4–3.0 µs per record at `z` and 0.8–1.8 µs at O3.
  A 1000-row list with one formula column takes 1.4–3 ms.
- **Wide records** (50 extra fields): the JSON boundary takes 34–37 µs per call, because every
  field crosses. The object boundary takes 2.0–4.3 µs, because only the referenced fields cross.
- **The WASM floor is the boundary, not the engine.** At `z`, `1` with no fields costs 346 ns
  (object) and 1 162 ns (JSON). Each field read through the object boundary costs ≈ 0.6–1.1 µs
  (key string, `hasOwn`, `Reflect.get`, type probes, f64 → decimal through shortest-repr text).
- **Native vs Java:** native is 1–4× slower than the JIT on arithmetic (exact decimal vs
  double, SipHash field lookup, a fresh value stack per run) and faster on regex and dates.
  Absolute cost is a fraction of a microsecond in every case.
- **Cold (cache miss: parse + compile):**

  | Engine | Cold cost |
  |---|---|
  | Native | 0.7–2.5 µs |
  | WASM at `z` | 3.9–12.1 µs |
  | WASM at O3 | 1.6–4.6 µs |
  | TS ref (parse + eval) | 2.9–15.7 µs |
  | Java ref (parse + eval) | 0.6–4.8 µs |

  Builders that validate on every keystroke run about at TS speed.

### 6.3 Parse time for large expressions (median of 21, ms)

| Expression | Chars | Native parse | Native parse + compile | WASM `z` parse + compile | WASM O3 | TS ref parse | Java ref parse |
|---|---|---|---|---|---|---|---|
| `AND(` 2 000 mixed clauses `)` | 46 616 | 0.71 | 1.25 | 5.25 | 1.78 | 8.0 | 2.27 |
| 200-deep nested IF | 4 982 | 0.09 | 0.13 | 0.54 | 0.19 | 0.94 | 0.39 |
| 100 000-term `1 + 1 + …` | 399 997 | 16.4 | 20.6 | 49.8 | 13.2 | 45.8 (evaluation then crashes) | 10.7 (evaluation then crashes) |

Exporting the TS-shaped AST JSON (`parse()`, tooling only) takes 16.5 ms for the wide
expression and 2.0 ms for the nested one in WASM `z`, after the fix in §4.

### 6.4 Nesting depth capacity (`IF(true, IF(true, …1…, 0), 0)`, parse + compile + run)

| Build | 2 MB thread | 8 MB thread |
|---|---|---|
| native release | 3 111 | 12 473 |
| native debug | 441 | 1 774 |
| WASM in Node 22 (defaults) | ≈ 1 693 (parentheses) / 1 694 (IF) | — |

The limit is 512. That leaves 6× headroom on a default release thread and 3.3× in WASM.
`examples/depth.rs` re-measures it.

## 7. What the `core-formula` slice spec must decide

1. **The language definition.** Adopt §3 as the semantics and `vectors/` as the conformance
   suite. Native and WASM run it in CI, and a vector is added with every new function. The
   references stay as oracles only until cutover.
2. **Migration of stored formulas.** Before cutover, run every production formula through the
   Java oracle and kn-formula on sampled records, and diff the results. That covers FORMULA
   fields, validation rules, trigger filters, Decision conditions, layout rules and page
   bindings. The `oracle/java` harness here does exactly this. Then decide per difference:
   accept, rewrite, or keep a compatibility flag. D-01 (`"5.0"` text), D-10 (exact decimal),
   D-11 (backreferences) and D-12 (newly invalid) are the ones that change working formulas.
3. **Time zone and clock source.**
   - The engine requires `Env { now, tz }`. The spec must name the zone: tenant default, user,
     or per field. Server-enforced logic (validation, triggers, Decision) and its UI preview
     must use the **same** zone, so the UI must not use the browser's local zone for these.
   - Ship one tzdb release on both sides, either bundled (+87 KB gzip) or fetched per-zone
     TZif. Define how it is bumped.
4. **Number model.**
   - Exact decimal, 28 significant digits. Decide the division scale and rounding mode (today
     1/3 keeps 28 digits) and the output format (normalized, no exponent).
   - Accept a smaller range than double, with an overflow error.
   - The JS boundary returns non-integers as f64, which is lossy beyond about 15 digits.
     Decide whether money crosses as a string.
5. **Schema-typed context.** Build the field map from the collection schema in one shared
   place: DATE → date, DATETIME → instant, NUMBER/CURRENCY → decimal from the database text,
   not f64. Today Java receives `Instant` for DATE fields, and that breaks DATEDIFF and every
   date comparison (§8). Typed fields also make the native hot path about 1.5× faster (§6.2).
6. **Blank and null semantics.** Both references agree that `'x' + null` = `"xnull"` and
   `null >= 0` is true, so they are kept for compatibility. Either confirm that, or move to
   blank propagation and treat it as a §7-2 migration item.
7. **Lazy evaluation (D-02).** Confirm it. Laziness also decides which host functions are
   called.
8. **Regex profile.** Keep the linear-time engine (it is safe against ReDoS on tenant input)
   and accept losing backreferences and lookaround. Pick the Unicode level: full (+91 KB),
   min (+36 KB), or ASCII. Decide whether `\d` stays Unicode, which differs from both
   references. Enforce one feature set across both targets in the build.
9. **Error policy per consumer.** Today the same failure becomes `#ERROR`, null, a silently
   passing validation rule, a trigger that never fires, or a failed flow step. Define one
   policy per consumer kind. A validation rule that errors should probably block the save
   with the message.
10. **Validate on save, plus a type check.** Reject invalid formulas server-side at save
    (`validate` already checks function names and arity). The references have no type
    checker. Decide whether to add a static one over schema field types: return type vs
    field `returnType`, and whether a validation rule returns a boolean.
11. **Limits.**

    | Limit | Value |
    |---|---|
    | Nesting | 512 (keep) |
    | Expression length | none today; a 400 KB expression parses in 16 ms; propose 64 KB |
    | Regex compiled size | 1 MB |
    | Program cache | 1000 entries |

    There are no loops, so cost is linear in expression size and no timeout is needed.
12. **Error positions.** They are UTF-16 offsets, which JS editors use directly. Confirm, and
    have the server convert for any byte-oriented consumer.
13. **Host and custom functions.**
    - Built-ins cannot be overridden (D-13).
    - A tenant or module function evaluates on one side only unless it ships to both.
      Choose: functions declared in metadata with a signature and evaluable on both sides, or
      functions flagged server-only, so the UI shows "evaluated on save" instead of a wrong
      preview.
    - Decide whether a maximum arity is enforced. Extra arguments are ignored today.
14. **The WASM boundary.**
    - The object boundary already wins for real records. The next step is field slots: the
      compiled program lists its field names, and JS passes an array of values in that order.
    - Use `evaluateMany` for list views.
    - Choose `opt-level` z (518 KB gzip) or 3 (586 KB, 1.5–2.5× faster).
15. **Bundle sharing.** One browser WASM module holds the formula engine, the Cedar simulator
    and the metadata validators, so the ≈245 KB core is paid once. Lazy-load it in the builders
    and the record form.
16. **Function backlog.** All docs agree on the 21 functions. Date arithmetic (`ADDDAYS`,
    `DATE`, `YEAR`/`MONTH`/`DAY`), number and date `FORMAT`, `CASE`, and `ISNUMBER` are additive
    and non-breaking, so list them for later slices.
17. **SQL / pgrx.** Today `FormulaToSqlTranslator` is dead. Formula filters and sorts are the
    roadmap's optional pgrx extension. The decimal and explicit-zone semantics chosen here are
    what make that possible later (Postgres `numeric`, a zone from the session), so keep them.
18. **The public AST.** Decide whether the `@kelta/formula` JSON AST stays a supported export
    for tooling, or is replaced by an opaque compiled handle plus `extractFieldRefs`.

## 8. Notes on the references

- **Java dates are broken server-side.** DATE and DATETIME values arrive as `Instant`.
  `DATEDIFF` then throws "Cannot convert", and a comparison with `TODAY()` throws
  `ClassCastException` (D-08, D-19, D-21).
- **Java leaks non-`FormulaException` errors** in 15 of 91 probes (TS in 4). `StackOverflowError` is an `Error`,
  so it escapes `catch (RuntimeException)` in FormulaComputeHook and `catch (Exception)` in the
  validation and trigger paths. A single deeply nested formula can therefore fail a request.
- **TS bugs:**
  - The REGEX alternation bug: `'a|b'` matches `'abc'`.
  - Inherited JS properties such as `constructor` resolve as fields.
  - `2026-02-30` rolls over into March in DATEDIFF.
- **Number text differs between UI and server today** (D-01). The preview in the browser
  shows `5`, and the stored TEXT formula value is `5.0`.

## Appendix A: observed probe outcomes (TS reference, Java reference, kn-formula WASM)

Generated by `harness/observe-probes.mjs` and the Java oracle (`out/divergence-probes.md`).
The references ran with `TZ=UTC`. D-21 probes pass `env` (now, tz) to kn-formula only, because
the references have no clock or zone input and use the real date. **Bold** marks an error that
is not a `FormulaException`.

| probe | expression | TS reference | Java reference | kn-formula (WASM) |
|---|---|---|---|---|
| d01.text_sum | `TEXT(2 + 3)` | `"5"` | `5.0` | `"5"` |
| d01.concat_sum | `'total: ' + (2 + 3)` | `"total: 5"` | `total: 5.0` | `"total: 5"` |
| d01.text_decimal_literal | `TEXT(5.0)` | `"5"` | `5.0` | `"5"` |
| d01.text_bigdecimal_field | `TEXT(price)`, price = BigDecimal `10.50` | `"10.5"` | `10.50` | `"10.5"` |
| d01.text_large_double | `TEXT(amount)`, amount = Double 12345678 | `"12345678"` | `1.2345678E7` | `"12345678"` |
| d01.len_sum | `LEN(2 + 3)` | `1` | `3` | `1` |
| d01.contains_dot | `CONTAINS(4 / 2, '.')` | `false` | `true` | `false` |
| d02.if_guard | `IF(x = 0, 0, 10 / x)`, x = 0 | throws | throws | `0` |
| d02.and_guard | `x != 0 && 10 / x > 1`, x = 0 | throws | throws | `false` |
| d02.or_guard | `x = 0 \|\| 10 / x > 1`, x = 0 | throws | throws | `true` |
| d02.blankvalue_lazy | `BLANKVALUE(name, 1 / 0)`, name = "a" | throws | throws | `"a"` |
| d03.bool_plus | `true + 1` | `2` | throws | throws |
| d03.value_bool | `VALUE(active)`, active = true | `1` | throws | throws |
| d03.bool_gt_number | `active > 0`, active = true | `true` | **ClassCastException** | throws |
| d04.value_empty | `VALUE('')` | `0` | throws | throws |
| d04.value_hex | `VALUE('0x10')` | `16` | throws | throws |
| d04.value_java_suffix | `VALUE('5d')` | throws | `5.0` | throws |
| d04.value_nan | `VALUE('NaN')` | throws | `NaN` | throws |
| d04.value_infinity | `VALUE('Infinity')` | `null` | `Infinity` | throws |
| d04.value_exponent | `VALUE('1e3')` | `1000` | `1000.0` | `1000` |
| d04.value_padded | `VALUE(' 42 ')` | `42` | `42.0` | `42` |
| d04.minus_empty_field | `amount - 1`, amount = "" | `-1` | throws | throws |
| d05.int_20_digits | `TEXT(12345678901234567891)` | `"12345678901234567000"` | throws | `"12345678901234567891"` |
| d05.int_32_digits | `12345678901234567890123456789012` | `1.2345678901234567e+31` | throws | throws |
| d06.text_gt_number | `'10' > 9` | `true` | **ClassCastException** | `true` |
| d06.text_field_gt_zero | `amount > 0`, amount = "5" | `true` | **ClassCastException** | `true` |
| d06.nonnumeric_text | `'abc' > 1` | throws | **ClassCastException** | throws |
| d06.bool_vs_text | `true > 'a'` | `true` | **ClassCastException** | throws |
| d07.utf16_order | `'～' < '😀'` | `false` | `false` | `false` |
| d08.today_vs_text | `TODAY() > '2000-01-01'` | `true` | **ClassCastException** | `true` |
| d08.text_field_vs_today | `due < TODAY()`, due = "2000-01-01" | `true` | **ClassCastException** | `true` |
| d08.instant_field_vs_today | `due < TODAY()`, due = Instant 2000-01-01T00:00:00Z | `true` | **ClassCastException** | `true` |
| d08.date_vs_number | `TODAY() > 5` | throws | **ClassCastException** | throws |
| d09.today_eq_text | `TODAY() = TEXT(TODAY())` | `true` | `false` | `true` |
| d10.point_three | `0.1 + 0.2 = 0.3` | `false` | `false` | `true` |
| d10.money_field | `price * 3 = 0.3`, price = BigDecimal 0.10 | `false` | `false` | `true` |
| d10.round_1005 | `ROUND(1.005, 2)` | `1` | `1.0` | `1.01` |
| d10.round_half | `ROUND(2.5, 0)` | `3` | `3.0` | `3` |
| d10.round_neg_half | `ROUND(-2.5, 0)` | `-2` | `-2.0` | `-2` |
| d10.third_times_three | `1 / 3 * 3 = 1` | `true` | `true` | `false` |
| d10.text_third | `TEXT(1 / 3)` | `"0.3333333333333333"` | `0.3333333333333333` | `"0.3333333333333333333333333333"` |
| d11.alternation | `REGEX('abc', 'a\|b')` | `true` | `false` | `false` |
| d11.backreference | `REGEX('aa', '(a)\\1')` | `true` | `true` | throws |
| d11.lookahead | `REGEX('ab', 'a(?=b)b')` | `true` | `true` | throws |
| d11.invalid_pattern | `REGEX('x', '[')` | **SyntaxError** | **PatternSyntaxException** | throws |
| d11.unicode_digit | `REGEX('٣', '\\d')` | `false` | `false` | `true` |
| d11.inline_flag | `REGEX('ABC', '(?i)abc')` | **SyntaxError** | `true` | `true` |
| d12.validate_arity | validate `IF(a)` | valid | valid | throws |
| d12.validate_unknown_fn | validate `BOGUS(1)` | valid | valid | throws |
| d12.extra_args_ignored | `LEN('ab', 'cd')` | `2` | `2` | `2` |
| d14.isblank_nbsp | `ISBLANK(x)`, x = NBSP | `true` | `false` | `true` |
| d14.trim_control_char | `LEN(TRIM(x))`, x = "\u0001x" | `2` | `1` | `2` |
| d14.trim_em_space | `LEN(TRIM(x))`, x = em space + "x" | `1` | `2` | `1` |
| d14.parse_nbsp | `1` NBSP `+ 2` | `3` | throws | `3` |
| d15.unicode_identifier | `LEN(café)` | throws | `1` | throws |
| d16.nesting_300 | 300 nested parentheses | `1` | `1` | `1` |
| d16.nesting_600 | 600 nested parentheses | `1` | `1` | throws (limit) |
| d16.nesting_20000 | 20 000 nested parentheses | **RangeError** | **StackOverflowError** | throws (limit) |
| d16.chain_100000 | `1 + 1 + …` (100 000 terms) | **RangeError** | **StackOverflowError** | `100000` |
| d17.isblank_constructor | `ISBLANK(constructor)` | `false` | `true` | `true` |
| d17.len_tostring | `LEN(toString) > 0` | `true` | `false` | `false` |
| d18.now_text_length | `LEN(TEXT(NOW()))` | `24` | `29` | `24` |
| d18.now_has_zone | `CONTAINS(TEXT(NOW()), 'Z')` | `true` | `false` | `true` |
| d19.datetime_text | `DATEDIFF('2026-01-10T10:00:00Z', '2026-01-01')` | `9` | **DateTimeParseException** | `9` |
| d19.invalid_calendar_date | `DATEDIFF('2026-02-30', '2026-02-01')` | `29` | **DateTimeParseException** | throws |
| d19.instant_field | `DATEDIFF(due, '2026-01-01')`, due = Instant 2026-01-10T00:00:00Z | `9` | throws | `9` |
| d19.null_arg | `DATEDIFF(missing, '2026-01-01')` | throws | throws | throws |
| d19.across_dst | `DATEDIFF('2026-03-30', '2026-03-28')` | `2` | `2` | `2` |
| d20.zero_eq_negzero | `0 == -0` | `true` | `false` | `true` |
| d20.text_negzero | `TEXT(-0)` | `"0"` | `-0.0` | `"0"` |
| d21.today_amsterdam_late_utc | `TEXT(TODAY())`; now 2026-01-15T23:30Z, Europe/Amsterdam | real date | real date | `"2026-01-16"` |
| d21.today_los_angeles_early_utc | `TEXT(TODAY())`; now 2026-01-15T05:00Z, America/Los_Angeles | real date | real date | `"2026-01-14"` |
| d21.today_fixed_offset | `TEXT(TODAY())`; now 2026-01-15T20:00Z, +05:30 | real date | real date | `"2026-01-16"` |
| d21.instant_field_date_in_zone | `DATEDIFF(due, '2026-01-01')`, due = Instant 2026-01-09T23:30Z; Europe/Amsterdam | `8` | throws | `9` |
| d21.instant_field_date_in_utc | same, UTC | `8` | throws | `8` |
| d21.zoneless_text_read_in_zone | `DATEDIFF('2026-01-10T00:30:00', '2026-01-01')`; America/New_York | `9` | **DateTimeParseException** | `9` |
| d22.list_concat | `tags + ''`, tags = ["a","b"] | `"a,b"` | `[a, b]` | `"[\"a\",\"b\"]"` |
| d22.map_compare | `geo > 1`, geo = map | throws | `false` | throws |
| d22.isblank_empty_list | `ISBLANK(tags)`, tags = [] | `false` | `false` | `false` |
| d23.mul_overflow | `99999999999999 * 99999999999999 * 99999999999999` | `9.999999999999699e+41` | `9.999999999999699E41` | throws (overflow) |
| agree.null_concat | `'x' + null` | `"xnull"` | `xnull` | `"xnull"` |
| agree.null_ge_zero | `amount >= 0`, amount = null | `true` | `true` | `true` |
| agree.null_gt_zero | `amount > 0`, amount = null | `false` | `false` | `false` |
| agree.number_eq_text | `5 = '5'` | `false` | `false` | `false` |
| agree.backslash_n | `LEN('a\nb')` | `3` | `3` | `3` |
| agree.upper_sharp_s | `UPPER('ß')` | `"SS"` | `SS` | `"SS"` |
| agree.len_emoji | `LEN('😀')` | `2` | `2` | `2` |
| agree.not_paren_is_unary | `NOT(a, b)` | throws | throws | throws |
| agree.double_minus | `2--3` | `5` | `5.0` | `5` |
| agree.minus_minus_error | `- -3` | throws | throws | throws |
| agree.comparison_non_assoc | `1 < 2 < 3` | throws | throws | throws |
