//! The route proxy's instruments (kn-dev spec p4/06 C21). No label carries a tenant, a module id
//! or a route key: cardinality must not grow with tenants and installs.

use std::time::Duration;

use kn_routes::{Auth, Kind};
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, UpDownCounter};

/// The `kind` label.
pub(crate) fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Http => "http",
        Kind::Sse => "sse",
        Kind::Ws => "ws",
    }
}

/// The `auth` label.
pub(crate) fn auth_label(auth: Auth) -> &'static str {
    match auth {
        Auth::Public => "public",
        _ => "required",
    }
}

/// The labels of `kn_module_route_calls_total`: the outcome (the answer's class, or the error
/// code), the route's kind and its auth, and nothing else.
pub(crate) fn call_labels(outcome: &str, kind: &'static str, auth: &'static str) -> [KeyValue; 3] {
    [
        KeyValue::new("outcome", outcome.to_owned()),
        KeyValue::new("kind", kind),
        KeyValue::new("auth", auth),
    ]
}

/// The class of a status the module's answer passed with: `2xx`, `4xx`.
pub(crate) fn class(status: u16) -> &'static str {
    match status / 100 {
        1 => "1xx",
        2 => "2xx",
        3 => "3xx",
        4 => "4xx",
        _ => "5xx",
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Metrics {
    calls: Counter<u64>,
    duration: Histogram<f64>,
    streams: UpDownCounter<i64>,
    reflected: Counter<u64>,
}

impl Metrics {
    pub(crate) fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            calls: meter
                .u64_counter("kn.module.route.calls")
                .with_description("Module route calls by outcome, kind and auth (kn-dev spec p4/06 C21).")
                .build(),
            duration: meter
                .f64_histogram("kn.module.route.call.duration")
                .with_unit("s")
                .with_description("Module route call duration to the answer's head, by kind.")
                .build(),
            streams: meter
                .i64_up_down_counter("kn.module.route.streams.open")
                .with_description("Open module route streams (sse, ws) on this replica.")
                .build(),
            reflected: meter
                .u64_counter("kn.module.route.reflected_tokens")
                .with_description(
                    "Module answers refused for carrying a token the call sent (kn-dev spec p5/01 review finding 2).",
                )
                .build(),
        }
    }

    /// One module answer refused for reflecting a token the call carried.
    pub(crate) fn reflected(&self) {
        self.reflected.add(1, &[]);
    }

    /// One call ended as `outcome` after `elapsed`.
    pub(crate) fn call(&self, outcome: &str, kind: Kind, auth: Auth, elapsed: Duration) {
        let kind = kind_label(kind);
        self.calls.add(1, &call_labels(outcome, kind, auth_label(auth)));
        self.duration
            .record(elapsed.as_secs_f64(), &[KeyValue::new("kind", kind)]);
    }

    /// A stream of `kind` opened (`+1`) or closed (`-1`).
    pub(crate) fn stream(&self, kind: Kind, delta: i64) {
        self.streams.add(delta, &[KeyValue::new("kind", kind_label(kind))]);
    }
}
