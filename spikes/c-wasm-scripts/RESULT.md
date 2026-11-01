# Spike (c): tenant JavaScript in wasmtime + javy

**Verdict (both halves): PASS, on one condition. Stay on wasmtime + javy. Do not switch to the
rquickjs fallback.** The condition: the per-instance memory cap must fit real flow state.

- **Same output as GraalVM.** Every script in the prod clone gives GraalVM's output under
  wasmtime + javy: **296 of 296** cases match, across all 10 distinct script sources (§11).
  - At the spike's 64 MiB cap, 11 of the 296 stop with `memory limit exceeded`. They are the
    two scripts that receive multi-MB flow state. Their peak is 59–190 MiB.
  - At a 512 MiB cap, all 296 match. No case differs in value or in error wording.
  - rquickjs gives the same: 285 / 11 at 64 MiB, 296 / 0 at 512 MiB.
- **Cold start passes.** The criterion is p99 < 5 ms. On the real scripts with KB-size inputs
  (270 cases, 135,000 calls), p99 per invocation is **1.96 ms** in the default pool, 1.37 ms with
  warm slots. Instantiation alone is 28 µs p50 and 209 µs p99. Production's GraalVM took 83 ms
  p50 and **2,005 ms p99** for the smallest prod script (§11.4).
- **Large inputs are slower.** Scripts that get 1–28 MB of bindings spend their time moving the
  data in: about 50 ms per MB in Wasm, 25 ms per MB in rquickjs. GraalVM's lazy proxies avoid that
  cost. The heaviest prod script takes 1.0–1.7 s in Wasm. The JVM oracle takes 0.93–1.03 s for
  it. Production's step time for it is 0.75 s p50 and 1.33 s p99. Its timeout is 60 s.
- **The deciding questions are all "no".** No prod script uses `Intl`, `toLocale*` (with or
  without a locale or options), `localeCompare`, `.sort(`, `async`, `await`, `Promise` or
  `.then(`. The two engine gaps of the synthetic half (`Intl`, promise-job timing; §5) affect no
  prod script. The custom javy plugin is not needed for parity.
- **Where prod scripts live.** `record_script` and `script` are empty. Every prod script is an
  inline `scriptSource` in a flow: 47 `INVOKE_SCRIPT` steps, 11 flows, 2 tenants, 10 distinct
  sources.
- **The oracle is confirmed.** In 232 cases production kept the result its GraalVM returned. The
  oracle reproduces all 232 exactly.

What Kelta Next must do, from the prod half (§11.5):

1. Size the memory cap per consumer. Flows need at least 256 MiB at today's binding contract.
2. Do not copy the whole flow state into `record` for a flow script. No prod script reads it,
   and it doubles memory and adds about 30% time on the heavy scripts.
3. Treat binding transfer as the cost to optimise, not instantiation.

**Synthetic half: PARTIAL.** Speed and limits pass. Every script in the repo gives the same
outcome as today. The engine has two gaps; the prod half shows neither matters for prod scripts:

- **`Intl`.** QuickJS has none.
- **Promise-job timing.** It is small, and closing it needs a custom javy plugin (§5).

- **Repo scripts.** All 38 script bodies found in the repo give the same outcome as the real
  `GraalVmScriptExecutor`.
  - 33 match exactly.
  - 5 are syntax errors. They have the same class and the same JS error name, with different
    engine wording.
- **Whole corpus.** 533 cases. On wasmtime + javy:
  - 452 match exactly.
  - 20 differ only in the error wording.
  - 3 report the memory cap differently.
  - 58 diverge. Every divergence is explained in §5:
    - 34 are deliberate behaviour changes (typed values, proxies, GraalJS-only globals, stack),
    - 19 are locale/`Intl`,
    - 4 are features missing from javy's QuickJS build,
    - 1 is promise-job timing.
- **Limits.** These are stopped cleanly with today's message class:
  - an infinite loop (four variants, plus one inside a promise job),
  - a deep recursion (two variants),
  - memory bombs (array, string, object),
  - a catch-the-OOM-and-continue script.

  Two things differ:
  - A stack overflow cannot be caught in Wasm. GraalJS lets a script catch it.
  - The memory cap is per instance (64 MiB). Today's limit is the shared JVM heap.
- **Cold start.** The criterion is p99 < 5 ms. Measured p99 per invocation, including
  instantiation and the script, is 0.28–0.79 ms for representative scripts across five pool
  configurations. Instantiation alone is 13 µs p50 and 21–24 µs p99 from the pooling allocator
  and the pre-initialized snapshot. GraalVM measured 0.46 ms p50 and **4.3 ms p99** for `2 + 3`
  on a warm engine.
- **rquickjs fallback.** It runs the same runner. Correctness is nearly the same: 457 matches,
  54 divergences. Cold start is about 1 ms, 2× slower than Wasm. A script can catch an OOM and
  carry on, and the fallback depends on the process time zone (§8).

Re-run everything (about 4 minutes; offline after the javy download). Nothing outside this directory is written.

```bash
cd ~/GitHub/kn-dev/spikes/c-wasm-scripts
export CARGO_BUILD_JOBS=6 KELTA_REF=<Kelta snapshot root at ef881096>
# javy CLI is not in git: fetch it and check the pinned sha256
(cd tools/javy-v9.1.0 && curl -fsSLO https://github.com/bytecodealliance/javy/releases/download/v9.1.0/javy-x86_64-linux-v9.1.0.gz \
  && echo "$(cat javy-x86_64-linux-v9.1.0.gz.sha256)  javy-x86_64-linux-v9.1.0.gz" | sha256sum -c - \
  && gunzip -kc javy-x86_64-linux-v9.1.0.gz > javy && chmod +x javy)
python3 -I corpus/build_corpus.py                 # -> corpus/corpus.json (533 cases)
oracle/run-oracle.sh --skip-tag limit             # GraalVM oracle -> oracle/expected.json
#   limit cases: one JVM each, e.g. ORACLE_OUT=oracle/limits/<id>.json oracle/run-oracle.sh --only <id>
scripts/build-engine.sh                           # javy -> build/kn-engine.wasm (+ dynamic variant)
~/.cargo/bin/cargo build --release && B=target/release/kn-script-spike
TZ=UTC $B corpus      # both back ends vs oracle -> results/corpus-*.json, results/divergences.md
TZ=UTC $B limits      # -> results/limits.txt
$B calibrate          # fuel/s + which time bound fires first
TZ=UTC $B coldstart 2000; TZ=UTC $B bench 10 6; $B memory; $B dynamic; $B random
~/.cargo/bin/cargo test --release && ~/.cargo/bin/cargo clippy --release --all-targets
```

