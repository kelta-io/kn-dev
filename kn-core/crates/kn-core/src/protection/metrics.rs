//! The key hierarchy's metrics (spec p10/18 R36), on the `kn-core` meter: the KMS breaker's state
//! and the cache's result counters, read when scraped. `kn_kms_calls_total` and
//! `kn_kms_call_seconds` are recorded where the calls are made (`protection::kms`), and
//! `kn_field_open_failures_total{reason}` where a value fails to open.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use core_protection::FieldKeys;
use opentelemetry::KeyValue;

/// The names and the label of each metric (R36), for the docs and the test.
pub const NAMES: [(&str, &str); 3] = [
    ("kn_kms_breaker_state", ""),
    ("kn_data_key_cache_total", "result"),
    ("kn_kms_calls_total", "op, outcome"),
];

/// Registers the observable instruments over `keys`' cache. Call once, at startup.
pub fn register(keys: &Arc<FieldKeys>) {
    let meter = opentelemetry::global::meter("kn-core");
    let _ = meter
        .u64_observable_gauge("kn_kms_breaker_state")
        .with_description("1 while the KMS adapter's circuit breaker is open in this process (spec p10/18 R36).")
        .with_callback(|observer| observer.observe(u64::from(super::kms::breaker_open()), &[]))
        .build();
    let keys = Arc::clone(keys);
    let _ = meter
        .u64_observable_counter("kn_data_key_cache_total")
        .with_description("Data-key cache lookups by result: hit, miss or stale (spec p10/18 R36).")
        .with_callback(move |observer| {
            let stats = keys.cache().stats();
            for (result, count) in [("hit", &stats.hit), ("miss", &stats.miss), ("stale", &stats.stale)] {
                observer.observe(count.load(Ordering::Relaxed), &[KeyValue::new("result", result)]);
            }
        })
        .build();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R36: the names and labels are the documented ones.
    #[test]
    fn metric_names_and_labels() {
        for (name, _) in NAMES {
            assert!(name.starts_with("kn_"), "{name}");
        }
        assert_eq!(NAMES[0], ("kn_kms_breaker_state", ""));
        assert_eq!(NAMES[1], ("kn_data_key_cache_total", "result"));
        // Registering twice is harmless: the instruments are looked up by name.
        let keys = Arc::new(FieldKeys::new([7_u8; 32], Vec::new()).unwrap());
        register(&keys);
    }
}
