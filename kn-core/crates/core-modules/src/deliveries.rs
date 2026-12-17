//! Event deliveries (kn-dev spec p4/05 C8, C11, C13, C15): one attempt of one delivery of
//! `KN_MODULE_DELIVERIES` to the install it names.
//!
//! kn-core's per-install work consumer (`kn_core::module_deliveries`) reads the delivery and
//! builds the event (the record projection is the record entry's, C12), then [`Deliveries::send`]
//! makes the attempt:
//!
//! 1. One short `TenantTx` read the install, its breaker, its version and its resolved settings
//!    ([`admission::load_id`]); no install acks and drops the delivery.
//! 2. Admission ([`admission::admit`]): `NotActive` acks and drops it (`not_active`); `Degraded`
//!    naks it until the later of its retry delay and the breaker's `retry_at`, without a call.
//! 3. `POST {baseUrl}/events/{key}`, signed as [`CallKind::EventDelivery`] with the principal token
//!    and no `caller`. `Idempotency-Key` is the delivery id, the same on every attempt and on a
//!    replay. The deadline is the subscription's `timeoutMs`, enforced by the client's limits and
//!    an outer timer (rule 8). The answer's body is not read.
//! 4. The outcome counts for the breaker ([`health::count`]: the deadline, a transport failure and a
//!    `5xx` count, a `4xx` does not), and [`verdict`] maps it to the delivery's end.
//!
//! A log line carries the delivery id, the install, the subscription, the event type and id, the
//! attempt and the outcome's code, never the body, the token or the module's answer (C15).

use std::time::Duration;

use http::Method;
use jiff::Timestamp;
use kn_db::TenantScope;
use kn_egress::EgressError;
use kn_nats::work::Backoff;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::admission::{self, InstallCall, Refusal};
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::contributors::subscriptions::{self, Subscription};
use crate::health::{self, Breaker, Monitor, Subject};

/// The setting of the retry delays (C13, C25).
pub const BACKOFF_SECONDS: &str = "modules.events.backoff-seconds";

/// The retry delays when the setting is unreadable.
pub const DEFAULT_BACKOFF: [u64; 5] = [5, 30, 120, 600, 3600];

/// The setting of an install's deliveries in flight (C10, C25).
pub const MAX_IN_FLIGHT: &str = "modules.events.max-in-flight";

/// Answer bytes read: the answer's body is not read (C11).
const MAX_ANSWER_BYTES: usize = 1024;

/// The retry delays of `modules.events.backoff-seconds`.
pub fn backoff(settings: &kn_settings::View) -> Backoff {
    backoff_of(settings.get_or::<Vec<u64>>(BACKOFF_SECONDS, DEFAULT_BACKOFF.to_vec()))
}

/// The retry delays of a list of seconds; an empty or zero-only list is the default.
pub fn backoff_of(seconds: Vec<u64>) -> Backoff {
    let delays: Vec<u64> = seconds.into_iter().filter(|s| *s > 0).collect();
    let delays = if delays.is_empty() {
        DEFAULT_BACKOFF.to_vec()
    } else {
        delays
    };
    Backoff::new(delays.into_iter().map(Duration::from_secs).collect())
}

/// How one attempt ends (C13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Acked: delivered, or dropped (`outcome` says which).
    Ack(&'static str),
    /// Nak'd with this delay; the code is the dead letter's should it be the last attempt.
    Retry {
        /// The code.
        code: String,
        /// The delay.
        after: Duration,
    },
    /// Dead-lettered at once with this code.
    Dead(String),
}

/// The delivered outcome.
pub const DELIVERED: &str = "delivered";
/// No such install, or its subscription no longer names the event (C12).
pub const NO_SUBSCRIPTION: &str = "no_subscription";
/// The install is not `active` (C13).
pub const NOT_ACTIVE: &str = "not_active";
/// The event is older than the install's `deliveries_from` (C8).
pub const STALE: &str = "stale";
/// The principal may not read the record (C12).
pub const NOT_READABLE: &str = "not_readable";

/// The dead letter's code of an egress failure: never the module's text (C16).
fn egress_code(error: &EgressError) -> &'static str {
    match error {
        EgressError::Timeout => "MODULE_TIMEOUT",
        EgressError::Blocked(_) => "DESTINATION_BLOCKED",
        _ => "MODULE_UNREACHABLE",
    }
}

