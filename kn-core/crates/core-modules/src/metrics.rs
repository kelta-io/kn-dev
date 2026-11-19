//! The install instruments (kn-dev spec p4/03 C32): counters only, never a tenant label.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};

use crate::plan::Operation;

struct Instruments {
    applies: Counter<u64>,
    notices: Counter<u64>,
    calls: Counter<u64>,
    call_duration: Histogram<f64>,
    breaker: Counter<u64>,
    port_calls: Counter<u64>,
    action_calls: Counter<u64>,
}

fn instruments() -> &'static Instruments {
    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-core");
        Instruments {
            applies: meter
                .u64_counter("kn.module.applies")
                .with_description("Install, upgrade and uninstall applies by outcome (spec p4/03 C32).")
                .build(),
            notices: meter
                .u64_counter("kn.module.lifecycle_notices")
                .with_description("Lifecycle notices by event and outcome (spec p4/03 C32).")
                .build(),
            calls: meter
                .u64_counter("kn.module.calls")
                .with_description("Calls to modules by kind and outcome (spec p4/04 C31).")
                .build(),
            call_duration: meter
                .f64_histogram("kn.module.call.duration")
                .with_unit("s")
                .with_description("How long a call to a module took, by kind (spec p4/04 C31).")
                .build(),
            breaker: meter
                .u64_counter("kn.module.breaker.transitions")
                .with_description("Module breaker transitions: opened or closed (spec p4/04 C31).")
                .build(),
            port_calls: meter
                .u64_counter("kn.module.port_calls")
                .with_description("Port calls through core's broker by caller kind and outcome (spec p4/07 C13).")
                .build(),
            action_calls: meter
                .u64_counter("kn.module.action_calls")
                .with_description("Direct module action calls by caller and outcome (kn-dev spec p5/16 C5).")
                .build(),
        }
    })
}

/// One apply of `operation`: `applied` or `refused`.
pub fn apply(operation: Operation, outcome: &'static str) {
    instruments().applies.add(1, &apply_labels(operation, outcome));
}

/// One notice attempt's outcome: `acknowledged`, `refused`, `retried`, `undelivered`, `held` or
/// `superseded`.
pub fn notice(event: &str, outcome: &'static str) {
    instruments().notices.add(1, &notice_labels(event, outcome));
}

/// One call to a module of `kind` (`action`, `job`, `health`, `port`): its outcome and how long it took.
pub fn call(kind: &'static str, outcome: &'static str, duration: std::time::Duration) {
    let instruments = instruments();
    instruments.calls.add(1, &call_labels(kind, outcome));
    instruments
        .call_duration
        .record(duration.as_secs_f64(), &[KeyValue::new("kind", kind)]);
}

/// One breaker transition: `opened` or `closed`.
pub fn breaker(transition: &'static str) {
    instruments().breaker.add(1, &[KeyValue::new("transition", transition)]);
}

/// One port call (kn-dev spec p4/07 C13): `caller_kind` `install` or `system`, and its outcome
/// (`output`, `error`, or the refusal's reason). No module, port or tenant label.
pub fn port_call(caller_kind: &'static str, outcome: &'static str) {
    instruments().port_calls.add(1, &port_call_labels(caller_kind, outcome));
}

/// One direct module action call (kn-dev spec p5/16 C5): `caller` `direct`, and its outcome
/// (`output`, `error`, `timeout`, `unavailable`, `invalid`, or `refused` for a refusal before the
/// call). No module, action or tenant label.
pub fn action_call(caller: &'static str, outcome: &'static str) {
    instruments().action_calls.add(1, &action_call_labels(caller, outcome));
}

fn action_call_labels(caller: &'static str, outcome: &'static str) -> [KeyValue; 2] {
    [KeyValue::new("caller", caller), KeyValue::new("outcome", outcome)]
}

fn port_call_labels(caller_kind: &'static str, outcome: &'static str) -> [KeyValue; 2] {
    [
        KeyValue::new("caller_kind", caller_kind),
        KeyValue::new("outcome", outcome),
    ]
}

fn call_labels(kind: &'static str, outcome: &'static str) -> [KeyValue; 2] {
    [KeyValue::new("kind", kind), KeyValue::new("outcome", outcome)]
}

fn apply_labels(operation: Operation, outcome: &'static str) -> [KeyValue; 2] {
    [
        KeyValue::new("operation", operation.as_str()),
        KeyValue::new("outcome", outcome),
    ]
}

fn notice_labels(event: &str, outcome: &'static str) -> [KeyValue; 2] {
    [
        KeyValue::new("event", event.to_owned()),
        KeyValue::new("outcome", outcome),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(labels: &[KeyValue]) -> Vec<&str> {
        labels.iter().map(|label| label.key.as_str()).collect()
    }

    /// C32: the instruments' labels are the operation or event and the outcome, never a tenant, an
    /// install or a module id.
    #[test]
    fn module_metrics_have_no_tenant_label() {
        for operation in [Operation::Install, Operation::Upgrade, Operation::Uninstall] {
            assert_eq!(keys(&apply_labels(operation, "applied")), ["operation", "outcome"]);
        }
        assert_eq!(keys(&notice_labels("installed", "acknowledged")), ["event", "outcome"]);
        // Spec p4/04 C31: no module or tenant label on a call.
        assert_eq!(keys(&call_labels("action", "ok")), ["kind", "outcome"]);
        // Spec p4/07 C13: a port call's labels are the caller kind and the outcome only.
        assert_eq!(keys(&port_call_labels("install", "output")), ["caller_kind", "outcome"]);
    }
}
