# Runbook: the wasm sandbox

`crates/core-wasm` runs a module's wasm code (kn-dev spec p4/11). Today only its check runs in
production: the module fetch refuses code the sandbox would not run. The engine, the pool and the
compiled cache are built and tested, and nothing calls them until the bindings land
([`.claude/docs/wasm.md`](../../.claude/docs/wasm.md) → What is built). The sections marked
"when the bindings land" describe what an operator will see then.

## A module version is refused: `422 INVALID_WASM_COMPONENT`

`POST /api/module-versions` (or the admin route) fetched a `wasmComponents[]` file whose digest was
right and whose code the check refuses. `meta.file` is the file and `meta.problem` the reason.
Nothing is stored.

| `meta.problem` | Meaning | What the module's author does |
|---|---|---|
| `WASM_COMPONENT_INVALID` | Not a component (a core module is refused), invalid, past a static cap (4 MiB of code, 20 000 functions, 512 KiB in one function, 10 000 locals) or the pool's maxima (1 memory of at most 512 MiB, 8 tables, 32 core instances); or a JavaScript bundle | Build a component (`wasm32-wasip2`), smaller if a cap says so. JavaScript bundles are refused until the engine ships |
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

## When the bindings land

- **`503 MODULE_UNAVAILABLE` `busy`**: no pool slot, tenant slot or tenant fuel within
  `wasm.slot-wait-ms`, or guest memory is full. Watch `kn.wasm.pool.in_use` against
  `KN_WASM_POOL_SLOTS` and raise the slots, `KN_WASM_THREADS` or `KN_WASM_MEMORY_MIB` (a restart).
  One tenant holds at most three quarters of the slots.
- **`422 MODULE_FAILED` `fuel`, `memory`, `stack`, `trap`**: the module's code, the same way on
  every retry. The module's author fixes it; disabling the install stops it.
- **Guest logs** are the module's own text and may hold what its principal reads. They are
  escaped, capped per call and logged at `warn` at most.
- **A digest mismatch** of stored code is logged at `error` and the code never runs.