/// What the module's answer, or its absence, means (C13): any `2xx` acks; `408`, `425`, `429`, a
/// `5xx`, the deadline, a connection or TLS failure and no token retry after `delay`; any other
/// status, a redirect included, and a blocked destination are dead-lettered at once.
pub fn verdict(sent: &Result<kn_egress::Response, CallError>, delay: Duration) -> Verdict {
    let retry = |code: String| Verdict::Retry { code, after: delay };
    match sent {
        Ok(response) => {
            let status = response.status.as_u16();
            let code = format!("MODULE_STATUS_{status}");
            if response.status.is_success() {
                Verdict::Ack(DELIVERED)
            } else if matches!(status, 408 | 425 | 429) || response.status.is_server_error() {
                retry(code)
            } else {
                Verdict::Dead(code)
            }
        }
        Err(CallError::Token) => retry("MODULE_TOKEN_UNAVAILABLE".to_owned()),
        Err(CallError::Egress(error @ EgressError::Blocked(_))) => Verdict::Dead(egress_code(error).to_owned()),
        Err(CallError::Egress(error)) => retry(egress_code(error).to_owned()),
        // The platform's own state (no signing key, an unsignable call): a later attempt may pass.
        Err(error @ (CallError::Signing | CallError::Invalid)) => retry(error.code().to_owned()),
    }
}

/// C8: an event older than the install's `deliveries_from` is dropped; a replay compares the time
/// it was replayed at instead (C19).
pub fn stale(occurred_at: Timestamp, replayed_at: Option<Timestamp>, deliveries_from: Option<Timestamp>) -> bool {
    let at = replayed_at.unwrap_or(occurred_at);
    deliveries_from.is_some_and(|from| at < from)
}

/// The event of a delivery as the module receives it (`event-delivery.v1` `event`).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// The envelope's `eventId`, as its wire id (kn-dev spec p10/09 R35).
    pub id: String,
    /// Its `eventType`.
    pub event_type: String,
    /// Its `timestamp`.
    pub occurred_at: Timestamp,
    /// Its `userId`, as a wire id.
    pub user_id: Option<String>,
    /// Its `orgNodeId` (kn-dev spec p9/06 R40): the tenant's root for an event about no node, as a
    /// wire id.
    pub org_node_id: String,
    /// The members after the common five: a record event's `record`, `change`, `changedFields`,
    /// `previous` and `payloadOmitted`, or a catalog event's `payload`.
    pub rest: serde_json::Map<String, Value>,
}

/// One delivery's attempt.
#[derive(Clone, Debug)]
pub struct Attempt<'a> {
    /// The tenant.
    pub tenant: &'a TenantScope,
    /// The install.
    pub install: Uuid,
    /// The subscription.
    pub subscription: &'a Subscription,
    /// The delivery id.
    pub delivery_id: Uuid,
    /// The broker's delivery number, from 1.
    pub attempt: u32,
    /// The event.
    pub event: &'a Event,
}

/// The call's body (kn-protocol `event-delivery.v1`).
pub fn body(attempt: &Attempt<'_>, settings: &Value) -> Value {
    let mut event = json!({
        "id": attempt.event.id,
        "type": attempt.event.event_type,
        "occurredAt": attempt.event.occurred_at.to_string(),
        "userId": attempt.event.user_id,
        "orgNodeId": attempt.event.org_node_id,
    });
    if let Some(object) = event.as_object_mut() {
        object.extend(attempt.event.rest.clone());
    }
    json!({
        "deliveryId": attempt.delivery_id,
        "subscription": attempt.subscription.key,
        "attempt": attempt.attempt.max(1),
        "event": event,
        "settings": if settings.is_object() { settings.clone() } else { json!({}) },
        "timeoutMs": attempt.subscription.timeout_ms,
    })
}

/// The subscription a delivery names, if the installed version still declares it with the event's
/// type (C12: after an upgrade it may not).
pub fn subscription_of(install: &InstallCall, key: &str, event_type: &str) -> Option<Subscription> {
    subscriptions::find(install.manifest(), key)
        .filter(|s| s.runtime != "native" && s.event_types.iter().any(|t| t == event_type))
}

/// The sender of deliveries.
#[derive(Clone)]
pub struct Deliveries {
    state: ModulesState,
}

