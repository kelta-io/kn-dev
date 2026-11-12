//! The install instruments (kn-dev spec p4/03 C32): counters only, never a tenant label.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

use crate::plan::Operation;

struct Instruments {
    applies: Counter<u64>,
    notices: Counter<u64>,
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
    }
}
