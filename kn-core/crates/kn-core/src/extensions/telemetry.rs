//! The wasm runtime's instruments, spans and guest log lines (kn-dev spec p4/11 →
//! Observability). No label carries a tenant or a module id: install by URL makes module ids
//! unbounded. Per-module detail is in spans and logs. **No record value, problem message or guest
//! log line is ever a span attribute**, and every guest string is escaped before it is logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use core_wasm::{Level, LogLine};
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge, Histogram};
use uuid::Uuid;

/// The instruments.
#[derive(Clone, Debug)]
pub struct Metrics {
    calls: Counter<u64>,
    duration: Histogram<f64>,
    fuel: Histogram<u64>,
    memory: Histogram<u64>,
    pool_in_use: Gauge<u64>,
    pool_wait: Histogram<f64>,
    compiles: Counter<u64>,
    compile_duration: Histogram<f64>,
    cache_bytes: Gauge<u64>,
    log_dropped: Counter<u64>,
    /// The calls counted, for a test: the process's meter exports nothing there.
    #[cfg(test)]
    seen: Arc<Mutex<Vec<(&'static str, String)>>>,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    /// The instruments of the process's meter.
    pub fn new() -> Self {
        let meter = opentelemetry::global::meter("kn-core.wasm");
        Self {
            calls: meter
                .u64_counter("kn.wasm.calls")
                .with_description("Wasm capability calls, by kind and outcome (spec p4/11).")
                .build(),
            duration: meter
                .f64_histogram("kn.wasm.call.duration")
                .with_unit("ms")
                .with_description("How long a wasm call ran, its wait for a slot included.")
                .build(),
            fuel: meter
                .u64_histogram("kn.wasm.call.fuel")
                .with_description("Fuel a wasm call burned, host calls included.")
                .build(),
            memory: meter
                .u64_histogram("kn.wasm.call.memory")
                .with_unit("By")
                .with_description("The most linear memory a wasm call held.")
                .build(),
            pool_in_use: meter
                .u64_gauge("kn.wasm.pool.in_use")
                .with_description("Pool slots in use.")
                .build(),
            pool_wait: meter
                .f64_histogram("kn.wasm.pool.wait")
                .with_unit("ms")
                .with_description("How long a wasm call waited for a slot.")
                .build(),
            compiles: meter
                .u64_counter("kn.wasm.compiles")
                .with_description("Wasm compiles, by outcome: ok, invalid, digest, unavailable, limited.")
                .build(),
            compile_duration: meter
                .f64_histogram("kn.wasm.compile.duration")
                .with_unit("ms")
                .with_description("How long one wasm compile took.")
                .build(),
            cache_bytes: meter
                .u64_gauge("kn.wasm.cache.bytes")
                .with_unit("By")
                .with_description("Compiled code held by this process.")
                .build(),
            log_dropped: meter
                .u64_counter("kn.wasm.log.dropped")
                .with_description("Guest log lines dropped by the caps or the tenant's rate.")
                .build(),
            #[cfg(test)]
            seen: Arc::default(),
        }
    }

    /// One call ended with `outcome`.
    pub fn call(&self, kind: &'static str, outcome: &str) {
        self.calls.add(1, &call_labels(kind, outcome));
        #[cfg(test)]
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((kind, outcome.to_owned()));
    }

    /// What a call that ran measured.
    pub fn measured(&self, kind: &'static str, measured: &Measured, pool_in_use: u32) {
        self.used(kind, measured.duration, measured.fuel, measured.memory);
        self.pool_wait.record(millis(measured.pool_wait), &[]);
        self.pool_in_use.record(u64::from(pool_in_use), &[]);
    }

    /// What a call outside the capability pool used: a flow's script has places of its own (kn-dev
    /// spec p8/42 R14).
    pub fn used(&self, kind: &'static str, duration: Duration, fuel: u64, memory: u64) {
        let labels = [KeyValue::new("kind", kind)];
        self.duration.record(millis(duration), &labels);
        self.fuel.record(fuel, &labels);
        self.memory.record(memory, &labels);
    }

    /// The calls counted so far, in order: `(kind, outcome)`.
    #[cfg(test)]
    pub(crate) fn seen(&self) -> Vec<(&'static str, String)> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// One compile ended with `outcome`.
    pub fn compiled(&self, outcome: &'static str, took: Duration) {
        self.compiles.add(1, &[KeyValue::new("outcome", outcome)]);
        if outcome != "limited" {
            self.compile_duration.record(millis(took), &[]);
        }
    }

    /// The compiled cache holds `bytes`.
    pub fn cache_bytes(&self, bytes: u64) {
        self.cache_bytes.record(bytes, &[]);
    }

    /// `lines` guest lines were dropped.
    pub fn dropped(&self, lines: u64) {
        if lines > 0 {
            self.log_dropped.add(lines, &[]);
        }
    }
}

/// What a call that ran measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measured {
    /// Its run, the slot wait included.
    pub duration: Duration,
    /// Its wait for a slot.
    pub pool_wait: Duration,
    /// Fuel burned.
    pub fuel: u64,
    /// Peak memory, in bytes.
    pub memory: u64,
}

/// The labels of `kn.wasm.calls`: the kind and the outcome, and nothing else.
pub fn call_labels(kind: &'static str, outcome: &str) -> [KeyValue; 2] {
    [
        KeyValue::new("kind", kind),
        KeyValue::new("outcome", outcome.to_owned()),
    ]
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// `text` with every control character, newlines included, as `\u{..}`, so a guest cannot forge
/// a log line. At most `max` characters of the input are kept.
pub fn escaped(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max));
    for c in text.chars().take(max) {
        if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// The guest's level as the field `guest_level`.
pub fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "debug",
        Level::Info => "info",
        Level::Warn => "warn",
        Level::Error => "error",
    }
}