The prod half needs the prod clone. Its data and its extraction tools live in `prod/`, which is
gitignored: the tools name tenant collections and flow states. About 20 minutes, most of it the
cold-start run.

```bash
prod/tools/export.sh                              # clone (read-only) -> prod/raw/
python3 -I prod/tools/build_prod_corpus.py prod   # -> prod/corpus/*.json (296 cases, 25 files)
export KELTA_REF=<Kelta snapshot root at f10ce99> ORACLE_BUILD=prod/oracle-build
for f in prod/corpus/*.json; do                   # one JVM per file; heavy files need 4 GiB
  ORACLE_XMX=4g ORACLE_CORPUS=$f ORACLE_OUT=prod/oracle/$(basename $f) oracle/run-oracle.sh; done
python3 -I prod/tools/check_prod.py prod          # oracle vs the results production recorded
export KN_SPIKE_DATA=prod                         # corpus/oracle/results under prod/
TZ=UTC $B corpus && mv prod/results prod/results-64mib   # 64 MiB cap
KN_MEMORY_LIMIT_MIB=512 KN_OUTPUT_CAP_MIB=64 TZ=UTC $B corpus
python3 -I prod/tools/norecord.py prod            # heavy scripts with `record` = {}
KN_SPIKE_DATA=prod/variants/norecord KN_MEMORY_LIMIT_MIB=512 KN_OUTPUT_CAP_MIB=64 TZ=UTC $B corpus
KN_MEMORY_LIMIT_MIB=512 KN_OUTPUT_CAP_MIB=64 TZ=UTC $B coldstart-corpus 500
```

Toolchain and libraries:

- rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`, clippy clean, 8 unit tests.
- wasmtime 50.0.1 and wasmtime-wasi 50.0.1.
- javy CLI 9.1.0 (release binary, sha256 in `tools/`). Its engine is quickjs-ng 0.15.
- rquickjs 0.14.0 (quickjs-ng 0.16).
- The oracle is the reference `GraalVmScriptExecutor` compiled read-only from the snapshot. It
  runs on GraalVM polyglot/js 25.0.5 and OpenJDK 25.0.4.1, interpreter-only like the prod worker,
  with `-Duser.timezone=UTC -Duser.language=en -Duser.country=US`. The synthetic half compiles it
  from `ef88109`, the prod half from `f10ce99`, which production runs. The executor and its
  callers are the same at both (§11.1).

## 1. What was built

| Piece | Shape |
|---|---|
| `runner/core.js` | One JS function expression shared by both back ends. It reproduces today's contract (§2). It does five things:<ul><li>installs the bindings as globals;</li><li>evaluates the source as a sloppy global script and takes its completion value;</li><li>converts the result the way `convertValue` and Jackson do;</li><li>maps a thrown value to GraalJS's `PolyglotException` message;</li><li>removes engine extras.</li></ul>It captures every intrinsic it needs before tenant code runs, so a script that overwrites `JSON`, `Object.keys` or prototypes cannot change how its result is reported. |
| `build/kn-engine.wasm` (1.37 MB) | Built by `javy build` with these options:<ul><li>static mode;</li><li>`-J javy-stream-io=y text-encoding=y event-loop=y simd-json-builtins=n`;</li><li>`-C deterministic=y source=omitted`.</li></ul>The module holds the QuickJS runtime that javy's wizer step pre-initialized, plus the runner bytecode. The tenant source is **data**: it arrives on stdin with the bindings. No module is ever built per script, and no custom Rust guest is needed. `unsafe_code = "forbid"` rules out writing our own `#[export_name]` guest anyway. |
| `kn-script-api` | Holds the parts both back ends share:<ul><li>`ScriptRequest` / `ScriptResult` mirror `ScriptExecutor.ScriptExecutionRequest` / `Result`, plus captured logs;</li><li>the error-message constants;</li><li>Java `isBlank` semantics for the source check;</li><li>the timeout default;</li><li>the runner request/response protocol;</li><li>a per-invocation `Math.random` seed from the OS.</li></ul> |
| `kn-script-wasm` | One `Engine` + `Module` + `InstancePre` per process. Each call gets a new `Store` and a pooled instance whose memory is a copy-on-write map of the snapshot. Nothing survives a call. Limits:<ul><li>time: fuel and/or epoch;</li><li>memory: a `ResourceLimiter`;</li><li>stack: `max_wasm_stack` plus the shadow-stack trap (§6).</li></ul>The WASI p1 context has stdin/stdout/stderr memory pipes and nothing else: no preopens, no env, no args, no sockets. |
| `kn-script-quickjs` | The rquickjs fallback. Each call builds a fresh `Runtime` + `Context::full` with `set_memory_limit`, `set_max_stack_size` and an interrupt handler with a wall-clock deadline, then runs the same `core.js`. |
| `kn-script-spike` | The driver: `corpus`, `limits`, `calibrate`, `coldstart`, `bench`, `memory`, `dynamic`, `random`, `probe`. |
| `oracle/` | `ScriptOracle.java` feeds every corpus case through the real `GraalVmScriptExecutor`. It turns `{"$java": "BigDecimal"/"Instant"/"SqlDate"/"UUID"/"Long"/"Double"}` markers into the JDBC types the worker passes, and records the outcome, the Java type tree and the timings. |

**Dynamic linking was measured and not adopted.** The test used javy's 1.34 MB plugin plus a
12 KB runner, both instantiated per call (`results/dynamic.log`).

- It is slightly faster on `2 + 3`: 185 µs p50, against 259 µs for the static module in epoch
  mode.
- But the CLI cannot set `-J` options on the emitted plugin. Without `event-loop`, any script
  that leaves a promise job pending fails with "Pending jobs in the event queue". The corpus has
  two such cases, and GraalJS accepts both.
- Dynamic mode pays off when there are many small per-script modules. Here the runner is
  constant and the tenant source is data, so there is nothing to share.

## 2. Today's contract (`GraalVmScriptExecutor`, reference `ef881096`)

**Consumers.** All of them share one executor, built by `FlowConfig.scriptExecutor`
(`kelta.script.timeout-seconds`, default 30).