impl std::fmt::Debug for Deliveries {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deliveries").finish_non_exhaustive()
    }
}

/// What [`Deliveries::admit`] found.
#[derive(Debug)]
pub enum Admitted {
    /// Call it, unless the event is [`stale`].
    Call {
        /// The install.
        install: Box<InstallCall>,
        /// Its `deliveries_from` (C8).
        deliveries_from: Option<Timestamp>,
    },
    /// The attempt's end without a call.
    Ended(Verdict),
}

/// An admission refusal's end (C13): `NotActive` acks and drops the delivery; `Degraded` naks it
/// until the later of its retry delay and the breaker's `retry_at`, without a call; a version
/// whose base URL was never consented to is dead-lettered.
pub fn refused(refusal: &Refusal, delay: Duration, now: Timestamp) -> Verdict {
    match refusal {
        Refusal::NotActive => Verdict::Ack(NOT_ACTIVE),
        Refusal::Degraded { retry_at } => {
            let until = retry_at
                .and_then(|at| Duration::try_from(at.duration_since(now)).ok())
                .unwrap_or_default();
            Verdict::Retry {
                code: "MODULE_DEGRADED".to_owned(),
                after: delay.max(until),
            }
        }
        Refusal::NotConsented => Verdict::Dead(refusal.code().to_owned()),
    }
}

/// The retry delay of attempt `deliveries` (C13): the list's, or none after the last, when a
/// retry dead-letters (the consumer's `max_deliver` is the list's length plus one).
pub fn delay_of(backoff: &Backoff, deliveries: u32) -> Duration {
    backoff.delay(deliveries.max(1)).unwrap_or_default()
}

/// What the work runtime does with a verdict: `Ok` acks (with the outcome's label); a retry naks
/// it with its delay, or dead-letters it after the last attempt; a refusal dead-letters at once.
///
/// # Errors
/// The verdict's failure.
pub fn settle(verdict: Verdict) -> Result<&'static str, kn_nats::work::WorkFailure> {
    match verdict {
        Verdict::Ack(outcome) => Ok(outcome),
        Verdict::Retry { code, after } => Err(kn_nats::work::WorkFailure::Retry { error: code, after }),
        Verdict::Dead(code) => Err(kn_nats::work::WorkFailure::Permanent(code)),
    }
}

impl Deliveries {
    /// The sender on `state`'s call client.
    pub fn new(state: ModulesState) -> Self {
        Self { state }
    }

    /// The state.
    pub fn state(&self) -> &ModulesState {
        &self.state
    }

    /// Steps 1 and 2: the install and its `deliveries_from`, read in one short transaction, and
    /// admission.
    ///
    /// # Errors
    /// The read's, as text.
    pub async fn admit(&self, scope: &TenantScope, install: Uuid, delay: Duration) -> Result<Admitted, String> {
        let mut tx = self
            .state
            .db()
            .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:deliveries"))
            .await
            .map_err(|e| e.to_string())?;
        let loaded = admission::load_id(&self.state, &mut tx, install)
            .await
            .map_err(|e| e.to_string())?;
        let from: Option<(Option<i64>,)> = sqlx::query_as(
            "SELECT (EXTRACT(EPOCH FROM deliveries_from) * 1000000)::bigint FROM tenant_module WHERE id = $1",
        )
        .bind(install)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        let Some(loaded) = loaded else {
            return Ok(Admitted::Ended(Verdict::Ack(NO_SUBSCRIPTION)));
        };
        let deliveries_from = from
            .and_then(|(at,)| at)
            .and_then(|micros| Timestamp::from_microsecond(micros).ok());
        Ok(match admission::admit(&loaded) {
            Ok(()) => Admitted::Call {
                install: Box::new(loaded),
                deliveries_from,
            },
            Err(refusal) => Admitted::Ended(refused(&refusal, delay, Timestamp::now())),
        })
    }

    /// Steps 3 and 4: the signed call, its breaker count, and its verdict.
    pub async fn send(&self, attempt: &Attempt<'_>, install: &InstallCall, delay: Duration) -> Verdict {
        let started = std::time::Instant::now();
        let sent = self.call(attempt, install).await;
        let recorded = Monitor::new(self.state.clone())
            .record(
                attempt.tenant,
                Subject::of(&install.install),
                install.had_failures(),
                health::count(&sent),
            )
            .await;
        if let Err(error) = recorded {
            tracing::warn!(install = %attempt.install, %error, "a delivery's outcome was not recorded on the breaker");
        }
        let verdict = verdict(&sent, delay);
        crate::metrics::call("event", label(&verdict), started.elapsed());
        verdict
    }

