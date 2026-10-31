//! Tenant scripts in wasmtime: the javy engine module (QuickJS compiled to Wasm, runtime
//! pre-initialized by javy's wizer step) runs every invocation in a fresh instance.
//!
//! * One `Engine` + `Module` + `InstancePre` per process; each call gets a new `Store` and a new
//!   instance from the pooling allocator, whose linear memory is a copy-on-write map of the
//!   pre-initialized snapshot. Nothing survives an invocation.
//! * Time: fuel (deterministic instruction budget) and/or epoch interruption (wall clock).
//!   Either trap is reported as today's "Script execution timed out after N seconds".
//! * Memory: a `ResourceLimiter` caps linear memory; growing past it traps (a script cannot
//!   catch it, as it cannot catch today's `Java heap space`).
//! * Stack: javy's QuickJS does not catch its own overflow inside Wasm, so recursion ends in a
//!   trap — either the native Wasm call stack (`max_wasm_stack`) or the C shadow stack at the
//!   bottom of linear memory wrapping below address 0. Both are reported as today's
//!   "Script error: RangeError: Maximum call stack size exceeded"; neither can be caught.
//! * Capabilities: WASI preview 1 with no preopened directories, no environment, no arguments,
//!   no sockets; stdin carries the request, stdout the response, stderr the console output
//!   (capped). Clocks and random are the only ambient inputs (Date, Math.random).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kn_script_api::{
    DEFAULT_TIMEOUT_SECONDS, ScriptBackend, ScriptRequest, ScriptResult, effective_timeout,
    messages, outcome_to_result, parse_runner_response, runner_request_json, source_is_blank,
};
use wasmtime::{
    Config, Enabled, Engine, InstanceAllocationStrategy, InstancePre, Linker, Module, OptLevel,
    PoolingAllocationConfig, ResourceLimiter, Store, Trap,
};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::p1::WasiP1Ctx;
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};

/// How time is bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeLimit {
    /// Deterministic: `timeoutSeconds * fuel_per_second` units of fuel.
    Fuel { fuel_per_second: u64 },
    /// Wall clock: epoch ticks of `tick` each.
    Epoch { tick: Duration },
    /// Fuel as the budget plus the epoch as a wall-clock backstop.
    FuelAndEpoch {
        fuel_per_second: u64,
        tick: Duration,
    },
}

#[derive(Debug, Clone)]
pub struct WasmConfig {
    pub time: TimeLimit,
    /// Linear-memory cap per instance.
    pub memory_limit_bytes: usize,
    /// Native stack wasmtime allows Wasm code (guards against interpreter recursion).
    pub max_wasm_stack: usize,
    /// Pooling allocator slots (concurrent instances). `None` = on-demand allocation.
    pub pool_slots: Option<u32>,
    /// Pooling only: bytes of each linear memory reset with `memset`/copy instead of `madvise`
    /// when a slot is reused, so the next instance does not page-fault them back in.
    pub keep_resident_bytes: usize,
    /// Pooling only: use Linux's PAGEMAP_SCAN ioctl (kernel >= 6.7) to reset only dirty pages.
    pub pagemap_scan: bool,
    pub log_cap_bytes: usize,
    pub output_cap_bytes: usize,
    pub default_timeout_seconds: u32,
}

/// Fuel per second of QuickJS execution, measured by `kn-script-spike calibrate` on the spike
/// machine: 1.2e10/s for a tight loop, 8.3e9/s for an allocating one (see RESULT.md). The
/// budget sits between them; with `FuelAndEpoch` the epoch deadline still bounds wall time.
pub const DEFAULT_FUEL_PER_SECOND: u64 = 10_000_000_000;

impl Default for WasmConfig {
    fn default() -> Self {
        Self {
            time: TimeLimit::FuelAndEpoch {
                fuel_per_second: DEFAULT_FUEL_PER_SECOND,
                tick: Duration::from_millis(10),
            },
            memory_limit_bytes: 64 * 1024 * 1024,
            max_wasm_stack: 1024 * 1024,
            pool_slots: Some(64),
            keep_resident_bytes: 0,
            pagemap_scan: false,
            log_cap_bytes: 64 * 1024,
            output_cap_bytes: 16 * 1024 * 1024,
            default_timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

struct Limiter {
    cap: usize,
    hit: bool,
    peak: usize,
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > self.cap {
            self.hit = true;
            // An error (not Ok(false)) traps the instance: QuickJS never sees a failed malloc
            // it could turn into a catchable exception.
            return Err(wasmtime::format_err!("memory limit exceeded"));
        }
        self.peak = self.peak.max(desired);
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= 100_000)
    }
}

struct StoreData {
    wasi: WasiP1Ctx,
    limiter: Limiter,
}

/// Per-invocation measurements the benchmark reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct InvocationStats {
    pub instantiate: Duration,
    pub run: Duration,
    pub fuel_consumed: u64,
    pub peak_memory_bytes: usize,
}

