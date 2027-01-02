# P4.11 — The wasm runtime: `core-wasm`, the WIT world `kn:extension`, module write hooks and validators

> **Status:** ✅ Built (2026-11-13). The contracts (kn-protocol#191, #205, #206), the sandbox and
> the bindings (kn-core#230, #243), the guest SDKs, the stubs and the JavaScript engine
> (kn-sdk-rust#83, released v0.34.0, and #87; kn-sdk-web#79). What the build decided and what it left is in
> §10. The black-box cases run once a kn-core release with #243 is pinned in `kn`.
> 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-11).
> Security slice. Reviewed by the reviewer bot on 2026-11-11 (kn-dev#508 comment 6807385650: 4
> blockers, 15 major, 5 minor); every finding is accepted and answered in this revision (§9). The
> code PRs touch security paths (→ Security paths).
> **Repos:** kn-core (crate `core-wasm`: the engine, the instance pool, the limits, the component
> check, the host functions' sandbox side; `kn-core/src/extensions/`: the bindings, the pipeline
> stages, the record reads; the settings), kn-protocol (the WIT package `kn:extension@1.0.0`, its
> JSON mapping and its check vectors; the manifest changes of → Capabilities), kn-sdk-rust (the Rust
> guest crate `kn-extension`, the JavaScript engine component `kn-js-engine`, the wasm stub),
> kn-sdk-web (`@kn/extension`, the JavaScript guest SDK), kn-dev (`kn` wiring, the wasm fixtures and
> `acceptance/modules/tests/wasm-runtime.spec.ts`) · **Extractor session:** the p4/11 extractor
> session, 2026-11-11 · **Implementer session:** the p4/11 implementer session, 2026-11-12 and 2026-11-13
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `GVM` =
`kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/spi/graalvm/GraalVmScriptExecutor.java`.
"Spec p1/NN", "p2/NN", "p3/NN" are earlier slices; their terms (`TenantTx`, `PlatformTx`,
`ConfigChanged`, write pipeline and its stages, `Actor`, `PlatformWriter`, `ReadScope`, package,
provenance, setting scopes `P T N`, `at-most-inherited`) are used as defined there. "Slice 01" to
"slice 15" are the Phase 4 slices of [`README.md`](README.md); their terms (manifest, module
version, install, service principal, consent, install plan) are used as the README defines them.
Spike c is [`spikes/c-wasm-scripts/RESULT.md`](https://github.com/kelta-io/kn-dev/blob/50de55f98e807901284f59a1371b0b34274abd72/spikes/c-wasm-scripts/RESULT.md).

## 1. Scope

Inventory row: `core.modules.invocation`, its hooks half: a module's synchronous write hooks and
validators. Slice 04 does the row's calls half (actions, schedules, settings per call). No other row
is in scope. No module uses wasm today (README → What production uses), and tenant scripts build on
this runtime right after Phase 4 (spec p3 → Decisions, Q2). They are spec
[p8/42](../p8/42-flow-script-step.md): the flow tool `script.run`.

This slice builds the one sandbox in core (README design call 10) and its first consumers:

- **`core-wasm`**, a kn-core crate on wasmtime. Every call gets fuel, a memory cap, an epoch
  deadline and a fresh instance from a pre-initialized pool. The host offers no ambient network and
  no file system. It offers only the functions the capability declared.
- **The WIT package `kn:extension@1.0.0`** in kn-protocol: the world `write` (hooks and validators)
  and the internal world `js-engine`.
- **`runtime: wasm` hooks and validators**, pinned by `sha256`, running inside the write's
  transaction. A sync hook never runs over HTTP (design call 6).
- **Two guest SDKs.** Rust: the `kn-extension` crate on `wit-bindgen`. JavaScript: `@kn/extension`,
  whose bundles run on kn's own engine component, built on QuickJS.
- **The wasm stub.** One stub component and one stub bundle exercise every verdict and host
  function. The stub module's wasm-only version `conformance-stub-wasm` (slice 10's
  `kn-module-stub`, spec p4/10 C34) carries them, and the black-box cases install it.

Dependencies. The runtime and its native tests need two things from slice 01 (spec p4/01, kn-dev
PR #507): the manifest's capability shape (its C3, C6 and Annex A) and its version-file call for the
stored component bytes (its C15). The bindings need slice 02's service principal per install,
slice 03's install apply and slice 04's resolved module settings. **Every black-box case needs slices
01, 02 and 03**: the cases fetch the stub module's version by URL and install it, so they also need
the stub module served in the stack (slice 15 adds it to the gate stacks; the suite's fixture server comes from slice 01's
scaffold).

Out of scope: `runtime: wasm` on actions, jobs, subscriptions and port operations, which slice 01's
schema refuses (`INVALID_MANIFEST`) until a world defines them (spec p4/01 C3), and wasm field types,
which the v2 manifest does not have (spec p4/01 §4). The scripts slice after Phase 4 adds the
`script` tool on this runtime. A module field type adds its world when its first module needs one
(README → Not in Phase 4).

### Terms

- **Capability**: one `hooks[]` or `validators[]` entry of a manifest with `runtime: wasm`.
- **Code**: what a capability runs. Either a **component** (a WebAssembly component implementing
  `kn:extension/write@1.0.0`) or a **bundle** (one JavaScript ES module, run on the engine).
- **Engine**: `kn-js-engine`, kn's own component that runs bundles. kn-core vendors it, pinned by
  its `sha256`.
- **Binding**: one capability of one enabled install, bound to one collection of the tenant.
- **Call**: one run of one capability for one record write, in one fresh instance.

### The sandbox (`core-wasm`)

`core-wasm` knows nothing of records, tenants or HTTP. It compiles and checks code, links the host
interfaces it is given, and runs one call under limits. kn-core's `extensions` module (→ Where calls
run) supplies the records and the host functions. The crate is `unsafe_code = "forbid"` like every
kn-core crate. It uses only wasmtime's safe API: `Component::new`, `Linker`, `InstancePre` and
`Store`. It never uses `Component::deserialize`, which is `unsafe` (spike c §7).

- **One `Engine` per process**, built in `main()` from the bootstrap config:
  - The component model is on, with async support.
  - `consume_fuel` and `epoch_interruption` are on.
  - `memory_init_cow` is on.
  - NaN canonicalization is on, so every replica's CPU computes the same verdict.
  - Relaxed SIMD is deterministic.
  - wasmtime's Spectre mitigations keep their defaults.
  - `parallel_compilation` is off: one compile uses one thread (→ Compilation).
  - `async_stack_zeroing` is on: a reused fiber stack holds nothing of the last call.
  - Every proposal the guest SDKs do not need is off: threads, shared memory, `memory64`, GC,
    exception handling, stack switching, wide arithmetic, custom page sizes.
  - The engine config's fingerprint is part of every compiled-cache key.
- **The pooling allocator is the instance pool.**
  - It has `KN_WASM_POOL_SLOTS` slots (bootstrap; → Limits).
  - Each slot holds one component instance. A slot has at most one linear memory of at most
    512 MiB (the hard cap), plus the tables and core instances the SDKs' outputs need.
  - Those per-component maxima are engine constants, and so is the table size (100 000 elements).
    The implementer records them in the crate docs. A component past them is refused at fetch and
    plan (`WASM_COMPONENT_INVALID`), and the `ResourceLimiter` refuses table growth past the cap.
  - When a call ends, its slot's memory is reset to the code's initial image (copy-on-write,
    `madvise` reset; spike c §7). No page of one call is ever visible to the next, whatever tenant
    makes it.
- **Pre-initialized instances.**
  - Code is compiled once per process and linked once into an `InstancePre`.
  - Each call is a new `Store` plus an instantiation from the pool. Spike c measured 13–28 µs p50
    and 21–209 µs p99 for that step.
  - The guest's own start-up runs at build time: javy's wizer step for the engine, and optionally
    `wasmtime-wizer` for a Rust component. So a call starts from an initialized heap.
  - Nothing survives a call: not the store, not the instance, not the memory.
- **One call.** `core_wasm::Call::run(code, entry, input, limits, host)`:
  1. It waits, at most `wasm.slot-wait-ms`, for a pool slot, a slot of the tenant's share
     (`wasm.max-concurrent-per-tenant`) and the call's whole fuel in the tenant's fuel bucket
     (`wasm.fuel-per-second-per-tenant`, a token bucket per process; unused fuel is returned when
     the call ends). Past the wait it is `busy`.
  2. It sets the store's fuel, a `ResourceLimiter` and the epoch deadline. The limiter enforces the
     call's memory cap (past it: `memory`, `422`), and counts every store's memory against the
     process's guest-memory budget (`KN_WASM_MEMORY_MIB`) and the tenant's share of it
     (`wasm.max-memory-mib-per-tenant`) through one shared counter (past either: `busy`, `503`).
  3. It instantiates, calls `entry` with `input`, and reads the result.
  4. It reports the outcome (→ What the client sees), the fuel used, the peak memory and the duration.
- **Guests run on their own threads.** Calls run on a dedicated tokio runtime of `KN_WASM_THREADS`
  worker threads (bootstrap), never on the runtime that serves requests, the outbox and NATS.
  - A running guest yields its worker at every epoch tick (10 ms, an engine constant: the deadline's
    resolution) and traps when its deadline passes.
  - One dedicated OS thread advances the epoch, never a tokio task.
  - A host read does not run on the guest runtime. The guest's future sends it to the write's own
    task, which runs it on the write's transaction and answers (→ Where calls run).
  - So guests share only their own threads: a looping guest delays the other guests by at most one
    tick each, and never delays a request, outbox or NATS task. The tenant fuel bucket bounds one
    tenant's share of those threads.
- **Stack.** The wasm stack is 1 MiB (`max_wasm_stack`, an engine constant), with a 2 MiB async
  stack. Spike c measured about 800–1600 JavaScript frames at this size. An overflow is a trap
  reported as `stack`.

### The WIT world `kn:extension@1.0.0`

The contract is kn-protocol's `wit/kn-extension/*.wit` (rule 9). This is its text; comments there
carry the details below.

```wit
package kn:extension@1.0.0;

/// Types of the write path.
interface types {
    /// A JSON text (RFC 8259, I-JSON). A record is its JSON:API `attributes` object, in the
    /// wire form the API answers, plus `id`.
    type json = string;

    enum operation { create, update, delete }

    /// An approval's outcome carries the acting user (`user` or `platform-admin`).
    enum caller-kind { user, service, platform-admin, guest }

    record caller {
        kind: caller-kind,
        /// The user id (a UUID); none for `guest`.
        user-id: option<string>,
    }

    /// One record write, as one capability sees it.
    record write {
        /// The capability's `key` in the manifest: one component may serve several.
        capability: string,
        tenant-id: string,
        collection: string,
        operation: operation,
        /// None on create.
        record-id: option<string>,
        /// The stored record (update, delete). None on create.
        before: option<json>,
        /// The record as it will be stored (create, update). None on delete.
        after: option<json>,
        /// The fields this write sets or changes, sorted. Empty on delete.
        changed: list<string>,
        caller: caller,
        /// `API`, `WORKFLOW` or `APPROVAL`: the values of kn-core's `ChangeSource` (spec p2/30
        /// history) whose writes run bindings (→ Who runs them). Generated from that enum.
        change-source: string,
        /// The caller's locale (BCP 47), for messages.
        locale: string,
        /// The write's instant, RFC 3339 UTC with microseconds: what the clocks read, and what
        /// stage 9 stamps (→ Determinism).
        now: string,
        /// The install's resolved module settings (spec p1/04 C21), a JSON object.
        settings: json,
    }

    /// One reason a capability refuses a write.
    record problem {
        /// A field of the collection; none for the record as a whole.
        field: option<string>,
        /// The module's own code, `^[A-Z][A-Z0-9_]{0,62}$`.
        code: option<string>,
        /// Shown to the user: 1 to 1000 characters.
        message: string,
    }

    variant save-verdict {
        allow,
        /// Allow, and set these fields: a JSON object of field name to value.
        change(json),
        reject(list<problem>),
        conflict(problem),
    }

    variant delete-verdict {
        allow,
        reject(list<problem>),
        conflict(problem),
    }
}

/// Log lines for the platform operator.
interface log {
    enum level { debug, info, warn, error }
    /// One line. The platform caps lines and bytes per call and drops the rest.
    write: func(level: level, message: string);
}

/// Record reads as the install's service principal, inside the write's transaction.
interface records {
    use types.{json};

    variant read-error {
        /// The calling capability's `reads` does not name this collection.
        not-declared,
        /// The install's principal may not read this collection.
        forbidden,
        /// The call's read limits are spent.
        limit-exceeded,
        /// The filter does not parse; the text says why.
        invalid-filter(string),
        /// The read could not run now.
        unavailable,
    }

    /// One record by id; none when it does not exist or the principal cannot see it.
    get: func(collection: string, id: string) -> result<option<json>, read-error>;

    /// Up to `limit` records matching `filter`, in id order. `filter` is the list grammar's
    /// `filter[…]` query parameters (spec p1/08), URL-encoded and `&`-joined; empty matches all.
    find: func(collection: string, filter: string, limit: u32) -> result<list<json>, read-error>;
}

/// Before-save and before-delete hooks.
interface hooks {
    use types.{write, save-verdict, delete-verdict};
    before-save: func(write: write) -> save-verdict;
    before-delete: func(write: write) -> delete-verdict;
}

/// Validators: problems with the record to be stored.
interface validators {
    use types.{write, problem};
    validate: func(write: write) -> list<problem>;
}

/// A module's write-path code.
world write {
    import log;
    import records;
    export hooks;
    export validators;
}

/// kn's JavaScript engine (kn-sdk-rust `kn-js-engine`), not for modules.
interface javascript {
    use types.{write, problem, save-verdict, delete-verdict};

    variant js-error {
        /// Not one self-contained ES module, or a syntax error; the text says where.
        syntax(string),
        /// The bundle threw; the text is the error's name and message.
        exception(string),
        /// The bundle returned a value that is no verdict; the text says why.
        invalid-result(string),
    }

    record compiled {
        bytecode: list<u8>,
        /// Which of `beforeSave`, `beforeDelete`, `validate` the bundle exports.
        exports: list<string>,
    }

    compile: func(source: string) -> result<compiled, js-error>;
    before-save: func(code: list<u8>, write: write) -> result<save-verdict, js-error>;
    before-delete: func(code: list<u8>, write: write) -> result<delete-verdict, js-error>;
    validate: func(code: list<u8>, write: write) -> result<list<problem>, js-error>;
}

world js-engine {
    import log;
    import records;
    export javascript;
}
```

- **One world for modules.** A component implements both `hooks` and `validators`. The SDKs
  default an export the author does not write: `allow`, or no problems. So the host checks one
  shape, and a capability's `wasm` entry names only its component: the kind and the write's event
  pick the function (→ Capabilities).
- **Records are JSON, not WIT records.** A collection's fields are tenant metadata, so no static
  WIT type can describe them. A record is the JSON:API `attributes` object the API would answer,
  plus `id`. Its values are in wire form: numbers, dates as `YYYY-MM-DD`, date-times as RFC 3339,
  references as id strings.
- **Versioning.** `1.0.0` is the first version.
  - A minor version only adds: optional record fields, variant cases a guest may ignore, or new
    interfaces.
  - A component built against `1.x` runs on every `1.y` with `y ≥ x`.
  - A major version is a new world. The platform keeps running the old one for at least one phase.
  - The manifest's `world` names the version. A version the platform does not offer is refused at
    install (`WASM_WORLD_UNSUPPORTED`).

### JavaScript

A JavaScript capability is a **bundle**, not a component. The platform runs it on the engine
(design call D2).

- **The engine** is kn-sdk-rust's `kn-js-engine`.
  - It is a Rust component implementing `kn:extension/js-engine@1.0.0`, on QuickJS through
    `rquickjs`. Spike c chose QuickJS through javy; RUSTSEC-2026-0709 ended that (N21).
  - It is pre-initialized with wizer, so the QuickJS runtime is in its snapshot.
  - kn-core vendors the built engine at `crates/core-wasm/engine/kn-js-engine.wasm`, with its
    `sha256` and the kn-sdk-rust tag that built it.
  - At startup, `core-wasm` checks the vendored engine's digest. A mismatch refuses to start (`78`).
  - **Provenance.** kn-sdk-rust's `crates/kn-js-engine/BUILD.md` pins every build input: the Rust
    toolchain, wasi-sdk (for QuickJS's C), wizer, the preview1 adapter and the engine's crates. kn-core's
    CI rebuilds the engine from the named tag with those inputs and fails unless the `sha256`
    matches the vendored file, so a swapped binary cannot pass review as a binary diff.
    `crates/core-wasm/engine/` has CODEOWNERS. `cargo deny` covers the engine's dependency graph in
    kn-sdk-rust, and the runbook tracks QuickJS and rquickjs advisories with wasmtime's.
- **A bundle** is one UTF-8 ES module with no `import`. It exports one or more of `beforeSave`,
  `beforeDelete` and `validate`.
  - Its manifest entry pins its bytes by `sha256` like a component's (→ Capabilities).
  - `compile` runs in a sandboxed engine call on the compile pool (→ Compilation), under its own
    limits: `wasm.compile.fuel`, the memory hard cap and `wasm.compile.max-bytecode-bytes`. It yields
    QuickJS bytecode and the export list. The fetch's and the plan's `check` run it, and each process
    runs it once per bundle digest for the cache. A `syntax` error, or a compile past its limits, is
    `WASM_COMPONENT_INVALID`.
  - The bytecode is held only in the compiled cache, keyed by (bundle digest, engine digest). It is
    never stored or shared (→ Compilation).
  - Each call copies the bytecode into a fresh engine instance. It counts toward the call's memory,
    not toward `wasm.write.max-input-bytes`.
- **The JavaScript binding of the world** (kn-protocol `wit/README.md` → JavaScript):
  - A call passes the `write` record as a plain object with camelCase keys. `before`, `after` and
    `settings` are parsed objects.
  - `beforeSave` returns one of:
    - `undefined` or `{allow: true}`;
    - `{change: {...}}`;
    - `{reject: [{field?, code?, message}]}`;
    - `{conflict: {field?, code?, message}}`.
  - `beforeDelete` returns the same, without `change`. `validate` returns an array of problems.
  - A missing export answers `allow` or `[]`.
  - Any other value is `invalid-result`. A thrown value is `exception`.
- **Engine outcomes.** The engine sets no QuickJS memory limit: the `ResourceLimiter` is the only
  memory cap.

  | Engine outcome | Answer |
  |---|---|
  | `syntax` (at compile) | `WASM_COMPONENT_INVALID` at fetch or plan |
  | `exception`: an uncaught throw | `422 MODULE_FAILED` `trap` |
  | QuickJS out of memory, or a memory trap | `422 MODULE_FAILED` `memory` |
  | QuickJS `InternalError: stack overflow`, or a trap in the shadow stack | `422 MODULE_FAILED` `stack` |
  | `invalid-result` | `422 MODULE_FAILED` `invalid-verdict` |
  | fuel, deadline, budget | as for a component |

- **Input size.** The JSON binding costs about 50 ms per MB in QuickJS (spike c §11.5 item 3), so
  the default `wasm.write.max-input-bytes` is 256 KiB, and a test keeps that default within the
  default fuel.
- **Globals.**
  - `kn.log(level, message)` and `console.log` / `info` / `warn` / `error` become `log` lines.
  - `kn.records.get(collection, id)` and `kn.records.find(collection, filter, limit)` are
    synchronous for the guest. They return a value, or throw an `Error` whose `name` is the
    `read-error` case in camelCase (`notDeclared`, `forbidden`, …).
- **Absent:** `fetch`, `XMLHttpRequest`, `WebSocket`, `require`, `process`, `Javy`, `WebAssembly`,
  `setTimeout`, `performance`, `Intl`. Spike c §6 lists what javy's build exposes; the engine
  removes the rest. The engine has no module loader, so `import()` rejects with a `TypeError`.
- **Engine behavior.** The engine's behavior is QuickJS's, with spike c §5's divergences: no `Intl`,
  locale arguments ignored, always UTC. `Date.now()` and `new Date()` read the write's time
  (→ Determinism). `Math.random` is reseeded per call from host randomness: spike c found that
  instances from one snapshot repeat each other's sequence otherwise.

### Capabilities in the manifest

Slice 01 owns `module/manifest.schema.json` (spec p4/01 C3, C6 and Annex A; `2.0.0-draft` until the
Phase 4 gate). Its capability base is `{key, runtime, wasm: {component}, timeoutMs}`, and a
`wasmComponents[]` entry is `{key, path, sha256, world, type?, limits?}`. Its Annex A points here
for the hook and validator fields and the component's `world`, `type` and `limits`, so they are
defined once, in this table, and kn-protocol's schema takes them from it:

| Field | Rule | Why |
|---|---|---|
| `runtime` | required, `wasm` only (spec p4/01 C3). An `http` hook or validator is `422 INVALID_MANIFEST`, constraint `enum`, at `/hooks/<n>/runtime` | design call 6: a sync hook or validator never runs over HTTP; HTTP modules react after commit through events (slice 05) |
| `wasm` | `{component}`: a `wasmComponents[].key` | the world fixes the exports (`before-save`, `before-delete`, `validate`), and the capability's kind and the write's event pick one |
| `wasmComponents[].world` | enum `kn:extension/write@1.0.0` for Phase 4; minor versions join the enum | one world for modules (→ The WIT world) |
| `wasmComponents[].type` | `component` (default) or `javascript` | a bundle runs on the engine (→ JavaScript). The host never guesses a kind from the bytes |
| `wasmComponents[].limits` | `{fuel?: ≥ 1, memoryMiB?: 1–512}`. The platform applies the lowest of these, its settings and its hard caps (→ Limits) | the module may ask for less, never more |
| `timeoutMs` | 100–5000, default 2000. The call's deadline is the lowest of it, `wasm.write.deadline-ms` and the hard cap (→ Limits) | the same |
| `hooks[].collections`, `validators[].collections` | user collection names, or `["*"]` alone: every user collection, including later ones | the reference's job (R1) |
| `hooks[].events` | `beforeCreate`, `beforeUpdate`, `beforeDelete` (1–3, unique) | R1 |
| `hooks[].order` | integer 0–10000, default 1000 | the order between modules' hooks (R1, R3) |
| `hooks[].failurePolicy` | `fail` (default) or `ignore`. Validators have none: they always fail closed | the reference's job (R9) |
| `validators[].operations` | `create`, `update` (1–2, unique; default both) | a validator checks a record that will exist |
| `validators[].fields` | field names, each readable by the principal (`WASM_DECLARATION_INVALID`). The validator runs only when one of them changes (default: every write of its operations) | C8 |
| `reads` (hooks and validators) | collection names (default none) | the host functions a capability may use are those it declares, and consent shows them |
| `writes` (hooks) | field names, each a field of every collection the hook lists (default none; refused with `["*"]`). Never a protected field (encrypted, secret or server-only, spec p2/21), the collection's owner field (spec p2/25), a computed field (formula, rollup, auto-number) or a system, identity, audit or tenant field (`WASM_DECLARATION_INVALID`) | what a `change` verdict may set, shown at consent |
| `permissions` | spec p4/02's (the principal's requested grants). Every `reads` collection needs read in it, and every `writes` field needs write (`WASM_DECLARATION_INVALID`) | consent is the grant (design call 4) |
| `egress` | grants a wasm capability nothing: wasm code has no network (→ Host functions) | slice 04's, for HTTP calls |

Consent (slice 03) shows, for each capability: its kind, its collections, its events or operations,
its `reads` and its `writes`. A binding never exceeds what was consented. An upgrade that widens
`reads` or `writes`, or adds a capability, asks consent again (slice 03).

### Install checks

`core_wasm::check(code, declared)` is the gate for code. `declared` is the component's manifest
entry and the capabilities that name it. For a component it validates with `wasmparser` and applies
static caps; it never runs Cranelift, so a check costs a parse, not a compile. A bundle's check is
the engine's `compile`, under the compile limits (→ JavaScript). The static caps are settings
(→ Limits): `wasm.compile.max-code-bytes` (the code section), `wasm.compile.max-functions`,
`wasm.compile.max-function-bytes` (one body) and `wasm.compile.max-locals` (per function). It runs
three times:

- **At fetch** (spec p4/01 Annex B step 3), right after the component's digest: the checks that need
  only the version (every code below but the last two). A refusal is `422 INVALID_WASM_COMPONENT`
  (new in `errors.yaml`) with `meta.file` (the component's path), `meta.problem` (the code) and a
  detail naming the import, export or limit, and nothing is stored. The digest and the size are slice
  01's own checks before it (spec p4/01 C17, C19): a wrong digest is `422 MODULE_DIGEST_MISMATCH`,
  and code over `modules.wasm.max-component-bytes` is `502 MODULE_FETCH_FAILED` `TOO_LARGE`. This
  slice changes that setting: its default becomes 4 MiB (the engine is 1.37 MB, the stub well under
  1 MB), and its scopes become `P T N`, protected, so only the platform admin sets a tenant's
  value.
- **At slice 03's install plan**, at every install and upgrade: every check, the tenant's too, since
  the engine may have changed since the fetch. A failure is a plan blocker with its code, a pointer
  into the manifest and the same detail. The tenant checks (the last two codes) are
  `extensions::check_declarations(tx, install)`, which slice 03's enable reruns.
- **At every compile** (→ Compilation), before Cranelift runs.

A detail never holds code bytes.

| Code | When |
|---|---|
| `WASM_COMPONENT_INVALID` | not a valid component (`wasmparser`; a core module is refused), past a static cap or the pool's per-component maxima; a bundle that is not UTF-8, has an `import` declaration, or does not compile on the engine within the compile limits (the engine's syntax text, capped at 1000 characters, is in the detail) |
| `WASM_WORLD_UNSUPPORTED` | the `world` is not a version this platform offers |
| `WASM_WORLD_MISMATCH` | a component does not export the world's `hooks` and `validators` with the world's types; a bundle exports none of the functions its capabilities need |
| `WASM_IMPORT_NOT_ALLOWED` | a component imports anything outside the allowed set below, e.g. `wasi:sockets/*`, `wasi:http/*`; the detail names the first such import |
| `WASM_CAPABILITY_LIMIT` (plan only) | the install would bind more than `wasm.write.max-capabilities-per-collection` capabilities to one collection, counting every enabled install's and `*` |
| `WASM_DECLARATION_INVALID` (plan only) | a capability names a system collection; `reads` names a collection the install's principal may not read; a validator's `fields` names a field the principal may not read; `writes` names a field the principal may not write, or a field the `writes` row of → Capabilities excludes (R12) |

The **allowed imports** are the closed set below. A component importing anything else is refused
(`WASM_IMPORT_NOT_ALLOWED`): no ambient network, no file system, no other host surface.

- `kn:extension/log` and `kn:extension/records` at `1.x`.
- WASI `0.2.x`, any patch up to the host's: `wasi:cli/environment`, `exit`, `stdin`, `stdout`,
  `stderr`, `terminal-input`, `terminal-output`, `terminal-stdin`, `terminal-stdout`,
  `terminal-stderr`; `wasi:clocks/wall-clock` and `monotonic-clock`; `wasi:random/random`,
  `insecure` and `insecure-seed`; `wasi:io/error`, `poll` and `streams`; `wasi:filesystem/types`
  and `preopens`.
- The list is the union of what the platform's own guests import: the stub, the engine with its
  preview1 adapter, and the Rust SDK's output. A test builds them and checks that each one passes.

They are linked as follows:

| Interface | Linked as |
|---|---|
| `wasi:cli/environment` | no variables, no arguments, no working directory |
| `wasi:cli/stdin` | empty |
| `wasi:cli/stdout`, `wasi:cli/stderr` | `log` lines at `info` and `warn`, under the same caps |
| `wasi:cli/exit` | ends the call as a `trap` |
| `wasi:cli/terminal-*` | no terminal: `get-terminal-*` return none |
| `wasi:clocks/*` | frozen; `subscribe-*` pollables are ready at once (→ Determinism) |
| `wasi:filesystem/preopens` | **no directory** |
| `wasi:filesystem/types` | linked only so standard libraries link; with no preopen, no path can be opened |

Never linked: `wasi:sockets/*`, `wasi:sockets/ip-name-lookup` and `wasi:http/*`. The linker adds
each allowed interface one by one. It never calls wasmtime-wasi's `add_to_linker_*`, which links the
whole command world, sockets included. A test checks that the linker's interface set equals the
allow-list. A component that imports anything else cannot instantiate, and the check refuses it
first.

### Where calls run in a write

Bindings run in the write pipeline (spec p1/03 → Write-pipeline contract, as
`crates/core-metadata/src/pipeline.rs` numbers it today). They run inside the write's own
`TenantTx`, as new stages.

- **What binds.** Only **user collections** (kind `data`) bind. A capability on a system
  collection is refused at install (`WASM_DECLARATION_INVALID`). `*` means every user collection
  of the tenant, including ones created later. A module therefore cannot block `tenant-modules`
  (its own disable or uninstall), `users`, profiles, settings or any setup write. The same holds
  for spec p2/26's rules (Q2 there).
- **Before the transaction.** The pipeline resolves a write's bindings from the cached definition,
  with those of its cascade's child collections, before it takes a connection (`begin_tenant`).
  - Code not yet compiled is waited for there, at most `wasm.compile-wait-ms`, holding no
    connection. Still compiling, the write answers `503 MODULE_UNAVAILABLE` `compiling`.
  - The compiled code is pinned for the request, so eviction cannot drop it mid-write.
  - Inside the transaction nothing waits on a compile. Code missing there (a binding that arrived
    through the version read below) answers `503 compiling` at once.
  - So a compile's own blob read, in its own `TenantTx`, never runs while the write holds a
    connection.
- **Stage 6b, before-save hooks** (create, update).
  - They run after coerce, normalize and defaults (stage 6), and before generic validation (7).
  - Each hook sees the record as the earlier hooks left it (R3).
  - Order, as today (R2): the hooks on the collection first, in ascending `order`, then the `*`
    hooks in ascending `order`. At equal `order`, module id, then `key`.
  - `allow` continues.
  - `change` sets fields. Only fields of the hook's `writes` may be set.
    - The install's principal must hold write on each of them (spec p2/24 field grants, read per
      call).
    - A field the `writes` row of → Capabilities excludes is refused per call too, since a field can
      change type after install. So is any other field: the verdict is `invalid-change` at that
      field.
    - Values are coerced like a caller's (stage 6's coercion).
    - The owner stage (5b) ran before, and `writes` never names the owner field, so a hook cannot
      move a record's owner.
  - **The commit's security check** (`check_security_commit`, `core-metadata/src/actor.rs`) checks
    the caller's grants on the fields the caller sent and the principal's on the fields hooks set.
  - **History** (spec p2/30) records the caller as the version's actor, and the fields each hook
    set with the install's principal (`moduleChanges: [{principal, fields}]` on the version row).
  - `reject` and `conflict` end the write. Later hooks do not run.