| Consumer | Bindings | What it does with the result |
|---|---|---|
| `RecordScriptHook`, BEFORE_CREATE / BEFORE_UPDATE (`record_script`) | `record`, `previousRecord` (`{}` on create), `context{tenantId, collectionName, recordId, event}` | **Fail-closed.** Any failure blocks the write, and `errorMessage` becomes the user-facing error, so error **wording is user-visible**. If `result` is a map:<ul><li>with a string `error` (and optional `field`), it blocks the write;</li><li>otherwise its entries are merged as field updates.</li></ul> |
| `RecordScriptHook`, AFTER_* | same; AFTER_DELETE `record` = `{id}` | Errors are logged and ignored. |
| `InvokeScriptActionHandler`, flow `INVOKE_SCRIPT` (inline `scriptSource` or `scriptId`) | `record` (event data), `previousRecord`, `input` (step config), `context{tenantId, collectionName, recordId, userId}` | A failure fails the step with `errorMessage`. The output is `{result, status, executionTimeMs}`, plus `scriptId` and `scriptName` when run by id. |
| `ScriptExecutionController` `POST /api/scripts/{id}/execute` | `input` (body `input`), `context{tenantId, userId, scriptId, collectionName, recordId}` | Returns `{success, output, executionTimeMs, message}`. Timeout 0 means the default. |
| `ScheduledJobExecutorService.executeScriptJob` (`script.source_code`) | `context{tenantId, jobId, scriptId, triggerType: "SCHEDULED"}` | SUCCESS / FAILED plus `errorMessage` in the execution log. |

**Evaluation.**

- Each call gets a new `Context` on a shared `Engine`, with `SandboxPolicy.CONSTRAINED` and
  `HostAccess.CONSTRAINED`, and no process, thread or native access.
- Bindings are installed with `putMember`. A Java `Map` becomes a `ProxyObject`; a `List`
  becomes a `ProxyArray`.
- The source is a sloppy global script named `script.js`. Its **completion value** is the result:
  `return` at top level is a SyntaxError, and so is `export`.
- It runs on a virtual thread under `future.get(timeout)`. A timeout calls `context.close(true)`.

**Result conversion.** `convertValue`, then Jackson:

- `null` and `undefined` become `null`.
- Booleans and strings pass through.
- Numbers: an integral value in int/long range becomes `Integer`/`Long`; anything else becomes
  `Double`. Jackson then writes `NaN`/`Infinity` as **strings** and `-0` as `-0.0`.
- BigInt: exact when it fits a long, a double otherwise.
- Arrays and array-likes (typed arrays, `arguments`) become `List`.
- Other objects become a `LinkedHashMap` of their enumerable own keys.
- `Date`, `Map`, `Set`, `RegExp`, `Error`, `Promise` and functions become `{}`.
- A cyclic value gives `Execution error: null`.

**Errors.**

| Outcome | Message |
|---|---|
| blank or null source (Java `isBlank`) | `Script source is required` |
| timeout | `Script execution timed out after N seconds` |
| thrown in JS (`PolyglotException`) | `Script error: <msg>`. For an `Error` the message is `name: message`. For a primitive it is `String(v)`. For other objects the name comes from `name` or `constructor.name`. The exact rule is `thrownMessage` in `core.js`, derived from 42 `err/throw-*` probes. |
| anything else | `Execution error: <msg>` (e.g. a cyclic result) |

**Limits.**

- Time is the wall clock.
- Stack depth is what the virtual thread's stack allows: about **500–750** frames of simple
  recursion. `d(1000)` already overflows. The overflow is catchable.
- There is **no per-script memory limit** (§9).

**Typed values.** A binding read from JDBC — `previousRecord`, or a flow record re-read by id
when the NATS payload was omitted — carries JDBC objects. GraalJS shows them as host objects:

- `BigDecimal`, `java.sql.Date` and `UUID` are opaque. `typeof` gives `object`, arithmetic gives
  `NaN`, `String()` gives `[object Object]`, and `JSON` gives `{}`.
- `Instant` behaves as a JS `Date`.

## 3. The corpus

`corpus/build_corpus.py` builds 533 cases.

**38 come from the repo.** Every script body found in tests, docs, examples, templates, seed
data and e2e specs, each with its file and line:

- `GraalVmScriptExecutorTest` 18
- `InvokeScriptActionHandlerTest` 6 (+1 from its Javadoc)
- `ScheduledJobExecutorServiceTest` 4
- `ScriptExecutionControllerTest` 3
- marketing `action-handlers.md` 2
- spec `7-server-event-scripts.md` 2
- `RecordScriptHookTest` 1
- `ScriptsPage.test.tsx` 1

The e2e specs, seed data and templates contain no script bodies.

**495 are synthetic probes** of the contract:

- bindings and interop;
- typed JDBC values;
- result conversion;
- numbers, strings, regex, Date, Intl, JSON;
- language features, promise jobs, globals and errors;
- recursion depth;
- limits.

Each case records its consumer (executor 387, flow 92, hook 42, HTTP 6, scheduled 6). The 19 cases
whose Java test states an expected value were checked against the oracle, and the oracle satisfies
all 19.

The repo set has three surprises:

- The controller-test examples `return {}`, `return true` and `return {ok:true}` are SyntaxErrors
  in the real executor.
- The spec-7 `kelta.validationError(...)` sample fails with `ReferenceError: kelta is not defined`.
- `{ error: '...' }` without parentheses parses as a block. It returns a string, so the hook does
  **not** block.

## 4. Results

| Verdict | wasmtime + javy | rquickjs | Meaning |
|---|---:|---:|---|
| match | **452** | 457 | Same success flag and the same value (objects compared as maps), or the same error message. |
| error-text | 20 | 20 | Both are `Script error: <SameName>: …`; only the engine wording differs. |
| error-message | 3 | 2 | Same class, different message. These are the memory cases: `Java heap space` vs `memory limit exceeded (64 MiB)`. |
| divergence | 58 | 54 | A different value or outcome; explained in §5. |
| repo scripts | 33 match + 5 error-text | same | All 5 are syntax-error wording. |

`results/divergences.md` lists every non-match with both outputs. `results/corpus-*.json` holds
the full rows.

The runner contains these fixes, each found by the corpus:

- **Lone surrogates.** A lone surrogate in a result string becomes U+FFFD. JSON on the wire
  cannot carry one.
- **javy's JSON.** javy's SIMD `JSON.stringify` was off-spec (it did not escape lone
  surrogates), so `simd-json-builtins` is turned off.
- **Leaked global.** javy's leaked `__javy_*` global is removed. So are `performance`,
  `queueMicrotask`, `btoa` and `atob`, which GraalJS lacks. Javy I/O and
  `TextEncoder`/`TextDecoder` are removed because they are capabilities.
- **Date strings.** `Date.prototype.toString` / `toTimeString` append ` (GMT)` in UTC, as GraalJS
  does.
