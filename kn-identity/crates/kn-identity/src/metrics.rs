//! kn-identity's counters (spec p1/09b → Logs and metrics), on the global meter `kn-identity`.
//! Labels are small closed sets: an outcome, a reason or a kind, never an id.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, ObservableGauge};

use crate::store::revoke::Reason;

/// The connected-app counters (kn-dev spec p5/08 C23).
pub const CONNECTED_APP_METRICS: [&str; 4] = [
    "kn_identity_connected_app_tokens_total",
    "kn_identity_connected_app_secret_checks_total",
    "kn_identity_connected_apps_reload_failed_total",
    "kn_identity_connected_app_revocations_total",
];

/// The federation counters (kn-dev spec p5/06).
pub const FEDERATION_METRICS: [&str; 4] = [
    "kn_identity_federated_sign_ins_total",
    "kn_identity_federated_identities_linked_total",
    "kn_identity_federated_identities_unlinked_total",
    "kn_identity_federation_backchannel_total",
];

/// Staff impersonations by outcome (kn-dev spec p10/14 R58).
pub const IMPERSONATION_METRIC: &str = "kn_identity_impersonations_total";

/// The client metadata document metrics (kn-dev spec p8/07 C16).
pub const CLIENT_DOCUMENT_METRICS: [&str; 2] = [
    "kn_identity_client_documents_total",
    "kn_identity_client_document_fetch_seconds",
];

/// Every `outcome` of `kn_identity_client_documents_total` (kn-dev spec p8/07 C15): a closed set,
/// never a URL, a host, a tenant or a user.
pub const CLIENT_DOCUMENT_OUTCOMES: [&str; 7] = [
    "ok",
    "cached",
    "fetch-failed",
    "invalid",
    "not-allowed",
    "disabled",
    "busy",
];

struct Instruments {
    client_documents: Counter<u64>,
    client_document_fetch: Histogram<f64>,
    federated_sign_ins: Counter<u64>,
    links_made: Counter<u64>,
    links_removed: Counter<u64>,
    backchannel: Counter<u64>,
    impersonations: Counter<u64>,
    refresh: Counter<u64>,
    grants_revoked: Counter<u64>,
    sessions_ended: Counter<u64>,
    markers: Counter<u64>,
    sweeps: Counter<u64>,
    service_tokens: Counter<u64>,
    delegated_tokens: Counter<u64>,
    core_keys_failed: Counter<u64>,
    app_tokens: Counter<u64>,
    app_secret_checks: Counter<u64>,
    apps_reload_failed: Counter<u64>,
    app_revocations: Counter<u64>,
    reset_floor_overruns: Counter<u64>,
    stamp_failures: Counter<u64>,
    magic_link_floor_overruns: Counter<u64>,
    sign_in_links_deleted: Counter<u64>,
    bot_challenges: Counter<u64>,
    dpop_proofs: Counter<u64>,
    device_codes: Counter<u64>,
    signup_work_dropped: Counter<u64>,
    _core_keys_age: ObservableGauge<f64>,
}

/// When core's `principal-grant` keys were last read with success (kn-dev spec p4/02 C26).
static CORE_KEYS_LOADED: Mutex<Option<Instant>> = Mutex::new(None);