- **Stage 7** validates the merged record once, as today.
  - An error at a field whose value a hook set last is answered `422 MODULE_FAILED` with reason
    `invalid-change`, pointing at that field and naming the hook. It is not the field's usual
    `400`: the caller did not write that value.
  - When fields the caller sent fail too, the caller's `400` errors are the answer, and
    `invalid-change` is not reported.
- **Validators** (create, update: each on its `operations`) run at the end of stage 8.
  - They run after the core validator hooks, only when stages 7 and 8 found nothing, and before
    rules (stage 8a) and quota (stage 8b).
  - A validator with `fields` runs only when one of them is in `changed` (on create, every field
    set counts).
  - `changed` is computed before the principal's projection, so a field the principal could read
    at consent still triggers its validator. A validator whose `fields` the principal can no longer
    read fails closed (`422 MODULE_FAILED` `forbidden`).
  - Every validator runs. Their problems are collected in the same order as hooks, then answered
    together.
- **Before-delete hooks** run after the core delete guards pass (and after any confirmation they
  ask for), before the guards' `prepare`. Same order as before-save hooks.
- **Which deletes run before-delete hooks.**
  - A record `DELETE`, and each record of a bulk delete: yes.
  - A record that a delete's `MASTER_DETAIL` cascade deletes: yes, its collection's hooks. A guard
    on a child cannot be bypassed by deleting its parent. The cascade stays bounded by
    `query.cascade.max-records`.
  - A cascade's lookup clear: no. It is the platform keeping integrity, so it runs no hook (as it
    runs no rule, spec p2/26 C6).
  - Deleting a collection or a field (DDL), retention purges (spec p3/04), tenant offboarding and
    uninstall's removal of the module's own package data: no. They are platform maintenance.
  - Uninstall's apply (slice 03) deletes the install's bindings first, in the same transaction, and
    removes package data as `PlatformWriter::MODULE_HOST`, which runs none. A module's own hook
    cannot refuse its cleanup.