- **Locale defaults.** The no-argument (or `'en'`/`'en-US'`) forms of
  `Number.prototype.toLocaleString` and `Date.prototype.toLocale{,Date,Time}String` reproduce
  ICU's en-US output exactly: `1,234,567.891`, half-up to 3 digits, `-0`, `∞`, and
  `7/12/2025, 1:50:00 AM` with U+202F before `AM`. The 16 probes added for this all match.
- **DATETIME values.** These arrive as ISO strings at the JSON Pointers listed in
  `ScriptRequest.date_paths`. The runner rebuilds them as `Date`, so `getTime()`,
  `instanceof Date`, comparison and `String()` behave as today's `Instant` does.
- **Error messages.** QuickJS's `InternalError: string too long` becomes
  `RangeError: Invalid string length`. `cannot read/set property` becomes `Cannot …`, and
  `invalid array length` becomes `Invalid array length`. These are the common user-visible
  messages.
- **Nesting depth.** Results nest up to 1000 levels. serde's 128-level cap is lifted; deeper
  results are rejected in the guest.

## 5. Divergences (wasmtime + javy, 58)

| Area | Cases | Today (GraalVM) | New | Disposition |
|---|---:|---|---|---|
| Typed JDBC values (`previousRecord`, flow re-reads) | 17 | `BigDecimal`/`SqlDate`/`UUID` are opaque host objects: `typeof` `object`, `x > 0` false, `x * 2` NaN, `String(x)` `[object Object]`, `JSON` `{}` | The JSON:API wire form: number, `YYYY-MM-DD`, UUID string. `Instant` → `Date` matches today. | **Behaviour change (a bug fix).** Today every such script silently computes `NaN`/`false`. Kelta Next hands scripts the same values the API returns. NUMBER values above 2^53 lose precision as JS numbers; pass them as strings if exactness matters. Prod: no prod script reads a typed value (§10.3). |
| Binding proxies | 11 | `ProxyArray` rejects `push`/`pop`/`splice`/`length=`, `Object.defineProperty` and `freeze`. `isFrozen(items)` true, `isExtensible(record)` false, no `Object.prototype`. Keys come in **HashMap order** (`owner,amount,name,status,tags`). | Plain JS objects and arrays: mutable, insertion-ordered. | **Behaviour change (more permissive).** Nothing that works today breaks, unless a script relies on a TypeError or on HashMap iteration order. HashMap order is an accident of Java hashing and table size; nobody can rely on it. Prod: no prod script enumerates or mutates a binding (§10.4). |
| `Intl` and locale arguments | 19 | Full ICU: `Intl.*` (11 cases), `toLocaleString('de-DE')`, `{style:'percent'}`, `toLocaleUpperCase('tr')`, ICU collation in `localeCompare` (`a,ä,b,C`), `toLocaleDateString('de-DE' / options)` | `Intl` is undefined. Locale arguments are ignored. `localeCompare` compares code units (`C,a,b,ä`). The en-US no-argument forms are fixed (§4). | **Gap, but no prod script needs it (§10.2).** Not a parity blocker. Fix it only when a tenant needs `Intl`. Options, cheapest first:<ol><li>A custom javy plugin (Rust, wasm32-wasip1) that bundles a FormatJS-style `Intl` polyfill and evaluates it **at wizer time**. Its cost moves to build time; only the snapshot grows.</li><li>ICU4X compiled into that plugin, behind `Intl.*` / `localeCompare` natives.</li><li>Host functions for collation and formatting.</li></ol> |
| Missing in javy's QuickJS build | 4 | Regex `v` flag; `WeakRef`; `SharedArrayBuffer` + `Atomics` | All absent in javy 9.1. rquickjs (quickjs-ng 0.16) has the first three. The constructor list also differs (QuickJS adds `Iterator`, `DisposableStack`, …). | **Documented.** These are QuickJS versions and build flags. A newer javy, or a custom plugin, closes them. They are unlikely in tenant scripts. |
| GraalJS-only globals | 3 | `load`, `loadWithNewGlobal`, `Graal`, `arguments` at top level | Absent. | **Behaviour change (on purpose).** `load` reads files and URLs, which no tenant script should do. `print`/`printErr` are kept. |
| Promise jobs | 1 | `eval` drains the job queue **before** the completion value is converted: `var r = []; Promise.resolve().then(() => r.push(1)); r` gives `[1]`. Errors thrown in jobs are swallowed. A loop in a job times out. | javy drains jobs only after the top level returns, and the runner writes the response at the top level, so the result is `[]`. Errors are swallowed, and a loop in a job times out, as today. | **Gap, but no prod script needs it (§10.8).** Fix it in the plugin when one is built. rquickjs already matches: the host drains jobs between `start()` and `finish()`. Wasm needs the same between the two phases. A javy WIT export (`finish`) does not work, because javy re-evaluates the module on every export call; a custom plugin is needed. Tenant scripts have no async APIs, so this only matters for stylistic `async` code, and no prod script has any. |
| Stack | 3 | Overflow at about 500–750 frames, **catchable** | About 800–1600 frames (1 MiB `max_wasm_stack`), **not catchable** (a trap) | **Behaviour change.** Deeper recursion now works (`d(1000)` succeeds). A script that catches its own overflow and continues gets `Script error: RangeError: Maximum call stack size exceeded` instead. rquickjs keeps it catchable. A custom plugin that sets QuickJS's stack limit below the shadow-stack size would restore catchability (§6). |

**The 20 error-text cases** are syntax errors and engine wording. Two examples:

- GraalJS gives `script.js:1:0 Invalid return statement` plus the source line and a caret.
- QuickJS gives `return not in a function`.

Other wording pairs: `o.f is not a function` vs `not a function`, the JSON parse errors,
`Assignment to constant "c"` vs `'c' is read-only`, and the `toFixed` range. The class and the
JS error name always match. These messages are user-visible in fail-closed hooks (§2), but no
consumer branches on them. **Documented behaviour change.**

## 6. Limits

| Case | GraalVM today | wasmtime + javy | rquickjs |
|---|---|---|---|
| `while(true){}`, loop in catch, loop in finally, loop in a promise job, executor-test loop (timeout 1 s) | `timed out after 1 seconds`, 1.39–1.41 s | same message, **1.005–1.016 s** | same message, 1.001 s |
| unbounded recursion; recursion through `toString` | `Script error: RangeError: Maximum call stack size exceeded` (~470 ms) | same, 0–1 ms | same, 1 ms |
| array / object memory bomb | `Script error: Java heap space` after **5–6 s**, filling the shared 1 GiB heap (oracle RSS 1.26 GB) | `Script error: memory limit exceeded (64 MiB)`, 126 / 598 ms | same, 98 / 233 ms |
| string doubling | `Script error: RangeError: Invalid string length` | same | same |
| catch the OOM and continue | `Script error: Java heap space` (not catchable) | same class, not catchable | **`"survived"`**: QuickJS's OOM is a catchable exception |

