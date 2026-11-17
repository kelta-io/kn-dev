//! Operational transitions and static failure categories, never recipients or template variables.
use crate::delivery::Failure;
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram},
};
use std::sync::OnceLock;
struct Instruments {
    messages: Counter<u64>,
    seconds: Histogram<f64>,
    failures: Counter<u64>,
    discarded: Counter<u64>,
    broker: Counter<u64>,
    retention: Counter<u64>,
}
fn instruments() -> &'static Instruments {
    static METRICS: OnceLock<Instruments> = OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-notify");
        Instruments {
            messages: meter
                .u64_counter("notify_messages_total")
                .with_description(
                    "Committed message state transitions by authenticated source and status",
                )
                .build(),
            seconds: meter
                .f64_histogram("notify_delivery_seconds")
                .with_description("SMTP attempt duration")
                .with_unit("s")
                .build(),
            discarded: meter
                .u64_counter("kn.events.consumer.discarded")
                .with_description("Private work messages rejected before tenant delivery")
                .build(),
            broker: meter
                .u64_counter("notify_broker_unavailable_total")
                .with_description("Delivery worker waits for an unreachable broker, or an acknowledgement it did not take")
                .build(),
            failures: meter
                .u64_counter("notify_delivery_failures_total")
                .with_description("Delivery failures by static category")
                .build(),
            retention: meter
                .u64_counter("kn.retention.rows")
                .with_description("Retention rows matched and deleted, by job type")
                .build(),
        }
    })
}
/// One committed transition. Source is the validated service identifier or `api`.
pub fn transition(source: &str, status: &'static str) {
    instruments().messages.add(
        1,
        &[
            KeyValue::new("source", source.to_owned()),
            KeyValue::new("status", status),
        ],
    );
}
/// One bounded SMTP attempt, regardless of outcome, by the relay in effect (`platform` or
/// `tenant`, kn-dev spec p5/12 C9).
pub fn duration(seconds: f64, relay: &'static str) {
    instruments()
        .seconds
        .record(seconds, &[KeyValue::new("relay", relay)]);
}
/// One categorized failure, containing no untrusted SMTP text, by the relay in effect.
pub fn failure(failure: Failure, relay: &'static str) {
    instruments().failures.add(
        1,
        &[
            KeyValue::new("kind", failure.code()),
            KeyValue::new("relay", relay),
        ],
    );
}

/// One malformed private event, discarded without logging its payload or any supplied id.
pub fn discarded() {
    instruments().discarded.add(
        1,
        &[
            KeyValue::new("consumer", crate::queue::CONSUMER),
            KeyValue::new("reason", "invalid work envelope"),
        ],
    );
}

/// The delivery worker could not reach the broker (`fetch`) or it did not take an acknowledgement
/// (`ack`); the worker retries, the process keeps serving.
pub fn broker_unavailable(stage: &'static str) {
    instruments()
        .broker
        .add(1, &[KeyValue::new("stage", stage)]);
}
/// One retention run's rows (kn-dev spec p3/04 C6): `kn_retention_rows_total{type,outcome}`.
pub fn retention(job_type: &'static str, matched: u64, deleted: u64) {
    for (outcome, rows) in [("matched", matched), ("deleted", deleted)] {
        instruments().retention.add(
            rows,
            &[
                KeyValue::new("type", job_type),
                KeyValue::new("outcome", outcome),
            ],
        );
    }
}