/// Each tenant's guest lines of the current minute (`wasm.log.max-lines-per-minute-per-tenant`).
#[derive(Debug, Default)]
pub struct LogRate {
    windows: Mutex<HashMap<Uuid, (Instant, u64)>>,
}

impl LogRate {
    /// How many of `wanted` lines `tenant` may still write this minute; they are counted.
    pub fn take(&self, tenant: Uuid, wanted: u64, per_minute: u64, now: Instant) -> u64 {
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        // A window per tenant that wrote in the last minute: the map stays the size of the
        // tenants running guests now.
        windows.retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(60));
        let (_, used) = windows.entry(tenant).or_insert((now, 0));
        let allowed = per_minute.saturating_sub(*used).min(wanted);
        *used += allowed;
        allowed
    }
}

/// Who a guest line or a failure's log is about.
#[derive(Clone, Copy, Debug)]
pub struct Subject<'a> {
    /// The tenant.
    pub tenant: Uuid,
    /// The module's id.
    pub module: &'a str,
    /// The capability's key.
    pub capability: &'a str,
}

/// Writes a call's guest lines to the target `kn::wasm::guest`, at `warn` at most, so a guest's
/// `error` never pages an operator, under the tenant's rate. Returns the lines dropped by the
/// rate.
pub fn emit_guest_lines(
    rate: &LogRate,
    subject: Subject<'_>,
    lines: &[LogLine],
    per_minute: u64,
    max_chars: usize,
) -> u64 {
    let wanted = u64::try_from(lines.len()).unwrap_or(u64::MAX);
    let allowed = rate.take(subject.tenant, wanted, per_minute, Instant::now());
    for line in lines.iter().take(usize::try_from(allowed).unwrap_or(usize::MAX)) {
        let message = escaped(&line.message, max_chars);
        let guest_level = level_name(line.level);
        match line.level {
            Level::Debug => tracing::debug!(
                target: "kn::wasm::guest",
                tenant_id = %subject.tenant, module = %subject.module, capability = %subject.capability,
                guest_level, "{message}"
            ),
            Level::Info => tracing::info!(
                target: "kn::wasm::guest",
                tenant_id = %subject.tenant, module = %subject.module, capability = %subject.capability,
                guest_level, "{message}"
            ),
            Level::Warn | Level::Error => tracing::warn!(
                target: "kn::wasm::guest",
                tenant_id = %subject.tenant, module = %subject.module, capability = %subject.capability,
                guest_level, "{message}"
            ),
        }
    }
    wanted - allowed
}

/// A failure's backtrace for the host's log: the guest's function names, escaped, at most 20
/// frames of at most 128 characters each.
pub fn backtrace(frames: &[String]) -> String {
    let (max_frames, max_chars) = core_wasm::caps::BACKTRACE;
    frames
        .iter()
        .take(max_frames)
        .map(|name| escaped(name, max_chars))
        .collect::<Vec<_>>()
        .join(" < ")
}

/// A shared [`LogRate`].
pub type SharedLogRate = Arc<LogRate>;