pub struct WasmScriptEngine {
    engine: Engine,
    pre: InstancePre<StoreData>,
    config: WasmConfig,
    ticker: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// Size of the module's initial linear memory (the pre-initialized snapshot).
    pub initial_memory_bytes: usize,
    pub compile_time: Duration,
}

impl WasmScriptEngine {
    pub fn new(wasm: &[u8], config: WasmConfig) -> wasmtime::Result<Self> {
        let mut c = Config::new();
        c.cranelift_opt_level(OptLevel::Speed);
        c.max_wasm_stack(config.max_wasm_stack);
        // Unused (no async calls), but wasmtime requires it to be at least max_wasm_stack.
        c.async_stack_size(config.max_wasm_stack + 256 * 1024);
        c.memory_init_cow(true);
        let (fuel, epoch) = match config.time {
            TimeLimit::Fuel { .. } => (true, None),
            TimeLimit::Epoch { tick } => (false, Some(tick)),
            TimeLimit::FuelAndEpoch { tick, .. } => (true, Some(tick)),
        };
        c.consume_fuel(fuel);
        c.epoch_interruption(epoch.is_some());
        if let Some(slots) = config.pool_slots {
            let mut pool = PoolingAllocationConfig::new();
            pool.total_core_instances(slots)
                .total_memories(slots)
                .total_tables(slots)
                .max_memory_size(config.memory_limit_bytes)
                .max_unused_warm_slots(slots)
                .linear_memory_keep_resident(config.keep_resident_bytes)
                .pagemap_scan(if config.pagemap_scan {
                    Enabled::Yes
                } else {
                    Enabled::No
                });
            c.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        }
        let engine = Engine::new(&c)?;
        let t0 = Instant::now();
        let module = Module::new(&engine, wasm)?;
        let compile_time = t0.elapsed();
        let initial_memory_bytes = module
            .exports()
            .find_map(|e| e.ty().memory().map(|m| m.minimum()))
            .unwrap_or(0) as usize
            * 65536;

        let mut linker: Linker<StoreData> = Linker::new(&engine);
        wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |d: &mut StoreData| &mut d.wasi)?;
        let pre = linker.instantiate_pre(&module)?;

        let ticker = epoch.map(|tick| {
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = Arc::clone(&stop);
            let engine2 = engine.clone();
            let handle = std::thread::spawn(move || {
                while !stop2.load(Ordering::Relaxed) {
                    std::thread::sleep(tick);
                    engine2.increment_epoch();
                }
            });
            (stop, handle)
        });

        Ok(Self {
            engine,
            pre,
            config,
            ticker,
            initial_memory_bytes,
            compile_time,
        })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn execute_with_stats(&self, request: &ScriptRequest) -> (ScriptResult, InvocationStats) {
        let start = Instant::now();
        let mut stats = InvocationStats::default();
        if source_is_blank(request.source.as_deref()) {
            return (
                ScriptResult::failure(messages::SOURCE_REQUIRED.to_owned(), 0, String::new()),
                stats,
            );
        }
        let timeout = effective_timeout(request, self.config.default_timeout_seconds);
        let input = runner_request_json(request);
        let stdout = MemoryOutputPipe::new(self.config.output_cap_bytes);
        let stderr = MemoryOutputPipe::new(self.config.log_cap_bytes);
        let wasi = WasiCtxBuilder::new()
            .stdin(MemoryInputPipe::new(input.into_bytes()))
            .stdout(stdout.clone())
            .stderr(stderr.clone())
            .build_p1();
        let mut store = Store::new(
            &self.engine,
            StoreData {
                wasi,
                limiter: Limiter {
                    cap: self.config.memory_limit_bytes,
                    hit: false,
                    peak: self.initial_memory_bytes,
                },
            },
        );
        store.limiter(|d| &mut d.limiter);
        let fuel_budget = match self.config.time {
            TimeLimit::Fuel { fuel_per_second }
            | TimeLimit::FuelAndEpoch {
                fuel_per_second, ..
            } => Some(u64::from(timeout).saturating_mul(fuel_per_second)),
            TimeLimit::Epoch { .. } => None,
        };
        if let Some(budget) = fuel_budget {
            // Fuel is only enabled for these modes, so set_fuel cannot fail here.
            let _ = store.set_fuel(budget);
        }
        if let TimeLimit::Epoch { tick } | TimeLimit::FuelAndEpoch { tick, .. } = self.config.time {
            let ticks =
                (Duration::from_secs(u64::from(timeout)).as_nanos() / tick.as_nanos()) as u64;
            store.set_epoch_deadline(ticks.max(1) + 1);
            store.epoch_deadline_trap();
        }

        let elapsed_ms = |s: Instant| s.elapsed().as_millis() as u64;
        let logs = |p: &MemoryOutputPipe| String::from_utf8_lossy(&p.contents()).into_owned();

        let instance = match self.pre.instantiate(&mut store) {
            Ok(i) => i,
            Err(e) => {
                return (
                    ScriptResult::failure(
                        format!("{}{e}", messages::EXECUTION_ERROR),
                        elapsed_ms(start),
                        String::new(),
                    ),
                    stats,
                );
            }
        };
        stats.instantiate = start.elapsed();
        let run_start = Instant::now();
        let call = instance
            .get_typed_func::<(), ()>(&mut store, "_start")
            .and_then(|f| f.call(&mut store, ()));
        stats.run = run_start.elapsed();
        if let Some(budget) = fuel_budget {
            stats.fuel_consumed = budget.saturating_sub(store.get_fuel().unwrap_or(0));
        }
        stats.peak_memory_bytes = store.data().limiter.peak;
        let ms = elapsed_ms(start);
        let log_text = logs(&stderr);

        if let Err(e) = call {
            let exited_ok = e
                .downcast_ref::<wasmtime_wasi::I32Exit>()
                .is_some_and(|x| x.0 == 0);
            if !exited_ok {
                return (self.map_trap(&e, timeout, &store, ms, log_text), stats);
            }
        }
        let text = String::from_utf8_lossy(&stdout.contents()).into_owned();
        let result = match parse_runner_response(&text) {
            Ok(outcome) => outcome_to_result(outcome, ms, log_text),
            Err(bad) => {
                ScriptResult::failure(format!("{}{bad}", messages::EXECUTION_ERROR), ms, log_text)
            }
        };
        (result, stats)
    }

