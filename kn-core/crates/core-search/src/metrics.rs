//! Search's metrics (spec p2/32 §9.8). No tenant label: tenants are unbounded.

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge, Histogram};

/// The instruments.
#[derive(Clone, Debug)]
pub struct Metrics {
    /// `kn.search.indexed`: field rows written.
    pub indexed: Counter<u64>,
    /// `kn.search.purged`: field rows purged by a definition change or a walk.
    pub purged: Counter<u64>,
    /// `kn.search.truncated`: values cut at `search.index.max-field-bytes`.
    pub truncated: Counter<u64>,
    /// `kn.search.unparsable`: messages with no usable tenant.
    pub unparsable: Counter<u64>,
    /// `kn.search.failed_records`: capped `search_retry` rows seen by the last poll.
    pub failed_records: Gauge<u64>,
    /// `kn.search.query_seconds`.
    pub query_seconds: Histogram<f64>,
    /// `kn.search.coverage_missing`: missing, stale and orphan rows of the last walk.
    pub coverage_missing: Gauge<u64>,
}

impl Metrics {
    /// The global meter's instruments.
    pub fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            indexed: meter.u64_counter("kn.search.indexed").build(),
            purged: meter.u64_counter("kn.search.purged").build(),
            truncated: meter.u64_counter("kn.search.truncated").build(),
            unparsable: meter.u64_counter("kn.search.unparsable").build(),
            failed_records: meter.u64_gauge("kn.search.failed_records").build(),
            query_seconds: meter.f64_histogram("kn.search.query_seconds").with_unit("s").build(),
            coverage_missing: meter.u64_gauge("kn.search.coverage_missing").build(),
        }
    }

    /// One coverage result of `kind` (`missing`, `stale`, `orphan`).
    pub fn coverage(&self, kind: &'static str, count: u64) {
        self.coverage_missing.record(count, &[KeyValue::new("kind", kind)]);
    }
}
