# P4.11 — The wasm runtime: `core-wasm`, the WIT world `kn:extension`, module write hooks and validators

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-11).
> Security slice: the reviewer bot reviews this spec, and its findings are answered in §9 before
> the PR merges. The code PRs touch security paths (→ Security paths).
> **Repos:** kn-core (crate `core-wasm`: the engine, the instance pool, the limits, the component
> check, the host functions' sandbox side; `kn-core/src/extensions/`: the bindings, the pipeline
> stages, the record reads; the settings), kn-protocol (the WIT package `kn:extension@1.0.0`, its
> JSON mapping and its check vectors; the manifest changes of → Capabilities), kn-sdk-rust (the Rust
> guest crate `kn-extension`, the JavaScript engine component `kn-js-engine`, the wasm stub),
> kn-sdk-web (`@kn/extension`, the JavaScript guest SDK), kn-dev (`kn` wiring, the wasm fixtures and
> `acceptance/modules/tests/wasm-runtime.spec.ts`) · **Extractor session:** the p4/11 extractor
> session, 2026-11-11 · **Implementer session:** —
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
Spike c is [`spikes/c-wasm-scripts/RESULT.md`](../../spikes/c-wasm-scripts/RESULT.md).

## 1. Scope

Inventory row: `core.modules.invocation`, its hooks half: a module's synchronous write hooks and
validators. Slice 04 does the row's calls half (actions, schedules, settings per call). No other row
is in scope. No module uses wasm today (README → What production uses), and tenant scripts build on
this runtime right after Phase 4 (spec p3 → Decisions, Q2).

This slice builds the one sandbox in core (README design call 10) and its first consumers:

- **`core-wasm`**, a kn-core crate on wasmtime. Every call gets fuel, a memory cap, an epoch
  deadline and a fresh instance from a pre-initialized pool. The host offers no ambient network and
  no file system. It offers only the functions the capability declared.
- **The WIT package `kn:extension@1.0.0`** in kn-protocol: the world `write` (hooks and validators)
  and the internal world `js-engine`.
- **`runtime: wasm` hooks and validators**, pinned by `sha256`, running inside the write's
  transaction. A sync hook never runs over HTTP (design call 6).
- **Two guest SDKs.** Rust: the `kn-extension` crate on `wit-bindgen`. JavaScript: `@kn/extension`,
  whose bundles run on kn's own engine component, built on javy's QuickJS.
