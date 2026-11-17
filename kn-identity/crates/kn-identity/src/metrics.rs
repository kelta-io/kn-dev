//! kn-identity's counters (spec p1/09b → Logs and metrics), on the global meter `kn-identity`.
//! Labels are small closed sets: an outcome, a reason or a kind, never an id.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, ObservableGauge};

use crate::store::revoke::Reason;

struct Instruments {
    refresh: Counter<u64>,
    grants_revoked: Counter<u64>,
    sessions_ended: Counter<u64>,
    markers: Counter<u64>,
    sweeps: Counter<u64>,
    service_tokens: Counter<u64>,
    delegated_tokens: Counter<u64>,
    core_keys_failed: Counter<u64>,
    _core_keys_age: ObservableGauge<f64>,
}

/// When core's `principal-grant` keys were last read with success (kn-dev spec p4/02 C26).
static CORE_KEYS_LOADED: Mutex<Option<Instant>> = Mutex::new(None);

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
            service_tokens: meter
                .u64_counter("kn_identity_service_tokens_total")
                .with_description("Service-token grant answers, by outcome")
                .build(),
            delegated_tokens: meter
                .u64_counter("kn_identity_delegated_tokens_total")
                .with_description("Delegation grant answers, by outcome")
                .build(),
            core_keys_failed: meter
                .u64_counter("kn_identity_core_keys_refresh_failed_total")
                .with_description("Failed or unusable reads of core's principal-grant keys")
                .build(),
            _core_keys_age: meter
                .f64_observable_gauge("kn_identity_core_keys_age_seconds")
                .with_description("Seconds since kn-identity last read core's principal-grant keys")
                .with_unit("s")
                .with_callback(|observer| {
                    let loaded = *CORE_KEYS_LOADED.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(at) = loaded {
                        observer.observe(at.elapsed().as_secs_f64(), &[]);
                    }
                })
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

/// One answer of the service-token grant (kn-dev spec p4/02 C26): `issued`, or the RFC 6749 error
/// it answered (`invalid_client`, `invalid_request`, `invalid_grant`, `temporarily_unavailable`).
pub fn service_token(outcome: &'static str) {
    instruments()
        .service_tokens
        .add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One answer of the delegation grant (kn-dev spec p5/01 C8, C19): `issued`, or the RFC 6749 error
/// it answered. No label names a tenant, a user or a module.
pub fn delegated_token(outcome: &'static str) {
    instruments()
        .delegated_tokens
        .add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One failed or unusable read of core's `principal-grant` keys.
pub fn core_keys_refresh_failed() {
    instruments().core_keys_failed.add(1, &[]);
}

/// A good read of core's `principal-grant` keys: the age gauge restarts.
pub fn core_keys_loaded() {
    let _ = instruments();
    *CORE_KEYS_LOADED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}