- **Who runs them.** One closed predicate, `extensions::runs_bindings(actor, source)`, decides:
  - **Run:** users, service principals, platform admins and guests, through the API (`API`), flows
    (`WORKFLOW`) and approval outcomes (`APPROVAL`, written as `PlatformWriter::APPROVALS` for the
    acting user), and every record of a bulk write (R13).
  - **Never run:** every other `PlatformWriter` purpose (`DEFINITIONS`, `GRANT_CLEANUP`,
    `BOOTSTRAP`, `MIGRATE`, `PACKAGE_INSTALL`, `CONVERTER`, `UI_RESET`, and spec p4/02's
    `MODULE_HOST`), and the change sources `SYSTEM`, `IMPORT` (the converter) and `APPLY` (a
    configuration apply and its seeds, spec p2/31).
  - A test lists every purpose with its answer, so a new purpose fails it until classified.
- **How the verdict joins the transaction.**
  - The call is a step of the write. Its input is built from the write's own `TenantTx`.
  - Its record reads run on that same transaction, so a bulk write's earlier records are visible.
    There is no second connection: the write's task serves the guest's read requests.
  - **Each read runs in its own savepoint**, with `SET LOCAL statement_timeout` at the call's
    remaining deadline (at least 1 ms), restored after.
    - A failed read rolls back to its savepoint, and the guest sees `unavailable`.
    - If the savepoint cannot be restored, the write fails `503 MODULE_UNAVAILABLE` `unavailable`,
      whatever the `failurePolicy`.
    - A read in flight is never abandoned. Its statement timeout bounds it on the server, and the
      call's deadline is checked when it returns.
  - **One budget per write.** All the calls of one request draw on one budget: every capability,
    every record of a bulk write, every cascade child.
    - Limits: `wasm.write.budget-ms` of wall clock, and at most `wasm.write.max-calls` calls.
    - Each call's deadline is the lower of its own and the budget left.
    - Past the budget the write fails `503 MODULE_UNAVAILABLE` `deadline`. Past the call count it
      fails `422 MODULE_FAILED` `call-limit`.
    - A settings write is refused unless the budget is at most `api.request-timeout-seconds` and
      below `db.idle-in-transaction-timeout-ms`. So a write's guests never outlive its request or
      its transaction.
  - It has no other effect. It cannot write, publish, fetch or keep state.
  - `reject`, `conflict` and a failure become a `WriteError`. The write rolls back: nothing is
    stored, no event or history row is written, and no later stage runs.
  - `allow` and `change` let the write continue to the next stage.
  - A hook's verdict is final for that write: a retry of the request is a new write with new calls.
- **The input.**
  - `before` and `after` hold only the fields the install's principal may read. They are projected
    through its scope (`extensions::principal_scope`, → Host functions; R11), and the `changed` the
    guest sees is filtered the same way.
  - A field the principal cannot read never reaches the guest, and a hook can neither branch on it
    nor echo it.
  - **Protected fields never reach a guest**, whatever the principal may read: encrypted, secret
    and server-only fields (spec p2/21).
    - The input is built from the write's `Record`, which holds no protected value (p2/21 R5).
    - A module that needs one waits for its own spec, which would add a p2/21 Annex B read path.

### What the client sees