**Time.**

- Fuel is deterministic: the same script burns the same fuel on any load. Calibration
  (`results/calibrate.log`) measured 1.2e10 fuel/s for a tight loop and 8.2e9 for an allocating
  one.
- The default is `FuelAndEpoch` at 1e10 fuel per timeout second, with a 10 ms epoch tick. On
  this machine the epoch (wall clock) fired first in both loops: 9.9e9 and 7.1e9 fuel used.
- Run fuel alone for fully deterministic budgets. Run epoch alone for the cheapest wall-clock
  bound: fuel costs about 15% on a trivial call (§7).
- Both traps map to today's message.

**Memory.**

- `ResourceLimiter::memory_growing` refuses growth past the cap and marks the store. The guest
  then aborts, and the host reports `Script error: memory limit exceeded (N MiB)`. It is
  uncatchable, like `Java heap space`.
- The cap is per instance, so one tenant can no longer exhaust a pod.
- The pooling allocator's `max_memory_size` is the same cap.

**Stack.**

- javy's QuickJS cannot catch its own overflow inside Wasm. Its stack check compares against a
  limit at or beyond the bottom of the 1 MiB C shadow stack.
- Recursion therefore ends in one of two traps:
  - the native Wasm stack (`max_wasm_stack`, 1 MiB ≈ 800–1600 frames), or
  - the shadow stack wrapping below address 0. With javy's stack-first layout, this faults above
    4 GiB as a clean out-of-bounds trap that never writes the heap. It happens at about 3200–3600
    frames.
- Both traps are reported as today's stack-overflow message.
- Raising `max_wasm_stack` past about 3.5 MiB makes the shadow stack the binding limit. wasmtime
  then requires `async_stack_size >= max_wasm_stack`, and the host thread needs that much stack.

**Capabilities.** A probe confirms that tenant code sees none of these: `Javy`, `require`,
`process`, `std`, `os`, `fetch`, `WebAssembly`, `setTimeout`, `TextDecoder`, `performance`. WASI
offers no files, env, args or sockets. Clocks are real (`Date.now()`). `-C deterministic` only
fixes the clock and RNG **during pre-initialization**.

**Math.random was a real finding.** QuickJS seeds `Math.random` from the clock when an instance
starts. Instances from one snapshot that start in the same tick repeat each other's sequence:
**1,215 of 8,000** concurrent invocations duplicated another's numbers. The host now sends a
128-bit OS-random seed per call. The runner installs xoshiro128\*\* as `Math.random`, and the
result is 8,000 distinct of 8,000. That costs about 2 µs per call in Wasm. A custom plugin could
reseed QuickJS natively instead.

## 7. Speed and memory (32-core shared machine, load average 3–10)

Cold start per invocation. Each measurement is 2,000 calls after 50 warm-ups. Total = `Store` +
WASI context + instantiate + `_start` + response parse. Results are in `results/coldstart.json`.

| Configuration | `2 + 3` p50 / p99 | repo flow script p50 / p99 | typical hook (validation + 10 lines) p50 / p99 |
|---|---|---|---|
| pool, madvise reset, fuel+epoch (default) | 451 / 478 µs | 474 / 628 µs | 602 / 748 µs |
| pool + 4 MiB kept resident | 314 / 379 µs | 328 / 794 µs | 453 / 504 µs |
| pool + kept resident + `pagemap_scan` | **294 / 410 µs** | 310 / 335 µs | 438 / 449 µs |
| pool + kept resident, epoch only | **259 / 288 µs** | 270 / 284 µs | 380 / 395 µs |
| on-demand allocation (no pool) | 482 / 771 µs | 495 / 633 µs | 622 / 747 µs |
| rquickjs, fresh runtime per call | 974 / 1027 µs | 995 / 1098 µs | 1064 / 1612 µs |
| GraalVM today, warm engine, new `Context` per call | 457 / **4281 µs** | — | — |

**Against the 5 ms criterion: PASS, with about 10× headroom at p99.**

- Instantiation alone is 13 µs p50 and 21–24 µs p99 pooled; 23 µs p50 and 34 µs p99 on demand.
- These runs share a 32-core machine with other work (load average 3–10). The worst single
  p99 here is 0.79 ms, and the worst single call observed was 1.7 ms.
- The remaining ~250 µs is javy loading the runner bytecode and running `core.js` and the
  script.
- A custom plugin that evaluates `core.js` at wizer time would remove most of that. It is not
  needed for the criterion.

Whole-corpus mix (522 non-limit cases × 10, `results/bench.json`):

| Mode | p50 | p90 | p99 | max | one thread |
|---|---|---|---|---|---|
| wasm, fuel+epoch | 490 µs | 532 µs | 4.2 ms | 108 ms | 1063/s |
| wasm, fuel only | 463 µs | 499 µs | 3.8 ms | 96 ms | 1176/s |
| wasm, epoch only | 426 µs | 456 µs | 3.2 ms | 97 ms | 1221/s |
| rquickjs, fresh runtime | 998 µs | 1022 µs | 2.4 ms | — | 830/s |
| GraalVM, warm (5 warm-ups per case, 519 cases) | 491 µs | 1139 µs | 5.0 ms | 196 ms | — |

- Six threads ran 4,568 invocations/s on the corpus mix.
- The corpus p99 and max are script work, for example a one-million-iteration loop. They are
  not start-up cost.
- GraalVM's first call per script, as recorded by the oracle, is 2 ms p50 and 60 ms p99.

**Memory.**

- **Snapshot and linear memory.** The pre-initialized linear memory is 1.44 MB. Peak linear
  memory is 1.5 MB p50 and 3.4 MB max across the non-limit corpus.
- **Resident memory per live instance.** Measured as the RSS slope at 1/8/32/60 concurrent
  threads (`results/memory.log`):
  - about **0.39–0.46 MiB** with madvise reset: copy-on-write, so only dirtied pages are private;
  - about **1.5 MiB per warm slot** with `keep_resident`. That buys the 130–150 µs above. Size
    `max_unused_warm_slots` to match.
- **Process baseline.** About 160–190 MB, mostly from compiling the 1.37 MB module with
  Cranelift (343–404 ms at start).
- **Precompiled modules** (`Module::deserialize`) are `unsafe`, so the forbid rule rules them out
  here. Production should use wasmtime's safe compilation cache (`Config::cache`), or a single
  audited crate that is allowed `unsafe` for that one call.

## 8. rquickjs comparison