- **The wasm stub.** One stub component and one stub bundle exercise every verdict and host
  function. The stub module (slice 10's `kn-conformance`) carries them, and the black-box cases
  install it.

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
  - Every proposal the guest SDKs do not need is off: threads, shared memory, `memory64`, GC,
    exception handling, stack switching, wide arithmetic, custom page sizes.
  - The engine config's fingerprint is part of every compiled-cache key.
- **The pooling allocator is the instance pool.**
  - It has `KN_WASM_POOL_SLOTS` slots (bootstrap; → Limits).
  - Each slot holds one component instance. A slot has at most one linear memory of at most
    512 MiB (the hard cap), plus the tables and core instances the SDKs' outputs need.
  - Those per-component maxima are engine constants. The implementer records them in the crate
    docs. A component past them is refused at install (`WASM_COMPONENT_INVALID`).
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
  1. It waits for a pool slot (`wasm.slot-wait-ms`) and a slot of the tenant's share
     (`wasm.max-concurrent-per-tenant`).
  2. It sets the store's fuel, a `ResourceLimiter` with the memory cap, and the epoch deadline.
  3. It instantiates, calls `entry` with `input`, and reads the result.
  4. It reports the outcome (→ Outcomes), the fuel used, the peak memory and the duration.
- **Yielding.** A running guest yields its tokio worker at every epoch tick (10 ms, an engine
  constant: the deadline's resolution). It traps when its deadline passes. Host functions are
  async. So a looping guest delays no other task by more than one tick.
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

    enum caller-kind { user, service, platform-admin, guest, platform }

    record caller {
        kind: caller-kind,
        /// The user id (a UUID) for every kind but `platform`.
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
        /// `API`, `WORKFLOW`, `APPROVAL` or `IMPORT` (spec p1/03 history sources).
        change-source: string,
        /// The caller's locale (BCP 47), for messages.
        locale: string,
        /// The write's time, RFC 3339 UTC with microseconds: what the clocks read.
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
  - It is a Rust component implementing `kn:extension/js-engine@1.0.0`, on the crates of javy 9.x
    (QuickJS). Spike c chose that engine.
  - It is pre-initialized with wizer, so the QuickJS runtime is in its snapshot.
  - kn-core vendors the built engine at `crates/core-wasm/engine/kn-js-engine.wasm`, with its
    `sha256` and the kn-sdk-rust tag that built it.
  - At startup, `core-wasm` checks the vendored engine's digest. A mismatch refuses to start (`78`).
- **A bundle** is one UTF-8 ES module with no `import`. It exports one or more of `beforeSave`,
  `beforeDelete` and `validate`.
  - Its manifest entry pins its bytes by `sha256` like a component's (→ Capabilities).
  - `compile` runs once per process per bundle digest, in a sandboxed engine call under the write
    limits. It yields QuickJS bytecode and the export list.
  - The bytecode is held only in the compiled cache, keyed by (bundle digest, engine digest). It is
    never stored or shared (→ Compilation).
  - Each call runs the bytecode on a fresh engine instance.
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
- **Globals.**
  - `kn.log(level, message)` and `console.log` / `info` / `warn` / `error` become `log` lines.
  - `kn.records.get(collection, id)` and `kn.records.find(collection, filter, limit)` are
    synchronous for the guest. They return a value, or throw an `Error` whose `name` is the
    `read-error` case in camelCase (`notDeclared`, `forbidden`, …).
- **Absent:** `fetch`, `XMLHttpRequest`, `WebSocket`, `require`, `process`, `Javy`, `WebAssembly`,
  `setTimeout`, `performance`, `Intl`. Spike c §6 lists what javy's build exposes; the engine
  removes the rest.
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
| `validators[].fields` | field names. The validator runs only when one of them changes (default: every write of its operations) | C8 |
| `reads` (hooks and validators) | collection names (default none) | the host functions a capability may use are those it declares, and consent shows them |
| `writes` (hooks) | field names, each a field of every collection the hook lists (default none; refused with `["*"]`) | what a `change` verdict may set, shown at consent |
| `permissions` | spec p4/02's (the principal's requested grants). Every `reads` collection needs read in it, and every `writes` field needs write (`WASM_DECLARATION_INVALID`) | consent is the grant (design call 4) |
| `egress` | grants a wasm capability nothing: wasm code has no network (→ Host functions) | slice 04's, for HTTP calls |

Consent (slice 03) shows, for each capability: its kind, its collections, its events or operations,
its `reads` and its `writes`. A binding never exceeds what was consented. An upgrade that widens
`reads` or `writes`, or adds a capability, asks consent again (slice 03).

### Install checks

`core_wasm::check(code, declared)` is the gate for code. `declared` is the component's manifest
entry and the capabilities that name it. It runs three times:

- **At fetch** (spec p4/01 Annex B step 3), right after the component's digest: the checks that need
  only the version (every code below but the last two). A refusal is `422 INVALID_WASM_COMPONENT`
  (new in `errors.yaml`) with `meta.file` (the component's path), `meta.problem` (the code) and a
  detail naming the import, export or limit, and nothing is stored. The digest and the size are slice
  01's own checks before it (spec p4/01 C17, C19): a wrong digest is `422 MODULE_DIGEST_MISMATCH`,
  and code over `modules.wasm.max-component-bytes` (default 16 MiB, kept) is `502
  MODULE_FETCH_FAILED` `TOO_LARGE`.
- **At slice 03's install plan**, at every install and upgrade: every check, the tenant's too, since
  the engine may have changed since the fetch. A failure is a plan blocker with its code, a pointer
  into the manifest and the same detail.
- **At every compile** (→ Compilation).

A detail never holds code bytes.

| Code | When |
|---|---|
| `WASM_COMPONENT_INVALID` | not a valid component (a core module is refused), or it does not compile, or it is past the pool's per-component maxima; a bundle that is not UTF-8, has an `import`, or does not compile on the engine (the engine's syntax text, capped at 1000 characters, is in the detail) |
| `WASM_WORLD_UNSUPPORTED` | the `world` is not a version this platform offers |
| `WASM_WORLD_MISMATCH` | a component does not export the world's `hooks` and `validators` with the world's types; a bundle exports none of the functions its capabilities need |
| `WASM_IMPORT_NOT_ALLOWED` | a component imports anything outside the allowed set below, e.g. `wasi:sockets/*`, `wasi:http/*`; the detail names the first such import |
| `WASM_CAPABILITY_LIMIT` (plan only) | the install would bind more than `wasm.write.max-capabilities-per-collection` capabilities to one collection, counting every enabled install's and `*` |
| `WASM_DECLARATION_INVALID` (plan only) | `reads` names a collection the install's principal may not read; `writes` names a field the principal may not write, or a system-maintained, identity, audit or tenant field (R12) |

The **allowed imports** are the closed set below. A component importing anything else is refused
(`WASM_IMPORT_NOT_ALLOWED`): no ambient network, no file system, no other host surface.

- `kn:extension/log` and `kn:extension/records` at `1.x`.
- WASI 0.2: `wasi:cli/environment`, `exit`, `stdin`, `stdout`, `stderr`; `wasi:clocks/wall-clock`
  and `monotonic-clock`; `wasi:random/random`, `insecure` and `insecure-seed`; `wasi:io/error`,
  `poll` and `streams`; `wasi:filesystem/types` and `preopens`.

They are linked as follows:

| Interface | Linked as |
|---|---|
| `wasi:cli/environment` | no variables, no arguments, no working directory |
| `wasi:cli/stdin` | empty |
| `wasi:cli/stdout`, `wasi:cli/stderr` | `log` lines at `info` and `warn`, under the same caps |
| `wasi:cli/exit` | ends the call as a `trap` |
| `wasi:clocks/*` | frozen (→ Determinism) |
| `wasi:filesystem/preopens` | **no directory** |
| `wasi:filesystem/types` | linked only so standard libraries link; with no preopen, no path can be opened |

Never linked: `wasi:sockets/*` and `wasi:http/*`. A component that imports them cannot
instantiate, so the check refuses it first.

### Where calls run in a write

Bindings run in the write pipeline (spec p1/03 → Write-pipeline contract, as
`crates/core-metadata/src/pipeline.rs` numbers it today). They run inside the write's own
`TenantTx`, as new stages.

- **What binds.** Only **user collections** (kind `data`) bind. A capability on a system
  collection is refused at install (`WASM_DECLARATION_INVALID`). `*` means every user collection
  of the tenant, including ones created later. A module therefore cannot block `tenant-modules`
  (its own disable or uninstall), `users`, profiles, settings or any setup write. The same holds
  for spec p2/26's rules (Q2 there).
- **Stage 6b, before-save hooks** (create, update).
  - They run after coerce, normalize and defaults (stage 6), and before generic validation (7).
  - Each hook sees the record as the earlier hooks left it (R3). Order is ascending `order`; at
    equal `order`, a hook on the collection runs before a `*` hook, then module id, then `key`
    (R2).
  - `allow` continues.
  - `change` sets fields. Only fields of the hook's `writes` may be set. The install's principal
    must hold write on each of them (spec p2/24 field grants, read per call). Values are coerced
    like a caller's (stage 6's coercion). Any other field makes the verdict invalid
    (`MODULE_FAILED`, `invalid-verdict`).
  - `reject` and `conflict` end the write. Later hooks do not run.
- **Stage 7** validates the merged record once, as today. An error at a field whose value a hook
  set last is answered `422 MODULE_FAILED` with reason `invalid-change`, pointing at that field and
  naming the hook. It is not the field's usual `400`: the caller did not write that value.
- **Stage 8c, validators** (create, update: each validator on its `operations`).
  - They run after the core validator hooks (stage 8), only when stages 7 and 8 found nothing, and
    before rules (8a) and quota (8b).
  - A validator with `fields` runs only when one of them is in `changed` (on create, every field
    set counts).
  - Every validator runs. Their problems are collected in the same order as hooks, then answered
    together.
- **Before-delete hooks** run after the core delete guards pass (and after any confirmation they
  ask for), before the guards' `prepare`. Same order as before-save hooks.
- **Cascades.** A record that a delete's `MASTER_DETAIL` cascade deletes runs its collection's
  before-delete hooks: a guard on a child cannot be bypassed by deleting its parent. The cascade
  stays bounded by `query.cascade.max-records`. A cascade's lookup clear is the platform keeping
  integrity, so it runs no hook (as it runs no rule, spec p2/26 C6).
- **Who skips.** Bindings run for every actor except `Actor::Platform` (migrate, package install,
  the Phase 7 converter), as rules and quota do. `PlatformWriter::APPROVALS`, flows (`WORKFLOW`),
  API callers, imports through the API and every record of a bulk write run them (R13).
- **How the verdict joins the transaction.**
  - The call is a step of the write. Its input is built from the write's own `TenantTx`.
  - Its record reads run on that same transaction, so a bulk write's earlier records are visible.
    There is no second connection: the write's task drives the guest's future and serves its read
    requests.
  - It has no other effect. It cannot write, publish, fetch or keep state.
  - `reject`, `conflict` and a failure become a `WriteError`. The write rolls back: nothing is
    stored, no event or history row is written, and no later stage runs.
  - `allow` and `change` let the write continue to the next stage.
  - A hook's verdict is final for that write: a retry of the request is a new write with new calls.
- **The input.**
  - `before` and `after` hold only the fields the install's principal may read. They are projected
    through its `ReadScope` (slice 02; R11), and `changed` is filtered the same way.
  - A field the principal cannot read never reaches the guest, and a hook can neither branch on it
    nor echo it.
  - Encrypted and server-only fields follow the principal's read, as they do over the API.

### What the client sees

Every answer is a JSON:API error document (rule 2) with `meta.requestId`. These are the new codes.
Every one names `meta.module` (the module id), `meta.version` and `meta.capability` (the
capability's `key`).

| Status, code | When | `detail`, `source`, `meta` |
|---|---|---|
| `422 MODULE_REJECTED` | a hook's `reject`, or a validator's problems | One error object per problem, in order. `detail` is the module's `message`. `source.pointer` is `/data/attributes/<field>`, or `/data/attributes/_record` without a field. `meta.moduleCode` is the problem's `code`. A `reject` with no problem is one error, `"Rejected by module '<id>'"` (R6). |
| `409 MODULE_CONFLICT` | a hook's `conflict` | One error object, as above (R7). |
| `422 MODULE_FAILED` | the capability could not decide, for a reason that repeats with the same input: `fuel`, `memory`, `stack`, `trap`, `invalid-verdict`, `invalid-change`, `input-too-large`, `output-too-large` | Static `detail`: `"Module '<id>' could not check this write"`. `meta.reason` is the reason. `source.pointer` only for `invalid-change`. Never the guest's trap text, exception text, log or backtrace (R8). |
| `503 MODULE_UNAVAILABLE`, `Retry-After: <api.retry-after-seconds>` | the capability could not run now: `deadline`, `busy` (no pool or tenant slot in time), `compiling` (not compiled within `wasm.compile-wait-ms`), `unavailable` (the code could not be loaded, or its stored bytes fail their digest) | Static `detail`: `"Module '<id>' is unavailable"`. `meta.reason` is the reason. |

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
  what its principal reads: the admin consented to those reads. The platform caps the text at 1000
  characters and adds nothing to it.

### Limits

Every per-call limit is a runtime setting with a seeded default (rule 1). Changes arrive through
the settings service's broadcast and apply to the next call. The effective value of each limit is
the lowest of three: the platform/tier setting, the manifest's request (the component's
`limits.fuel` and `limits.memoryMiB`, the capability's `timeoutMs`), and the hard cap. A hard cap is the schema
maximum below, or an engine constant. No setting can exceed a hard cap.

| Setting | Schema (hard cap is the maximum) | Default | Scopes | Exposure | Applies |
|---|---|---|---|---|---|
| `wasm.write.fuel` | integer 1 000 000–10 000 000 000 | 500 000 000 | P T | admin | fuel per call. Spike c measured 8.2e9–1.2e10 fuel/s, so the default is about 40–60 ms of guest work and the maximum about 1 s. |
| `wasm.write.memory-mib` | integer 1–512 | 64 | P T | admin | linear memory per call (spike c §11.5: hooks keep 64 MiB) |
| `wasm.write.deadline-ms` | integer 10–5000 | 2000 | P T | admin | wall clock per call; also at most half of `db.idle-in-transaction-timeout-ms`, so a call never outlives its transaction |
| `wasm.write.max-input-bytes` | integer 65 536–16 777 216 | 1 048 576 | P T | admin | the `write` record's size; over it the call does not start (`input-too-large`) |
| `wasm.write.max-output-bytes` | integer 1024–4 194 304 | 262 144 | P T | admin | the verdict's size; over it, `output-too-large` |
| `wasm.write.max-reads` | integer 0–100 | 10 | P T | admin | `records.get` and `records.find` calls per call |
| `wasm.write.max-read-records` | integer 1–200 | 50 | P T | admin | records one `find` returns; its `limit` is clamped |
| `wasm.write.max-capabilities-per-collection` | integer 1–50 | 10 | P T | admin | checked at install (`WASM_CAPABILITY_LIMIT`): every write runs every capability |
| `wasm.max-concurrent-per-tenant` | integer 1–1024 | 8 | P T | admin | calls of one tenant running at once in one process; past it a call waits `wasm.slot-wait-ms`, then `busy` |
| `wasm.slot-wait-ms` | integer 0–2000 | 100 | P | platform | how long a call waits for a pool or tenant slot |
| `wasm.compile-wait-ms` | integer 0–30 000 | 3000 | P | platform | how long a write waits for a compile in flight before `compiling` |
| `wasm.cache.max-compiled-bytes` | integer 16 777 216–8 589 934 592 | 536 870 912 | P | platform | the compiled cache's size per process (→ Compilation) |
| `wasm.log.max-lines` | integer 0–200 | 20 | P | platform | `log` lines kept per call |
| `wasm.log.max-bytes` | integer 0–65 536 | 8192 | P | platform | `log` bytes kept per call |

- **Bootstrap** (rule 6: the pool is fixed when the engine is built and cannot change while
  running): `KN_WASM_POOL_SLOTS`, integer 1–1024, default 64. It is the number of instances one
  process runs at once. kn-core's declared variables include it, so `kn::DECLARED_VARS` does too.
  A value out of range refuses to start (`78`).
- **Engine constants** (the engine's layout, not policy):
  - a pool slot's memory size: 512 MiB, the memory hard cap;
  - the wasm stack: 1 MiB;
  - the epoch tick: 10 ms;
  - the per-component maxima: core instances, tables, memories.
- **Protocol constants** (kn-protocol `wit/README.md`; the contract, not knobs):
  - a problem's message is 1–1000 characters;
  - a `code` matches `^[A-Z][A-Z0-9_]{0,62}$`;
  - a verdict has at most 100 problems.
- **Fuel ends a runaway guest before the deadline does.** The defaults keep fuel at about 2–3 % of
  the deadline, so loops end on fuel and answer `422`. A wasmtime upgrade may change the fuel cost
  per instruction. The fuel tests (§6) pin the default's order of magnitude, and a kn-core release
  note states such a change.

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
- **Each replica compiles for itself.**
  - Compiling runs `check`, then `Component::new` (or the engine's `compile` for a bundle), on a
    blocking thread. At most 2 compiles run at once per process (an engine constant).
  - Concurrent writes that need one digest share one compile (single flight).
  - The result is kept in the **compiled cache**: an in-memory LRU keyed by (code digest, engine
    fingerprint, and for a bundle the engine digest), bounded by `wasm.cache.max-compiled-bytes`.
  - Compiled artifacts are **never persisted or shared** between processes. A shared artifact is
    native code, or bytecode, that whoever can write the shared store could replace. And
    `Component::deserialize` is `unsafe`.
  - Spike c measured 343–404 ms to compile the 1.37 MB engine once per process.
- **The cache needs no invalidation.** Its keys are content digests: a new version has a new
  digest, and an unused entry ages out. Rule 3 governs the bindings, not this cache.
- **Bindings are configuration, and they follow rule 3.**
  - Slice 03's apply writes one row per wasm capability of an enabled install, in the install's
    `TenantTx`: table `module_wasm_binding` (tenant-scoped, RLS forced), with provenance
    `module:<id>@<version>`. Enable, disable, upgrade and uninstall rewrite or delete the rows.
  - The same transaction bumps the `current_version` of every user collection the rows bind
    (`definition::bump_version`). For `*`, that is every user collection of the tenant.
  - A user collection's resolved definition carries its bindings, as it carries its validation
    rules (spec p2/26 → Consistency across pods).
  - `UserCollections` changes only in a `ConfigChanged` handler. `tenant-modules` joins
    `collections`, `fields` and `validation-rules` there.
  - A write on a pod that has not caught up finds a different definition version and retries once
    from the database (spec p1/08 C21). So a committed install, disable or uninstall is in force on
    every pod for every write that starts after its commit, with no extra read per write. A
    disabled module's hooks never run (R10).
- **Warm-up.** The `ConfigChanged` handler for `tenant-modules` starts compiling any new digest in
  the background. A write rarely waits. When it does, it waits at most `wasm.compile-wait-ms`; past
  that it answers `503 MODULE_UNAVAILABLE` `compiling`, and the compile goes on. Startup compiles
  nothing up front: readiness does not wait for tenants' code.

### Determinism

A verdict is a function of the call's input, its reads and its randomness. Time is not an input of
its own.

- **Time is the write's time.** `wasi:clocks/wall-clock` returns `now`: the transaction's
  timestamp, the same one stage 9 stamps as `updatedAt`. `monotonic-clock` reads 0 and never
  advances. JavaScript's `Date.now()` and `new Date()` read `now`.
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
- **The same verdict on every replica.** Fuel is deterministic, NaN canonicalization and
  deterministic relaxed SIMD hold across CPUs, and reads see one transaction. A wasmtime or engine
  upgrade can change where a guest runs out of fuel. That is in the release note.

### Host functions

| Function | Available to | Bounded by | Refused with |
|---|---|---|---|
| `log.write`, WASI stdout and stderr | every call | `wasm.log.max-lines`, `wasm.log.max-bytes`; the rest is dropped, and one `truncated` line says so | — |
| `records.get`, `records.find` | a capability whose `reads` names the collection | `wasm.write.max-reads`, `wasm.write.max-read-records`, `wasm.write.max-output-bytes` (the call's returned bytes count toward it), the write's statement timeout | `not-declared` (not in `reads`), `forbidden` (the principal's grants no longer allow it: they can narrow after consent), `limit-exceeded`, `invalid-filter`, `unavailable` |

- **Reads go through the install's service principal** (slice 02), never the caller.
  - They use the ordinary record engine with that principal's `ReadScope`: authorization, field
    security, owner scope and encryption apply as on the public API (design call 4).
  - They read inside the write's transaction.
  - A record the principal cannot see is `none`.
  - `find` uses the list grammar (spec p1/08), filters only. It is in id order, and its `limit` is
    clamped. It takes no sort and no include.
- **A manifest's `egress` grants nothing here.** Its hosts (spec p4/01 Annex A) are slice 04's, for
  HTTP calls. A wasm capability has no network whatever it lists.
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
  - `kn.wasm.compiles` (counter, `outcome`: `ok`, `invalid`, `digest`, `unavailable`),
    `kn.wasm.compile.duration` (histogram, ms) and `kn.wasm.cache.bytes` (gauge).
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
  - A failure logs the trap kind and a backtrace of function names, at most 20 frames, at `warn`.
  - Guest lines go to the target `kn::wasm::guest` with `tenant_id`, `module`, `capability` and
    `level`. They are the module's own text: the caps bound them, and the runbook says a module may
    log what its principal reads.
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
  opens a TCP socket (so it imports `wasi:sockets`). It exists to be refused.
- **Where the stubs are used.**
  - The stub module of slice 10's `kn-conformance` declares them. The p4/11 black-box cases serve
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
  - the stage calls in kn-core `crates/core-metadata/src/pipeline.rs`;
  - kn-protocol `wit/**`;
  - kn-sdk-rust `crates/kn-js-engine/**`, because kn-core vendors and runs it.
- **Not security paths.** The guest crates `kn-extension` and `stub`, and `@kn/extension`, run only
  inside the sandbox.
- **The line for CLAUDE.md rule 10's list.** Spec p4/02 (§8) adds the module host's line, with
  kn-core `crates/core-modules/` and `crates/core-wasm/`. This slice's code PR extends that line
  with the rest, or adds the whole line if it lands first:

  > kn-core `crates/core-wasm/**`, `crates/kn-core/src/extensions/**` and the extension stage calls
  > in `crates/core-metadata/src/pipeline.rs` (the wasm sandbox and its bindings, spec p4/11);
  > kn-protocol `wit/**`; kn-sdk-rust `crates/kn-js-engine/**`

- **Dependency hygiene.** wasmtime's security advisories are this sandbox's advisories. `cargo deny`
  already fails on a RUSTSEC advisory. A wasmtime security release is a pin bump PR the same week;
  the runbook says so.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module declares hooks per collection (a name, or `*`) on any of `beforeCreate`, `beforeUpdate`, `beforeDelete`, with `order` (default 1000), `timeoutMs` (100–5000, default 2000) and `failurePolicy` (`fail` default, `ignore`). | `RC/module/ModuleManifestParser.java:59-65,78,325-351`; `docs/module-protocol/openapi.yaml:1068-1093` |
| R2 | Hooks run in ascending `order`. At equal order, a hook on the collection runs before a `*` hook. | `RC/workflow/BeforeSaveHookRegistry.java:161-183` |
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
| C6 | Failures split. Repeatable ones (`fuel`, `memory`, `stack`, `trap`, `invalid-verdict`, `invalid-change`, `input-too-large`, `output-too-large`) are `422 MODULE_FAILED`, not retryable. Transient ones (`deadline`, `busy`, `compiling`, `unavailable`) are `503 MODULE_UNAVAILABLE` with `Retry-After`. Today every failure is `503 ModuleTimeout` or `ModuleUnavailable`. | yes | A client must know whether a retry can help. A runaway guest fails the same way every time. |
| C7 | The input carries more than today's: `before`, the merged `after`, `changed`, `caller`, `changeSource`, `locale`, `now` and the resolved `settings`. On delete it carries the stored record. Today `record` is the patch, a delete sends no record, and `settings` is documented but never sent (`docs/module-protocol/openapi.yaml:866`). | yes (module authors) | A hook should not re-merge the patch. Module settings are data (rule 1). |
| C8 | Validators are a new capability kind: field problems only, run when declared `fields` change. Today there is no module validator. | yes | The v2 draft's job: a cheaper, declared check that changes nothing. |
| C9 | Hooks have a `key`, so a module may have several hooks on one collection. Today a module has one hook entry per collection (`RC/module/ModuleManifestParser.java:333`). | yes (module authors) | One component serves several capabilities, and errors and metrics name each one. |
| C10 | A capability declares `reads` and `writes`, and consent shows both. Host reads go through the install's principal inside the write's transaction. There is no network, file system or credential access. Today an HTTP hook may call anything with its token. | yes | Least privilege for untrusted code (Q1). Consent is the grant (design call 4). |
| C11 | Every call has fuel, a memory cap and a deadline, all settings with hard caps. Today record scripts have a wall-clock timeout only, and no memory limit: a script can fill the shared JVM heap (spike c §9.1). | yes | One tenant's code cannot exhaust a process. |
| C12 | A committed install, disable or uninstall is in force on every pod for the next write, through the collection's definition version. Today each pod's registry updates on its own. | no | Rule 3. |
| C13 | No circuit breaker for wasm capabilities. Today a per-pod breaker opens after 5 failures (`W/module/ModuleCircuitBreaker.java:23-24`). | no | Nothing remote to protect. The limits bound each call. |
| C14 | Time inside a call is the write's time, and monotonic time does not move. Randomness is real. | yes (module authors) | One write, one time; no timers for untrusted code. |
| C15 | A delete's `MASTER_DETAIL` cascade runs the children's before-delete hooks. The lookup clear runs none. | yes | A child's guard cannot be bypassed through its parent. |
| C16 | `Actor::Platform` writes (migrate, package install, converter) run no binding. Today package and CSV imports run hooks. | no | Imported history must load, as for rules and quota. API imports still run them (R13). |
| C17 | JavaScript runs as a bundle on kn's engine, not as code compiled per module. | yes (module authors) | One engine for modules and the scripts slice; no wasm toolchain for JavaScript authors. |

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
  loop fails the same way every time (`422`). The deadline catches what fuel cannot: a stall in
  host reads, or a starved process (`503`).
- **D5. Compiled code stays in process.** Each replica compiles from verified bytes. No compiled
  artifact is stored or shared: a shared artifact is native code another writer could replace, and
  wasmtime's `deserialize` is `unsafe`. The cost is one compile per digest per process (about
  0.35 s for the engine).
- **D6. Frozen time.** The clocks read the write's time. One write sees one time, and untrusted
  code gets no timer. Real randomness is kept.
- **D7. Bindings ride the collection's definition version.** This is spec p2/26's mechanism for
  rules: no read per write, and a committed change is in force on every pod for the next write.

## 6. Test map

Black-box cases are `acceptance/modules/tests/wasm-runtime.spec.ts`, all `forSlice('p4/11')`. They
also need slice 01's fetch, slices 02 and 03's install and the stub module in the stack (§1).

| Rule | Test | Where |
|---|---|---|
| R1, R3, C7 | `wasm-runtime.spec.ts › a hook allows a write` | Kelta Next suite (black-box) |
| R4, C2 | `wasm-runtime.spec.ts › a hook's change is stored` | black-box |
| R6, C4 | `wasm-runtime.spec.ts › a hook rejects a write with its message, and nothing is stored` | black-box |
| R7, C5 | `wasm-runtime.spec.ts › a hook's conflict is 409` | black-box |
| C8 | `wasm-runtime.spec.ts › a validator's problem is answered at its field` | black-box |
| R5 | `wasm-runtime.spec.ts › a before-delete hook keeps a record` | black-box |
| C6, C11, D4 | `wasm-runtime.spec.ts › an endless loop is stopped by fuel, and other requests are unaffected` | black-box |
| C11 | `wasm-runtime.spec.ts › a memory bomb is capped, and the next write passes` | black-box |
| R8, C6 | `wasm-runtime.spec.ts › a trap answers a static error without the guest's text` | black-box |
| install checks (slice 01's fetch) | `wasm-runtime.spec.ts › a component whose digest mismatches is refused` | black-box |
| C10, install checks | `wasm-runtime.spec.ts › a component that imports sockets is refused` | black-box |
| C10, JavaScript | `wasm-runtime.spec.ts › a JavaScript hook has no fetch` | black-box |
| C10, D3 | `wasm-runtime.spec.ts › an undeclared read is refused to the hook` | black-box |
| C14, D6 | `wasm-runtime.spec.ts › a hook's clock reads the write's time` | black-box |
| R10, C12 | `wasm-runtime.spec.ts › a disabled module's hook does not run` | black-box |
| R2, R3 | `kn_core::extensions::it::hooks_run_in_order_and_chain` | kn-core DB test |
| R3 | `kn_core::extensions::it::a_rejection_rolls_back_and_emits_nothing` | kn-core DB test |
| R4 | `kn_core::extensions::it::a_change_sets_only_declared_writes`, `::a_change_needs_the_principals_write_grant` | kn-core DB test |
| C2 | `kn_core::extensions::it::a_changed_value_that_fails_validation_is_invalid_change` | kn-core DB test |
| R11 | `kn_core::extensions::it::the_input_is_what_the_principal_reads` | kn-core DB test |
| C7 | `kn_core::extensions::tests::input_snapshot` (create, update, delete) | kn-core unit test |
| C8 | `kn_core::extensions::it::validators_run_after_core_validators_and_only_on_declared_fields` | kn-core DB test |
| C3, D1 | `kn_core::extensions::it::system_collections_never_bind`, `::star_binds_every_user_collection_and_new_ones` | kn-core DB test |
| C15 | `kn_core::extensions::it::a_cascade_runs_child_delete_hooks`, `::a_lookup_clear_runs_no_hook` | kn-core DB test |
| C16, R13 | `kn_core::extensions::it::platform_actors_skip_bindings`, `::every_record_of_a_bulk_write_runs_them` | kn-core DB test |
| R9 | `kn_core::extensions::it::ignore_lets_the_write_through_and_drops_the_change`, `::rejections_are_never_ignored` | kn-core DB test |
| C12, D7, rule 3 | `kn_core::extensions::it::a_stale_pod_retries_with_the_new_bindings`; `kn_core::extensions::tests::bindings_change_only_in_config_changed` (scan) | kn-core DB test; unit test |
| D3 | `kn_core::extensions::it::reads_see_the_write_transaction`, `::an_undeclared_read_is_not_declared`, `::a_narrowed_grant_is_forbidden`, `::read_limits_are_enforced` | kn-core DB test |
| C4–C6 | `kn_core::extensions::tests::error_documents` (snapshot of the four error bodies and `Retry-After`) | kn-core unit test |
| R8 | `kn_core::extensions::tests::no_guest_text_reaches_the_answer` | kn-core unit test |
| Limits | `kn_core::extensions::tests::effective_limits_are_the_lowest`, `::the_deadline_stays_below_idle_in_transaction` | kn-core unit test |
| Limits | `kn_core::extensions::it::tenant_concurrency_waits_then_busy` | kn-core DB test |
| Limits | `kn_core::tests::wasm_settings_definitions` (each key, schema, default, scope) | kn-core unit test |
| D4, C11 | `core_wasm::tests::fuel_stops_an_endless_loop`, `::fuel_default_is_tens_of_milliseconds` | kn-core unit test |
| D4 | `core_wasm::tests::the_deadline_stops_a_guest_stalled_in_a_host_call` | kn-core unit test |
| C11 | `core_wasm::tests::memory_growth_past_the_cap_is_refused`, `::initial_memory_past_the_cap_is_refused`, `::a_stack_overflow_is_reported_as_stack` | kn-core unit test |
| Sandbox | `core_wasm::tests::no_state_survives_a_call` (a canary written by one tenant's call is not readable by the next, in the same slot) | kn-core unit test |
| Sandbox | `core_wasm::tests::a_looping_guest_yields_every_tick` (a task on a current-thread runtime runs within one tick) | kn-core unit test |
| Sandbox | `core_wasm::tests::pool_exhaustion_waits_then_busy` | kn-core unit test |
| Install checks | `core_modules::fetch::it::a_refused_component_stores_nothing` (`INVALID_WASM_COMPONENT`, `meta.problem`) | kn-core DB test |
| Install checks | `core_wasm::check::tests::vectors` (every kn-protocol `wit/vectors/` case gives its expected code) | kn-core unit test |
| Install checks | `core_wasm::check::tests::refuses_sockets_and_http`, `::refuses_a_core_module`, `::refuses_an_unsupported_world`, `::refuses_past_the_pool_maxima` | kn-core unit test |
| C10 | `core_wasm::tests::the_file_system_has_no_preopens`, `::environment_and_arguments_are_empty`, `::stdout_becomes_capped_log_lines` | kn-core unit test |
| Host functions | `core_wasm::tests::log_caps_lines_and_bytes` | kn-core unit test |
| D6 | `core_wasm::tests::clocks_read_the_write_time`, `::randomness_differs_per_call` | kn-core unit test |
| Determinism | `core_wasm::tests::nan_is_canonical` | kn-core unit test |
| D5 | `core_wasm::cache::tests::keyed_by_digest_and_engine`, `::evicts_by_compiled_bytes`, `::one_compile_per_digest` | kn-core unit test |
| Compilation | `core_wasm::tests::a_stored_digest_mismatch_is_never_run` | kn-core unit test |
| JavaScript | `core_wasm::engine::tests::the_vendored_engine_matches_its_digest`, `::globals_are_absent` (`fetch`, `Intl`, `require`, …), `::math_random_differs_per_call`, `::a_thrown_error_is_exception`, `::missing_exports_allow` | kn-core unit test |
| JavaScript | `kn_js_engine` tests: `compile_refuses_an_import`, `the_binding_maps_every_verdict` | kn-sdk-rust unit test |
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
- **Settings**: the 14 `wasm.*` definitions in kn-core's `metadata/system/platform/setting-definitions.json`.
- **Bootstrap**: `KN_WASM_POOL_SLOTS` in kn-core's declared variables.
- **What this slice needs from slices 01, 02 and 03**:
  - slice 01's version-file call `ComponentSource::load(version, component)` (spec p4/01 C15), and
    its fetch calling `core_wasm::check` after each component's digest (its Annex B step 3);
  - slice 02's service principal per install, whose consented `permissions` the record reads use
    (spec p4/02 C15);
  - slice 03's apply writing and deleting `module_wasm_binding` rows and bumping the bound
    collections' versions in the install's transaction;
  - slice 03's plan calling `core_wasm::check` and listing its codes as blockers.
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
  - `acceptance/modules/README.md`: this slice's cases in its inventory table, and its
    environment.
  - `inventory/features.yaml`: `core.modules.invocation` names slice p4/11 for its hooks half.
    It turns green when slices 04 and 11 are both built.
  - This status line.
  - README row 11's Spec column.

## 9. Review

The reviewer bot's findings go here, each with where it is answered.