Every answer is a JSON:API error document (rule 2) with `meta.requestId`. These are the new codes.
Every one names `meta.module` (the module id), `meta.version` and `meta.capability` (the
capability's `key`).

| Status, code | When | `detail`, `source`, `meta` |
|---|---|---|
| `422 MODULE_REJECTED` | a hook's `reject`, or a validator's problems | One error object per problem, in order. `detail` is the module's `message`. `source.pointer` is `/data/attributes/<field>` when the caller may read that field, and `/data/attributes/_record` otherwise or without a field. A before-delete refusal has no `source`: a delete has no request document. `meta.moduleCode` is the problem's `code`. A `reject` with no problem is one error, `"Rejected by module '<id>'"` (R6). |
| `409 MODULE_CONFLICT` | a hook's `conflict` | One error object, as above (R7). |
| `422 MODULE_FAILED` | the capability could not decide, for a reason that repeats with the same input: `fuel`, `memory`, `stack`, `trap`, `invalid-verdict`, `invalid-change`, `input-too-large`, `output-too-large`, `call-limit` (the write's `wasm.write.max-calls`, or a call's `wasm.write.max-host-calls`), `forbidden` (a validator's `fields` the principal can no longer read) | Static `detail`: `"Module '<id>' could not check this write"`. `meta.reason` is the reason. `source.pointer` only for `invalid-change`. Never the guest's trap text, exception text, log or backtrace (R8). |
| `503 MODULE_UNAVAILABLE`, `Retry-After: <api.retry-after-seconds>` | the capability could not run now: `deadline` (its own, or the write's budget), `busy` (no pool slot, tenant slot or tenant fuel in time; the process's or the tenant's guest memory full), `compiling` (not compiled within `wasm.compile-wait-ms`, or past the tenant's compile rate), `unavailable` (the code could not be loaded, its stored bytes fail their digest, the principal is not `ACTIVE`, or a read's savepoint could not be restored) | Static `detail`: `"Module '<id>' is unavailable"`. `meta.reason` is the reason. |

- **An invalid verdict** (`invalid-verdict`): a `change` that is not a JSON object; a problem at a
  field the collection lacks; an empty message or one over 1000 characters; a `code` that does not
  match its pattern; more than 100 problems; a delete or validator verdict of the wrong shape.
- **The two failure codes split on retry.** A guest that loops forever, allocates without bound or
  recurses without end fails the same way every time. So it is `422`, and a client must not
  retry. Fuel, not the wall clock, ends such a guest (→ Limits).
- **The wall-clock deadline is a backstop.** It ends a guest stalled in host reads or starved by
  load. That may pass on a retry, so it is `503`.
- **Failure policy.** With a hook's `failurePolicy: ignore`, `MODULE_FAILED` and
  `MODULE_UNAVAILABLE` do not refuse the write. The hook's verdict is dropped: none of its changes
  apply. The write continues, and the outcome is logged at `warn` and counted (R9).
  `MODULE_REJECTED` and `MODULE_CONFLICT` are never ignored. Validators always fail closed (R16).
- **The module's message may hold data.** It is the module's own text, and the module may echo
  what its principal reads.
  - It reaches every caller who writes to the bound collections, guests included.
  - Consent (slice 03) states that disclosure for every capability that has `reads`. It asks
    explicitly when a bound collection grants guests create or edit.
  - A `change` reaches the caller only through the stored record, which the caller's own read
    projects.
  - The platform caps the text at 1000 characters and adds nothing to it.

### Limits

Every per-call limit is a runtime setting with a seeded default (rule 1). Changes arrive through
the settings service's broadcast and apply to the next call. The effective value of each limit is
the lowest of three: the platform/tier setting, the manifest's request (the component's
`limits.fuel` and `limits.memoryMiB`, the capability's `timeoutMs`), and the hard cap.

- **Hard caps are code.** Each is a constant in `core_wasm::caps` (a security path), and `core-wasm`
  clamps every value to it, whatever the setting says. Each setting's schema maximum below equals
  its constant, and a test checks that they agree. So an edit of the seed file cannot raise a cap.
- `P T` scopes are platform and tier: a tenant's own admin cannot raise its limits.

| Setting | Schema (hard cap is the maximum) | Default | Scopes | Exposure | Applies |
|---|---|---|---|---|---|
| `wasm.write.fuel` | integer 1 000 000–10 000 000 000 | 500 000 000 | P T | admin | fuel per call. Spike c measured 8.2e9–1.2e10 fuel/s, so the default is about 40–60 ms of guest work and the maximum about 1 s. |
| `wasm.write.memory-mib` | integer 1–512 | 64 | P T | admin | linear memory per call (spike c §11.5: hooks keep 64 MiB) |
| `wasm.write.deadline-ms` | integer 10–5000 | 2000 | P T | admin | wall clock per call; the write's budget left bounds it too |
| `wasm.write.budget-ms` | integer 10–20 000 | 5000 | P T | admin | wall clock for every call of one write (→ Where calls run). A write of this or of `api.request-timeout-seconds` or `db.idle-in-transaction-timeout-ms` is refused (`400`) unless the budget stays at most the request timeout and below the idle timeout. |
| `wasm.write.max-calls` | integer 1–10 000 | 1000 | P T | admin | calls in one write; past it, `call-limit` (a bulk write or a large cascade on bound collections) |
| `wasm.write.max-host-calls` | integer 1–100 000 | 10 000 | P T | admin | host calls in one call: `log`, `records`, every WASI call; past it, `call-limit` |
| `wasm.write.max-input-bytes` | integer 65 536–16 777 216 | 262 144 | P T | admin | the `write` record's size; over it the call does not start (`input-too-large`) |
| `wasm.write.max-output-bytes` | integer 1024–4 194 304 | 262 144 | P T | admin | the verdict's size, checked before it is parsed (`output-too-large`); separately, the bytes all of a call's reads return (`limit-exceeded` to the read) |
| `wasm.write.max-reads` | integer 0–100 | 10 | P T | admin | `records.get` and `records.find` calls per call |
| `wasm.write.max-read-records` | integer 1–200 | 50 | P T | admin | records one `find` returns; its `limit` is clamped |
| `wasm.write.max-capabilities-per-collection` | integer 1–50 | 10 | P T | admin | checked at install (`WASM_CAPABILITY_LIMIT`): every write runs every capability |
| `wasm.max-concurrent-per-tenant` | integer 1–1024 | 8 | P T | admin | calls of one tenant running at once in one process; past it a call waits `wasm.slot-wait-ms`, then `busy`. The effective value is at most `max(1, ⌊3 × KN_WASM_POOL_SLOTS / 4⌋)`, so one tenant never holds the whole pool. |
| `wasm.fuel-per-second-per-tenant` | integer 100 000 000–100 000 000 000 | 5 000 000 000 | P T | admin | the tenant's fuel bucket per process (about half a core at spike c's rate). A call takes its whole fuel before it starts and returns what it did not use. |
| `wasm.max-memory-mib-per-tenant` | integer 64–65 536 | 512 | P T | admin | the tenant's share of `KN_WASM_MEMORY_MIB`: the memory of its stores running at once |
| `wasm.slot-wait-ms` | integer 0–2000 | 100 | P | platform | how long a call waits for a pool or tenant slot |
| `wasm.compile-wait-ms` | integer 0–30 000 | 3000 | P | platform | how long a write waits for a compile in flight before `compiling` |
| `wasm.cache.max-compiled-bytes` | integer 16 777 216–8 589 934 592 | 536 870 912 | P | platform | the compiled cache's size per process (→ Compilation) |
| `wasm.cache.max-compiled-bytes-per-tenant` | integer 1 048 576–8 589 934 592 | 134 217 728 | P T | platform | one tenant's share of the compiled cache |
| `wasm.compile.max-code-bytes` | integer 65 536–16 777 216 | 4 194 304 | P T | platform | a component's code section (static cap, → Install checks) |
| `wasm.compile.max-functions` | integer 1–100 000 | 20 000 | P T | platform | functions in a component |
| `wasm.compile.max-function-bytes` | integer 1024–2 097 152 | 524 288 | P T | platform | one function body |
| `wasm.compile.max-locals` | integer 1–50 000 | 10 000 | P T | platform | locals in one function |
| `wasm.compile.fuel` | integer 1 000 000–10 000 000 000 | 2 000 000 000 | P T | platform | the engine's fuel to compile one bundle |
| `wasm.compile.max-bytecode-bytes` | integer 65 536–67 108 864 | 8 388 608 | P T | platform | one bundle's compiled bytecode |
| `wasm.compile.max-per-hour-per-tenant` | integer 1–10 000 | 100 | P T | platform | compiles of one tenant's code per process in a rolling hour; past it, a write waiting on one answers `compiling` |
| `wasm.log.max-lines` | integer 0–200 | 20 | P | platform | `log` lines kept per call |
| `wasm.log.max-bytes` | integer 0–65 536 | 8192 | P | platform | `log` bytes kept per call |
| `wasm.log.max-lines-per-minute-per-tenant` | integer 0–100 000 | 600 | P T | platform | guest lines one tenant writes per process per minute; the rest are dropped and counted (`kn.wasm.log.dropped`) |

The platform's own guests (the engine, the stub, the Rust SDK's output) fit under every default;
a test checks it (§6).

- **Bootstrap** (rule 6: fixed when the engine and its threads are built, and they cannot change
  while running). kn-core's declared variables include them, so `kn::DECLARED_VARS` does too. A
  value out of range refuses to start (`78`).
  - `KN_WASM_POOL_SLOTS`, integer 1–1024, default 64: instances one process runs at once.
  - `KN_WASM_THREADS`, integer 1–64, default 2: the guest runtime's worker threads.
  - `KN_WASM_COMPILE_THREADS`, integer 1–16, default 1: the compile pool's threads.
  - `KN_WASM_MEMORY_MIB`, integer 64–65 536, default 2048: the memory of all stores running at
    once in the process.
- **Engine constants** (the engine's layout, not policy):
  - a pool slot's memory size: 512 MiB, the memory hard cap;
  - the wasm stack: 1 MiB;
  - the epoch tick: 10 ms;
  - the per-component maxima: core instances, tables, memories, and the table size;
  - a host call's fuel: 10 000 per call plus 1 per byte that crosses (→ Host functions).
- **A limit change and existing bindings.** Lowering `wasm.write.max-capabilities-per-collection`
  keeps the bindings that exist: they run. The next plan or enable checks the new value (slice 03
  reruns the tenant checks at enable).
- **Protocol constants** (kn-protocol `wit/README.md`; the contract, not knobs):
  - a problem's message is 1–1000 characters;
  - a `code` matches `^[A-Z][A-Z0-9_]{0,62}$`;
  - a verdict has at most 100 problems.
- **Fuel ends a runaway guest before the deadline does.** The defaults keep fuel at about 2–3 % of
  the deadline, so loops end on fuel and answer `422`. Host calls burn fuel too, so a loop of host
  calls ends on fuel or `call-limit`, never on the clock. A wasmtime upgrade may change the fuel cost
  per instruction. The fuel tests (§6) pin the fuel of a fixed sequence of operations, and a
  kn-core release note states such a change.

### Compilation, caching and consistency across replicas

- **The bytes come from slice 01's store.**
  - A binding names its install, its module version, its component id and its `sha256`.
  - `core-wasm` asks `ComponentSource::load(version, component)`, slice 01's version-file call
    (spec p4/01 C15). It reads a tenant's own version in a `TenantTx` of the binding's tenant (its
    own, never the write's) and a registry version's blob through slice 01's labelled platform read
    `module-blob-read`. It answers for any version the tenant can read. That the version is
    installed and bound is this slice's check: only a binding names a version to load. How slice 01
    stores the blobs (`bytea` first, its design call 8) is slice 01's.
  - `core-wasm` recomputes the `sha256` of every load. A mismatch is refused (`unavailable`), is
    logged at `error`, and is counted (`kn.wasm.compiles{outcome="digest"}`). The bytes are never
    run.
- **Each replica compiles for itself, on its own threads.**
  - Compiling runs `check` (its static caps first), then `Component::new` (or the engine's `compile`
    for a bundle, under the compile limits).
  - It runs on the **compile pool**: `KN_WASM_COMPILE_THREADS` OS threads (bootstrap), never the
    request runtime or the guest runtime. `parallel_compilation` is off, so one compile uses one
    thread and cannot spread across the pod's cores.
  - Concurrent writes that need one digest share one compile (single flight).
  - **Per tenant**, in one process: at most one compile in flight (the tenant's next waits behind
    it, never taking a second thread), and at most `wasm.compile.max-per-hour-per-tenant` compiles
    in a rolling hour. A write that needs code past either answers `compiling` after its wait. A
    digest two tenants use is compiled once and charged to the tenant whose write asked first.
  - A bundle's check at fetch and plan compiles on the engine, so it runs on the compile pool and
    counts toward the tenant's compiles. A component's check at fetch and plan only validates.
  - Cranelift takes no deadline and cannot be cancelled. The static caps bound its input, and a
    nightly test compiles a worst-case component at every cap on one thread within a set time.
  - The result is kept in the **compiled cache**: an in-memory LRU keyed by (code digest, engine
    fingerprint, and for a bundle the engine digest), bounded by `wasm.cache.max-compiled-bytes`.
  - Each tenant's entries are bounded by `wasm.cache.max-compiled-bytes-per-tenant` too. When the
    cache is full, eviction takes from the tenant furthest over its share first, so one tenant's
    churn evicts its own code before anyone else's.
  - Compiled artifacts are **never persisted or shared** between processes. A shared artifact is
    native code, or bytecode, that whoever can write the shared store could replace. And
    `Component::deserialize` is `unsafe`.
  - Spike c measured 343–404 ms to compile the 1.37 MB engine once per process.
- **The cache needs no invalidation.** Its keys are content digests: a new version has a new
  digest, and an unused entry ages out. Rule 3 governs the bindings, not this cache.
- **Bindings are configuration, and they follow rule 3.**
  - Slice 03's apply writes one row per wasm capability of an `active` or `pending` install, in
    the install's `TenantTx`: table `module_wasm_binding` (tenant-scoped, RLS forced), with
    provenance `module:<id>@<version>`. Enable, disable, upgrade, a settle that fails the install
    (spec p4/03 C21) and uninstall rewrite or delete the rows.
  - The same transaction bumps the `current_version` of every user collection the rows bind
    (`definition::bump_version`). For `*`, that is every user collection of the tenant.
  - A user collection's resolved definition carries its bindings, as it carries its validation
    rules (spec p2/26 → Consistency across pods).
  - `UserCollections` changes only in a `ConfigChanged` handler. `tenant-modules` joins
    `collections`, `fields` and `validation-rules` there.
  - **A stale pod never runs a removed binding.** When the cached definition has bindings, the
    pipeline reads the collection's `current_version` in the write's transaction before the first
    call (`definition::version`, one indexed read). If it moved, the write reloads the definition
    from the database and restarts its stages, once, before any guest runs (spec p1/08 C21's
    retry, moved earlier for bound collections). So a disabled or uninstalled module's guest never
    answers a write after the commit, whatever its verdict (R10).
  - **A stale pod never misses an added binding.** A write on a collection with no cached bindings
    reads no version first. p1/08 C21's own check finds the moved version and retries the write
    from the database, so the new bindings run.
  - So a committed install, enable, disable or uninstall is in force on every pod for every write
    that starts after its commit. A write on an unbound collection pays no extra read; one on a
    bound collection pays one indexed read.
- **Warm-up.** The `ConfigChanged` handler for `tenant-modules` starts compiling, in the
  background, each new digest that an **enabled** binding names, under the tenant's compile limits.
  A fetched or disabled version compiles nothing. A write rarely waits; when it does, it waits
  before its transaction (→ Where calls run). Startup compiles nothing up front: readiness does not
  wait for tenants' code.

### Determinism

A verdict is a function of the call's input, its reads and its randomness. Time is not an input of
its own.

- **Time is the write's time.** The pipeline takes one instant per request, before the first call,
  and stage 9 stamps that instant as `updatedAt` (and `createdAt` on create).
  - That is a pipeline change: today stage 9 reads the clock itself. Every record of a bulk write
    shares the instant.
  - An update whose stored `updatedAt` is not before the instant is stamped 1 µs after the stored
    value, so `updatedAt` still moves forward. Only then does the stamp differ from what the guest
    read.
  - `wasi:clocks/wall-clock` returns `now`, with a resolution of 1 µs. JavaScript's `Date.now()`
    and `new Date()` read `now`.
  - `monotonic-clock` reads 0, its resolution is 1 ns, and `subscribe-instant` and
    `subscribe-duration` give pollables that are ready at once. A sleep returns at once, so a guest
    that sleeps in a loop burns fuel and never waits.
  - Every call of one write sees one time.
  - "Is the due date in the past?" asks what the stamp says.
  - Untrusted code gets no timer to measure anything with: no timing side channel, no
    busy-wait on the clock.
  - A guest that waits for the clock to move waits until fuel runs out.
- **Time zone and locale.** The time zone is UTC. JavaScript has no `Intl` (spike c §5). The
  caller's locale is the input's `locale`, for the module's own messages.
- **Randomness is real.** `wasi:random/random` is the OS CSPRNG. `insecure` and `insecure-seed`
  are fresh OS randomness per call. The engine seeds `Math.random` from it per call. A generated
  code or nonce stays unpredictable. A test vector never depends on randomness.
- **The same verdict on every replica**, given the same limits and the same engine. Fuel is
  deterministic, NaN canonicalization and deterministic relaxed SIMD hold across CPUs, and reads
  see one transaction. A tier with other limits can answer differently. A wasmtime or engine
  upgrade can change where a guest runs out of fuel. That is in the release note.

### Host functions

| Function | Available to | Bounded by | Refused with |
|---|---|---|---|
| `log.write`, WASI stdout and stderr | every call | `wasm.log.max-lines`, `wasm.log.max-bytes`, the tenant's line rate; the rest is dropped, and one `truncated` line says so | — |
| `records.get`, `records.find` | a capability whose `reads` names the collection | `wasm.write.max-reads`, `wasm.write.max-read-records`, `wasm.write.max-output-bytes` (all of the call's reads' returned bytes together), the read's statement timeout | `not-declared` (not in `reads`), `forbidden` (the principal's grants no longer allow it: they can narrow after consent), `limit-exceeded` (a count, or a result that would pass the bytes: nothing is copied), `invalid-filter`, `unavailable` |

- **Every host call costs.** It burns fuel, 10 000 per call plus 1 per byte that crosses in or out
  (engine constants), and counts toward `wasm.write.max-host-calls`. Every WASI call counts, the
  clocks and random included.
- **Arguments are measured before they are copied.** Host functions take `WasmStr` and `WasmList`,
  wasmtime's lazy views of guest memory, and check the length first:
  - a collection name or id over 64 bytes: `not-declared` or `none`, with nothing copied;
  - a filter over 4096 bytes: `invalid-filter`;
  - a log line: truncated to the bytes left, with only those copied.
- **The verdict** is lifted from the guest's memory, which the memory cap bounds. Its size is
  checked against `wasm.write.max-output-bytes` before it is parsed as JSON.
- **Reads go through the install's service principal** (slice 02), never the caller.
  - `extensions::principal_scope(tx, install)` builds the principal's read scope once per write and
    install, before the first call. The principal must be `ACTIVE` and not retired, and its install
    enabled; otherwise the write fails `503 MODULE_UNAVAILABLE` `unavailable`. The scope is an
    `Actor` with `Amr::Service`, at the write's pinned authorization bundle version.
  - Reads use the ordinary record engine with that scope: authorization, field security, owner
    scope and encryption apply as on the public API (design call 4).
  - They read inside the write's transaction.
  - A record the principal cannot see is `none`.
  - `find` uses the list grammar (spec p1/08), filters only. It is in id order, and its `limit` is
    clamped. It takes no sort and no include.
- **A manifest's `egress` grants nothing here.** Its hosts (spec p4/01 Annex A) are slice 04's, for
  HTTP calls. A wasm capability has no network whatever it lists.
- **Per-call state lives in the `Store`.** The tenant, the transaction's channel, the principal's
  scope, the limits and the counters are the `Store`'s data, made per call. The `Linker` and the
  `InstancePre` are shared by every tenant that runs one digest. Their host closures capture
  nothing, and read only the `Store`'s data. A test runs two tenants on one digest and checks that
  each reads only its own rows.
- **No other host function exists in `1.0.0`.** There is no network (the ROADMAP's "allow-listed
  fetch" is not in the write world: a fetch inside a write is design call 6's problem again). There
  is no file system, no credential read, no write, no event publish and no settings read beyond
  the input's `settings`.
- **A host function that fails.**
  - A host function returns `read-error`; it never traps the guest. The guest decides what to do.
  - The stub module turns `not-declared` into its rejection message, which is how the black-box
    case observes it.
  - A host panic or a database error in a read is `unavailable` to the guest. It is logged at
    `error`.

### Observability

- **Metrics** (OTLP, kn-telemetry). There is no tenant or module label: install by URL makes module
  ids unbounded. Per-module detail is in spans and logs.
  - `kn.wasm.calls` (counter), labels `kind` (`before-save`, `before-delete`, `validate`) and
    `outcome`. The outcomes are `allow`, `change`, `reject`, `conflict`, `ignored`, and every
    `MODULE_FAILED` and `MODULE_UNAVAILABLE` reason.
  - `kn.wasm.call.duration` (histogram, ms), `kn.wasm.call.fuel` (histogram) and
    `kn.wasm.call.memory` (histogram, peak bytes), each labelled `kind`.
  - `kn.wasm.pool.in_use` (gauge) and `kn.wasm.pool.wait` (histogram, ms).
  - `kn.wasm.compiles` (counter, `outcome`: `ok`, `invalid`, `digest`, `unavailable`, `limited`),
    `kn.wasm.compile.duration` (histogram, ms) and `kn.wasm.cache.bytes` (gauge).
  - `kn.wasm.log.dropped` (counter): guest lines dropped by the caps or the tenant's rate.
- **Spans.** One span `wasm.call` per call, a child of the write's span. Its attributes:
  - `kn.tenant_id`;
  - `kn.module.id`, `kn.module.version`;
  - `kn.wasm.code.sha256` (and `kn.wasm.engine.sha256` for a bundle);
  - `kn.wasm.capability.kind`, `kn.wasm.capability.key`;
  - `kn.collection`;
  - `kn.wasm.fuel_used`, `kn.wasm.memory_peak`, `kn.wasm.reads`, `kn.wasm.outcome`.

  Compiles get a `wasm.compile` span. **No record value, problem message or guest log line is ever
  an attribute.**
- **Logs.**
  - The host's own lines carry the span's identifiers and the outcome, never record values.
  - A failure logs the trap kind and a backtrace of function names, at `warn`. The names come from
    the guest's name section, so they are the guest's text: at most 20 frames, each name at most
    128 characters, escaped as below.
  - Guest lines go to the target `kn::wasm::guest` with `tenant_id`, `module`, `capability` and
    the guest's level in the field `guest_level`. They are emitted at `warn` at most, so a guest's
    `error` never pages an operator.
  - Every guest string is escaped before it is logged: control characters, newlines included,
    become `\u{..}`. So a guest cannot forge a log line.
  - Guest lines are bounded per call (`wasm.log.max-lines`, `wasm.log.max-bytes`) and per tenant
    (`wasm.log.max-lines-per-minute-per-tenant`). They are the module's own text, and the runbook
    says a module may log what its principal reads.
- **Audit.** A call writes no audit entry. A hook rejection is not a security event. Install
  refusals and consent are slice 03's audit.

### Guest SDKs

- **Rust: kn-sdk-rust `crates/kn-extension`** (guest, `wasm32-wasip2`).
  - Its bindings are `wit-bindgen`'s, generated from kn-protocol's WIT at a pinned tag. It has typed
    helpers: `Write`, `Problem`, `SaveVerdict`, `DeleteVerdict`, records as `serde_json::Value`,
    and `records::get` and `find`.
  - Authors implement the trait `Extension`. Its methods `before_save`, `before_delete` and
    `validate` default to `allow` and no problems. `kn_extension::export!(MyExtension)` exports the
    world.
  - The crate's README shows the build: `cargo build --release --target wasm32-wasip2`, a pinned
    toolchain and `--remap-path-prefix`, so two builds give one `sha256`. It also shows how to
    print the digest for the manifest.
  - The host's `unsafe_code = "forbid"` binds every host crate. A guest crate keeps `forbid` if
    `wit-bindgen`'s output compiles under it (kn-core's `core-formula-wasm` does so with
    `wasm-bindgen`). Otherwise it sets `deny` and allows it only on the generated bindings module,
    and its `CLAUDE.md` says why. The sandbox contains a guest's memory safety.
- **The engine: kn-sdk-rust `crates/kn-js-engine`** (guest, `wasm32-wasip2`).
  - It implements `js-engine` (→ JavaScript) and is pre-initialized with wizer. Its build is
    reproducible, and each tag publishes the component and its `sha256`.
  - If javy's crates cannot target `wasm32-wasip2`, it builds for `wasm32-wasip1` and is made a
    component with the WASI preview1 reactor adapter. The host sees a component either way.
- **JavaScript: kn-sdk-web `packages/extension`** (`@kn/extension`).
  - TypeScript types of the JavaScript binding and `defineExtension({beforeSave, beforeDelete,
    validate})`.
  - `kn-extension bundle <entry> --out <file.js>` makes one ES module with no `import`, and prints
    its `sha256`.
  - `kn-extension test` runs a bundle on the pinned engine (the engine transpiled with `jco`), with
    stub `records` and `log`. So an author's tests run on the platform's own engine.
  - It is a development aid, not the sandbox: under `jco` there is no fuel, no memory cap, no
    frozen clock and no NaN canonicalization. The authoritative run is `kn-conformance` (slice 10)
    against a stack.
  - No author needs a wasm toolchain.

### The conformance stub

- **kn-sdk-rust `crates/kn-extension/stub`** builds `kn-extension-stub.wasm`, a component on
  `kn-extension`. Its hook and validator act on the written record's `name`:
  - `allow`: allows.
  - `change`: sets `note` to `"set by the stub"`.
  - `reject`: rejects at `name`, code `STUB_REJECTED`, message `"The stub rejects this record"`.
  - `conflict`: a conflict.
  - `loop`: loops forever.
  - `bomb`: allocates until refused.
  - `deep`: recurses without end.
  - `trap`: panics with the message `"stub panic"`.
  - `bad-verdict`: rejects at a field the collection lacks.
  - `read`: `find`s on the collection named by the record's `code`. It rejects with `"found <n>"`
    on success, and with the `read-error` case's name (`not-declared`, …) on an error.
  - `clock`: sets `note` to the wall clock's time, RFC 3339.
  - `keep`: allowed on save; its before-delete hook refuses the delete.
  - The validator flags `code: "bad"` at `code`.
- **kn-sdk-web `packages/extension/stub`** builds `stub.js`: the same behaviors as a bundle, plus
  `net`, which calls `fetch` and rejects with the thrown error's name (`ReferenceError`, since
  `fetch` is absent).
- **kn-sdk-rust `crates/kn-extension/stub-net`** builds `kn-extension-net.wasm`, a component that
  implements `write` like the stub and also opens a TCP socket (so it imports `wasi:sockets`). Its
  import is its only fault, so the check's refusal is `WASM_IMPORT_NOT_ALLOWED`. It exists to be
  refused.
- **Where the stubs are used.**
  - The wasm-only version `conformance-stub-wasm` of slice 10's stub module declares them (spec
    [p4/10](10-module-sdk.md) C34; amended 2026-11-13). The p4/11 black-box cases serve
    the vendored builds (kn-dev `acceptance/modules/fixtures/wasm/`, each with its `sha256`) through
    the suite's module fixture, fetch them by URL and install them (`acceptance/modules/support/wasm.ts`).
  - kn-core's native tests run the same builds, vendored with their digests.
  - kn-protocol's `wit/vectors/` holds them with each expected `check` result, plus bad cases: a
    core module, a wrong export type, an unknown import, `wasi:http`, a world `2.0.0`, and a bundle
    with an `import`. kn-core's `check` and `kn-conformance`'s `wasm-components` check (slice 10)
    both run the vectors, so the install gate and the author's kit agree.

