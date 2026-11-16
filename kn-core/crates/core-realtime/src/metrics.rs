//! The realtime metrics (spec p2/02 → Observability): no tenant or user label.

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, UpDownCounter};

#[derive(Clone, Debug)]
pub(crate) struct Metrics {
    sockets: UpDownCounter<i64>,
    subscriptions: UpDownCounter<i64>,
    delivered: Counter<u64>,
    filtered: Counter<u64>,
    dropped: Counter<u64>,
    resyncs: Counter<u64>,
    closes: Counter<u64>,
    latency: Histogram<f64>,
}

/// Why an event did not reach a subscription.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Filtered {
    NoAccess,
    Undecidable,
    Error,
}

impl Metrics {
    pub(crate) fn new() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            sockets: meter
                .i64_up_down_counter("kn.realtime.sockets")
                .with_description("Open realtime sockets on this replica (spec p2/02).")
                .build(),
            subscriptions: meter
                .i64_up_down_counter("kn.realtime.subscriptions")
                .with_description("Realtime subscriptions on this replica.")
                .build(),
            delivered: meter
                .u64_counter("kn.realtime.events.delivered")
                .with_description("record.changed messages queued to a socket.")
                .build(),
            filtered: meter
                .u64_counter("kn.realtime.events.filtered")
                .with_description("Events the per-event check did not deliver, by reason.")
                .build(),
            dropped: meter
                .u64_counter("kn.realtime.events.dropped")
                .with_description("Events dropped from a full send queue.")
                .build(),
            resyncs: meter
                .u64_counter("kn.realtime.resyncs")
                .with_description("resync messages, by reason.")
                .build(),
            closes: meter
                .u64_counter("kn.realtime.closes")
                .with_description("Closed realtime sockets, by close code.")
                .build(),
            latency: meter
                .f64_histogram("kn.realtime.delivery.latency")
                .with_unit("s")
                .with_description("From the event's timestamp to its delivery to a socket's queue.")
                .build(),
        }
    }

    pub(crate) fn opened(&self) {
        self.sockets.add(1, &[]);
    }

    pub(crate) fn closed(&self, code: &str, subscriptions: usize) {
        self.sockets.add(-1, &[]);
        self.subscriptions(-i64::try_from(subscriptions).unwrap_or(0));
        self.closes.add(1, &[KeyValue::new("code", code.to_owned())]);
    }

    pub(crate) fn refused(&self, code: &str) {
        self.closes.add(1, &[KeyValue::new("code", code.to_owned())]);
    }

    pub(crate) fn subscriptions(&self, delta: i64) {
        if delta != 0 {
            self.subscriptions.add(delta, &[]);
        }
    }

    pub(crate) fn delivered(&self, latency_seconds: f64) {
        self.delivered.add(1, &[]);
        self.latency.record(latency_seconds.max(0.0), &[]);
    }

    pub(crate) fn filtered(&self, reason: Filtered) {
        let reason = match reason {
            Filtered::NoAccess => "no-access",
            Filtered::Undecidable => "undecidable",
            Filtered::Error => "error",
        };
        self.filtered.add(1, &[KeyValue::new("reason", reason)]);
    }

    pub(crate) fn dropped(&self, n: usize) {
        self.dropped.add(n as u64, &[KeyValue::new("reason", "queue-full")]);
        self.resyncs.add(1, &[KeyValue::new("reason", "queue-full")]);
    }

    pub(crate) fn reloaded(&self, sockets: usize) {
        self.resyncs.add(sockets as u64, &[KeyValue::new("reason", "reloaded")]);
    }
}
