//! The `wasm.*` settings (kn-dev spec p4/11 → Limits): core's package defines the 35 of them
//! with their defaults, ranges and scopes. Each reader here falls back to the seeded default when
//! a value cannot be read, so a missing row never lifts a bound, and `core-wasm` clamps every
//! value to its hard cap whatever a row says.
//!
//! [`DEFINITIONS`] is the table the definitions are checked against
//! (`kn_core::tests::wasm_settings_definitions`): key, minimum, hard cap, default.

use std::time::Duration;

use core_wasm::{CacheLimits, ScriptSettings, Settings, Share, StaticCaps, caps};
use kn_settings::View;

/// `wasm.write.fuel`.
pub const FUEL: &str = "wasm.write.fuel";
/// `wasm.write.memory-mib`.
pub const MEMORY_MIB: &str = "wasm.write.memory-mib";
/// `wasm.write.deadline-ms`.
pub const DEADLINE_MS: &str = "wasm.write.deadline-ms";
/// `wasm.write.budget-ms`.
pub const BUDGET_MS: &str = "wasm.write.budget-ms";
/// `wasm.write.max-calls`.
pub const MAX_CALLS: &str = "wasm.write.max-calls";
/// `wasm.write.max-host-calls`.
pub const MAX_HOST_CALLS: &str = "wasm.write.max-host-calls";
/// `wasm.write.max-input-bytes`.
pub const MAX_INPUT_BYTES: &str = "wasm.write.max-input-bytes";
/// `wasm.write.max-output-bytes`.
pub const MAX_OUTPUT_BYTES: &str = "wasm.write.max-output-bytes";
/// `wasm.write.max-reads`.
pub const MAX_READS: &str = "wasm.write.max-reads";
/// `wasm.write.max-read-records`.
pub const MAX_READ_RECORDS: &str = "wasm.write.max-read-records";
/// `wasm.write.max-capabilities-per-collection`.
pub const MAX_CAPABILITIES_PER_COLLECTION: &str = "wasm.write.max-capabilities-per-collection";
/// `wasm.max-concurrent-per-tenant`.
pub const MAX_CONCURRENT_PER_TENANT: &str = "wasm.max-concurrent-per-tenant";
/// `wasm.fuel-per-second-per-tenant`.
pub const FUEL_PER_SECOND_PER_TENANT: &str = "wasm.fuel-per-second-per-tenant";
/// `wasm.max-memory-mib-per-tenant`.
pub const MAX_MEMORY_MIB_PER_TENANT: &str = "wasm.max-memory-mib-per-tenant";
/// `wasm.slot-wait-ms`.
pub const SLOT_WAIT_MS: &str = "wasm.slot-wait-ms";
/// `wasm.compile-wait-ms`.
pub const COMPILE_WAIT_MS: &str = "wasm.compile-wait-ms";
/// `wasm.cache.max-compiled-bytes`.
pub const CACHE_MAX_BYTES: &str = "wasm.cache.max-compiled-bytes";
/// `wasm.cache.max-compiled-bytes-per-tenant`.
pub const CACHE_MAX_BYTES_PER_TENANT: &str = "wasm.cache.max-compiled-bytes-per-tenant";
/// `wasm.compile.max-code-bytes`.
pub const COMPILE_MAX_CODE_BYTES: &str = "wasm.compile.max-code-bytes";
/// `wasm.compile.max-functions`.
pub const COMPILE_MAX_FUNCTIONS: &str = "wasm.compile.max-functions";
/// `wasm.compile.max-function-bytes`.
pub const COMPILE_MAX_FUNCTION_BYTES: &str = "wasm.compile.max-function-bytes";
/// `wasm.compile.max-locals`.
pub const COMPILE_MAX_LOCALS: &str = "wasm.compile.max-locals";
/// `wasm.compile.fuel`.
pub const COMPILE_FUEL: &str = "wasm.compile.fuel";
/// `wasm.compile.max-bytecode-bytes`.
pub const COMPILE_MAX_BYTECODE_BYTES: &str = "wasm.compile.max-bytecode-bytes";
/// `wasm.compile.max-per-hour-per-tenant`.
pub const COMPILE_MAX_PER_HOUR_PER_TENANT: &str = "wasm.compile.max-per-hour-per-tenant";
/// `wasm.log.max-lines`.
pub const LOG_MAX_LINES: &str = "wasm.log.max-lines";
/// `wasm.log.max-bytes`.
pub const LOG_MAX_BYTES: &str = "wasm.log.max-bytes";
/// `wasm.log.max-lines-per-minute-per-tenant`.
pub const LOG_MAX_LINES_PER_MINUTE_PER_TENANT: &str = "wasm.log.max-lines-per-minute-per-tenant";