fn instruments() -> &'static Instruments {
    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-identity");
        Instruments {
            client_documents: meter
                .u64_counter(CLIENT_DOCUMENT_METRICS[0])
                .with_description("URL client lookups at authorize, by outcome (kn-dev spec p8/07 C16)")
                .build(),
            client_document_fetch: meter
                .f64_histogram(CLIENT_DOCUMENT_METRICS[1])
                .with_unit("s")
                .with_description("Client metadata document fetches, connect to last byte (kn-dev spec p8/07 C16)")
                .build(),
            reset_floor_overruns: meter
                .u64_counter("identity_password_reset_floor_overrun_total")
                .with_description("Forgot-password answers that came after the failure floor (kn-dev spec p5/03)")
                .build(),
            stamp_failures: meter
                .u64_counter("identity_email_verification_stamp_failed_total")
                .with_description("Mailed-link redemptions whose email stamp failed (kn-dev spec p5/03 C9)")
                .build(),
            magic_link_floor_overruns: meter
                .u64_counter("identity_magic_link_floor_overrun_total")
                .with_description("Magic-link requests whose work ended after the failure floor (kn-dev spec p5/10)")
                .build(),
            sign_in_links_deleted: meter
                .u64_counter("identity_sign_in_links_deleted_total")
                .with_description("Spent sign-in links deleted after their retention (kn-dev spec p5/10)")
                .build(),
            bot_challenges: meter
                .u64_counter("identity_bot_challenge_total")
                .with_description("Bot challenges issued and verified, by route and outcome (kn-dev spec p5/11)")
                .build(),
            dpop_proofs: meter
                .u64_counter("identity_dpop_proofs_total")
                .with_description("DPoP proofs checked at the token endpoint, by outcome (kn-dev spec p8/03 R25)")
                .build(),
            device_codes: meter
                .u64_counter("identity_device_codes_total")
                .with_description("Device codes issued, decided, expired and redeemed (kn-dev spec p8/03 R25)")
                .build(),
            signup_work_dropped: meter
                .u64_counter("identity_portal_signup_work_dropped_total")
                .with_description("Portal signups whose work found the pool full (kn-dev spec p5/11)")
                .build(),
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
            app_tokens: meter
                .u64_counter(CONNECTED_APP_METRICS[0])
                .with_description("Connected-app token answers, by grant type and outcome")
                .build(),
            app_secret_checks: meter
                .u64_counter(CONNECTED_APP_METRICS[1])
                .with_description("Connected-app secret checks, by scheme and outcome")
                .build(),
            apps_reload_failed: meter
                .u64_counter(CONNECTED_APP_METRICS[2])
                .with_description("Failed reloads of a tenant's connected apps")
                .build(),
            federated_sign_ins: meter
                .u64_counter(FEDERATION_METRICS[0])
                .with_description("Federated sign-in outcomes: succeeded, or the refusal reason")
                .build(),
            links_made: meter
                .u64_counter(FEDERATION_METRICS[1])
                .with_description("Federated identities linked, by proof")
                .build(),
            links_removed: meter
                .u64_counter(FEDERATION_METRICS[2])
                .with_description("Federated identities unlinked, by reason (self, admin, anonymized)")
                .build(),
            backchannel: meter
                .u64_counter(FEDERATION_METRICS[3])
                .with_description("Back-channel logout tokens, by outcome (ended, none or a refusal reason)")
                .build(),
            impersonations: meter
                .u64_counter(IMPERSONATION_METRIC)
                .with_description("Staff impersonations, by outcome (opened, ended or a refusal code)")
                .build(),
            app_revocations: meter
                .u64_counter(CONNECTED_APP_METRICS[3])
                .with_description("Connected-app grants revoked, by reason")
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

/// A magic-link request whose work ended after the failure floor (kn-dev spec p5/10 → The request,
/// step 4): no label, so the count says nothing about the address or the outcome.
pub fn magic_link_floor_overrun() {
    tracing::warn!("a magic-link request ended after the failure floor");
    instruments().magic_link_floor_overruns.add(1, &[]);
}

/// A bot challenge issued or verified (kn-dev spec p5/11 → Bot challenge): `route` `issue`,
/// `sign-in-links` or `portal-signups`; `outcome` `issued`, `passed`, `missing`, `invalid`,
/// `expired`, `replayed` or `unavailable`. Closed label sets.
pub fn bot_challenge(route: &'static str, outcome: &'static str) {
    instruments()
        .bot_challenges
        .add(1, &[KeyValue::new("route", route), KeyValue::new("outcome", outcome)]);
}

/// A signup whose detached work found the pool full (kn-dev spec p5/11 → Self-signup, step 4): no
/// label, so the count says nothing about the address.
pub fn portal_signup_work_dropped() {
    instruments().signup_work_dropped.add(1, &[]);
}

/// Spent sign-in links the cleanup deleted (kn-dev spec p5/10 → Sign-in links, Retention).
pub fn sign_in_links_deleted(count: u64) {
    instruments().sign_in_links_deleted.add(count, &[]);
}

/// One refresh-grant answer: `rotated`, `invalid_grant`, `reuse`, `invalid_client`,
/// `invalid_request`, `invalid_scope`, `unauthorized_client` or `unavailable`.
pub fn refresh(outcome: &'static str) {
    instruments().refresh.add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One DPoP proof checked (kn-dev spec p8/03 R25): `ok`, `invalid` or `replayed`.
pub fn dpop_proof(outcome: &'static str) {
    instruments().dpop_proofs.add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One device code event (kn-dev spec p8/03 R25): `issued`, `approved`, `denied`, `expired` or
/// `redeemed`.
pub fn device_code(outcome: &'static str) {
    instruments().device_codes.add(1, &[KeyValue::new("outcome", outcome)]);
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

/// One connected-app token answer (kn-dev spec p5/08 C23): `grant_type` `authorization_code`,
/// `refresh_token` or `client_credentials`; `outcome` `issued` or the RFC 6749 error.
pub fn connected_app_token(grant_type: &'static str, outcome: &'static str) {
    instruments().app_tokens.add(
        1,
        &[
            KeyValue::new("grant_type", grant_type),
            KeyValue::new("outcome", outcome),
        ],
    );
}

/// One check of a presented app secret: `scheme` `hmac-sha256` or `bcrypt`; `outcome` `ok`,
/// `mismatch` or `busy`.
pub fn connected_app_secret_check(scheme: &'static str, outcome: &'static str) {
    instruments()
        .app_secret_checks
        .add(1, &[KeyValue::new("scheme", scheme), KeyValue::new("outcome", outcome)]);
}

/// A tenant's apps failed to reload; the registry kept the apps it had.
pub fn connected_apps_reload_failed() {
    instruments().apps_reload_failed.add(1, &[]);
}

/// One connected-app grant revoked, by its reason.
pub fn connected_app_revocation(reason: &'static str) {
    instruments().app_revocations.add(1, &[KeyValue::new("reason", reason)]);
}

/// One federated sign-in's outcome: `succeeded` or a `sign-in.failed` reason (a closed set).
pub fn federated_sign_in(outcome: &'static str) {
    instruments()
        .federated_sign_ins
        .add(1, &[KeyValue::new("outcome", outcome)]);
}

/// A link made (`via` `verified-email` or `confirm-password`).
pub fn federated_identity_linked(via: &'static str) {
    instruments().links_made.add(1, &[KeyValue::new("via", via)]);
}

/// Links removed (`reason` `self`, `admin` or `anonymized`).
pub fn federated_identities_unlinked(reason: &'static str, count: u64) {
    instruments()
        .links_removed
        .add(count, &[KeyValue::new("reason", reason)]);
}

/// One back-channel logout token (kn-dev spec p10/14 R24): `ended`, `none` or the check that
/// refused it. No tenant label.
pub fn backchannel(outcome: &'static str) {
    instruments().backchannel.add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One staff impersonation event (kn-dev spec p10/14 R58): `opened`, `ended` or a refusal code.
/// No label carries a tenant, a user or an actor.
pub fn impersonation(outcome: &'static str) {
    instruments()
        .impersonations
        .add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One URL client lookup (kn-dev spec p8/07 C16); `outcome` is one of
/// [`CLIENT_DOCUMENT_OUTCOMES`], anything else is counted as `invalid`.
pub fn client_document(outcome: &'static str) {
    let outcome = if CLIENT_DOCUMENT_OUTCOMES.contains(&outcome) {
        outcome
    } else {
        "invalid"
    };
    instruments()
        .client_documents
        .add(1, &[KeyValue::new("outcome", outcome)]);
}

/// One client metadata document fetch's duration (no label).
pub fn client_document_fetch(seconds: f64) {
    instruments().client_document_fetch.record(seconds, &[]);
}

/// A forgot-password answer that overran the failure floor (kn-dev spec p5/03 request step 3).
pub fn password_reset_floor_overrun() {
    instruments().reset_floor_overruns.add(1, &[]);
}

/// A mailed link's redemption whose email stamp failed (kn-dev spec p5/03 reset step 5).
pub fn email_verification_stamp_failed() {
    instruments().stamp_failures.add(1, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C23: the four connected-app counters exist under their names, and recording one never
    /// panics before or after the meter provider is set.
    #[test]
    fn connected_app_metrics_are_registered() {
        assert_eq!(
            CONNECTED_APP_METRICS,
            [
                "kn_identity_connected_app_tokens_total",
                "kn_identity_connected_app_secret_checks_total",
                "kn_identity_connected_apps_reload_failed_total",
                "kn_identity_connected_app_revocations_total",
            ]
        );
        connected_app_token("client_credentials", "issued");
        connected_app_secret_check("hmac-sha256", "ok");
        connected_apps_reload_failed();
        connected_app_revocation(Reason::GrantLimit.as_str());
    }

    /// kn-dev spec p8/07 C16: the document metrics exist under their names and the outcome label
    /// is a closed set; an unknown outcome is folded into `invalid`.
    #[test]
    fn client_document_labels_are_bounded() {
        assert_eq!(
            CLIENT_DOCUMENT_METRICS,
            [
                "kn_identity_client_documents_total",
                "kn_identity_client_document_fetch_seconds"
            ]
        );
        assert_eq!(
            CLIENT_DOCUMENT_OUTCOMES,
            [
                "ok",
                "cached",
                "fetch-failed",
                "invalid",
                "not-allowed",
                "disabled",
                "busy"
            ]
        );
        for outcome in CLIENT_DOCUMENT_OUTCOMES {
            assert!(outcome.len() < 16 && !outcome.contains(['/', '.', ':']), "{outcome}");
            client_document(outcome);
        }
        for outcome in crate::clients::url::Outcome::ALL {
            assert!(CLIENT_DOCUMENT_OUTCOMES.contains(&outcome.as_str()));
        }
        client_document("https://agent.example.test/x");
        client_document_fetch(0.01);
    }

    /// kn-dev spec p8/03 R25: the native counters record their closed label sets.
    #[test]
    fn native_counters_record() {
        for outcome in ["ok", "invalid", "replayed"] {
            dpop_proof(outcome);
        }
        for outcome in ["issued", "approved", "denied", "expired", "redeemed"] {
            device_code(outcome);
        }
        refresh("retried");
        refresh("dpop_mismatch");
    }
}
