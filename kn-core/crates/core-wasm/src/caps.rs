//! The hard caps (spec p4/11 → Limits). Each is the schema maximum of its setting, and
//! [`crate::Limits::effective`] clamps every value to it, whatever a setting says. So an edit of
//! the settings seed cannot raise a cap: these constants are code, on a security path.
//!
//! The second half is the engine's layout: constants that are not policy.

/// `wasm.write.fuel`: fuel per call.
pub const FUEL: u64 = 10_000_000_000;
/// The least fuel a call may be given.
pub const FUEL_MIN: u64 = 1_000_000;
/// `wasm.write.memory-mib`: linear memory per call, in MiB. Also a pool slot's memory size.
pub const MEMORY_MIB: u64 = 512;
/// `wasm.write.deadline-ms`: wall clock per call.
pub const DEADLINE_MS: u64 = 5_000;
/// `wasm.write.budget-ms`: wall clock for every call of one write.
pub const BUDGET_MS: u64 = 20_000;
/// `wasm.write.max-calls`: calls in one write.
pub const CALLS: u64 = 10_000;
/// `wasm.write.max-host-calls`: host calls in one call.
pub const HOST_CALLS: u64 = 100_000;
/// `wasm.write.max-input-bytes`: the `write` record's size.
pub const INPUT_BYTES: u64 = 16_777_216;
/// `wasm.write.max-output-bytes`: the verdict's size, and a call's reads' returned bytes.
pub const OUTPUT_BYTES: u64 = 4_194_304;
/// `wasm.write.max-reads`: `records` calls in one call.
pub const READS: u64 = 100;
/// `wasm.write.max-read-records`: records one `find` returns.
pub const READ_RECORDS: u64 = 200;
/// `wasm.write.max-capabilities-per-collection`.
pub const CAPABILITIES_PER_COLLECTION: u64 = 50;
/// `wasm.max-concurrent-per-tenant`.
pub const CONCURRENT_PER_TENANT: u64 = 1024;
/// `wasm.fuel-per-second-per-tenant`.
pub const FUEL_PER_SECOND_PER_TENANT: u64 = 100_000_000_000;
/// `wasm.max-memory-mib-per-tenant`.
pub const MEMORY_MIB_PER_TENANT: u64 = 65_536;
/// `wasm.slot-wait-ms`.
pub const SLOT_WAIT_MS: u64 = 2_000;
/// `wasm.compile-wait-ms`.
pub const COMPILE_WAIT_MS: u64 = 30_000;
/// `wasm.cache.max-compiled-bytes`.
pub const CACHE_BYTES: u64 = 8_589_934_592;
/// `wasm.cache.max-compiled-bytes-per-tenant`.
pub const CACHE_BYTES_PER_TENANT: u64 = 8_589_934_592;
/// `wasm.compile.max-code-bytes`: a component's code sections.
pub const CODE_BYTES: u64 = 16_777_216;
/// `wasm.compile.max-functions`.
pub const FUNCTIONS: u64 = 100_000;
/// `wasm.compile.max-function-bytes`: one function body.
pub const FUNCTION_BYTES: u64 = 2_097_152;
/// `wasm.compile.max-locals`: locals in one function.
pub const LOCALS: u64 = 50_000;
/// `wasm.compile.fuel`: the engine's fuel to compile one bundle.
pub const COMPILE_FUEL: u64 = 10_000_000_000;
/// `wasm.compile.max-bytecode-bytes`.
pub const BYTECODE_BYTES: u64 = 67_108_864;
/// `wasm.compile.max-per-hour-per-tenant`.
pub const COMPILES_PER_HOUR_PER_TENANT: u64 = 10_000;
/// `wasm.log.max-lines`.
pub const LOG_LINES: u64 = 200;
/// `wasm.log.max-bytes`.
pub const LOG_BYTES: u64 = 65_536;
/// `wasm.log.max-lines-per-minute-per-tenant`.
pub const LOG_LINES_PER_MINUTE_PER_TENANT: u64 = 100_000;