### Security paths

- **This slice's security paths:**
  - kn-core `crates/core-wasm/**`: the engine, the pool, the limits, the linker, `check`, the
    vendored engine and its digest;
  - kn-core `crates/kn-core/src/extensions/**`: the bindings and their loader, the pipeline stage
    adapters, the record reads as the service principal, the input projection;
  - the stage calls in kn-core `crates/core-metadata/src/pipeline.rs`, and the binding version read
    before the first call (`crates/core-api/src/records.rs`);
  - the split commit check in kn-core `crates/core-metadata/src/actor.rs`
    (`check_security_commit`, already an authorization path);
  - kn-protocol `wit/**`;
  - kn-sdk-rust `crates/kn-js-engine/**`, because kn-core vendors and runs it.
- **CODEOWNERS.** Spec p4/02 (§8) adds kn-core `crates/core-wasm/`. This slice's PRs add, in the same
  PRs as the code: kn-core `crates/kn-core/src/extensions/` and `crates/core-wasm/engine/` (the
  vendored engine and its digest), kn-protocol `wit/`, and kn-sdk-rust `crates/kn-js-engine/`.
- **Not security paths.** The guest crates `kn-extension` and `stub`, and `@kn/extension`, run only
  inside the sandbox.
- **The line for CLAUDE.md rule 10's list.** Spec p4/02 (§8) adds the module host's line, with
  kn-core `crates/core-modules/` and `crates/core-wasm/`. This slice's code PR extends that line
  with the rest, or adds the whole line if it lands first:

  > kn-core `crates/core-wasm/**`, `crates/kn-core/src/extensions/**`, the extension stage calls
  > in `crates/core-metadata/src/pipeline.rs` and the binding version read in
  > `crates/core-api/src/records.rs` (the wasm sandbox and its bindings, spec p4/11); kn-protocol
  > `wit/**`; kn-sdk-rust `crates/kn-js-engine/**`

- **Dependency hygiene.** wasmtime's security advisories are this sandbox's advisories. `cargo deny`
  already fails on a RUSTSEC advisory. A wasmtime security release is a pin bump PR the same week;
  the runbook says so.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module declares hooks per collection (a name, or `*`) on any of `beforeCreate`, `beforeUpdate`, `beforeDelete`, with `order` (default 1000), `timeoutMs` (100–5000, default 2000) and `failurePolicy` (`fail` default, `ignore`). | `RC/module/ModuleManifestParser.java:59-65,78,325-351`; `docs/module-protocol/openapi.yaml:1068-1093` |
| R2 | The hooks on the collection run first, in ascending `order`, then the `*` hooks, in ascending `order`. | `RC/workflow/BeforeSaveHookRegistry.java:12-17,161-183` |
| R3 | Each hook sees the earlier hooks' field changes. The first refusal stops the chain, and nothing is stored. | `RC/workflow/BeforeSaveHookRegistry.java:270-283` |
| R4 | On create and update, a hook may set fields. Setting a field the module may not write is a module error, not a silent drop. | `W/module/RemoteBeforeSaveHook.java:223-233` |
| R5 | On delete, a hook only allows or refuses. | `W/module/RemoteBeforeSaveHook.java:224` |
| R6 | A refusal answers one error per problem, at `/data/attributes/<field>` or `_record`, with the module's message. A refusal without problems says `Rejected by module '<id>'`. | `RC/query/DefaultQueryEngine.java:931-951`; `RC/router/GlobalExceptionHandler.java:68-102`; `W/module/RemoteBeforeSaveHook.java:240-241` |
| R7 | A hook may answer a conflict, which is `409` naming the module. | `W/module/RemoteBeforeSaveHook.java:235-238`; `RC/router/GlobalExceptionHandler.java:278-297` |
| R8 | A hook that cannot answer refuses the write with a static message naming the module. Its own error text is logged, never returned. | `RC/router/GlobalExceptionHandler.java:304-322`; `W/module/ExternalModuleInvoker.java:138-203` |
| R9 | With `failurePolicy: ignore`, a hook that cannot answer lets the write through, with a warning log. | `W/module/RemoteBeforeSaveHook.java:137-143` |
| R10 | A disabled or uninstalled module's hooks never run. | `W/module/ExternalModuleRegistry.java:379-398` |
| R11 | The record a hook receives holds only what the module may read. | `W/module/RemoteBeforeSaveHook.java:156` |
| R12 | An install whose hook names a collection the module cannot read is blocked at the plan. | `W/module/ExternalModulePlanner.java:381-385` |
| R13 | Hooks run for every record of a bulk or import write. | `W/service/BulkOperationService.java:120-188`; `W/service/CsvImportService.java:141` |
| R14 | Every hook call is counted by outcome. | `W/module/ExternalModuleInvoker.java:50-53,289-296` |
| R15 | Untrusted code gets no process, thread, native, file or network access, and a fresh context per run. | `GVM:68,164-172` |
| R16 | A before-save script's runtime error refuses the write (fail closed). | `W/listener/RecordScriptHook.java:109-111` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Hooks and validators run in wasm, in core, never over HTTP. Slice 01 refuses an `http` hook or validator (`INVALID_MANIFEST`, `enum`). Today every module hook is a synchronous HTTP call holding the write's pooled connection for up to 5 s (`.claude/docs/specs/module-platform/9-external-modules.md:397-400`). | yes (module authors) | Design call 6: no remote latency or availability inside a write. |
| C2 | Before-save hooks run before generic validation (stage 6b), so their changes are validated. A failing changed value is `422 MODULE_FAILED` `invalid-change` at that field. Today hooks run after validation and their updates are not re-validated (`RC/query/DefaultQueryEngine.java:299-318,425-450`). | yes | A module cannot store a value the field's rules refuse. |
| C3 | Bindings attach to user collections only. `*` is every user collection, including later ones. | yes | No module can block its own disable or uninstall, or any setup write (the reasoning of spec p2/26 Q2). |
| C4 | A refusal is `422 MODULE_REJECTED`, with the module's code in `meta.moduleCode`. Today it is `400` with the module's code as the error's `code`. | yes | The error `code` is the platform's catalog (rule 2). A module refusal is a business rule, like spec p2/26's `422`. |
| C5 | A conflict is `409 MODULE_CONFLICT`. Today the code is the module's, or `ModuleConflict`. | yes | As C4. |
| C6 | Failures split. Repeatable ones (`fuel`, `memory`, `stack`, `trap`, `invalid-verdict`, `invalid-change`, `input-too-large`, `output-too-large`, `call-limit`, `forbidden`) are `422 MODULE_FAILED`, not retryable. Transient ones (`deadline`, `busy`, `compiling`, `unavailable`) are `503 MODULE_UNAVAILABLE` with `Retry-After`. Today every failure is `503 ModuleTimeout` or `ModuleUnavailable`. | yes | A client must know whether a retry can help. A runaway guest fails the same way every time. |
| C7 | The input carries more than today's: `before`, the merged `after`, `changed`, `caller`, `changeSource`, `locale`, `now` and the resolved `settings`. On delete it carries the stored record. Today a hook gets `record` (the patch), `previousRecord` and `changedFields` (`W/module/RemoteBeforeSaveHook.java:155-157`), but no merged record, no caller or time; a delete sends no record, and `settings` is documented but never sent (`docs/module-protocol/openapi.yaml:866`). | yes (module authors) | A hook should not re-merge the patch. Module settings are data (rule 1). |
| C8 | Validators are a new capability kind: field problems only, run when declared `fields` change. Today there is no module validator. | yes | The v2 draft's job: a cheaper, declared check that changes nothing. |
| C9 | Hooks have a `key`, so a module may have several hooks on one collection. Today a module has one hook entry per collection (`RC/module/ModuleManifestParser.java:333`). | yes (module authors) | One component serves several capabilities, and errors and metrics name each one. |
| C10 | A capability declares `reads` and `writes`, and consent shows both. Host reads go through the install's principal inside the write's transaction. There is no network, file system or credential access. Today an HTTP hook may call anything with its token. | yes | Least privilege for untrusted code (Q1). Consent is the grant (design call 4). |
| C11 | Every call has fuel, a memory cap and a deadline; every write a budget; every tenant a share of the process's slots, fuel, guest memory, compiles and compiled cache. All are settings with hard caps in code. Today record scripts have a wall-clock timeout only, and no memory limit: a script can fill the shared JVM heap (spike c §9.1). | yes | One tenant's code cannot exhaust a process. |
| C12 | A committed install, disable or uninstall is in force on every pod for the next write, through the collection's definition version: one indexed read before the first call on a bound collection, none on an unbound one. Today each pod's registry updates on its own. | no | Rule 3. |
| C13 | No circuit breaker for wasm capabilities. Today a per-pod breaker opens after 5 failures (`W/module/ModuleCircuitBreaker.java:23-24`). | no | Nothing remote to protect. The limits bound each call. |
| C14 | Time inside a call is the write's time, and monotonic time does not move. Randomness is real. | yes (module authors) | One write, one time; no timers for untrusted code. |
| C15 | A delete's `MASTER_DETAIL` cascade runs the children's before-delete hooks. The lookup clear runs none. | yes | A child's guard cannot be bypassed through its parent. |
| C16 | Bindings run for API, flow and approval writes only (`extensions::runs_bindings`). Every other platform writer and the sources `SYSTEM`, `IMPORT` and `APPLY` run none. Today package and CSV imports run hooks. | no | Imported history and configuration must load, as for rules and quota. API imports still run them (R13). |
| C17 | JavaScript runs as a bundle on kn's engine, not as code compiled per module. | yes (module authors) | One engine for modules and the scripts slice; no wasm toolchain for JavaScript authors. |
| C18 | One instant per request: the guests' clock and stage 9's `createdAt` and `updatedAt` are one value, shared by every record of a bulk write. Today each record is stamped as it is written. | yes | A hook's "now" is the record's stamp. |
| C19 | History records the fields a hook set with the install's principal (`moduleChanges` on the version row, spec p2/30). Today a hook's updates are not told apart from the caller's. | yes | Who changed a field is part of its history. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| HTTP before-save hooks (`POST {baseUrl}/kelta/v1/hooks`) | C1, design call 6 | `W/module/RemoteBeforeSaveHook.java:131-135` |
| The per-pod circuit breaker for hooks | C13 | `W/module/ModuleCircuitBreaker.java:23-24` |
| `record_script` and the script engine (`GraalVmScriptExecutor`) | Scripts come right after Phase 4 on this runtime (spec p3 Q2). The prod clone has 0 `record_script` rows (spike c §10.1). | spike c §11.2 |
| After-save module hooks | They never existed for modules: modules react to events (slice 05). The record script's `AFTER_*` events go with scripts. | `.claude/docs/specs/module-platform/9-external-modules.md:358`; `W/listener/RecordScriptHook.java:131-141` |
| The script cache's 60 s TTL | Rule 3: bindings change in a `ConfigChanged` handler (spike c §9.2). | `W/listener/RecordScriptHook.java:46,168-180` |
| Allow-listed fetch from wasm | No consumer in the write path (design call 6). The scripts slice decides it for the `script` tool, through `kn-egress`. | ROADMAP → Three execution modes |