| | wasmtime + javy | rquickjs |
|---|---|---|
| Corpus | 452 match / 20 / 3 / 58 | 457 / 20 / 2 / 54 |
| Gains over Wasm | — | `v` flag, `WeakRef`, `SharedArrayBuffer`; catchable stack overflow (depth ~1250); promise jobs drained before the result is converted, as today |
| Losses | — | OOM is catchable (`catch-oom-and-continue` survives). A per-runtime custom allocator would need `unsafe impl Allocator`. |
| Time zone | always UTC (WASI) | **the process TZ**. Without `TZ=UTC` it diverged on 9 more Date cases. |
| Cold start p50 / p99 | 0.26–0.62 / 0.28–0.79 ms | 0.97–1.06 / 1.03–1.61 ms. Building a fresh runtime and evaluating `core.js` from source is 0.8 ms of that; a bytecode cache would help. |
| Isolation | separate linear memory, no ambient capabilities, traps cannot corrupt the host | same address space as the worker. A QuickJS memory-safety bug is a host bug. |

The fallback is viable: both pass the 5 ms criterion with room to spare. Wasm is the better
primary for three reasons: isolation, memory caps that cannot be caught, and fuel determinism.

## 9. Reference findings

Handle the first one as a security item; never auto-merge it.

1. **No per-script memory limit today.** `SandboxPolicy.CONSTRAINED` sets no heap limit. A
   script that allocates without bound fills the worker's **shared** JVM heap: the oracle's
   1 GiB heap filled in 5–6 s. Other requests in the same JVM can fail while that happens. Kelta
   Next's per-instance cap closes it.
2. **Script caching uses a TTL instead of a broadcast.** `RecordScriptHook` caches active scripts
   with a 60 s TTL instead of a broadcast. Kelta Next's rule 3 requires a `ConfigChanged` refresh.
3. **Docs and tests show scripts that cannot work.** The controller-test examples (`return {}`)
   and the spec-7 `kelta.validationError` helper do not work on the real executor (§3).
4. **A flow script gets the whole flow state as `record`.** `TaskStateExecutor` passes the
   post-`InputPath` state as `data`, and `InvokeScriptActionHandler` binds it as `record`. On
   GraalVM it is a lazy proxy and costs nothing. In a sandbox that copies bindings it is the
   biggest binding: 4.3–14.7 MB on the two heavy prod scripts, read by no prod script (§11.3).
5. **The heaviest prod script needs about 190 MiB in a copying sandbox.** Today its state is
   already on the shared JVM heap and the proxies copy nothing, so no cap applies to it. A
   per-instance cap must be sized for it (§11.5).

## 10. What the prod-script half checked

1. **Extract every script body.** Done (§11.1, §11.2).
   - `record_script.script_source` (hooks): 0 rows. The column is `script_source`, not `source`.
   - `script.source_code` (HTTP, scheduled, flow by id): 0 rows. No scheduled job has type
     SCRIPT, and no flow step uses `scriptId`.
   - Inline `scriptSource`: 47 `INVOKE_SCRIPT` steps in 11 flows of 2 tenants, with 10 distinct
     sources.

   All 10 are in a corpus of 296 cases with real binding shapes. Each case ran on the oracle and
   on both back ends. Tenant data stays in gitignored `prod/`.
2. **`Intl` and locale use: none.** No prod script contains `Intl`, any `toLocale` call (with or
   without a locale or options), `toLocaleUpperCase`, `localeCompare` or `.sort(`. The §5 `Intl`
   gap blocks no prod script.
3. **Typed values: none reach a prod script.**
   - All 10 scripts read only `input`. No script reads `record`, `previousRecord` or `context`.
   - `TaskStateExecutor` writes the resolved `inputPayload` as JSON, and
     `InvokeScriptActionHandler` parses it back. So `input` holds only JSON types, never a JDBC
     object, and no prod script can depend on `NaN` or `[object Object]`.
   - The one DATETIME value a script reads (an `updatedAt`) arrives as an ISO-8601 string with
     nanoseconds. The script cuts it with `slice`. No `date_paths` entry is needed.
   - Hooks bind typed values, but the clone has no hook.
4. **Proxy assumptions: none.**
   - No `Object.keys`, `for…in` or `JSON.stringify` on any binding.
   - No script writes to a binding. All 12 `push` calls target arrays the script created.
   - Scripts call `Array.isArray` (15 times) and `slice` on binding arrays. GraalJS supports both
     on host arrays, and the production-recorded results confirm it (§11.3).
5. **Error-text reliance: none.**
   - No prod script failed in the retention window: 417 script runs, and no script error in any
     of the 27,466 retained executions.
   - 22 of the 47 steps have a `Catch` on `States.ALL`. None reads the caught `Cause`, and no
     Choice state tests an error field.
   - With no hook, no script message reaches a user.
6. **Recursion and limits.**
   - No recursion: no script function calls itself. No script has `try`, so none catches a stack
     overflow.
   - The largest `timeoutSeconds` is 300 (one script). The others are 60 (two scripts), 30 (one),
     10 (three) and 5 (three). The slowest call measured is 1.7 s in Wasm, against a 60 s timeout.
   - Peak memory: 8 of 10 scripts stay under 15 MiB. S04 peaks at 126–190 MiB and S05 at
     59–89 MiB (§11.3). At the 64 MiB cap, 11 of their 12 cases fail.
     **Size the cap per consumer, or pass less data (§11.5).**
7. **Environment: UTC and en-US, as the oracle assumed.**
   - The deployed `emf-worker:main-f10ce99` is the JVM image from `kelta-worker/Dockerfile.jvm`
     (`eclipse-temurin:25-jre-alpine`, JDK 25.0.5). CI rejects any other worker Dockerfile.
   - In the image, `TZ` is unset and the clock reads UTC. `LANG` and `LC_ALL` are `en_US.UTF-8`.
     This was read from the image with the entrypoint replaced by a shell; the worker never ran.
   - The deployment and its config map set no TZ, no locale and no `JAVA_TOOL_OPTIONS`.
     `JAVA_OPTS` holds GC and heap flags only.
   - No prod script uses `Date.parse`, `new Date(...)` or any `Date` method except `Date.now()`.
     Two scripts build UTC strings from `Date.now()` with integer arithmetic. One cuts an ISO
     string. The time zone cannot change any prod result.
8. **Promise and async: none.** No `async`, `await`, `Promise` or `.then(` in any prod script.
   The promise-job gap (§5) affects no prod script, and the custom javy plugin is not needed for
   parity.

## 11. Production half (prod clone, 2026-11-01)

### 11.1 Method

