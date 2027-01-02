# The wasm sandbox (`crates/core-wasm`)

kn-dev spec p4/11. **A security path**: this crate runs untrusted code. It is the only place in
core that does (kn-dev `specs/p4/README.md`, design call 10).

`core-wasm` knows nothing of records, tenants' data or HTTP. It checks code, compiles it once per
process and digest, and runs one call under limits. The bindings (`crates/kn-core/src/extensions/`,
not built yet) will supply the write, the record reads and the settings.

## What is built

| Part | Where |
|---|---|
| `check` (validate, world, imports, static caps, pool maxima) | `core-wasm`; the module fetch (`core_modules::fetch`, `INVALID_WASM_COMPONENT`) and the install plan (`installs::api::code_findings`) call it |
| The engine, the pool, the limits, the linker, one call (`Sandbox::run`), the compiled cache | `core-wasm` |
| JavaScript bundles on the vendored engine (`js.rs`, `engine/`) | `core-wasm` |
| Flow scripts on the same engine (`script.rs`), their settings readers, the flow tool and the trial route | `core-wasm`, `core_modules::wasm_settings`, kn-core `scripts.rs`, `script_tool.rs`, `script_evaluations.rs` |
| `KN_WASM_*` bootstrap variables, the sandbox in `service()` | `kn-core` `config`, `lib.rs` |
| The `wasm.*` settings (28 of a module's code, 7 of flow scripts) and the budget cross-check | `metadata/system/platform/setting-definitions.json`, `core_modules::wasm_settings`, `core_settings::hooks::budget_refusal` |
| Bindings: `module_wasm_binding`, the contributor, the plan checks | migration `0079`, `core_modules::contributors::wasm` |
| A collection's definition carries its bindings | `core_model::ModuleBinding`, `core_storage::definition`, `UserCollections` (follows `tenant-modules`) |
| Pipeline stages 6b and 8, before-delete, one instant per request, `moduleChanges` | `core_metadata::extensions`, `pipeline.rs`, `history` |
| The runtime: budget, pinned code, principal reads, verdicts, telemetry, warm-up | `crates/kn-core/src/extensions/` |

Not built: a bulk write route (the session already spans every write of one request), the
caller's locale in `write.locale` (it is `en`), and consent's explicit question for a
guest-writable collection (`guestWritable` is listed empty).

## Files

| File | What |
|---|---|
| `caps.rs` | The hard caps (each setting's schema maximum) and the engine's layout constants |
| `limits.rs` | `Settings`, `Requested`, `Limits::effective` (the lowest of setting, request, cap), `Share`, `StaticCaps` |
| `check.rs` | `check(code, declared)`: `wasmparser` validation and `wit-parser` decoding. It never compiles |
| `engine.rs` | `Bootstrap`, `Sandbox::start`: the engine config, the pooling allocator, the guest runtime, the compile threads, the epoch thread |
| `linker.rs` | `LINKED`: every host interface, linked by name, one by one. The frozen clocks, stdout and stderr as log lines, `log.write`, `records.get` and `find` |
| `state.rs` | The `Store`'s data of one call, its limiter, the `Host` trait |
| `shares.rs` | Pool slots, each tenant's share of them, its fuel bucket, the guest-memory budget |
| `compile.rs` | `Sandbox::compile`: digest, check, then the one `Component::new` |
| `call.rs` | `Sandbox::run`: one call, and how its end is classified |
| `cache.rs` | `Cache`: the compiled LRU, single flight, per-tenant compile limits and shares |
| `js.rs`, `engine/` | The vendored `kn-js-engine.wasm`, its pinned digest, `Sandbox::compile_bundle`, a bundle's call |
| `script.rs` | Flow scripts: `Scripts` (the bytecode cache), a check and a run, their share, limits and failures |
| `wit/` | a link to kn-protocol's `wit/`: the WIT and check vectors, read in place |
| `tests/guest/`, `tests/probe.wasm` | The probe guest and its vendored build |

## The engine

One `Engine` per process. `engine::settings()` is the list the config is built from; the test
`engine_config_snapshot` pins it, and its hash is the fingerprint in every compiled-cache key.

- Fuel and epoch interruption are on. NaN canonicalization and deterministic relaxed SIMD are on,
  so every replica computes the same verdict.
- `memory_init_cow` and `async_stack_zeroing` are on.
- wasmtime is built with `default-features = false`. Its on-disk code cache, parallel compilation,
  threads, GC, stack switching and component-model async are compiled out, so no config can turn
  them on. `memory64`, shared memory, wide arithmetic and custom page sizes are off in the config.
- The pooling allocator is the instance pool: `KN_WASM_POOL_SLOTS` slots, each one linear memory
  of at most 512 MiB, at most 8 tables of 100 000 elements and 32 core instances
  (`caps::*_PER_COMPONENT`). `check` refuses a component past them.
- Only wasmtime's safe API is used. The workspace forbids `unsafe`. Nothing is serialized or
  deserialized: a compiled artifact lives in the process's memory and nowhere else.

## One call

`Sandbox::run(code, Call)`:

1. A `write` over `limits.input_bytes` does not start (`input-too-large`).
2. It waits, at most the share's `slot-wait`, for a pool slot, a slot of the tenant's share and
   the call's whole fuel in the tenant's bucket. Past the wait it is `busy`.
3. On the guest runtime (`kn-wasm-guest` threads, never the caller's runtime) it makes a `Store`,
   sets its fuel, its limiter, its epoch deadline and its call hook, instantiates from the pool,
   calls the export and lifts the verdict.
4. It returns the unused fuel to the tenant's bucket and reports the outcome, the fuel used, the
   peak memory, the host calls, the reads and the guest's log lines.

A call never returns an error: `Report.outcome` is the verdict or a `Failure`.

| Failure | When | Retry |
|---|---|---|
| `fuel` | The store's fuel is spent, host-call fuel included. An endless loop ends here, the same way every time | no |
| `memory` | The limiter refused growth past the call's cap (or a table past its cap) and the guest then trapped; or the memory starts past the cap | no |
| `stack` | wasmtime's stack-overflow trap | no |
| `trap` | Any other trap, a panic, `wasi:cli/exit`, a host panic | no |
| `invalid-verdict` | Over 100 problems, a message that is empty or over 1000 characters, a `code` off its pattern, a `change` that is no JSON object | no |
| `input-too-large`, `output-too-large` | The byte caps. The output cap is checked before a `change` is parsed | no |
| `call-limit` | Past `limits.host_calls` | no |
| `deadline` | The epoch passed the call's deadline tick, at a tick or when a host read returned | yes |
| `busy` | No slot or fuel in time; the process's guest memory or the tenant's share is full | yes |

Things that are easy to get wrong:

- **The verdict is lifted when the export returns.** wasmtime runs the guest's post-return right
  after, which frees it. Never read a verdict lazily (`WasmStr`, `WasmList`) after the call.
- **The slot is free only when the store is dropped.** `execute` drops the store, then the
  permit. A permit released first lets the next call instantiate into a full pool.
- **Host fuel is a debt.** The call hook cannot change fuel, so each host call adds 10 000 to
  `State::debt`. `log` and `records` settle it (they have the store); the call ends on `fuel` when
  the debt passes the fuel left, at the next host call or at the end.
- **An epoch tick comes through the call hook as a host call.** The epoch callback takes the
  count and the fuel back, and the limits are checked when a host call returns, so a tick costs
  nothing and fuel does not depend on timing (`a_looping_guest_yields_at_every_epoch`).
- **The deadline does not interrupt a host function.** `records` checks it when the read returns;
  a read in flight is never abandoned. The bindings bound a read with its statement timeout
  (`Host::get`'s `remaining`).
- **`memory` and `busy` are decided by the limiter's last refusal** (`State::denied`), not by the
  trap: a Rust guest that cannot allocate aborts with `unreachable`.

## The linker

`linker::LINKED` is the list and `linker::link` has one arm per name: `kn:extension/types`, `log`
and `records`, and the WASI 0.2 interfaces a standard library needs. The test
`the_linker_links_exactly_the_allow_list` holds it equal to `check::ALLOWED_IMPORTS` and fails if
`linker.rs` names a whole-world helper (`add_to_linker_async`), sockets or HTTP.

- The clocks are ours (`Frozen`): the wall clock is `Call.now`, the monotonic clock is 0, and a
  subscription is ready at once. wasmtime-wasi's own monotonic clock would sleep for real.
- stdout and stderr are `LogStream`: `log` lines at `info` and `warn`, under the call's caps.
- The environment, the arguments and the preopens are wasmtime-wasi's with an empty `WasiCtx`.
  `wasi:filesystem/types` is linked only so a standard library links.
- Host closures capture nothing. Everything of one call is in the `Store`'s data.

## Check

`check(code, &Declared { world, kind, caps })` → `Checked` or a `Refusal { code, detail }`.

1. The parse-only pass: a component at all (a core module is refused), the static caps, the pool
   maxima.
2. `wasmparser` validation with the features the engine allows (`check::features`).
3. The declared `world` is one of `check::WORLDS`.
4. The world's `hooks` and `validators` are exported at `1.x` with the vendored WIT's types
   (structural comparison; names of types do not count, names of fields and cases do).
5. Every import is an interface of `ALLOWED_IMPORTS`: `kn:extension` at `1.0`, WASI at `0.2.x`
   with a patch at most the host's (`WASI_PATCH`).

A bundle (`Kind::Javascript`) must be UTF-8 without an `import` declaration. That is all `check`
does for it, and all the fetch does. The rest of a bundle's check is the engine's `compile`
(`Sandbox::compile_bundle`): the plan runs it through `contributors::wasm::BundleCheck`, and
every process runs it once per digest for the cache.

`check::tests::vectors` runs every kn-protocol vector, read in place (`wit/` is a link to
kn-protocol's `wit/`).

## The probe guest

`crates/core-wasm/tests/guest` is a Rust guest of the world, built for `wasm32-wasip2` with
`wit-bindgen`. It is its own workspace: the host workspace forbids `unsafe`, and `wit-bindgen`'s
output needs it. `write.capability` picks a behavior and `write.settings` carries its arguments.

```bash
rustup target add wasm32-wasip2
kn-core/crates/core-wasm/tests/guest/build.sh   # writes tests/probe.wasm and tests/probe.wasm.sha256
```

CI does not rebuild it; `the_probe_is_the_vendored_build` checks the vendored file against its
digest. kn-sdk-rust's stub replaces it when the guest SDK is built.

## Tests

`cargo nextest run -p core-wasm`. Timing is never asserted: the epoch and the fuel buckets' clock
are driven by hand (`Epoch::Manual`, `Sandbox::tick`, a manual `Clock`). The one `#[ignore]`d test,
`a_worst_case_component_at_the_caps_compiles_within_budget`, compiles 4 MiB of code; run it with
`cargo test -p core-wasm -- --ignored`.

## JavaScript (`js.rs`)

- `engine/kn-js-engine.wasm` is the build of `kn-sdk-rust/crates/kn-js-engine/`, vendored with its
  `sha256` (`engine/kn-js-engine.wasm.sha256`). `Sandbox::start` recomputes the digest and refuses
  to start on a mismatch. CI's `Wasm guests` job rebuilds the engine to its committed digest, and
  the `Guards` step "kn-core's vendored JS engine is the SDK's build" fails if this copy differs.
- The engine is compiled once per process, on the compile pool, when the first bundle needs it,
  through the same linker as a module's component. It has no host function a component lacks.
- `Sandbox::compile_bundle(source, pinned, world, BundleLimits, Share)` is a sandboxed engine call:
  `wasm.compile.fuel`, the memory hard cap, `wasm.compile.max-bytecode-bytes`. A syntax error or a
  compile past its limits is `WASM_COMPONENT_INVALID`; no exported function is
  `WASM_WORLD_MISMATCH`. The bytecode lives only in the `Compiled` the cache holds, keyed by the
  bundle's digest and the engine's.
- A bundle's call passes the bytecode and the `write` to the engine's `javascript` export. An
  engine error is classified and never returned: `invalid-result` is `invalid-verdict`; an
  exception is `trap`, or `stack` (`stack overflow`) or `memory` (`out of memory`) by its text.
- QuickJS burns fuel faster than it fills memory: a JavaScript bomb at the default limits ends
  on `fuel`, not `memory`.

## Flow scripts (`script.rs`, kn-dev spec p8/42)

The engine's third JavaScript call: the source of a flow's `script.run` step, through the engine's
`script` export (`kn:extension/script`, `compile` and `run`). It gets one JSON value and returns one.

- **It computes only.** The engine takes `kn` out of the globals before the module is evaluated, and
  the host gives the call `NoReads`, so a script that found a way to the import would read nothing.
- **Its own share.** `Bootstrap.script_slots` (`KN_SCRIPT_SLOTS`, 2–64, 8) instances of the pool,
  their own threads and a fuel bucket per tenant. A tenant holds at most
  `wasm.script.max-concurrent-per-tenant` of them and never more than half. Their memory is at most
  the slots times one call's cap and is not counted in `KN_WASM_MEMORY_MIB`.
- **Bytecode is never stored.** `Scripts` caches it by the source's digest, the engine config's
  fingerprint and the engine's digest. A compile takes `wasm.compile.fuel` and
  `wasm.compile.max-bytecode-bytes` from the script bucket, and does not count toward
  `wasm.compile.max-per-hour-per-tenant`.
- **Failures** are `ScriptRefusal` (the source: syntax, no default export, too complex to compile)
  and `ScriptFailure` (the run). The limiter, not the engine's answer, decides what was `memory`.
  `Thrown::cause` is the error's text and place, cut to 1000 characters without losing the place.
- **kn-core** binds them: `scripts::FlowScripts` (the save check of every `flows` write, the config
  plan's check through `core_metadata::plan_checks::RowCheck`, the switch, the log lines),
  `script_tool::Run` (the tool: no free place is `Deferred` for 1 to 3 s and spends no attempt) and
  `script_evaluations` (`POST /{slug}/api/flow-script-evaluations`). A process outside `serve` that
  writes flows (`migrate`, an operator command) starts a small sandbox of its own at the first
  script it must check.

## Renders (`render.rs`, kn-dev spec p6/12 C18, C21; spec p6/17 R27)

The second entry point: `Sandbox::render(renderer, RenderCall)`, for first-party render guests of
the world `kn:render/renderer` (kn-protocol `wit/kn-render/`). The document renderer is the one
such guest (`crates/documents-render`, vendored in `core-documents`).

The world has two more exports, for official PDF forms: `Sandbox::render_form(renderer,
RenderCall<FormRequest>) -> RenderReport<FormOutput>` and `Sandbox::inspect(renderer,
RenderCall<Vec<u8>>) -> RenderReport<Inspection>` (the request is the PDF's bytes). All three run
through one `run_export`, so everything below holds for each; the caller picks the kind of slot.
A hostile PDF can also end as `Stack`, `Memory`, `Fuel` or `Trap`, not only as the guest's
`source` or `active` error.

- **No import, twice.** `render::check` (wasmparser, no compile) refuses a component that is
  invalid, past the pool's per-component maxima or imports anything (the component's own
  `(type (eq …))` imports are type exports, not counted); no static code caps apply to a
  first-party guest. `Sandbox::compile_renderer` compiles on the compile pool and links through a
  `Linker<RenderState>` that holds nothing, so `instantiate_pre` fails on any import too.
- **Its own pool slots, threads and memory.** `Bootstrap` has `render_slots` (`KN_RENDER_SLOTS`,
  2–8), `preview_slots` (`KN_PREVIEW_SLOTS`, 2–4) and `render_memory_mib`
  (`KN_RENDER_MEMORY_MIB`, 512–16384, default 2048). The pooling allocator is sized for
  `total_slots()`; the write `Shares` keep `pool_slots`. Renders run on the runtime
  `kn-wasm-render` with `render_slots + preview_slots` threads. A render never touches the fuel
  buckets, the write shares or `KN_WASM_MEMORY_MIB`.
- **Admission** (`RenderSlots`): a slot of its kind, at most `RenderShare::concurrency` of the
  kind's slots for one tenant (the setting, at most half rounded up), and its whole
  `memory_bytes` from the render budget, all at once, within `slot_wait` (at most
  `caps::RENDER_SLOT_WAIT_MS`); else `RenderFailure::Busy`. The store's limiter caps the guest at
  the same `memory_bytes`, so a render never fails for memory another render holds.
- **Abort on drop.** The guest task's `JoinHandle` is aborted when the `render` future drops; the
  guest yields at every epoch tick, so its slot and memory come back within a tick.
- **Limits.** `RenderSettings` (`wasm.render.*`, read by `core_documents::settings`) through
  `RenderLimits::effective`, each clamped by `caps::RENDER_*` (min, max). The request's bytes are
  checked before admission; the output's after the call. Failures: `Busy`, `InputTooLarge`,
  `OutputTooLarge`, `Fuel`, `Memory`, `Deadline`, `Stack`, `Trap`, and the guest's closed
  `Guest(RenderError)`.
- **Tests** (`src/render/tests.rs`) run the render probe `tests/render-guest` (built for
  `wasm32-unknown-unknown` by its `build.sh`, vendored as the core module
  `tests/render-probe.wasm`, made a component in the test with `wit-component`).

## Bindings (`core_modules::contributors::wasm`, `core_storage::definition`)

- One `module_wasm_binding` row per capability and collection (`*` is a row of its own) of an
  install that runs. Install, upgrade and enable replace the install's rows; disable, a failed
  settle and uninstall delete them. The same transaction bumps the definition version of every
  user collection the old or new rows bind.
- `definition::load_all` / `load_one` / `load_by_name` read a collection's rows with it
  (`Collection::extensions`, in run order: the collection's own by `order`, then the `*` ones).
- `UserCollections::apply` reloads the whole tenant on `tenant-modules`; the install API already
  advances `authz_revision`, so the served bundle follows too.
- Plan checks (`wasm::plan`, beside the contributor list like the subscriptions'):
  `WASM_DECLARATION_INVALID` (a system or unknown collection, `reads` or `fields` the consent
  does not read, `writes` it does not write or `module_bindings::unwritable` refuses) and
  `WASM_CAPABILITY_LIMIT`. The code's check runs again there with the tenant's static caps.

## The stages (`core_metadata::extensions`, `pipeline.rs`)

- `WriteSession` is one request's instant, budget clock, call count and runtime state. The record
  entry makes one per request (`Request::within`); a write without one gets its own. Stage 9
  stamps `session.now()`; `next_updated_at` keeps `updatedAt` moving forward.
- `Pipeline::stage` is the gate: the collection has bindings, the request is no cascade's lookup
  clear and no apply, and `extensions::runs_bindings(actor, source)` admits the writer.
- Stage 6b `before_save` may set fields in the body; `Saved::judge` turns stage 7's error at a
  hook-set field into `MODULE_FAILED` `invalid-change`, unless the caller's own fields fail too.
- The module validators run after `check` (stages 7 and 8) found nothing, before rules and quota.
- Before-delete hooks run after the delete guards pass, before their `prepare`.
- `WriteError::Module` carries the four answers; `core_api::ApiError` serves one error per problem.

## The runtime (`crates/kn-core/src/extensions/`)

- `Extensions::prepare` runs in the record entry before `begin_write`: the tenant's settings are
  read, each binding's code is waited for (`wasm.compile-wait-ms`) and pinned in the session.
  Inside the transaction nothing waits: missing code is `compiling` at once.
- The record entry reads a bound collection's definition version before `perform`
  (`records::within`); the runtime reads it again per collection and session (`Stage::current`),
  which covers a cascade's children. A moved version restarts the attempt before any guest runs.
- One call (`Stage::run`): budget and call count, pinned code, the install is enabled and its
  principal `ACTIVE`, the principal's projection (`record_tools::principal_projection`), the
  `write` (`input.rs`), `Sandbox::run` with the reads served on the write's task (`reads.rs`).
- Reads go through `record_tools::principal_read` (`core_api::records::tool_call` with
  `module_read`): the record entry's list or get as the principal, in a savepoint, with
  `TenantTx::bound_statements` at the call's remaining deadline. `find` takes `filter[…]` only.
- A `change` is checked per call: the field is in `writes`, `unwritable` admits it, and the
  principal may write it now (`record_tools::principal_writes`).
- `failurePolicy: ignore` lets a hook's `MODULE_FAILED` or `MODULE_UNAVAILABLE` through, except
  when a read left the transaction unusable. A changed value that stage 7 refuses is not ignored.
- `follow` adds the warm-up to the config dispatcher: on `tenant-modules`, the tenant's enabled
  bindings' digests are compiled in the background.

## Tests

| Where | What |
|---|---|
| `core-wasm` `src/tests.rs`, `tests/`, `check/tests.rs`, `cache/tests.rs` | the sandbox, on the probe guest |
| `core-wasm` `src/script/tests.rs`, kn-core `scripts::tests`, `script_tool::tests`, `script_evaluations::tests`, `records_it::flow_runs::scripts`, `authz_it::flow_scripts` | flow scripts; the vectors are kn-protocol's `wit/vectors/script.json` |
| `core-wasm` `src/js/tests.rs` | the engine and bundles (the spec's `core_wasm::engine::tests` rows) |
| `core-wasm` `src/render/tests.rs` | renders on the render probe (kn-dev spec p6/12 C18, C21) |
| `core-documents` `src/engine.rs` | the vendored renderer: digest, startup check, the compile in kn-core's engine (about a minute in a debug build) |
| `kn-core` `extensions/tests.rs` | the runtime's unit tests |
| `kn-core` `authz_it/module_installs/wasm.rs` | the spec's `kn_core::extensions::it` rows: real fetch, install and record writes, on the stub (`crates/core-wasm/wit/vectors/kn-extension-stub.wasm`, `stub.js`) and the probe |
| `core-modules` `contributors/wasm/tests.rs` | the plan checks |