## 5. Open questions

**Questions for Craig: none.** Q1 (install by URL, so all code is untrusted) and Q2 (auto-approval)
settle the product calls. The design calls below are open to review.

- **D1. Hooks and validators only, in user collections only.** Wasm actions and field types are
  refused at install in Phase 4. No module uses wasm today. Each later kind is one world and one
  consumer. User collections only, because a module able to block `tenant-modules` could prevent
  its own uninstall.
- **D2. JavaScript is a bundle on one engine, not a component per module.** Alternatives:
  - The author's build makes a component per module, embedding QuickJS. That costs a wasm toolchain
    for every JavaScript author, and a 1.3 MB compile per module per process.
  - A second host ABI (javy's stdin/stdout JSON). That doubles the host's surface.

  The engine is kn's own, built reproducibly and vendored by digest, and the bundle's digest pins
  the module's code. The scripts slice reuses the engine with tenant source as data (spike c's
  design).
- **D3. Record reads, and nothing else.** A write-path capability may read records as its
  principal. It cannot fetch, write, publish or read credentials. Reads are the job HTTP hooks did
  with their token, and they stay inside the transaction and authorization. Fetch would bring back
  the remote latency that design call 6 removes.
- **D4. Fuel is the runaway bound, and the deadline is the backstop.** Fuel is deterministic, so a
  loop fails the same way every time (`422`). Host calls burn fuel too. The deadline catches what
  fuel cannot: a stall in host reads, or a starved process (`503`).
- **D5. Compiled code stays in process.** Each replica compiles from verified bytes. No compiled
  artifact is stored or shared: a shared artifact is native code another writer could replace, and
  wasmtime's `deserialize` is `unsafe`. The cost is one compile per digest per process (about
  0.35 s for the engine).
- **D6. Frozen time.** The clocks read the write's time. One write sees one time, and untrusted
  code gets no timer. Real randomness is kept.
- **D7. Bindings ride the collection's definition version.** This is spec p2/26's mechanism for
  rules, plus one indexed version read before the first call on a bound collection. A committed
  change is in force on every pod for the next write, and a removed binding's guest never runs.
- **D8. Compiling is bounded like running.** Components are validated, not compiled, at fetch and
  plan. Compiles run on their own threads, past static caps, with per-tenant shares of compiles and
  cache. A compiled artifact is never shared (D5), so the bound is per process.

## 6. Test map

Black-box cases are `acceptance/modules/tests/wasm-runtime.spec.ts`, all `forSlice('p4/11')`. They
also skip until slices 01, 02 and 03 are built (`sliceBuilt`), since each fetches and installs the
stub module (§1). The cross-tenant cases also need `TENANT_B_*`. No case asserts wall time: timing
bounds are kn-core tests on a controlled runtime.

