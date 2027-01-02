# Runbook: the wasm sandbox

`crates/core-wasm` runs a module's wasm hooks and validators inside record writes (kn-dev spec
p4/11; [`.claude/docs/wasm.md`](../../.claude/docs/wasm.md)). Metrics have no tenant or module
label; the span `wasm.call` and the logs name the tenant, the module and the capability.

## A module version is refused: `422 INVALID_WASM_COMPONENT`

`POST /api/module-versions` (or the admin route) fetched a `wasmComponents[]` file whose digest was
right and whose code the check refuses. `meta.file` is the file and `meta.problem` the reason.
Nothing is stored.

| `meta.problem` | Meaning | What the module's author does |
|---|---|---|
| `WASM_COMPONENT_INVALID` | Not a component (a core module is refused), invalid, past a static cap (4 MiB of code, 20 000 functions, 512 KiB in one function, 10 000 locals) or the pool's maxima (1 memory of at most 512 MiB, 8 tables, 32 core instances); or a JavaScript bundle that is not UTF-8 or has an `import` | Build a component (`wasm32-wasip2`), smaller if a cap says so; bundle JavaScript into one module without `import` |
| `WASM_WORLD_UNSUPPORTED` | The manifest's `world` is not `kn:extension/write@1.0.0` | Declare the world this platform offers |
| `WASM_WORLD_MISMATCH` | The component does not export `kn:extension/hooks` and `validators` at `1.x` with the world's types | Build against kn-protocol's `wit/kn-extension/` |
| `WASM_IMPORT_NOT_ALLOWED` | It imports an interface outside the allowed set; the detail names it (`wasi:sockets/…`, `wasi:http/…`) | Remove the dependency that opens sockets or files; wasm code has no network |

The detail never holds code bytes. The allowed imports are in kn-protocol's `wit/README.md`.

## wasmtime advisories

wasmtime's security advisories are this sandbox's advisories. `cargo deny` fails CI on a RUSTSEC
advisory. A wasmtime security release is a pin bump PR the same week:

1. Bump `wasmtime`, `wasmtime-wasi` and `wasmtime-wasi-io` together in
   `crates/core-wasm/Cargo.toml` (exact pins), and `wasmparser` and `wit-parser` to the versions the
   new wasmtime uses.
2. Update `"wasmtime"` in `engine::settings()` and in the test `engine_config_snapshot`: the
   fingerprint of the compiled cache changes with it.
3. Run `cargo nextest run -p core-wasm`. If `fuel_per_operation_is_pinned` moves, a guest may now
   run out of fuel at another point: say so in the release note.
4. Check `check::WASI_PATCH` against the new wasmtime-wasi's WASI version (`wasi:cli@0.2.<n>`).

## A plan blocker names the code or a capability

The install plan checks the code again (the engine may have changed since the fetch) and the
capabilities against the tenant:

| Code | Meaning |
|---|---|
| `WASM_COMPONENT_INVALID`, `WASM_WORLD_*`, `WASM_IMPORT_NOT_ALLOWED` at `/wasmComponents/<n>` | as at the fetch; for a JavaScript bundle also a syntax error or a compile past `wasm.compile.fuel` or `wasm.compile.max-bytecode-bytes` |
| `WASM_DECLARATION_INVALID` | a capability names a system or unknown collection, reads what the consent does not read, or writes a field the consent does not write or the platform keeps (protected, owner, computed, system) |
| `WASM_CAPABILITY_LIMIT` | more than `wasm.write.max-capabilities-per-collection` capabilities would run on one collection's writes, counting every running install and `*` |

## A write answers `MODULE_*`

| Answer | Meaning | What to do |
|---|---|---|
| `422 MODULE_REJECTED`, `409 MODULE_CONFLICT` | the module's own refusal, with its message | nothing: it is the module's rule |
| `422 MODULE_FAILED` `fuel`, `memory`, `stack`, `trap`, `invalid-verdict`, `invalid-change`, `input-too-large`, `output-too-large`, `call-limit`, `forbidden` | the module's code could not decide, the same way on every retry | the module's author fixes it. Disabling the install stops it at once on every replica. `forbidden`: a validator's field its principal can no longer read |
| `503 MODULE_UNAVAILABLE` `busy` | no pool slot, tenant slot or tenant fuel within `wasm.slot-wait-ms`, or guest memory is full | watch `kn.wasm.pool.in_use` against `KN_WASM_POOL_SLOTS`; raise the slots, `KN_WASM_THREADS` or `KN_WASM_MEMORY_MIB` (a restart), or the tenant's `wasm.max-concurrent-per-tenant`. One tenant holds at most three quarters of the slots |
| `503 MODULE_UNAVAILABLE` `deadline` | the call's deadline or the write's `wasm.write.budget-ms` passed | a stalled read or a starved process: check database latency and guest thread load |
| `503 MODULE_UNAVAILABLE` `compiling` | the code was not compiled within `wasm.compile-wait-ms`, or the tenant is past `wasm.compile.max-per-hour-per-tenant` | it passes on a retry once the compile lands (`kn.wasm.compiles`, `kn.wasm.compile.duration`) |
| `503 MODULE_UNAVAILABLE` `unavailable` | the code could not be loaded, its stored bytes fail their digest, the install is not enabled or its principal not `ACTIVE`, or a read left the transaction unusable | see the `error` log; a digest mismatch means the stored blob changed: fetch the version again |

