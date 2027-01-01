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
    unsubscribe: Counter<u64>,
    feedback: Counter<u64>,
    channel_deliveries: Counter<u64>,
    inbox_reads: Counter<u64>,
    receipts: Counter<u64>,
    provider_calls: Counter<u64>,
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
            unsubscribe: meter
                .u64_counter(UNSUBSCRIBE_METRIC)
                .with_description("Unsubscribe page requests by method and outcome")
                .build(),
            channel_deliveries: meter
                .u64_counter("notify_deliveries_total")
                .with_description("Deliveries written by channel and status (kn-dev spec p10/13 R57)")
                .build(),
            provider_calls: meter
                .u64_counter("notify_provider_calls_total")
                .with_description("Provider calls by channel, provider kind and outcome (kn-dev spec p10/13 R57)")
                .build(),
            inbox_reads: meter
                .u64_counter("notify_inbox_unread_reads_total")
                .with_description("Bulk inbox reads (kn-dev spec p10/13 R57)")
                .build(),
            receipts: meter
                .u64_counter("notify_receipts_total")
                .with_description("Delivery receipts by status and outcome (kn-dev spec p10/13 R57)")
                .build(),
            feedback: meter
                .u64_counter(FEEDBACK_METRIC)
                .with_description("SES feedback messages by SNS type and outcome")
                .build(),
        }
    })
}
/// `notify_unsubscribe_requests_total` (kn-dev spec p5/13 C22).
pub const UNSUBSCRIBE_METRIC: &str = "notify_unsubscribe_requests_total";
/// `notify_feedback_messages_total` (kn-dev spec p5/13 C22).
pub const FEEDBACK_METRIC: &str = "notify_feedback_messages_total";
/// The labels of one unsubscribe request: no tenant, address or token.
pub fn unsubscribe_labels(method: &'static str, outcome: &'static str) -> [KeyValue; 2] {
    [
        KeyValue::new("method", method),
        KeyValue::new("outcome", outcome),
    ]
}
/// One unsubscribe request (C22): `method` `GET`, `HEAD` or `POST`; `outcome` `confirm`,
/// `unsubscribed`, `stop_confirm`, `stopped` (kn-dev spec p11/06 R19), `invalid`, `unavailable` or `too_large`.
pub fn unsubscribe(method: &'static str, outcome: &'static str) {
    instruments()
        .unsubscribe
        .add(1, &unsubscribe_labels(method, outcome));
}
/// The labels of one feedback message: no tenant, address or topic.
pub fn feedback_labels(kind: &'static str, outcome: &'static str) -> [KeyValue; 2] {
    [
        KeyValue::new("type", kind),
        KeyValue::new("outcome", outcome),
    ]
}
/// One SES feedback message (C22): `type` the SNS type (`unknown` before it parses).
pub fn feedback(kind: &'static str, outcome: &'static str) {
    instruments()
        .feedback
        .add(1, &feedback_labels(kind, outcome));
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
/// The status label of a new message: `QUEUED`, or `SUPPRESSED` (kn-dev spec p5/13 C3).
pub fn status(summary: &crate::store::Summary) -> &'static str {
    if summary.status == "SUPPRESSED" {
        "SUPPRESSED"
    } else {
        "QUEUED"
    }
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
/// One delivery written, by channel and status (kn-dev spec p10/13 R57): no tenant, user, address,
/// provider name or template key is a label.
pub fn channel_delivery(channel: &str, status: &'static str) {
    instruments().channel_deliveries.add(
        1,
        &[
            KeyValue::new("channel", channel.to_owned()),
            KeyValue::new("status", status),
        ],
    );
}

/// One bulk inbox read (kn-dev spec p10/13 R32, R57).
pub fn inbox_read() {
    instruments().inbox_reads.add(1, &[]);
}

/// One receipt: its `status` (`DELIVERED` or `BOUNCED`) and what was done with it (R46, R57).
pub fn receipt(status: &'static str, outcome: &'static str) {
    instruments().receipts.add(
        1,
        &[
            KeyValue::new("status", status),
            KeyValue::new("outcome", outcome),
        ],
    );
}

/// One provider call (kn-dev spec p10/13 R57): the provider's kind, never its tenant-chosen name.
pub fn provider_call(
    channel: &str,
    kind: &'static str,
    outcome: crate::channels::provider::Outcome,
) {
    use crate::channels::provider::Outcome;
    let outcome = match outcome {
        Outcome::Accepted => "accepted",
        Outcome::ProviderFailure => "provider_failure",
        Outcome::RecipientRejected => "recipient_rejected",
    };
    instruments().provider_calls.add(
        1,
        &[
            KeyValue::new("channel", channel.to_owned()),
            KeyValue::new("provider_kind", kind),
            KeyValue::new("outcome", outcome),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Kn-dev spec p5/13 C22: the two new counters carry only static labels.
    #[test]
    fn no_tenant_or_address_label() {
        let names = |labels: &[KeyValue]| {
            labels
                .iter()
                .map(|label| label.key.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&unsubscribe_labels("POST", "unsubscribed")),
            ["method", "outcome"]
        );
        assert_eq!(
            names(&feedback_labels("Notification", "suppressed")),
            ["type", "outcome"]
        );
        for label in unsubscribe_labels("GET", "confirm")
            .iter()
            .chain(feedback_labels("Notification", "refused_topic").iter())
        {
            let value = label.value.as_str();
            assert!(!value.contains('@') && !value.contains(':'), "{value}");
        }
    }
}
