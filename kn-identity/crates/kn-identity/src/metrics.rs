//! kn-identity's counters (spec p1/09b → Logs and metrics), on the global meter `kn-identity`.
//! Labels are small closed sets: an outcome, a reason or a kind, never an id.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

use crate::store::revoke::Reason;

struct Instruments {
    refresh: Counter<u64>,
    grants_revoked: Counter<u64>,
    sessions_ended: Counter<u64>,
    markers: Counter<u64>,
    sweeps: Counter<u64>,
}

fn instruments() -> &'static Instruments {
    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-identity");
        Instruments {
            refresh: meter
                .u64_counter("identity_refresh_total")
                .with_description("Refresh-grant answers, by outcome")
                .build(),
            grants_revoked: meter
                .u64_counter("identity_grants_revoked_total")
                .with_description("Grants revoked, by reason")
                .build(),
            sessions_ended: meter
                .u64_counter("identity_sessions_ended_total")
                .with_description("Browser sessions ended, by reason")
                .build(),
            markers: meter
                .u64_counter("identity_revocation_markers_total")
                .with_description("KN_REVOCATIONS markers enqueued on kn-identity's outbox")
                .build(),
            sweeps: meter
                .u64_counter("identity_sweep_runs_total")
                .with_description("Sweep runs, by kind and outcome")
                .build(),
        }
    })
}

/// One refresh-grant answer: `rotated`, `invalid_grant`, `reuse`, `invalid_client`,
/// `invalid_request`, `invalid_scope`, `unauthorized_client` or `unavailable`.
pub fn refresh(outcome: &'static str) {
    instruments().refresh.add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One revoked grant and the markers written for it.
pub fn grant_revoked(reason: Reason, markers: usize) {
    let i = instruments();
    i.grants_revoked.add(1, &[KeyValue::new("reason", reason.as_str())]);
    i.markers.add(u64::try_from(markers).unwrap_or(u64::MAX), &[]);
}

/// Browser sessions ended for `reason` (a [`Reason`] value, or `idle`).
pub fn sessions_ended(reason: &'static str, count: usize) {
    instruments().sessions_ended.add(
        u64::try_from(count).unwrap_or(u64::MAX),
        &[KeyValue::new("reason", reason)],
    );
}

/// One sweep run: `kind` is `user`, `tenant` or `gap`; `outcome` is `ok` or `failed`.
pub fn sweep(kind: &'static str, outcome: &'static str) {
    instruments()
        .sweeps
        .add(1, &[KeyValue::new("kind", kind), KeyValue::new("outcome", outcome)]);
}