    fn map_trap(
        &self,
        e: &wasmtime::Error,
        timeout: u32,
        store: &Store<StoreData>,
        ms: u64,
        logs: String,
    ) -> ScriptResult {
        if store.data().limiter.hit {
            return ScriptResult::failure(
                messages::memory_limit(self.config.memory_limit_bytes),
                ms,
                logs,
            );
        }
        match e.downcast_ref::<Trap>() {
            Some(Trap::OutOfFuel) | Some(Trap::Interrupt) => {
                ScriptResult::failure(messages::timed_out(timeout), ms, logs)
            }
            Some(Trap::StackOverflow) => ScriptResult::failure(
                format!("{}{}", messages::SCRIPT_ERROR, messages::STACK_OVERFLOW),
                ms,
                logs,
            ),
            // The C shadow stack lives at the bottom of linear memory (stack-first layout), so
            // running it out wraps the stack pointer below 0 and the next access faults above
            // 4 GiB: a clean trap, never a write into the heap. Report it as a stack overflow.
            Some(Trap::MemoryOutOfBounds) if shadow_stack_wrapped(&format!("{e:#}")) => {
                ScriptResult::failure(
                    format!("{}{}", messages::SCRIPT_ERROR, messages::STACK_OVERFLOW),
                    ms,
                    logs,
                )
            }
            _ => {
                // javy aborts (`unreachable`) after printing an uncaught engine error to stderr.
                let detail = if logs.trim().is_empty() {
                    format!("{e:#}")
                } else {
                    logs.trim().to_owned()
                };
                ScriptResult::failure(format!("{}{detail}", messages::EXECUTION_ERROR), ms, logs)
            }
        }
    }
}

/// True when wasmtime's fault text names an address at or above 4 GiB (a wrapped 32-bit stack
/// pointer plus offset) — wasmtime does not expose the address structurally.
fn shadow_stack_wrapped(text: &str) -> bool {
    const MARK: &str = "memory fault at wasm address 0x";
    text.find(MARK)
        .map(|i| &text[i + MARK.len()..])
        .and_then(|rest| {
            let hex: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
            u64::from_str_radix(&hex, 16).ok()
        })
        .is_some_and(|addr| addr >= 1 << 32)
}

impl ScriptBackend for WasmScriptEngine {
    fn name(&self) -> &'static str {
        "wasmtime+javy"
    }

    fn execute(&self, request: &ScriptRequest) -> ScriptResult {
        self.execute_with_stats(request).0
    }
}

impl Drop for WasmScriptEngine {
    fn drop(&mut self) {
        if let Some((stop, handle)) = self.ticker.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shadow_stack_wrapped;

    #[test]
    fn only_faults_above_4_gib_count_as_a_wrapped_shadow_stack() {
        assert!(shadow_stack_wrapped(
            "error while executing: memory fault at wasm address 0x100000064 in linear memory"
        ));
        assert!(!shadow_stack_wrapped(
            "memory fault at wasm address 0x3fff0 in linear memory"
        ));
        assert!(!shadow_stack_wrapped(
            "wasm trap: out of bounds memory access"
        ));
    }
}