| Rule | Test | Where |
|---|---|---|
| R1 | `wasm-runtime.spec.ts › a hook allows a write` | Kelta Next suite (black-box) |
| R4, C2 | `wasm-runtime.spec.ts › a hook's change is stored` | black-box |
| R6, C4 | `wasm-runtime.spec.ts › a hook rejects a write with its message, and nothing is stored` | black-box |
| R7, C5 | `wasm-runtime.spec.ts › a hook's conflict is 409` | black-box |
| C8 | `wasm-runtime.spec.ts › a validator's problem is answered at its field` | black-box |
| R5 | `wasm-runtime.spec.ts › a before-delete hook keeps a record` | black-box |
| C6, C11, D4 | `wasm-runtime.spec.ts › an endless loop is stopped by fuel, and other requests are unaffected` | black-box |
| C11 | `wasm-runtime.spec.ts › another tenant's writes pass while a hook loops` | black-box (`TENANT_B_*`) |
| C11 | `wasm-runtime.spec.ts › a memory bomb is capped, and the next write passes` | black-box |
| C11 | `wasm-runtime.spec.ts › a recursion without end is a stack failure` | black-box |
| R8, C6 | `wasm-runtime.spec.ts › a trap answers a static error without the guest's text` | black-box |
| C6 | `wasm-runtime.spec.ts › a problem at a field the collection lacks is an invalid verdict` | black-box |
| install checks (slice 01's fetch) | `wasm-runtime.spec.ts › a component whose digest mismatches is refused` | black-box |
| C10, install checks | `wasm-runtime.spec.ts › a component that imports sockets is refused` | black-box |
| C10, C17, JavaScript | `wasm-runtime.spec.ts › a JavaScript hook has no fetch` | black-box |
| C10, D3 | `wasm-runtime.spec.ts › an undeclared read is refused to the hook` | black-box |
| D3, Host functions | `wasm-runtime.spec.ts › a hook reads only its own tenant` | black-box (`TENANT_B_*`) |
| C14, C18, D6 | `wasm-runtime.spec.ts › a hook's clock reads the write's time` | black-box |
| R10, C12 | `wasm-runtime.spec.ts › a disabled module's hook does not run` | black-box |
| R2, R3 | `kn_core::extensions::it::hooks_run_in_order_and_chain` (collection hooks, then `*` hooks) | kn-core DB test |
| R3 | `kn_core::extensions::it::a_rejection_rolls_back_and_emits_nothing` | kn-core DB test |
| R4 | `kn_core::extensions::it::a_change_sets_only_declared_writes`, `::a_change_needs_the_principals_write_grant`, `::a_change_to_an_excluded_field_is_invalid_change`, `::a_hook_cannot_move_the_owner` | kn-core DB test |
| R4, Where calls run | `kn_core::extensions::it::the_commit_check_splits_caller_and_principal_fields` | kn-core DB test |
| C2 | `kn_core::extensions::it::a_changed_value_that_fails_validation_is_invalid_change`, `::caller_errors_win_over_invalid_change` | kn-core DB test |
| R11 | `kn_core::extensions::it::the_input_is_what_the_principal_reads`, `::protected_fields_never_reach_the_guest` | kn-core DB test |
| R12 | `kn_core::extensions::it::declarations_are_checked_against_the_principal` (`WASM_DECLARATION_INVALID`: an unreadable collection or field, an excluded `writes` field, a system collection) | kn-core DB test |
| R12 | `kn_core::extensions::it::capability_limit_is_checked_at_plan_and_enable` (`WASM_CAPABILITY_LIMIT`; a lowered limit keeps existing bindings) | kn-core DB test |
| R13, C16 | `kn_core::extensions::tests::runs_bindings_classifies_every_purpose_and_source`; `kn_core::extensions::it::every_record_of_a_bulk_write_runs_them` | kn-core unit test; DB test |
| R14 | `kn_core::extensions::it::every_call_is_counted_by_outcome` (in-memory exporter) | kn-core DB test |
| R15 | `core_wasm::tests::the_linker_links_exactly_the_allow_list`, `::no_state_survives_a_call` | kn-core unit test |
| R16 | `kn_core::extensions::it::validators_fail_closed` | kn-core DB test |
| C1 | slice 01's `INVALID_MANIFEST` case for an `http` hook (spec p4/01 Annex D `http-hook`) | slice 01's tests |
| C7 | `kn_core::extensions::tests::input_snapshot` (create, update, delete) | kn-core unit test |
| C8 | `kn_core::extensions::it::validators_run_after_core_validators_and_only_on_declared_fields`, `::a_validator_on_unreadable_fields_is_forbidden` | kn-core DB test |
| C9 | `kn_core::extensions::it::two_hooks_of_one_module_on_one_collection_both_run` | kn-core DB test |
| C3, D1 | `kn_core::extensions::it::system_collections_never_bind`, `::star_binds_every_user_collection_and_new_ones` | kn-core DB test |
| C13 | `kn_core::extensions::it::failures_open_no_breaker` (after many failures the next call still runs) | kn-core DB test |
| C15 | `kn_core::extensions::it::a_cascade_runs_child_delete_hooks`, `::a_lookup_clear_runs_no_hook` | kn-core DB test |
| C15, Where calls run | `kn_core::extensions::it::platform_deletes_run_no_hook` (DDL, retention, offboarding), `::uninstall_removes_bindings_first` | kn-core DB test |
| C18 | `kn_core::extensions::it::the_clock_is_the_stamp`, `::bulk_records_share_one_instant`, `::a_stamp_not_after_the_stored_one_moves_forward` | kn-core DB test |
| C19 | `kn_core::extensions::it::history_records_the_hooks_fields_with_the_principal` | kn-core DB test |
| R9 | `kn_core::extensions::it::ignore_lets_the_write_through_and_drops_the_change`, `::rejections_are_never_ignored` | kn-core DB test |
| C12, D7, rule 3 | `kn_core::extensions::it::a_stale_pod_retries_with_the_new_bindings`, `::a_stale_pod_never_runs_a_removed_binding` (a disabled hook's `conflict` and `change` never reach a stale pod's write); `kn_core::extensions::tests::bindings_change_only_in_config_changed` (scan) | kn-core DB test; unit test |
| D3 | `kn_core::extensions::it::reads_see_the_write_transaction`, `::an_undeclared_read_is_not_declared`, `::a_narrowed_grant_is_forbidden`, `::read_limits_are_enforced` (count, records, bytes: `limit-exceeded`) | kn-core DB test |
| Host functions | `kn_core::extensions::it::two_tenants_one_digest_read_only_their_own`, `::a_suspended_principal_reads_nothing` (`503 unavailable`) | kn-core DB test |
| Host functions | `kn_core::extensions::it::a_failed_read_rolls_back_to_its_savepoint`, `::a_read_is_bounded_by_the_remaining_deadline` | kn-core DB test |
| Host functions, D4 | `core_wasm::tests::host_calls_burn_fuel`, `::a_host_call_loop_ends_on_call_limit`, `::oversized_host_arguments_are_refused_before_copy` | kn-core unit test |
| C4–C6 | `kn_core::extensions::tests::error_documents` (snapshot of the four error bodies and `Retry-After`; a delete refusal has no `source`; a hidden field's pointer is `_record`) | kn-core unit test |
| C6 | `kn_core::extensions::it::input_too_large_does_not_start`, `::output_too_large_fails`, `::an_invalid_verdict_fails` (each case of → What the client sees) | kn-core DB test |
| R8 | `kn_core::extensions::tests::no_guest_text_reaches_the_answer` | kn-core unit test |
| Limits, Where calls run | `kn_core::extensions::it::the_write_budget_spans_every_call` (`deadline`), `::past_max_calls_is_call_limit`, `::bindings_compile_before_the_transaction` (one-connection pool: a compile never waits inside a transaction) | kn-core DB test |
| Limits | `kn_core::extensions::tests::effective_limits_are_the_lowest`, `::tenant_concurrency_is_capped_by_the_pool`, `kn_core::tests::write_budget_cross_check` | kn-core unit test |
| Limits | `kn_core::extensions::it::tenant_concurrency_waits_then_busy` | kn-core DB test |
| Limits | `kn_core::tests::wasm_settings_definitions` (each key, schema, default, scope; each schema maximum equals its `core_wasm::caps` constant) | kn-core unit test |
| C11, D4 | `core_wasm::tests::fuel_stops_an_endless_loop`, `::fuel_per_operation_is_pinned` (the fuel of a fixed sequence of operations, within a band) | kn-core unit test |
| D4 | `core_wasm::tests::the_deadline_stops_a_guest_stalled_in_a_host_call` (manual epoch) | kn-core unit test |
| C11 | `core_wasm::tests::memory_growth_past_the_cap_is_refused`, `::initial_memory_past_the_cap_is_refused`, `::table_growth_past_the_cap_is_refused`, `::a_stack_overflow_is_reported_as_stack` | kn-core unit test |
| C11 | `core_wasm::tests::process_memory_budget_refuses_growth`, `::tenant_memory_share_is_busy`, `::a_tenant_past_its_fuel_rate_is_busy` (manual clock) | kn-core unit test |
| Sandbox | `core_wasm::tests::no_state_survives_a_call` (a canary written by one tenant's call is not readable by the next, in the same slot), `::engine_config_snapshot` (fuel, epochs, NaN, `parallel_compilation` off, `async_stack_zeroing` on, proposals) | kn-core unit test |
| Sandbox | `core_wasm::tests::a_looping_guest_yields_at_every_epoch` (a counting executor counts the guest future's yields as the test advances the epoch by hand) | kn-core unit test |
| Sandbox | `core_wasm::tests::pool_exhaustion_waits_then_busy` | kn-core unit test |
| Install checks | `core_modules::fetch::it::a_refused_component_stores_nothing` (`INVALID_WASM_COMPONENT`, `meta.problem`) | kn-core DB test |
| Install checks | `core_wasm::check::tests::vectors` (every kn-protocol `wit/vectors/` case gives its expected code: `WASM_COMPONENT_INVALID`, `WASM_WORLD_UNSUPPORTED`, `WASM_WORLD_MISMATCH`, `WASM_IMPORT_NOT_ALLOWED`) | kn-core unit test |
| Install checks | `core_wasm::check::tests::refuses_sockets_and_http`, `::refuses_a_core_module`, `::refuses_an_unsupported_world`, `::refuses_past_the_pool_maxima`, `::static_caps_refuse_before_compile`, `::a_component_check_never_compiles` | kn-core unit test |
| Install checks | `core_wasm::tests::the_allow_list_covers_the_platforms_own_guests` (the stub, the engine with its adapter, the Rust SDK's output pass `check` and fit every default) | kn-core unit test |
| Compilation, D8 | `core_wasm::tests::a_worst_case_component_at_the_caps_compiles_within_budget` (one thread) | kn-core nightly test |
| Compilation | `core_wasm::cache::tests::keyed_by_digest_and_engine`, `::evicts_by_compiled_bytes`, `::one_compile_per_digest`, `::one_compile_per_tenant_in_flight`, `::tenant_compile_rate`, `::eviction_takes_from_the_tenant_over_its_share` | kn-core unit test |
| Compilation | `core_wasm::tests::a_stored_digest_mismatch_is_never_run`; `kn_core::extensions::it::warm_up_compiles_only_enabled_bindings` | kn-core unit test; DB test |
| C10 | `core_wasm::tests::the_file_system_has_no_preopens`, `::environment_and_arguments_are_empty`, `::stdout_becomes_capped_log_lines` | kn-core unit test |
| Host functions, Observability | `core_wasm::tests::log_caps_lines_and_bytes`; `kn_core::extensions::tests::guest_logs_are_escaped_and_capped` (control characters, backtrace names, `guest_level`, at most `warn`), `::guest_log_rate_per_tenant` | kn-core unit test |
| Observability | `kn_core::extensions::tests::telemetry_carries_no_record_value_or_tenant_label` (a canary value in the record; in-memory exporter) | kn-core unit test |
| D6, C14 | `core_wasm::tests::clocks_read_the_write_time`, `::a_sleep_burns_fuel_and_never_waits`, `::randomness_differs_per_call` | kn-core unit test |
| Determinism | `core_wasm::tests::nan_is_canonical` | kn-core unit test |
| D5 | `core_wasm::tests::compiled_code_is_never_written` (no file or row is written by a compile) | kn-core unit test |
| JavaScript, C17 | `core_wasm::engine::tests::the_vendored_engine_matches_its_digest`, `::a_bundle_runs_on_the_vendored_engine`, `::globals_are_absent` (`fetch`, `Intl`, `require`, …), `::dynamic_import_rejects`, `::math_random_differs_per_call`, `::missing_exports_allow` | kn-core unit test |
| JavaScript | `core_wasm::engine::tests::engine_outcomes_map` (syntax, exception, out of memory, stack overflow, invalid result), `::compile_is_bounded` (`wasm.compile.fuel`, bytecode bytes) | kn-core unit test |
| JavaScript, provenance | kn-core CI `engine-provenance`: rebuilds `kn-js-engine` from the tag BUILD.md names and compares its digest with the vendored one | kn-core CI |
| JavaScript | `kn_js_engine` tests: `compile_refuses_an_import`, `the_binding_maps_every_verdict`; CI builds it twice with one digest | kn-sdk-rust unit test |
| Guest SDK | `kn_extension::tests::defaults_allow`, `kn_extension` CI: the stub builds for `wasm32-wasip2` twice with one digest | kn-sdk-rust |
| Guest SDK | `@kn/extension` tests: `bundle makes one module without import`, `test runs a bundle on the pinned engine` | kn-sdk-web |
| WIT | kn-protocol CI: `wasm-tools component wit` parses `wit/kn-extension/`; the vectors' expectations are valid | kn-protocol |

## 7. Contracts touched

- **kn-protocol `wit/kn-extension/`**, new: `types.wit`, `log.wit`, `records.wit`, `hooks.wit`,
  `validators.wit`, `write.wit` (the world), `javascript.wit` and `js-engine.wit`. The text is in
  → The WIT world.
- **kn-protocol `wit/README.md`**, new. It holds the JSON forms of records and settings, the
  JavaScript binding, the protocol constants, the versioning rule and the allowed WASI imports.
- **kn-protocol `wit/vectors/`**, new: components and bundles, each with its expected `check` code
  (→ The conformance stub).
- **kn-protocol `module/manifest.schema.json`** (slice 01's file, `2.0.0-draft`): the hook and
  validator fields and the component's `world` enum, `type` and `limits`, as → Capabilities defines
  them. An example `wasm-hook-and-validator`, and an invalid example `wasm-writes-on-star`.
- **kn-protocol error catalog**: `MODULE_REJECTED` (422), `MODULE_CONFLICT` (409),
  `MODULE_FAILED` (422) and `MODULE_UNAVAILABLE` (503), with their `meta` members and the `reason`
  values. `INVALID_WASM_COMPONENT` (422, `meta.file`, `meta.problem`). The check codes of → Install
checks, as `meta.problem` values and as plan blocker codes.
- **Settings**: the 28 `wasm.*` definitions in kn-core's `metadata/system/platform/setting-definitions.json`,
  and a change to slice 01's `modules.wasm.max-component-bytes`: default 4 MiB, scopes `P T N`,
  protected. The cross-check of `wasm.write.budget-ms` with `api.request-timeout-seconds` and
  `db.idle-in-transaction-timeout-ms` (→ Limits).
- **Bootstrap**: `KN_WASM_POOL_SLOTS`, `KN_WASM_THREADS`, `KN_WASM_COMPILE_THREADS` and
  `KN_WASM_MEMORY_MIB` in kn-core's declared variables.
- **The write pipeline** (kn-core): one instant per request, stamped at stage 9 (C18); the binding
  version read before the first call (C12); the split commit check (→ Where calls run).
- **History** (kn-protocol's history schema, spec p2/30): `moduleChanges: [{principal, fields}]` on
  a version row (C19).
- **What this slice needs from slices 01, 02 and 03**:
  - slice 01's version-file call `ComponentSource::load(version, component)` (spec p4/01 C15), and
    its fetch calling `core_wasm::check` after each component's digest (its Annex B step 3);
  - slice 02's service principal per install, whose consented `permissions` the record reads use
    (spec p4/02 C15);
  - slice 03's apply writing and deleting `module_wasm_binding` rows and bumping the bound
    collections' versions in the install's transaction;
  - slice 03's plan calling `core_wasm::check` and `extensions::check_declarations` and listing
    their codes as blockers, and its enable rerunning the tenant checks;
  - slice 03's consent stating what a capability's `reads` may disclose (→ What the client sees),
    explicitly for a collection guests can write;
  - slice 03's uninstall deleting the bindings before it removes package data.
- **No event type, OpenAPI path or AsyncAPI channel changes.** Wasm calls have no route.

## 8. Docs to update

- **kn-core**:
  - `CLAUDE.md`: the package map rows for `core-wasm` and `extensions`, marked security paths.
  - `.claude/docs/wasm.md` (new): the engine config, pool, limits, compile and cache, bindings and
    stages.
  - `docs/runbooks/wasm.md` (new): the metrics, a stuck or slow module, `busy` and pool sizing, a
    digest mismatch, guest logs, wasmtime advisories.
  - `.claude/docs/settings.md`: the `wasm.*` settings.
- **kn-protocol**: `CLAUDE.md` (the `wit/` directory, its CI) and `wit/README.md`.
- **kn-sdk-rust**: `CLAUDE.md` (`kn-extension`, `kn-js-engine`, the stubs, the guest lint rule)
  and each crate's README.
- **kn-sdk-web**: `CLAUDE.md` and `packages/extension/README.md`.
- **kn-dev**:
  - `CLAUDE.md` rule 10's list: the line of → Security paths, unless slice 02 added it.
  - Each repo's `.github/CODEOWNERS`: the entries of → Security paths.
  - `acceptance/modules/README.md`: this slice's cases in its inventory table, and its
    environment.
  - `inventory/features.yaml`: `core.modules.invocation` names slice p4/11 for its hooks half.
    It turns green when slices 04 and 11 are both built.
  - This status line.
  - README row 11's Spec column.

## 9. Review

The reviewer bot reviewed this spec at 2f4403e on 2026-11-11 (kn-dev#508 comment 6807385650: 4
blockers, 15 major, 5 minor). Every finding is accepted and answered in this revision:

| Finding | Answer |
|---|---|
| B1 compiling hostile code is unbounded in time, memory, CPU share and repeats | Engine config (`parallel_compilation` off); Install checks (a component is validated, never compiled, at fetch and plan; static caps); Compilation (the compile pool `KN_WASM_COMPILE_THREADS`, one compile in flight and `wasm.compile.max-per-hour-per-tenant` per tenant, the tenant's cache share, warm-up of enabled bindings only); Limits (the `wasm.compile.*` settings; `modules.wasm.max-component-bytes` 4 MiB, `P T N`, protected); D8; nightly test `a_worst_case_component_at_the_caps_compiles_within_budget` |
| B2 guests can exhaust a replica's memory and CPU across tenants | One call steps 1–2 (the tenant fuel bucket, the process budget `KN_WASM_MEMORY_MIB` and the tenant's share, `busy`); Guests run on their own threads (`KN_WASM_THREADS`, the epoch thread, reads on the write's task); Limits (tenant concurrency capped by the pool); C11; tests `process_memory_budget_refuses_growth`, `a_tenant_past_its_fuel_rate_is_busy` |
| B3 `change` and the input bypass field protection, the owner stage and validator gating | Capabilities (`writes` excludes protected, owner, computed and system fields; validator `fields` must be readable); stage 6b (exclusions rechecked per call, owner untouched, split commit check, history with the principal); The input (protected fields never reach a guest); validators (`forbidden`); C19; tests in §6 under R4, R11, C8, C19 |
| B4 the spec and cases contradict slice 01's v2 schema and p4/02 C15a | Answered by 6122428, a6e65f0 and 554d66a: manifest v2 with `package`, `wasmComponents[]` `{key, path, sha256, world, type?, limits?}`, `wasm: {component}`, `permissions`, hook `events`; an `http` hook is slice 01's `INVALID_MANIFEST` `enum` (spec p4/01 d4cb714, Annex D `http-hook`); C1 |
| M5 host work burns no fuel; host arguments copied before caps | Host functions (fuel per call and per byte, `wasm.write.max-host-calls`, lazy `WasmStr`/`WasmList` length checks, the verdict's size before parsing); Limits; D4; tests `host_calls_burn_fuel`, `a_host_call_loop_ends_on_call_limit`, `oversized_host_arguments_are_refused_before_copy` |
| M6 host reads share the transaction with no savepoint or statement bound | How the verdict joins the transaction (a savepoint per read, `SET LOCAL statement_timeout` at the remaining deadline, rollback on error, `503 unavailable` if a savepoint cannot be restored, no abandoned read); tests `a_failed_read_rolls_back_to_its_savepoint`, `a_read_is_bounded_by_the_remaining_deadline` |
| M7 one write can hold its connection far past 5 s; compile waits take a second connection | Where calls run → Before the transaction (bindings resolved and code compiled before `begin_tenant`, pinned; `503 compiling` at once inside); One budget per write (`wasm.write.budget-ms`, `wasm.write.max-calls`, the settings cross-check); Limits (the "half of idle" rule dropped); tests `the_write_budget_spans_every_call`, `bindings_compile_before_the_transaction` |
| M8 "in force on every pod" is false for `409` and `503` | Compilation → bindings (the version read before the first call on a bound collection and the restart; C21 for added bindings); C12; D7; the disable case writes `conflict` and `change`; test `a_stale_pod_never_runs_a_removed_binding` |
| M9 the principal's `ReadScope` does not exist; host isolation across tenants on one `InstancePre` | Host functions (`extensions::principal_scope`: `ACTIVE`, not retired, install enabled, `Amr::Service`, the pinned bundle version; per-call state in the `Store`, capture-free closures); tests `two_tenants_one_digest_read_only_their_own`, `a_suspended_principal_reads_nothing`; black-box `a hook reads only its own tenant` |
| M10 verdicts pass what the principal reads to every caller; pointers ignore field security | What the client sees (a hidden field's pointer is `_record`; consent states the disclosure, explicitly for guest-writable collections; `change` only through the caller's projection); §7 slice 03 hand-off |
| M11 the time claims do not match the pipeline; WASI leaves a real timer | Determinism (one instant per request stamped at stage 9, +1 µs rule, monotonic clock 0 with ready pollables, "same verdict" given the same limits); WIT `now`; C18; tests `the_clock_is_the_stamp`, `a_sleep_burns_fuel_and_never_waits` |
| M12 the WASI list may refuse the platform's own guests; linking could add sockets | Allowed imports (`0.2.x` up to the host's, `terminal-*` as no terminal, the list built from the platform's guests, interface-by-interface linking, never `add_to_linker_*`); tests `the_linker_links_exactly_the_allow_list`, `the_allow_list_covers_the_platforms_own_guests` |
| M13 the engine path leaves error mapping, compile limits and the size budget open | JavaScript (compile on the compile pool under `wasm.compile.fuel`, the memory cap and `wasm.compile.max-bytecode-bytes`; bytecode counts toward memory; the engine outcomes table; no QuickJS memory limit; input default 256 KiB; `import()` rejects); Guest SDKs (`kn-extension test` has no fuel, cap, frozen clock or NaN canonicalization; `kn-conformance` is the authoritative run); tests `engine_outcomes_map`, `compile_is_bounded` |
| M14 nothing ties the vendored engine to its source | JavaScript → provenance (BUILD.md inputs, the CI rebuild and digest match, CODEOWNERS on `crates/core-wasm/engine/`, `cargo deny`, advisories); test `engine-provenance` |
| M15 hard caps are data outside the security paths; one setting exceeds the pool; a hardcoded knob | Limits (hard caps are `core_wasm::caps` constants with a test against the schema maxima; tenant concurrency at most ¾ of the pool; compile threads are bootstrap; a lowered limit keeps bindings and enable rechecks) |
| M16 the skip rule contradicts the actor model; WIT enums do not match kn-core | Who runs them (`extensions::runs_bindings`, every purpose and source classified); WIT `caller-kind` and `change-source` (generated from kn-core's enum); C16; test `runs_bindings_classifies_every_purpose_and_source` |
| M17 which delete paths run before-delete hooks is unspecified | Which deletes run before-delete hooks (record, bulk, cascade children yes; lookup clear, DDL, retention, offboarding, uninstall's package data no; uninstall deletes bindings first); tests `platform_deletes_run_no_hook`, `uninstall_removes_bindings_first` |
| M18 rules, changes and refusals without tests; wall-time tests | §6: rows for R12, R14, R15, R16, C1, C9, C13, C17, every check code, every reason, telemetry without record values or tenant labels, two black-box cross-tenant cases, `deep` and `bad-verdict` cases; fuel per operation and a counting executor replace wall time |
| M19 cases flaky, under-asserting or gated on the wrong slices | The cases: no wall-clock thresholds; `a hook allows a write` maps to R1 (R3 and C7 are kn-core tests); a describe-level skip unless slices 01–03 are built; The conformance stub (`stub-net` implements `write`, so its import is its only fault) |
| m20 R2 and C7's reference claims are inaccurate | R2 (collection hooks, then `*` hooks, each by `order`) and stage 6b; C7 (`previousRecord` and `changedFields` are sent today) |
| m21 error shapes and stage order unclear | What the client sees (no `source` on a delete refusal); stage 7 (the caller's `400` errors win); Host functions (a read past the bytes is `limit-exceeded`); validators run "at the end of stage 8" |
| m22 logs can be injected into and flooded | Observability → Logs (escaped control characters, backtrace names at most 128 characters and 20 frames, guest lines at most `warn` with `guest_level`, `wasm.log.max-lines-per-minute-per-tenant`, `kn.wasm.log.dropped`) |
| m23 pool hygiene stops at linear memory | Engine config (`async_stack_zeroing` on); the pool (the table cap, refused by the limiter); Guests run on their own threads (the epoch OS thread); test `table_growth_past_the_cap_is_refused`, `engine_config_snapshot` |
| m24 CODEOWNERS and part of the path list missing | Security paths (CODEOWNERS for `extensions/`, `core-wasm/engine/`, `wit/`, `kn-js-engine/`; the binding version read in `crates/core-api/src/records.rs`; the split commit check); the rule 10 line |

## 10. Build notes

What the build decided where this spec left room, and what it left. The first part (2026-11-12:
kn-protocol#191, kn-core#230) built the contracts and the sandbox crate; the second (2026-11-13:
kn-core#243, kn-sdk-rust#83, kn-sdk-web#79, kn-protocol#205 and #206) built the bindings, the
settings, the wiring, the JavaScript engine and the guest SDKs.

### Decided in the build

| # | Decision | Why |
|---|---|---|
| N1 | **The verdict is lifted when the export returns**, as plain strings, not through `WasmStr`/`WasmList` views read later. | wasmtime 50 runs the guest's post-return inside the call, which frees the verdict: a lazy view then reads freed guest memory. The memory cap bounds what a guest can make the host copy, and the size is still checked against `wasm.write.max-output-bytes` before a `change` is parsed (→ Host functions). Host function *arguments* stay lazy views, measured before they are copied. |
| N2 | **Host-call fuel is a debt settled at the next `log` or `records` call**, and checked at every host call and at the end. | wasmtime's call hook, the only place that sees every host call (WASI included), cannot change a store's fuel. The outcome is the same: a call whose own fuel plus host fuel passes its limit ends on `fuel`. |
| N3 | **`memory` and `busy` are told apart by the limiter's last refusal**, not by the trap. | A Rust guest that cannot allocate aborts with `unreachable`. A refusal at the call's cap makes a later trap `memory`; one at the process's budget or the tenant's share makes it `busy`. |
| N4 | **`stack` is wasmtime's stack-overflow trap.** A guest that overflows its own shadow stack inside linear memory traps as `trap`. | The host cannot tell a shadow-stack fault from any other out-of-bounds access. The JavaScript engine reports its own (`InternalError: stack overflow`) when it lands. |
| N5 | **`check`'s order**: a component at all, the static caps and pool maxima, validation, the declared `world`, the exports, then the imports. | A component built against another major version fails as `WASM_WORLD_MISMATCH` (its exports), not on its imports; kn-protocol's vector `world-2-declared-1` pins it. |
| N6 | **The per-component maxima**: 1 memory of at most 512 MiB, 8 tables of at most 100 000 elements, 32 core instances (`core_wasm::caps`). | What the Rust guest's output needs, with room for the engine's adapter. |
| N7 | **`kn:extension/types` is an allowed import**, linked as an empty instance. | Every component of the world imports it for its types. |
| N8 | **A manifest whose hook on `*` declares `writes` is `INVALID_MANIFEST`, constraint `writesOnStar`**, at `/hooks/<n>/writes`. | → Capabilities says `writes` is refused with `["*"]`; the refusal needed a constraint code. |
| N9 | **The fetch applies the default static caps**, not the tenant's `wasm.compile.*` values. | Those settings are not defined yet. The plan and every compile will apply the tenant's. |
| N10 | **kn-core's tests run a probe guest** (`crates/core-wasm/tests/guest`, vendored as `tests/probe.wasm`), not kn-sdk-rust's stub. | The guest SDK is not built. The stub replaces the probe when it is. |
| N11 | **The working directory a Rust guest sees is `/`**, though the host gives none. | wasi-libc's own default. With no preopen it opens nothing. |

| N12 | **The DB tests of §6 are `kn_core::authz_it::module_installs::wasm::*`**, not `kn_core::extensions::it::*`, and the engine tests are `core_wasm::js::tests::*`, not `core_wasm::engine::tests::*`. Several §6 names are one test there (the table below). | The install harness (a real fetch, plan and apply against a local HTTPS host) is private to `authz_it::module_installs`. One test that installs once and checks several rules costs one database, not six. |
| N13 | **A session per request, not a bulk route.** `WriteSession` (kn-core `core_metadata::extensions`) is one request's instant, budget and call count; every write of the request shares it, a cascade's children included. | kn-core has no bulk write route. When one lands it passes its session to each record's write and R13 and C18 hold as written. |
| N14 | **`write.locale` is `en`.** | The record entry carries no caller locale yet. |
| N15 | **The principal's projection keeps no computed field**, besides no protected one: `before` and `after` hold the stored, readable, non-computed fields. A principal that reads none of a collection (a `*` hook on a collection its grants do not name) is given the record's `id` and an empty `changed`. | The projection is spec p4/05's (`reader_projection`): what an event's delivery holds. A formula or rollup value is not in the write's `Record`. |
| N16 | **A read is the record entry's list or get** as the principal (`core_api::records::tool_call` with `module_read`), each in a savepoint under `TenantTx::bound_statements` at the call's remaining deadline. After a failed read the write's transaction is probed; if it cannot run a statement the write fails `503 unavailable` whatever the policy. | One read path for the API, flows and modules. |
| N17 | **The definition version is read twice**: by the record entry before any stage (a moved version restarts the attempt from the database, C12), and by the runtime once per collection and request, which covers a cascade's children (a moved version there answers `503 DATABASE_BUSY`, which the entry retries within its wait). | The entry resolves only the request's own collection. |
| N18 | **A changed value that stage 7 refuses is `invalid-change` even under `failurePolicy: ignore`.** A `change` the hook may not make (outside `writes`, an excluded field, no grant) is dropped under `ignore`. | Stage 7 runs after every hook: dropping one hook's change there would need the stages run again. |
| N19 | **The budget cross-check** refuses a write of any of the three settings with code `crossCheck` at `value` (`400`), and compares the written value with the two others as the write's view resolves them. | The check is `core_settings::hooks::budget_refusal`. |
| N20 | **`service()` reads `KN_WASM_*` itself** (`config::wasm_bootstrap_from_env`); `kn-core serve` and `kn serve` take no new argument. | `kn` needs no code change for this slice: a pin bump is pin-only, and `kn::DECLARED_VARS` takes the names from `kn_core::config::VARS`. |
| N21 | **The engine builds for `wasm32-wasip1`** with the preview1 reactor adapter (wasmtime 50.0.2's), on `rquickjs` 0.15.0 and quickjs-ng 0.18.0, with no javy (2026-12-22: RUSTSEC-2026-0709 needs `rquickjs-sys` 0.15, and no released javy takes it). wizer, the adapter and `wit-component` are library dependencies of the engine's build tool, pinned by its `Cargo.lock`. | → Guest SDKs allows the adapter. kn-sdk-rust `crates/kn-js-engine/BUILD.md`. |
| N22 | **A JavaScript stack overflow is wasmtime's trap**, never `InternalError: stack overflow`: QuickJS's own check is off (quickjs-ng 0.18 no longer compiles it out under WASI, so the engine sets the limit to none). Out of memory is `exception("InternalError: out of memory")`, which the host maps to `memory` by its text; a bundle that catches it answers its own verdict. | What the engine does. |
| N23 | **A JavaScript bomb at the default limits ends on `fuel`**, not `memory`: QuickJS burns fuel faster than it fills 64 MiB. | Measured (`core_wasm::js::tests::engine_outcomes_map` lowers the cap to see `memory`). |
| N24 | **A bundle's exported functions may be `async`**; a promise that never settles is `invalid-result`. `console.debug` exists. `kn.records.get` answers `undefined` for none. | Needed to observe `import()` rejecting; the rest is the engine's binding. |
| N25 | **A bundle's check at fetch is its text only** (UTF-8, no `import` declaration, the world). The engine's `compile` runs at the plan (`contributors::wasm::BundleCheck`) and at every process's first use, not at fetch. | The fetch has no tenant share to charge a sandboxed call to; the plan has. Nothing is installed from a fetch alone. |
| N26 | **`@kn/extension` transpiles the engine with `@bytecodealliance/jco-transpile` 0.21.0** and bundles with rolldown; `kn-extension bundle` also runs the engine's `compile` on its output. `defineExtension` always returns all three functions. | The umbrella `jco` package pulls a wasm toolchain onto the author's machine. |
| N27 | **The stubs have one more behavior, `log`** (one line at each level, then allow), and the details §1 left open: `conflict` is code `STUB_CONFLICT`, `keep` refuses a delete with `STUB_KEPT`, the validator's code is `STUB_BAD_CODE`, `bad-verdict` names `no_such_field`, `read` is `find(code, "", 10)`. | kn-sdk-rust `crates/kn-extension/stub`. |
| N28 | **Consent's `capabilities` entries** carry `kind`, `key`, `runtime`, `collections`, `events` or `operations`, `reads`, `writes`, `disclosesReads` and `guestWritable`. `guestWritable` is always empty. | The plan does not read which collections grant guests create or edit; see "Left". |

| N29 | **The principal's scope is judged on the definition the authorization bundle serves.** A cascade's child collection is read from the database with no authorization stamp; the runtime resolves the stamped one before it builds the input or checks a `change`. | Found by `a_cascade_runs_child_delete_hooks`: on an unstamped collection the principal read nothing, a hook keyed on a field was given the record's id only, and the cascade passed (C15). Fixed in kn-core#243 before it merged. |

| N30 | **The stub module of slice 10 carries the stubs**: kn-sdk-rust `crates/kn-module-stub/version-wasm/wasm/` (`kn-extension-stub.wasm`, `stub.js`), declared as two hooks and a validator on `conformance_stub_wasm_items` (kelta-io/kn-sdk-rust#87). The black-box cases here serve the vendored builds through the suite's own fixture instead, each case with its own module id. | A case needs its own collection and limits; the stub module has one. |
| N31 | **kn-core's cargo builds are capped at 8 jobs** (`.cargo/config.toml`). | The CI runner pod sees 48 cores with a 10 GiB limit; with wasmtime and cranelift in the graph a cold build's parallel jobs passed it and the runner was lost three times. |

### How §6's rows are tested

| §6 names | Test |
|---|---|
| `hooks_run_in_order_and_chain`, `two_hooks_of_one_module_on_one_collection_both_run` | the same names in `module_installs::wasm` |
| `a_rejection_rolls_back_and_emits_nothing`, `the_clock_is_the_stamp`, `history_records_the_hooks_fields_with_the_principal`, `past_max_calls_is_call_limit`, `a_stale_pod_never_runs_a_removed_binding`, `star_binds_every_user_collection_and_new_ones`, `platform_deletes_run_no_hook`, `the_input_is_what_the_principal_reads` | the same names |
| `a_change_sets_only_declared_writes`, `a_change_to_an_excluded_field_is_invalid_change`, `a_changed_value_that_fails_validation_is_invalid_change` | `a_change_sets_only_what_the_hook_may` |
| `ignore_lets_the_write_through_and_drops_the_change`, `rejections_are_never_ignored`, `validators_fail_closed` | `ignore_lets_a_failure_through_and_never_a_rejection` |
| `failures_open_no_breaker`, `an_invalid_verdict_fails` | `failures_answer_a_static_422_and_open_no_breaker` |
| `validators_run_after_core_validators_and_only_on_declared_fields` | `validators_run_only_on_declared_fields` |
| `reads_see_the_write_transaction`, `an_undeclared_read_is_not_declared` | `reads_go_through_the_principal` |
| `system_collections_never_bind`, `declarations_are_checked_against_the_principal`, `capability_limit_is_checked_at_plan_and_enable` | `star_binds_every_user_collection_and_new_ones`, `declarations_and_the_capability_limit_are_checked_at_the_plan`, `core_modules::contributors::wasm::tests::*` |
| `uninstall_removes_bindings_first`, `a_stale_pod_retries_with_the_new_bindings` | `a_disabled_or_uninstalled_modules_hook_does_not_run` (each case writes right after its install, before the registry heard of it) |
| `every_call_is_counted_by_outcome`, `a_stored_digest_mismatch_is_never_run`, `warm_up_compiles_only_enabled_bindings` (the compile half) | `kn_core::extensions::tests::code::*` |
| `caller_errors_win_over_invalid_change`, `the_commit_check_splits_caller_and_principal_fields` (the caller's fields are admitted at stage 0, a hook's against its principal per call) | `core_metadata::extensions::tests::*`, `a_change_sets_only_what_the_hook_may` |
| `core_wasm::engine::tests::*` | `core_wasm::js::tests::*`, same names |
| `write_budget_cross_check` | `core_settings::hooks::budget_tests::write_budget_cross_check` |
| `a_cascade_runs_child_delete_hooks`, `a_suspended_principal_reads_nothing`, `the_write_budget_spans_every_call`, `read_limits_are_enforced` | the same names |
| `input_too_large_does_not_start`, `output_too_large_fails` | `input_and_output_past_their_caps_fail` |
| JavaScript black-box and the bundle | `module_installs::wasm::a_javascript_bundle_runs_on_the_engine` |

### Left

| What | Why | Where it goes |
|---|---|---|
| No black-box case of `acceptance/modules/tests/wasm-runtime.spec.ts` has run | They need a kn-core release with kn-core#243 pinned in `kn` and the distribution | The gate slice (p4/15), or the first stack on that pin with `KN_SLICES` naming `p4/11` |
| These §6 rows have no test of their own: `a_change_needs_the_principals_write_grant`, `a_hook_cannot_move_the_owner`, `protected_fields_never_reach_the_guest`, `a_validator_on_unreadable_fields_is_forbidden`, `a_narrowed_grant_is_forbidden`, `two_tenants_one_digest_read_only_their_own`, `a_failed_read_rolls_back_to_its_savepoint`, `a_read_is_bounded_by_the_remaining_deadline`, `a_lookup_clear_runs_no_hook`, `bindings_compile_before_the_transaction`, `tenant_concurrency_waits_then_busy`, `bulk_records_share_one_instant`, `every_record_of_a_bulk_write_runs_them`, `a_stamp_not_after_the_stored_one_moves_forward` (it is `pipeline::tests::updated_at_strictly_increases`) | The code is written for each; the sandbox halves (limits, reads' caps, two tenants on one digest) are `core_wasm` tests. The DB cases need a grant narrowed after consent, a protected or owner field, a master-detail pair or a one-connection pool in the install harness | A follow-up test PR in kn-core before the Phase 4 gate |
| Consent does not ask explicitly about a guest-writable collection (N28) | The plan does not read guest grants | Slice 09's consent dialog, with the plan's `guestWritable` filled |
| The nightly worst-case compile test has no CI caller | Not added | kn-core's nightly suite |