/// `wasm.script.enabled` (kn-dev spec p8/42 R18), the one that is no number: [`scripts_enabled`].
pub const SCRIPT_ENABLED: &str = "wasm.script.enabled";
/// `wasm.script.fuel`.
pub const SCRIPT_FUEL: &str = "wasm.script.fuel";
/// `wasm.script.memory-mib`.
pub const SCRIPT_MEMORY_MIB: &str = "wasm.script.memory-mib";
/// `wasm.script.deadline-ms`.
pub const SCRIPT_DEADLINE_MS: &str = "wasm.script.deadline-ms";
/// `wasm.script.max-source-bytes`.
pub const SCRIPT_MAX_SOURCE_BYTES: &str = "wasm.script.max-source-bytes";
/// `wasm.script.max-concurrent-per-tenant`.
pub const SCRIPT_MAX_CONCURRENT_PER_TENANT: &str = "wasm.script.max-concurrent-per-tenant";
/// `wasm.script.fuel-per-second-per-tenant`.
pub const SCRIPT_FUEL_PER_SECOND_PER_TENANT: &str = "wasm.script.fuel-per-second-per-tenant";
/// `flows.run.max-state-bytes`: a script's input and output are at most a run's state.
pub const MAX_STATE_BYTES: &str = "flows.run.max-state-bytes";

/// One definition, as → Limits states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The key.
    pub key: &'static str,
    /// The schema minimum.
    pub minimum: u64,
    /// The schema maximum: the hard cap of [`core_wasm::caps`].
    pub maximum: u64,
    /// The seeded default.
    pub default: u64,
    /// The scopes: `P` or `P T`.
    pub scopes: &'static [&'static str],
    /// `admin` or `platform`.
    pub exposure: &'static str,
}

const PT: &[&str] = &["PLATFORM", "TIER"];
const P: &[&str] = &["PLATFORM"];

const fn definition(
    key: &'static str,
    minimum: u64,
    maximum: u64,
    default: u64,
    scopes: &'static [&'static str],
    exposure: &'static str,
) -> Definition {
    Definition {
        key,
        minimum,
        maximum,
        default,
        scopes,
        exposure,
    }
}

