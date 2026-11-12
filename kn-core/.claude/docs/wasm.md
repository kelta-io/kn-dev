# The wasm sandbox (`crates/core-wasm`)

kn-dev spec p4/11. **A security path**: this crate runs untrusted code. It is the only place in
core that does (kn-dev `specs/p4/README.md`, design call 10).

`core-wasm` knows nothing of records, tenants' data or HTTP. It checks code, compiles it once per
process and digest, and runs one call under limits. The bindings (`crates/kn-core/src/extensions/`,
not built yet) will supply the write, the record reads and the settings.

## What is built, and what is not

| Part | State |
|---|---|
| `check` (validate, world, imports, static caps, pool maxima) | built; the module fetch calls it (`core_modules::fetch`, `INVALID_WASM_COMPONENT`) |
| The engine, the pool, the limits, the linker, one call (`Sandbox::run`) | built |
| The compiled cache (`Cache`) and the compile pool | built; nothing calls them outside tests yet |
| `main()` wiring, `KN_WASM_*` bootstrap variables, the `wasm.*` settings | not built |
| Bindings: `module_wasm_binding`, the pipeline stages 6b and 8, record reads as the principal, the four `MODULE_*` answers | not built |
| JavaScript bundles (`kn-js-engine`, `engine/`) | not built: a bundle's check refuses it (`WASM_COMPONENT_INVALID`, "no JavaScript engine yet") |
| The guest SDKs and their stub (kn-sdk-rust, kn-sdk-web) | not built: the tests run the probe guest below |

`hooks`, `validators` and `wasmComponents` stay in `core_modules::contributors::UNSUPPORTED` until
the bindings land, so no install claims a capability nothing runs.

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
| `wit/` | kn-protocol's WIT and check vectors, vendored (`scripts/vendor-wit.sh`) |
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

A bundle (`Kind::Javascript`) must be UTF-8 without an `import` declaration, and is then refused
until the engine is vendored.

`check::tests::vectors` runs every kn-protocol vector. After a kn-protocol WIT change:
`scripts/vendor-wit.sh`.

## The probe guest

`crates/core-wasm/tests/guest` is a Rust guest of the world, built for `wasm32-wasip2` with
`wit-bindgen`. It is its own workspace: the host workspace forbids `unsafe`, and `wit-bindgen`'s
output needs it. `write.capability` picks a behavior and `write.settings` carries its arguments.

```bash
rustup target add wasm32-wasip2
crates/core-wasm/tests/guest/build.sh     # writes tests/probe.wasm and tests/probe.wasm.sha256
```

CI does not rebuild it; `the_probe_is_the_vendored_build` checks the vendored file against its
digest. kn-sdk-rust's stub replaces it when the guest SDK is built.

## Tests

`cargo nextest run -p core-wasm`. Timing is never asserted: the epoch and the fuel buckets' clock
are driven by hand (`Epoch::Manual`, `Sandbox::tick`, a manual `Clock`). The one `#[ignore]`d test,
`a_worst_case_component_at_the_caps_compiles_within_budget`, compiles 4 MiB of code; run it with
`cargo test -p core-wasm -- --ignored`.