- **Clone.** A physical restore of production's backup. Its latest flow execution started
  2026-11-01 02:25 UTC. Queried with a read-only role. Nothing in the cluster was changed.
- **Reference.** Production runs `f10ce99`. From `ef88109` to `f10ce99`:
  - unchanged: `GraalVmScriptExecutor`, the `ScriptExecutor` SPI, `InvokeScriptActionHandler`,
    `StateDataResolver`, `RecordScriptHook`, `ScriptExecutionController`, the GraalVM pin (25.0.5);
  - `TaskStateExecutor` gained awaited-task resume. How it builds a script step's `data` and
    `inputPayload` is unchanged;
  - `ScheduledJobExecutorService` changed only how a pod claims a due job.

  The prod-half oracle is compiled from `f10ce99`.
- **Bindings.** Each case gets what `f10ce99` builds for an inline `INVOKE_SCRIPT` step:
  - `input`: `Parameters.inputPayload` resolved against the flow state like
    `StateDataResolver.resolveDeep`. A whole-string `${path}` gives the raw value; a missing value
    gives `""`. The result goes through JSON and back, as in production.
  - `record`: the whole flow state at the step.
  - `previousRecord`: `{}`, because `TaskStateExecutor` never sets it.
  - `context`: placeholders. No script reads it.
- **Inputs, by provenance.**

  | Provenance | Cases | Source |
  |---|---:|---|
  | real | 169 | Flow state production kept: untruncated step logs; the state of executions that failed later in the flow (it keeps the merged catalog, up to 5.5 MB, and the last snapshot, up to 1.0 MB); every retained config record; the exact SQL query one flow runs, on the clone (10,000 rows). |
  | rebuilt | 127 | Payloads production did not keep, rebuilt from real data: page 1 of a paged API response, from the merged catalog (pages 2 and up are real step logs); record-change events, from real rows; API detail responses, from records an earlier run enriched. |

- **Clock.** 81 cases of the clock script freeze `Date.now()` at the epoch production recorded,
  so the oracle can be checked against production's result. Two cases run the live clock; they
  compare with the clock values masked (`mask` in the corpus format).
- **Runs.** The oracle (GraalVM 25.0.5, JVM) and both back ends, exactly like the synthetic
  corpus, at a 64 MiB cap and again at 512 MiB.

### 11.2 Script inventory

| Source kind | Rows in the clone | In the corpus |
|---|---|---|
| `record_script.script_source` (hooks) | 0 | — |
| `script.source_code` (HTTP, scheduled, flow by id) | 0 | — |
| `scriptId` in flows; scheduled jobs of type SCRIPT; `flow_version` rows with a script | 0 | — |
| inline `scriptSource` in `flow.definition` | 47 steps, 11 flows (9 active), 2 tenants, 10 distinct sources | 10 sources, 296 cases |

| Script | What it does | Size | Flows | Cases | Timeout |
|---|---|---|---|---|---:|
| S01 | ISO-8601 UTC string from `Date.now()`, by integer arithmetic; no input | 24 lines | tenant A, 7 | 82 real | 5 s |
| S02 | URL from a config record (one regex `replace`) | 8 lines | A, 7 | 66 real | 5 s |
| S03 | page-URL list from a response's paging data | 15 lines | A, 7 | 6 rebuilt | 5 s |
| S04 | merge of paged API responses into one list | 31 lines | A, 7 | 6 rebuilt | 60 s |
| S05 | diff of a catalog against the last snapshot (one regex `test`) | 126 lines | A, 7 | 6 real | 300 s |
| S06 | counter over a Map-state result | 8 lines | A, 7 | 13 real | 60 s |
| S07 | tax and due-date arithmetic | 1 line, 1.1 KB | tenant B, 2 | 22 rebuilt | 10 s |
| S08 | stock-level fold | 1 line | B, 1 | 33 rebuilt | 10 s |
| S09 | mapper for an API detail response | 68 lines | A, 1 (inactive) | 60 rebuilt | 10 s |
| S10 | work list from SQL rows, stamped with `Date.now()` | 42 lines | A, 1 (inactive) | 2 real | 30 s |

- Tenant A has 8 flows. 7 of them (6 active and scheduled, 1 inactive) run S01–S06; the 8th
  (inactive) runs S09 and S10. Tenant B has 3 active record-triggered flows.
- In the 7-day retention window (2026-10-25 to 2026-11-01), tenant A's six scheduled flows ran
  81 times and ran 417 script steps. Every script step succeeded. 21 of the 81 runs failed at a
  later, non-script step; their retained state gives the heavy scripts' real inputs.
- Tenant B's flows and the 2 inactive flows have no retained run. S07–S09 get inputs rebuilt
  from real rows. S10 gets the real result of its SQL query on the clone.
- All 10 sources are ES5: `var`, function expressions (8 are one IIFE), `Array.isArray`, `Number`,
  `String`, `parseInt`, `Math.*`, string methods and 2 regex literals. None uses arrow functions,
  `let`/`const`, template literals, classes, `try`/`throw`, `Object.keys`, `for…in`, JSON, `Date`
  objects or `Date.parse`. 2 call `Date.now()`. Total 14.8 KB of source.

### 11.3 Results

| Verdict | wasmtime + javy, 64 MiB | wasmtime + javy, 512 MiB | rquickjs, 64 MiB | rquickjs, 512 MiB |
|---|---:|---:|---:|---:|
| match | 285 | **296** | 285 | **296** |
| error-text / error-message | 0 | 0 | 0 | 0 |
| divergence | 11 | 0 | 11 | 0 |

- **All 11 divergences at 64 MiB are the memory cap.** They are all 6 cases of S04 and 5 of
  the 6 cases of S05. GraalVM has no per-script cap (§9) and returns the value. The sixth S05
  case peaks at 58.8 MiB and passes.
- **rquickjs words 5 of them wrongly.** It reports the S05 cases as `Execution error: Null"null"`:
  the OOM hits while the result is converted. A fallback would need that fixed.
- **No value or wording differs.** No prod case fails on GraalVM, so the error-wording class of
  §5 never occurs.
- **The oracle matches production.** Production kept its GraalVM result for 232 cases. The
  oracle returns exactly that result for all 232:
  - S01 81, S02 66, S06 13: real inputs, real results;
  - S04 6: the merged catalog of 6,688–10,000 items, from 334–499 real page logs;
  - S03 6: the page-URL list, against the URLs the real page fetches used;
  - S09 60: the fields an earlier run stored. Its input was rebuilt from those fields, so this
    checks the rebuild more than GraalVM.

  So the JVM oracle behaves like the production worker, and the rebuilt inputs are faithful.

**Memory and time on the heavy scripts** (512 MiB cap, one call each):

