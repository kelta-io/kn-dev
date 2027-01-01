//! How messages ended, for operators (kn-dev spec p11/06 R15): without a workspace, since a count of
//! one workspace's failures would say something about the figures of one person in it.

use std::sync::LazyLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

static DELIVERIES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    opentelemetry::global::meter("kn-core")
        .u64_counter("kn.report.deliveries")
        .with_description("Messages of report schedules, by how each ended.")
        .build()
});

pub(super) fn delivered(status: &'static str, reason: Option<&'static str>) {
    let labels = [
        KeyValue::new("status", status),
        KeyValue::new("reason", reason.unwrap_or("none")),
    ];
    DELIVERIES.add(1, &labels);
}
