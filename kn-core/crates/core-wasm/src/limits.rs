//! A call's limits (spec p4/11 → Limits). The effective value of each is the lowest of three:
//! the platform or tier setting, what the module asked for, and the hard cap of [`crate::caps`].

use std::time::Duration;

use crate::caps;

/// The per-call settings (`wasm.write.*`, `wasm.log.*`), as the settings service resolved them
/// for the tenant. The defaults are the seeded ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `wasm.write.fuel`.
    pub fuel: u64,
    /// `wasm.write.memory-mib`.
    pub memory_mib: u64,
    /// `wasm.write.deadline-ms`.
    pub deadline_ms: u64,
    /// `wasm.write.max-host-calls`.
    pub max_host_calls: u64,
    /// `wasm.write.max-input-bytes`.
    pub max_input_bytes: u64,
    /// `wasm.write.max-output-bytes`.
    pub max_output_bytes: u64,
    /// `wasm.write.max-reads`.
    pub max_reads: u64,
    /// `wasm.write.max-read-records`.
    pub max_read_records: u64,
    /// `wasm.log.max-lines`.
    pub log_max_lines: u64,
    /// `wasm.log.max-bytes`.
    pub log_max_bytes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fuel: 500_000_000,
            memory_mib: 64,
            deadline_ms: 2000,
            max_host_calls: 10_000,
            max_input_bytes: 262_144,
            max_output_bytes: 262_144,
            max_reads: 10,
            max_read_records: 50,
            log_max_lines: 20,
            log_max_bytes: 8192,
        }
    }
}

/// What the module asked for: its component's `limits` and its capability's `timeoutMs`. It may
/// ask for less, never more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Requested {
    /// `wasmComponents[].limits.fuel`.
    pub fuel: Option<u64>,
    /// `wasmComponents[].limits.memoryMiB`.
    pub memory_mib: Option<u64>,
    /// The capability's `timeoutMs`.
    pub timeout_ms: Option<u64>,
}

/// One call's effective limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Fuel for the call, host calls included.
    pub fuel: u64,
    /// The most linear memory, in bytes.
    pub memory_bytes: usize,
    /// The wall-clock deadline.
    pub deadline: Duration,
    /// Host calls: `log`, `records`, every WASI call.
    pub host_calls: u64,
    /// The `write` record's size.
    pub input_bytes: usize,
    /// The verdict's size; separately, the bytes all of the call's reads return.
    pub output_bytes: usize,
    /// `records.get` and `records.find` calls.
    pub reads: u32,
    /// Records one `find` returns.
    pub read_records: u32,
    /// `log` lines kept.
    pub log_lines: usize,
    /// `log` bytes kept.
    pub log_bytes: usize,
}

fn lowest(setting: u64, requested: Option<u64>, cap: u64, floor: u64) -> u64 {
    setting.min(requested.unwrap_or(u64::MAX)).min(cap).max(floor)
}

impl Limits {
    /// The lowest of the settings, the module's request and the hard caps. `budget_left` is what
    /// is left of the write's budget: the deadline never passes it.
    #[must_use]
    pub fn effective(settings: &Settings, requested: &Requested, budget_left: Option<Duration>) -> Self {
        let deadline_ms = lowest(settings.deadline_ms, requested.timeout_ms, caps::DEADLINE_MS, 1);
        let mut deadline = Duration::from_millis(deadline_ms);
        if let Some(left) = budget_left {
            deadline = deadline.min(left);
        }
        let memory_mib = lowest(settings.memory_mib, requested.memory_mib, caps::MEMORY_MIB, 1);
        Self {
            fuel: lowest(settings.fuel, requested.fuel, caps::FUEL, 1),
            memory_bytes: usize::try_from(memory_mib << 20).unwrap_or(caps::SLOT_MEMORY_BYTES),
            deadline,
            host_calls: settings.max_host_calls.min(caps::HOST_CALLS),
            input_bytes: clamp_usize(settings.max_input_bytes, caps::INPUT_BYTES),
            output_bytes: clamp_usize(settings.max_output_bytes, caps::OUTPUT_BYTES),
            reads: u32::try_from(settings.max_reads.min(caps::READS)).unwrap_or(u32::MAX),
            read_records: u32::try_from(settings.max_read_records.clamp(1, caps::READ_RECORDS)).unwrap_or(u32::MAX),
            log_lines: clamp_usize(settings.log_max_lines, caps::LOG_LINES),
            log_bytes: clamp_usize(settings.log_max_bytes, caps::LOG_BYTES),
        }
    }
}