| Script | Bindings (of which `input`) | Peak linear memory | Peak with `record` = `{}` | Wasm | Wasm, `record` = `{}` | rquickjs | GraalVM oracle, first call | Production GraalVM |
|---|---|---|---|---|---|---|---|---|
| S04 | 18.8–28.3 MB (9.0–13.6 MB) | 126–190 MiB | 62–92 MiB | 0.99–1.68 s | 0.70–1.14 s | 0.37–0.67 s | 0.93–1.03 s | executor 0.38 s p50, 1.00 s max; step 0.75 s p50, 1.33 s p99 |
| S05 | 8.6–13.0 MB (4.3–6.5 MB) | 59–89 MiB | 30–45 MiB | 0.51–0.90 s | 0.36–0.66 s | 0.20–0.35 s | 1.13–1.28 s | executor 0.45 s p50, 1.18 s p99 |
| S10 | 1.3 MB (0.6 MB) | 15 MiB | — | 0.37 s | — | 0.13 s | 0.18–0.85 s | no run |
| S03 | 0.7–1.1 MB (22–25 KB) | 6–9 MiB | — | 40–66 ms | — | 17–30 ms | 85–107 ms | step 0.19 s p50 |
| S02 | 2 KB–1.0 MB (1 KB) | 1.4–9.0 MiB | — | ≤ 55 ms | — | ≤ 24 ms | 5 ms p50 | see §11.4 |
| S01, S06–S09 | ≤ 44 KB (≤ 5 KB) | 1.4–1.8 MiB | — | ≤ 3 ms | — | ≤ 1 ms | 4–8 ms p50 | see §11.4 |

- **Peak memory is about 7× the bindings' JSON.** Half of it is `record`, the whole flow state,
  which no prod script reads (§9.4). S04's `input` also carries every API page twice: as the raw
  response body and as the parsed response.
- The oracle's first call in each JVM includes engine start-up (up to 0.6 s). Its p50 is the
  fairer number for the small scripts.
- **Wasm spends about 50 ms per MB of bindings.** About 9 ms per MB is the host writing the JSON;
  the rest is javy decoding and `JSON.parse` in the guest. rquickjs needs about 25 ms per MB.
  GraalVM's proxies read lazily and pay almost nothing for unread data.
- **Every heavy call is far inside its timeout.** The worst is 1.7 s of 60 s.

### 11.4 Cold start on the real scripts

`coldstart-corpus 500`: every case 500 times after 3 warm-ups (cases over 1 MiB: 5 times).
32-core shared machine, load average 4–7. `instantiate` includes writing the request JSON.

| Request size | Cases | Calls | Wasm default (pool, madvise, fuel+epoch) p50 / p99 / max | Wasm, warm slots, epoch only p50 / p99 / max | Instantiate p50 / p99 | rquickjs p50 / p99 |
|---|---:|---:|---|---|---|---|
| ≤ 64 KiB | 270 | 135,000 | 0.68 / **1.96** / 7.6 ms | 0.46 / **1.37** / 2.5 ms | 28 / 209 µs | 1.11 / 1.65 ms |
| 64 KiB – 1 MiB | 9 | 4,500 | 54 / 76 / 130 ms | 44 / 53 / 57 ms | 11.1 / 28.3 ms | 25 / 30 ms |
| > 1 MiB | 17 | 85 | 0.79 / 1.68 / 1.71 s | 0.63 / 1.86 / 1.98 s | 84 / 135 ms | 0.32 / 0.68 s |

- **Against the 5 ms criterion: PASS.** Every case with a KB-size request has p99 under 5 ms.
  The worst single case is 3.4 ms p99 in the default pool and 1.5 ms with warm slots.
- In the two larger rows, `instantiate` is mostly writing the request into the instance. An
  empty instance starts in tens of µs (first row). The rest of the time is the binding transfer
  of §11.3.
- The 64 KiB – 1 MiB row is 9 cases of S02 and S03 whose flow state holds a 1 MB snapshot. With
  `record` not copied they would fall in the first row.

Per script, default pool (p50 / p99), next to production's GraalVM (the executor's own
`executionTimeMs`, kept in the flow state):

| Script | Wasm p50 / p99 | Production GraalVM p50 / p99 (runs) |
|---|---|---|
| S01 | 0.68 / 0.72 ms | 83 / 2,005 ms (81) |
| S02 | 0.67 / 55 ms | 44 / 312 ms (78) |
| S03 | 56 / 68 ms | step time 189 / 415 ms (77) |
| S04 | 1.58 / 1.71 s | 383 / 1,001 ms (17); step time 750 / 1,327 ms (77) |
| S05 | 0.79 / 0.99 s | 454 / 1,182 ms (60) |
| S06 | 0.76 / 2.0 ms | 12 / 302 ms (44) |
| S07 | 0.84 / 1.2 ms | no run |
| S08 | 0.60 / 0.87 ms | no run |
| S09 | 1.42 / 2.36 ms | no run |
| S10 | 384 / 401 ms | no run |

- Production's p99 for its smallest scripts is 0.3–2.0 s. That is GraalVM creating a context on
  a cold path, not script work. Wasm removes it.
- Wasm is slower than production only on S04 (2–4× at p50). It is the one script with tens of
  MB of bindings. S05 is slower at p50 and faster at p99.
- All 417 production script steps: 230 ms p50, 1,377 ms p99, 2,200 ms max.

### 11.5 What this means for Kelta Next

1. **Memory cap per consumer.** At today's binding contract, flows need at least 256 MiB
   (190 MiB seen). Without `record`, 128 MiB fits (92 MiB seen). Hooks and HTTP scripts can keep
   64 MiB. A per-tenant or per-script override is cheap: the pool's slot size is the largest cap.
2. **Do not copy the flow state into `record`.** Pass `input` and `context`. If `record` stays in
   the contract, pass the trigger record, or make it lazy through host calls. That halves peak
   memory on the heavy scripts and cuts their time by about 30%. No prod script reads it.
3. **Binding transfer is the cost to optimise.** At about 50 ms per MB it dominates every large
   call. Options: copy less (item 2); read the request in one step, not in 16 KiB chunks and a copy;
   a faster JSON path in a custom plugin. Instantiation needs no work.
4. **No `Intl` and no promise-job work is needed for prod parity.** Keep both on the plugin list
   for future tenant scripts.
5. **Stay on wasmtime + javy.** rquickjs is 2.5× faster on multi-MB bindings, but it shares the
   worker's address space, lets a script catch an OOM, and garbles one OOM path (§11.3). The
   speed gap is the transfer cost of item 3, not the engine.