A failing module with `failurePolicy: ignore` does not refuse writes: look for the `warn` line
"a hook with failurePolicy ignore could not decide" and the `ignored` outcome of `kn.wasm.calls`.

## Guest logs

Guest lines go to the target `kn::wasm::guest` with `tenant_id`, `module`, `capability` and
`guest_level`, at `warn` at most. They are the module's own text and may hold what its principal
reads. Every guest string is escaped; lines are capped per call (`wasm.log.max-lines`,
`wasm.log.max-bytes`) and per tenant per minute; drops count in `kn.wasm.log.dropped`.

## The JavaScript engine

`crates/core-wasm/engine/kn-js-engine.wasm` is vendored with its `sha256`. A process whose vendored
engine does not match refuses to start. To move to a new engine: copy the release's file and
digest from kn-sdk-rust, update `engine/SOURCE` with the tag, and let CI's `engine-provenance`
rebuild and compare. QuickJS and rquickjs advisories are tracked with wasmtime's.

## Flow scripts

A flow's `script.run` step runs JavaScript typed by a tenant's admin (kn-dev spec p8/42), on the same
engine with its own places, threads and fuel.

- **Turn them off:** set `wasm.script.enabled` to `false`, for the platform, a tier or one tenant.
  Every script step then fails `Script.Disabled` and nothing runs; flows still save. It works from
  the next step on, with no restart.
- **Steps wait, or a trial answers `503 SCRIPT_BUSY`:** every place is taken, or the tenant is at its
  share (`wasm.script.max-concurrent-per-tenant`, never more than half the places) or out of fuel
  (`wasm.script.fuel-per-second-per-tenant`). A waiting step holds no worker, spends no attempt and
  tries again after 1 to 3 s. Raise `KN_SCRIPT_SLOTS` (a restart) or the setting. Right after a start
  it is the JavaScript engine still compiling, about a second: a save or a trial that waited
  `wasm.compile-wait-ms` for it answers the same `503`, with `Retry-After: 1`.
- **`Script.LimitExceeded`:** the cause names the limit: `fuel`, `memory`, `stack`, `input` or
  `output`. The settings are `wasm.script.fuel` and `wasm.script.memory-mib`; input and output are
  bounded by `flows.run.max-state-bytes`. An endless loop ends on `fuel`.
- **What is logged:** a script's `console` lines, with the tenant, run and step. The text of an error
  is in the run only.

## Bootstrap

`KN_WASM_POOL_SLOTS` (1–1024, 64), `KN_WASM_THREADS` (1–64, 2), `KN_WASM_COMPILE_THREADS` (1–16,
1), `KN_WASM_MEMORY_MIB` (64–65536, 2048). A value out of range refuses to start (`78`).

`KN_SCRIPT_SLOTS` (2–64, 8) is how many flow scripts run at once, beside the write hooks' slots.
Their memory is at most the slots times `wasm.script.memory-mib`, outside `KN_WASM_MEMORY_MIB`.

Document renders (kn-dev spec p6/12 C21) have their own: `KN_RENDER_SLOTS` (2–8, 2) generations
and `KN_PREVIEW_SLOTS` (2–4, 2) previews at once, each a pool instance beside the write hooks'
slots and a thread of the render runtime, and `KN_RENDER_MEMORY_MIB` (512–16384, 2048), the memory
of all renders at once. A render takes its whole `wasm.render.memory-mib` (default 384) at
admission: with the defaults, four renders fit. One slot of either kind refuses to start.

The document renderer is checked at startup (its digest, its shape, no import) and compiled once,
in the background, after ready: about 30 s of one compile thread. Until then a render answers
`503 DOCUMENT_RENDER_BUSY`; the task is `document renderer warm-up`.