    async fn call(&self, attempt: &Attempt<'_>, install: &InstallCall) -> Result<kn_egress::Response, CallError> {
        let parts = self.state.invocation.as_deref();
        let Some(calls) = parts.and_then(|parts| parts.calls.as_ref()) else {
            return Err(CallError::Signing);
        };
        let slug = parts
            .and_then(|parts| parts.tenants.get(attempt.tenant.id()))
            .map(|tenant| tenant.slug.clone());
        let (Some(slug), Some(base_url)) = (slug, install.version.base_url.as_deref()) else {
            return Err(CallError::Invalid);
        };
        let bytes = serde_json::to_vec(&body(attempt, &install.settings)).map_err(|_| CallError::Invalid)?;
        let key = attempt.delivery_id.to_string();
        let path = path_of(attempt.subscription);
        let target = call::Install {
            id: install.install.id,
            principal: install.install.principal_id,
            tenant_id: attempt.tenant.id().as_uuid(),
            tenant_slug: &slug,
            base_url,
        };
        let request = request(&path, &bytes, &key);
        let limits = limits(
            attempt.subscription,
            Breaker::read(&self.state.settings().platform()).connect,
        );
        let timeout = limits.total;
        tokio::time::timeout(timeout + Duration::from_secs(1), calls.send(&target, request, limits))
            .await
            .unwrap_or(Err(CallError::Egress(EgressError::Timeout)))
    }
}

/// The call's path: `/events/{key}`.
pub fn path_of(subscription: &Subscription) -> String {
    format!("/events/{}", subscription.key)
}

/// The signed request (C11): `POST`, [`CallKind::EventDelivery`], the delivery id as
/// `Idempotency-Key`, and no `caller`: an event is not a user's request.
pub fn request<'a>(path: &'a str, bytes: &[u8], delivery_id: &'a str) -> ModuleRequest<'a> {
    ModuleRequest {
        kind: CallKind::EventDelivery,
        method: Method::POST,
        path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: bytes.to_vec().into(),
        }),
        idempotency_key: Some(delivery_id),
        caller: None,
        traceparent: None,
    }
}

/// The call's limits (C11): the subscription's `timeoutMs` is the whole call's deadline.
pub fn limits(subscription: &Subscription, connect: Duration) -> kn_egress::Limits {
    let total = Duration::from_millis(subscription.timeout_ms.max(1));
    kn_egress::Limits {
        connect: connect.min(total),
        total,
        max_body: MAX_ANSWER_BYTES,
    }
}