/// The `wasm.*` definitions that are numbers, in → Limits' order; the last six are kn-dev spec
/// p8/42 R13's.
pub const DEFINITIONS: [Definition; 34] = [
    definition(FUEL, caps::FUEL_MIN, caps::FUEL, 500_000_000, PT, "admin"),
    definition(MEMORY_MIB, 1, caps::MEMORY_MIB, 64, PT, "admin"),
    definition(DEADLINE_MS, 10, caps::DEADLINE_MS, 2000, PT, "admin"),
    definition(BUDGET_MS, 10, caps::BUDGET_MS, 5000, PT, "admin"),
    definition(MAX_CALLS, 1, caps::CALLS, 1000, PT, "admin"),
    definition(MAX_HOST_CALLS, 1, caps::HOST_CALLS, 10_000, PT, "admin"),
    definition(MAX_INPUT_BYTES, 65_536, caps::INPUT_BYTES, 262_144, PT, "admin"),
    definition(MAX_OUTPUT_BYTES, 1024, caps::OUTPUT_BYTES, 262_144, PT, "admin"),
    definition(MAX_READS, 0, caps::READS, 10, PT, "admin"),
    definition(MAX_READ_RECORDS, 1, caps::READ_RECORDS, 50, PT, "admin"),
    definition(
        MAX_CAPABILITIES_PER_COLLECTION,
        1,
        caps::CAPABILITIES_PER_COLLECTION,
        10,
        PT,
        "admin",
    ),
    definition(
        MAX_CONCURRENT_PER_TENANT,
        1,
        caps::CONCURRENT_PER_TENANT,
        8,
        PT,
        "admin",
    ),
    definition(
        FUEL_PER_SECOND_PER_TENANT,
        100_000_000,
        caps::FUEL_PER_SECOND_PER_TENANT,
        5_000_000_000,
        PT,
        "admin",
    ),
    definition(
        MAX_MEMORY_MIB_PER_TENANT,
        64,
        caps::MEMORY_MIB_PER_TENANT,
        512,
        PT,
        "admin",
    ),
    definition(SLOT_WAIT_MS, 0, caps::SLOT_WAIT_MS, 100, P, "platform"),
    definition(COMPILE_WAIT_MS, 0, caps::COMPILE_WAIT_MS, 3000, P, "platform"),
    definition(
        CACHE_MAX_BYTES,
        16_777_216,
        caps::CACHE_BYTES,
        536_870_912,
        P,
        "platform",
    ),
    definition(
        CACHE_MAX_BYTES_PER_TENANT,
        1_048_576,
        caps::CACHE_BYTES_PER_TENANT,
        134_217_728,
        PT,
        "platform",
    ),
    definition(
        COMPILE_MAX_CODE_BYTES,
        65_536,
        caps::CODE_BYTES,
        4_194_304,
        PT,
        "platform",
    ),
    definition(COMPILE_MAX_FUNCTIONS, 1, caps::FUNCTIONS, 20_000, PT, "platform"),
    definition(
        COMPILE_MAX_FUNCTION_BYTES,
        1024,
        caps::FUNCTION_BYTES,
        524_288,
        PT,
        "platform",
    ),
    definition(COMPILE_MAX_LOCALS, 1, caps::LOCALS, 10_000, PT, "platform"),
    definition(
        COMPILE_FUEL,
        1_000_000,
        caps::COMPILE_FUEL,
        2_000_000_000,
        PT,
        "platform",
    ),
    definition(
        COMPILE_MAX_BYTECODE_BYTES,
        65_536,
        caps::BYTECODE_BYTES,
        8_388_608,
        PT,
        "platform",
    ),
    definition(
        COMPILE_MAX_PER_HOUR_PER_TENANT,
        1,
        caps::COMPILES_PER_HOUR_PER_TENANT,
        100,
        PT,
        "platform",
    ),
    definition(LOG_MAX_LINES, 0, caps::LOG_LINES, 20, P, "platform"),
    definition(LOG_MAX_BYTES, 0, caps::LOG_BYTES, 8192, P, "platform"),
    definition(
        LOG_MAX_LINES_PER_MINUTE_PER_TENANT,
        0,
        caps::LOG_LINES_PER_MINUTE_PER_TENANT,
        600,
        PT,
        "platform",
    ),
    definition(
        SCRIPT_FUEL,
        caps::FUEL_MIN,
        caps::SCRIPT_FUEL,
        1_000_000_000,
        PT,
        "admin",
    ),
    definition(SCRIPT_MEMORY_MIB, 1, caps::SCRIPT_MEMORY_MIB, 64, PT, "admin"),
    definition(SCRIPT_DEADLINE_MS, 10, caps::SCRIPT_DEADLINE_MS, 5000, PT, "admin"),
    definition(
        SCRIPT_MAX_SOURCE_BYTES,
        1024,
        caps::SCRIPT_SOURCE_BYTES,
        32_768,
        PT,
        "admin",
    ),
    definition(
        SCRIPT_MAX_CONCURRENT_PER_TENANT,
        1,
        caps::SCRIPT_SLOTS.1 as u64,
        4,
        PT,
        "admin",
    ),
    definition(
        SCRIPT_FUEL_PER_SECOND_PER_TENANT,
        caps::FUEL_MIN,
        caps::FUEL_PER_SECOND_PER_TENANT,
        4_000_000_000,
        PT,
        "admin",
    ),
];

fn default_of(key: &str) -> u64 {
    DEFINITIONS.iter().find(|d| d.key == key).map_or(0, |d| d.default)
}

/// `key`'s value in `view`, its seeded default when it cannot be read, at most its hard cap.
pub fn value(view: &View, key: &str) -> u64 {
    let maximum = DEFINITIONS
        .iter()
        .find(|d| d.key == key)
        .map_or(u64::MAX, |d| d.maximum);
    view.u64_or(key, default_of(key)).min(maximum)
}

/// The per-call settings of a tenant.
pub fn call(view: &View) -> Settings {
    Settings {
        fuel: value(view, FUEL),
        memory_mib: value(view, MEMORY_MIB),
        deadline_ms: value(view, DEADLINE_MS),
        max_host_calls: value(view, MAX_HOST_CALLS),
        max_input_bytes: value(view, MAX_INPUT_BYTES),
        max_output_bytes: value(view, MAX_OUTPUT_BYTES),
        max_reads: value(view, MAX_READS),
        max_read_records: value(view, MAX_READ_RECORDS),
        log_max_lines: value(view, LOG_MAX_LINES),
        log_max_bytes: value(view, LOG_MAX_BYTES),
    }
}

/// A tenant's share of the process.
pub fn share(view: &View, tenant: uuid::Uuid) -> Share {
    Share {
        tenant,
        max_concurrent: value(view, MAX_CONCURRENT_PER_TENANT),
        fuel_per_second: value(view, FUEL_PER_SECOND_PER_TENANT),
        max_memory_mib: value(view, MAX_MEMORY_MIB_PER_TENANT),
        slot_wait_ms: value(view, SLOT_WAIT_MS),
    }
}

/// A tenant's static caps (`wasm.compile.*`).
pub fn static_caps(view: &View) -> StaticCaps {
    StaticCaps {
        code_bytes: value(view, COMPILE_MAX_CODE_BYTES),
        functions: value(view, COMPILE_MAX_FUNCTIONS),
        function_bytes: value(view, COMPILE_MAX_FUNCTION_BYTES),
        locals: value(view, COMPILE_MAX_LOCALS),
    }
}