/// `wasm.render.fuel` (kn-dev spec p6/12 C21, C39): the least and the most fuel of one render.
pub const RENDER_FUEL: (u64, u64) = (1_000_000_000, 200_000_000_000);
/// `wasm.render.memory-mib`: a render's linear memory, at most a pool slot's.
pub const RENDER_MEMORY_MIB: (u64, u64) = (16, MEMORY_MIB);
/// `wasm.render.deadline-ms`.
pub const RENDER_DEADLINE_MS: (u64, u64) = (100, 20_000);
/// `wasm.render.max-input-bytes`: values, fonts and assets.
pub const RENDER_INPUT_BYTES: (u64, u64) = (1_048_576, 33_554_432);
/// `wasm.render.max-output-bytes`: the PDF and the page images.
pub const RENDER_OUTPUT_BYTES: (u64, u64) = (1_048_576, 67_108_864);
/// `documents.render.slot-wait-ms`: the most a render waits for its slot.
pub const RENDER_SLOT_WAIT_MS: u64 = 5_000;
/// `KN_RENDER_SLOTS`: generations one process runs at once. One would let a tenant's half be the
/// whole, so the least is two.
pub const RENDER_SLOTS: (u32, u32) = (2, 8);
/// `KN_PREVIEW_SLOTS`: previews one process runs at once.
pub const PREVIEW_SLOTS: (u32, u32) = (2, 4);
/// `KN_RENDER_MEMORY_MIB`: the memory of all renders running at once; at least one render at
/// the memory cap.
pub const RENDER_PROCESS_MEMORY_MIB: (u64, u64) = (MEMORY_MIB, 16_384);

/// `wasm.script.fuel` (kn-dev spec p8/42 R13): the most fuel of one flow script.
pub const SCRIPT_FUEL: u64 = 10_000_000_000;
/// `wasm.script.memory-mib`: a script's linear memory, at most a pool slot's.
pub const SCRIPT_MEMORY_MIB: u64 = MEMORY_MIB;
/// `wasm.script.deadline-ms`: the wall clock of one script.
pub const SCRIPT_DEADLINE_MS: u64 = 10_000;
/// `wasm.script.max-source-bytes`: one script's text.
pub const SCRIPT_SOURCE_BYTES: u64 = 262_144;
/// `KN_SCRIPT_SLOTS`: scripts one process runs at once. One would let a tenant's half be the
/// whole, so the least is two.
pub const SCRIPT_SLOTS: (u32, u32) = (2, 64);

/// `KN_WASM_POOL_SLOTS`: the most instances one process runs at once.
pub const POOL_SLOTS: u32 = 1024;
/// `KN_WASM_THREADS`: the most guest worker threads.
pub const THREADS: usize = 64;
/// `KN_WASM_COMPILE_THREADS`: the most compile threads.
pub const COMPILE_THREADS: usize = 16;
/// `KN_WASM_MEMORY_MIB`: the least and the most memory of all stores running at once.
pub const PROCESS_MEMORY_MIB: (u64, u64) = (64, 65_536);

/// A pool slot's linear memory: the memory hard cap.
pub const SLOT_MEMORY_BYTES: usize = (MEMORY_MIB as usize) << 20;
/// The wasm stack. About 800–1600 JavaScript frames (spike c).
pub const WASM_STACK_BYTES: usize = 1 << 20;
/// The fiber stack a call runs on: the wasm stack plus room for host functions.
pub const ASYNC_STACK_BYTES: usize = 2 << 20;
/// The epoch tick: the deadline's resolution.
pub const EPOCH_TICK_MS: u64 = 10;
/// Linear memories in one component.
pub const MEMORIES_PER_COMPONENT: u32 = 1;
/// Tables in one component: one per core module of the guest SDKs' outputs (the module, its
/// preview1 adapter and wit-component's shims).
pub const TABLES_PER_COMPONENT: u32 = 8;
/// Core instances in one component.
pub const CORE_INSTANCES_PER_COMPONENT: u32 = 32;
/// Elements in one table.
pub const TABLE_ELEMENTS: usize = 100_000;
/// The metadata of one core instance, in bytes (the pooling allocator's bound).
pub const CORE_INSTANCE_BYTES: usize = 4 << 20;
/// The metadata of one component instance, in bytes.
pub const COMPONENT_INSTANCE_BYTES: usize = 4 << 20;
/// What every host call burns, before its bytes.
pub const HOST_CALL_FUEL: u64 = 10_000;
/// What each byte crossing in or out of a host call burns.
pub const HOST_BYTE_FUEL: u64 = 1;

/// A problem's message, in characters (kn-protocol `wit/README.md` → Protocol constants).
pub const MESSAGE_CHARS: usize = 1000;
/// Problems in one verdict.
pub const PROBLEMS: usize = 100;
/// A collection name or record id passed to `records`, in bytes.
pub const NAME_BYTES: usize = 64;
/// A `find` filter, in bytes.
pub const FILTER_BYTES: usize = 4096;
/// Frames of a failure's backtrace that are kept, and the characters of each name.
pub const BACKTRACE: (usize, usize) = (20, 128);