/// The metric label of a verdict.
fn label(verdict: &Verdict) -> &'static str {
    match verdict {
        Verdict::Ack(_) => "ok",
        Verdict::Retry { .. } => "transient",
        Verdict::Dead(_) => "failed",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::{HeaderMap, StatusCode};

    use super::*;

    fn response(status: u16) -> Result<kn_egress::Response, CallError> {
        Ok(kn_egress::Response {
            status: StatusCode::from_u16(status).unwrap(),
            headers: HeaderMap::new(),
            body: "the module's own text".to_owned().into(),
        })
    }

    /// C13: every class of answer.
    #[test]
    fn answer_mapping() {
        let delay = Duration::from_secs(5);
        let retry = |code: &str| Verdict::Retry {
            code: code.to_owned(),
            after: delay,
        };
        for status in [200, 201, 202, 204] {
            assert_eq!(verdict(&response(status), delay), Verdict::Ack(DELIVERED), "{status}");
        }
        for status in [408, 425, 429, 500, 502, 503, 504] {
            assert_eq!(
                verdict(&response(status), delay),
                retry(&format!("MODULE_STATUS_{status}")),
                "{status}"
            );
        }
        for status in [301, 302, 400, 401, 403, 404, 409, 410, 422] {
            assert_eq!(
                verdict(&response(status), delay),
                Verdict::Dead(format!("MODULE_STATUS_{status}")),
                "{status}"
            );
        }
        assert_eq!(
            verdict(&Err(CallError::Egress(EgressError::Timeout)), delay),
            retry("MODULE_TIMEOUT")
        );
        for error in [EgressError::Unreachable, EgressError::Tls, EgressError::Protocol] {
            assert_eq!(
                verdict(&Err(CallError::Egress(error)), delay),
                retry("MODULE_UNREACHABLE")
            );
        }
        assert_eq!(
            verdict(&Err(CallError::Token), delay),
            retry("MODULE_TOKEN_UNAVAILABLE")
        );
        let blocked = kn_egress::Blocked::Address;
        assert_eq!(
            verdict(&Err(CallError::Egress(EgressError::Blocked(blocked))), delay),
            Verdict::Dead("DESTINATION_BLOCKED".to_owned())
        );
    }

    /// C13: what counts against the breaker — the deadline, a transport failure and a `5xx`; a
    /// `4xx` does not.
    #[test]
    fn what_counts_against_the_breaker() {
        assert!(matches!(health::count(&response(503)), health::Count::Failure(_)));
        assert!(matches!(
            health::count(&Err(CallError::Egress(EgressError::Timeout))),
            health::Count::Failure(_)
        ));
        assert!(matches!(
            health::count(&Err(CallError::Egress(EgressError::Unreachable))),
            health::Count::Failure(_)
        ));
        assert_eq!(health::count(&response(404)), health::Count::Neutral);
        assert_eq!(health::count(&response(429)), health::Count::Neutral);
        assert_eq!(health::count(&response(200)), health::Count::Success);
    }

    /// C8, C19: an event before `deliveries_from` is stale, unless it was replayed after it.
    #[test]
    fn an_event_older_than_deliveries_from_is_dropped() {
        let from: Timestamp = "2026-11-12T10:00:00Z".parse().unwrap();
        let before: Timestamp = "2026-11-12T09:59:59Z".parse().unwrap();
        let after: Timestamp = "2026-11-12T10:00:01Z".parse().unwrap();
        assert!(stale(before, None, Some(from)));
        assert!(!stale(after, None, Some(from)));
        assert!(!stale(before, Some(after), Some(from)));
        assert!(stale(before, Some(before), Some(from)));
        assert!(!stale(before, None, None));
    }

    /// Replaces each `$ref` into the manifest schema with the definition it names.
    fn inline_manifest_refs(value: &mut Value, manifest: &Value) {
        const PREFIX: &str = "../module/manifest.v2.schema.json#/$defs/";
        match value {
            Value::Object(members) => {
                let named = members
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|r| r.strip_prefix(PREFIX))
                    .map(str::to_owned);
                if let Some(name) = named {
                    members.remove("$ref");
                    if let Some(Value::Object(definition)) = manifest["$defs"].get(&name) {
                        members.extend(definition.clone());
                    }
                }
                members.values_mut().for_each(|v| inline_manifest_refs(v, manifest));
            }
            Value::Array(items) => items.iter_mut().for_each(|v| inline_manifest_refs(v, manifest)),
            _ => {}
        }
    }

    fn orders(timeout_ms: u64) -> Subscription {
        Subscription {
            key: "orders".to_owned(),
            runtime: "http".to_owned(),
            timeout_ms,
            event_types: vec!["record.created".to_owned()],
            collections: Some(vec!["orders".to_owned()]),
        }
    }

    /// C11: no `caller`, the delivery id as the idempotency key, an event delivery's kind.
    #[test]
    fn no_caller_claim() {
        let path = path_of(&orders(5000));
        let id = Uuid::now_v7().to_string();
        let sent = request(&path, b"{}", &id);
        assert!(sent.caller.is_none());
        assert_eq!(sent.idempotency_key, Some(id.as_str()));
        assert_eq!(sent.kind, CallKind::EventDelivery);
        assert_eq!((sent.method, sent.path), (Method::POST, "/events/orders"));
    }

    /// C11: the deadline is the subscription's `timeoutMs`, and the connect deadline never exceeds it.
    #[test]
    fn the_deadline_is_the_subscriptions() {
        let limits = limits(&orders(7000), Duration::from_secs(2));
        assert_eq!(limits.total, Duration::from_millis(7000));
        assert_eq!(limits.connect, Duration::from_secs(2));
        let short = super::limits(&orders(500), Duration::from_secs(2));
        assert_eq!(short.connect, Duration::from_millis(500));
    }

    /// C13: the list's delays, then one more attempt; the last attempt's retry dead-letters.
    #[test]
    fn the_last_attempt_dead_letters() {
        let list = backoff_of(vec![5, 30]);
        assert_eq!(delay_of(&list, 1), Duration::from_secs(5));
        assert_eq!(delay_of(&list, 2), Duration::from_secs(30));
        assert_eq!(delay_of(&list, 3), Duration::ZERO);
        assert_eq!(list.max_deliver(), 3);
        assert_eq!(backoff_of(Vec::new()).max_deliver(), 6);
        let retried = settle(verdict(&response(503), delay_of(&list, 3)));
        assert!(matches!(retried, Err(kn_nats::work::WorkFailure::Retry { .. })));
        assert!(matches!(
            settle(verdict(&response(400), Duration::ZERO)),
            Err(kn_nats::work::WorkFailure::Permanent(code)) if code == "MODULE_STATUS_400"
        ));
        assert_eq!(settle(verdict(&response(204), Duration::ZERO)), Ok(DELIVERED));
    }

    /// C13: `Degraded` waits for the later of its delay and the breaker's `retry_at`, and is not a
    /// call; `NotActive` drops the delivery.
    #[test]
    fn degraded_waits_for_retry_at_without_calling() {
        let now: Timestamp = "2026-11-12T10:00:00Z".parse().unwrap();
        let later: Timestamp = "2026-11-12T10:02:00Z".parse().unwrap();
        let delay = Duration::from_secs(30);
        assert_eq!(
            refused(&Refusal::Degraded { retry_at: Some(later) }, delay, now),
            Verdict::Retry {
                code: "MODULE_DEGRADED".to_owned(),
                after: Duration::from_secs(120)
            }
        );
        assert_eq!(
            refused(&Refusal::Degraded { retry_at: Some(now) }, delay, now),
            Verdict::Retry {
                code: "MODULE_DEGRADED".to_owned(),
                after: delay
            }
        );
        assert_eq!(refused(&Refusal::NotActive, delay, now), Verdict::Ack(NOT_ACTIVE));
    }

    /// C11: the body matches `event-delivery.v1`, with no `caller` member and the subscription's
    /// deadline as `timeoutMs`.
    #[test]
    fn the_body_matches_event_delivery_v1() {
        let mut schema: Value =
            serde_json::from_str(include_str!("../../../schemas/modules/event-delivery.v1.schema.json")).unwrap();
        let manifest: Value =
            serde_json::from_str(include_str!("../../../schemas/module/manifest.v2.schema.json")).unwrap();
        inline_manifest_refs(&mut schema, &manifest);
        let tenant = TenantScope::new(
            kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
            kn_db::SchemaName::parse("tenant_deliveries").unwrap(),
        );
        let subscription = Subscription {
            key: "orders".to_owned(),
            runtime: "http".to_owned(),
            timeout_ms: 7000,
            event_types: vec!["record.created".to_owned()],
            collections: Some(vec!["orders".to_owned()]),
        };
        let record = json!({"record": {"type": "orders", "id": Uuid::now_v7().to_string(),
                "attributes": {"total": 10}, "references": {}},
            "change": "created", "changedFields": [], "previous": null, "payloadOmitted": false});
        let catalog = json!({"payload": {"invoiceId": "a"}});
        for (event_type, rest) in [("record.created", record), ("acc-billing.paid", catalog)] {
            let event = Event {
                id: Uuid::now_v7().to_string(),
                event_type: event_type.to_owned(),
                occurred_at: Timestamp::now(),
                user_id: None,
                org_node_id: tenant.id().as_uuid().to_string(),
                rest: rest.as_object().unwrap().clone(),
            };
            let attempt = Attempt {
                tenant: &tenant,
                install: Uuid::now_v7(),
                subscription: &subscription,
                delivery_id: Uuid::now_v7(),
                attempt: 2,
                event: &event,
            };
            let sent = body(&attempt, &json!({"region": "eu"}));
            assert_eq!(sent["timeoutMs"], 7000);
            assert!(sent.get("caller").is_none());
            let validator = jsonschema::draft202012::options().build(&schema).unwrap();
            let errors: Vec<String> = validator.iter_errors(&sent).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{errors:?}\n{sent}");
        }
    }
}