/// A bundle's compile limits (`wasm.compile.fuel`, `wasm.compile.max-bytecode-bytes`).
pub fn bundle(view: &View) -> core_wasm::js::BundleLimits {
    core_wasm::js::BundleLimits {
        fuel: value(view, COMPILE_FUEL),
        bytecode_bytes: value(view, COMPILE_MAX_BYTECODE_BYTES),
    }
}

/// The compiled cache's limits, a tenant's share among them.
pub fn cache(view: &View) -> CacheLimits {
    CacheLimits {
        max_bytes: value(view, CACHE_MAX_BYTES),
        max_bytes_per_tenant: value(view, CACHE_MAX_BYTES_PER_TENANT),
        max_per_hour_per_tenant: value(view, COMPILE_MAX_PER_HOUR_PER_TENANT),
    }
}

/// `wasm.script.enabled`: whether the tenant's script steps run (kn-dev spec p8/42 R18).
pub fn scripts_enabled(view: &View) -> bool {
    view.get(SCRIPT_ENABLED).unwrap_or(true)
}

/// A flow script's limits and share (kn-dev spec p8/42 R13, R14).
pub fn script(view: &View) -> ScriptSettings {
    ScriptSettings {
        fuel: value(view, SCRIPT_FUEL),
        memory_mib: value(view, SCRIPT_MEMORY_MIB),
        deadline_ms: value(view, SCRIPT_DEADLINE_MS),
        max_concurrent: value(view, SCRIPT_MAX_CONCURRENT_PER_TENANT),
        fuel_per_second: value(view, SCRIPT_FUEL_PER_SECOND_PER_TENANT),
        slot_wait_ms: value(view, SLOT_WAIT_MS),
        compile_wait_ms: value(view, COMPILE_WAIT_MS),
        compile: bundle(view),
        cache: cache(view),
        max_value_bytes: view.u64_or(MAX_STATE_BYTES, ScriptSettings::default().max_value_bytes),
        log_max_lines: value(view, LOG_MAX_LINES),
        log_max_bytes: value(view, LOG_MAX_BYTES),
    }
}

/// `wasm.write.budget-ms`: the wall clock of every call of one write.
pub fn budget(view: &View) -> Duration {
    Duration::from_millis(value(view, BUDGET_MS))
}

/// `wasm.write.max-calls`.
pub fn max_calls(view: &View) -> u64 {
    value(view, MAX_CALLS)
}

/// `wasm.write.max-capabilities-per-collection`.
pub fn max_capabilities_per_collection(view: &View) -> u64 {
    value(view, MAX_CAPABILITIES_PER_COLLECTION)
}

/// `wasm.compile-wait-ms`.
pub fn compile_wait(view: &View) -> Duration {
    Duration::from_millis(value(view, COMPILE_WAIT_MS))
}

/// `wasm.log.max-lines-per-minute-per-tenant`.
pub fn log_lines_per_minute(view: &View) -> u64 {
    value(view, LOG_MAX_LINES_PER_MINUTE_PER_TENANT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_is_within_its_range() {
        for d in DEFINITIONS {
            assert!(d.minimum <= d.default && d.default <= d.maximum, "{}", d.key);
        }
        let keys: std::collections::BTreeSet<&str> = DEFINITIONS.iter().map(|d| d.key).collect();
        assert_eq!(keys.len(), 34);
    }

    #[test]
    fn the_defaults_are_core_wasms() {
        let settings = Settings::default();
        assert_eq!(default_of(FUEL), settings.fuel);
        assert_eq!(default_of(MEMORY_MIB), settings.memory_mib);
        assert_eq!(default_of(MAX_READS), settings.max_reads);
        let caps = StaticCaps::default();
        assert_eq!(default_of(COMPILE_MAX_CODE_BYTES), caps.code_bytes);
        let cache = CacheLimits::default();
        assert_eq!(default_of(CACHE_MAX_BYTES), cache.max_bytes);
        let share = Share::of(uuid::Uuid::nil());
        assert_eq!(default_of(FUEL_PER_SECOND_PER_TENANT), share.fuel_per_second);
        let script = ScriptSettings::default();
        assert_eq!(
            [
                SCRIPT_FUEL,
                SCRIPT_MEMORY_MIB,
                SCRIPT_DEADLINE_MS,
                SCRIPT_MAX_CONCURRENT_PER_TENANT,
                SCRIPT_FUEL_PER_SECOND_PER_TENANT
            ]
            .map(default_of),
            [
                script.fuel,
                script.memory_mib,
                script.deadline_ms,
                script.max_concurrent,
                script.fuel_per_second
            ]
        );
    }
}
