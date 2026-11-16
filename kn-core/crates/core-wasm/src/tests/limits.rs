use std::time::Duration;

use crate::tests::tenant;
use crate::*;

#[test]
fn the_defaults_are_the_seeded_ones() {
    let limits = Limits::effective(&Settings::default(), &Requested::default(), None);
    assert_eq!(limits.fuel, 500_000_000);
    assert_eq!(limits.memory_bytes, 64 << 20);
    assert_eq!(limits.deadline, Duration::from_millis(2000));
    assert_eq!((limits.host_calls, limits.reads, limits.read_records), (10_000, 10, 50));
    assert_eq!((limits.input_bytes, limits.output_bytes), (262_144, 262_144));
    assert_eq!((limits.log_lines, limits.log_bytes), (20, 8192));
    let share = Share::of(tenant(1));
    assert_eq!(
        (
            share.max_concurrent,
            share.fuel_per_second,
            share.max_memory_mib,
            share.slot_wait_ms
        ),
        (8, 5_000_000_000, 512, 100)
    );
    assert_eq!(
        StaticCaps::default(),
        StaticCaps {
            code_bytes: 4_194_304,
            functions: 20_000,
            function_bytes: 524_288,
            locals: 10_000
        }
    );
    assert_eq!(
        CacheLimits::default(),
        CacheLimits {
            max_bytes: 536_870_912,
            max_bytes_per_tenant: 134_217_728,
            max_per_hour_per_tenant: 100
        }
    );
}

/// Spec p4/11 → Limits: the lowest of the setting, the module's request and the hard cap.
#[test]
fn effective_limits_are_the_lowest() {
    let settings = Settings::default();
    // The module asks for less: it gets less.
    let less = Limits::effective(
        &settings,
        &Requested {
            fuel: Some(1_000),
            memory_mib: Some(16),
            timeout_ms: Some(500),
        },
        None,
    );
    assert_eq!(
        (less.fuel, less.memory_bytes, less.deadline),
        (1_000, 16 << 20, Duration::from_millis(500))
    );
    // The module asks for more: the setting holds.
    let more = Limits::effective(
        &settings,
        &Requested {
            fuel: Some(u64::MAX),
            memory_mib: Some(512),
            timeout_ms: Some(5000),
        },
        None,
    );
    assert_eq!(
        (more.fuel, more.memory_bytes, more.deadline),
        (500_000_000, 64 << 20, Duration::from_millis(2000))
    );
    // The write's budget left bounds the deadline.
    let budget = Limits::effective(&settings, &Requested::default(), Some(Duration::from_millis(30)));
    assert_eq!(budget.deadline, Duration::from_millis(30));
}