fn clamp_usize(value: u64, cap: u64) -> usize {
    usize::try_from(value.min(cap)).unwrap_or(usize::MAX)
}

/// One tenant's share of a process (`wasm.max-concurrent-per-tenant`,
/// `wasm.fuel-per-second-per-tenant`, `wasm.max-memory-mib-per-tenant`, `wasm.slot-wait-ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Share {
    /// Whose share: the tenant's id.
    pub tenant: uuid::Uuid,
    /// Calls running at once.
    pub max_concurrent: u64,
    /// The fuel bucket's refill, per second.
    pub fuel_per_second: u64,
    /// The memory of the tenant's stores running at once, in MiB.
    pub max_memory_mib: u64,
    /// How long a call waits for a pool slot, a tenant slot and its fuel.
    pub slot_wait_ms: u64,
}

impl Share {
    /// The seeded defaults for `tenant`.
    #[must_use]
    pub fn of(tenant: uuid::Uuid) -> Self {
        Self {
            tenant,
            max_concurrent: 8,
            fuel_per_second: 5_000_000_000,
            max_memory_mib: 512,
            slot_wait_ms: 100,
        }
    }

    /// The tenant's concurrent calls: the setting, the hard cap, and at most three quarters of
    /// the pool, so one tenant never holds every slot.
    #[must_use]
    pub fn concurrency(&self, pool_slots: u32) -> u64 {
        self.concurrent(Self::of_pool(pool_slots))
    }

    /// Three quarters of a pool's slots.
    pub(crate) fn of_pool(pool_slots: u32) -> u64 {
        (u64::from(pool_slots) * 3 / 4).max(1)
    }

    /// The tenant's concurrent calls where it may hold at most `tenant_slots`.
    pub(crate) fn concurrent(&self, tenant_slots: u64) -> u64 {
        self.max_concurrent
            .min(caps::CONCURRENT_PER_TENANT)
            .min(tenant_slots)
            .max(1)
    }

    pub(crate) fn fuel_rate(&self) -> u64 {
        self.fuel_per_second.clamp(1, caps::FUEL_PER_SECOND_PER_TENANT)
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        usize::try_from(self.max_memory_mib.min(caps::MEMORY_MIB_PER_TENANT) << 20).unwrap_or(usize::MAX)
    }

    pub(crate) fn slot_wait(&self) -> Duration {
        Duration::from_millis(self.slot_wait_ms.min(caps::SLOT_WAIT_MS))
    }
}

/// The static caps of a component (`wasm.compile.*`), checked before Cranelift ever runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticCaps {
    /// `wasm.compile.max-code-bytes`: the code sections together.
    pub code_bytes: u64,
    /// `wasm.compile.max-functions`.
    pub functions: u64,
    /// `wasm.compile.max-function-bytes`: one body.
    pub function_bytes: u64,
    /// `wasm.compile.max-locals`: locals in one function.
    pub locals: u64,
}

impl Default for StaticCaps {
    fn default() -> Self {
        Self {
            code_bytes: 4_194_304,
            functions: 20_000,
            function_bytes: 524_288,
            locals: 10_000,
        }
    }
}

impl StaticCaps {
    /// These caps, each at most its hard cap.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            code_bytes: self.code_bytes.min(caps::CODE_BYTES),
            functions: self.functions.min(caps::FUNCTIONS),
            function_bytes: self.function_bytes.min(caps::FUNCTION_BYTES),
            locals: self.locals.min(caps::LOCALS),
        }
    }
}