/// Spec p4/11 → Limits: a setting past its hard cap is clamped, whatever the seed says.
#[test]
fn hard_caps_clamp_every_setting() {
    let wild = Settings {
        fuel: u64::MAX,
        memory_mib: u64::MAX >> 21,
        deadline_ms: u64::MAX,
        max_host_calls: u64::MAX,
        max_input_bytes: u64::MAX,
        max_output_bytes: u64::MAX,
        max_reads: u64::MAX,
        max_read_records: u64::MAX,
        log_max_lines: u64::MAX,
        log_max_bytes: u64::MAX,
    };
    let limits = Limits::effective(
        &wild,
        &Requested {
            fuel: Some(u64::MAX),
            memory_mib: Some(100_000),
            timeout_ms: Some(u64::MAX),
        },
        None,
    );
    assert_eq!(limits.fuel, caps::FUEL);
    assert_eq!(limits.memory_bytes, caps::SLOT_MEMORY_BYTES);
    assert_eq!(limits.deadline, Duration::from_millis(caps::DEADLINE_MS));
    assert_eq!(limits.host_calls, caps::HOST_CALLS);
    assert_eq!(
        (limits.input_bytes as u64, limits.output_bytes as u64),
        (caps::INPUT_BYTES, caps::OUTPUT_BYTES)
    );
    assert_eq!(
        (u64::from(limits.reads), u64::from(limits.read_records)),
        (caps::READS, caps::READ_RECORDS)
    );
    assert_eq!(
        (limits.log_lines as u64, limits.log_bytes as u64),
        (caps::LOG_LINES, caps::LOG_BYTES)
    );
    // The schema maxima of spec p4/11's table.
    assert_eq!(
        (caps::FUEL, caps::MEMORY_MIB, caps::DEADLINE_MS, caps::BUDGET_MS),
        (10_000_000_000, 512, 5000, 20_000)
    );
    assert_eq!(
        (caps::CALLS, caps::HOST_CALLS, caps::INPUT_BYTES, caps::OUTPUT_BYTES),
        (10_000, 100_000, 16_777_216, 4_194_304)
    );
    assert_eq!(
        (caps::READS, caps::READ_RECORDS, caps::CAPABILITIES_PER_COLLECTION),
        (100, 200, 50)
    );
    assert_eq!(
        (
            caps::CONCURRENT_PER_TENANT,
            caps::FUEL_PER_SECOND_PER_TENANT,
            caps::MEMORY_MIB_PER_TENANT
        ),
        (1024, 100_000_000_000, 65_536)
    );
    assert_eq!((caps::SLOT_WAIT_MS, caps::COMPILE_WAIT_MS), (2000, 30_000));
    assert_eq!(
        (caps::CACHE_BYTES, caps::CACHE_BYTES_PER_TENANT),
        (8_589_934_592, 8_589_934_592)
    );
    assert_eq!(
        (caps::CODE_BYTES, caps::FUNCTIONS, caps::FUNCTION_BYTES, caps::LOCALS),
        (16_777_216, 100_000, 2_097_152, 50_000)
    );
    assert_eq!(
        (
            caps::COMPILE_FUEL,
            caps::BYTECODE_BYTES,
            caps::COMPILES_PER_HOUR_PER_TENANT
        ),
        (10_000_000_000, 67_108_864, 10_000)
    );
    assert_eq!(
        (caps::LOG_LINES, caps::LOG_BYTES, caps::LOG_LINES_PER_MINUTE_PER_TENANT),
        (200, 65_536, 100_000)
    );
    assert_eq!(
        (caps::HOST_CALL_FUEL, caps::HOST_BYTE_FUEL, caps::EPOCH_TICK_MS),
        (10_000, 1, 10)
    );
}

/// Spec p4/11 → Limits: one tenant never holds the whole pool.
#[test]
fn tenant_concurrency_is_capped_by_the_pool() {
    let share = Share {
        max_concurrent: 1024,
        ..Share::of(tenant(1))
    };
    assert_eq!(share.concurrency(64), 48);
    assert_eq!(share.concurrency(4), 3);
    assert_eq!(share.concurrency(1), 1);
    assert_eq!(share.concurrency(1024), 768);
    assert_eq!(Share::of(tenant(1)).concurrency(64), 8);
    assert_eq!(
        Share {
            max_concurrent: 0,
            ..share
        }
        .concurrency(64),
        1
    );
    assert_eq!(
        Share {
            max_concurrent: u64::MAX,
            ..share
        }
        .concurrency(u32::MAX),
        1024
    );
}

#[test]
fn failures_split_on_retry() {
    use Failure::*;
    for failure in [
        Fuel,
        Memory,
        Stack,
        Trap,
        InvalidVerdict,
        InputTooLarge,
        OutputTooLarge,
        CallLimit,
    ] {
        assert!(!failure.transient(), "{}", failure.reason());
    }
    assert!(Deadline.transient() && Busy.transient());
    let reasons: Vec<&str> = [
        Fuel,
        Memory,
        Stack,
        Trap,
        InvalidVerdict,
        InputTooLarge,
        OutputTooLarge,
        CallLimit,
        Deadline,
        Busy,
    ]
    .map(Failure::reason)
    .to_vec();
    assert_eq!(
        reasons,
        [
            "fuel",
            "memory",
            "stack",
            "trap",
            "invalid-verdict",
            "input-too-large",
            "output-too-large",
            "call-limit",
            "deadline",
            "busy"
        ]
    );
    assert_eq!(
        [
            Entry::BeforeSave.kind(),
            Entry::BeforeDelete.kind(),
            Entry::Validate.kind()
        ],
        ["before-save", "before-delete", "validate"]
    );
}
