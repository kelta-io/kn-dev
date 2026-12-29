//! Read capabilities (spec p3/05 C13, C14, C19): the only way a stored secret is opened for use.
//! A capability is code here, not data (design call D2): it names its consumer, chooses the
//! credential from its own source (a platform setting), checks the type, the destination and
//! `active`, and answers the properties and the opened secret once, with `Cache-Control:
//! no-store`. No handler or layer logs a request or an answer body (kn-service's trace span
//! records the method, route and request id only), and a refusal logs its reason, never a value.
//!
//! Eight capabilities are served here. `notify.web-push` (a tenant's VAPID key) is [`super::web_push`] and
//! `notify.web-push-delivery` (kn-dev spec p6/14 R13, one browser's subscription and its key) is
//! [`super::web_push_delivery`]. `notify.fcm` (kn-dev spec p10/13 R40, a native Android app's FCM
//! service account, chosen by its app id) is [`super::fcm`]. `notify.apns` (kn-dev spec p8/02 R52, a native Apple app's APNs
//! key, chosen by its app id) is [`super::apns`]. `identity.oidc-client` (kn-dev spec p5/06 C3, a tenant's
//! OpenID Provider client secret) is [`super::oidc_client`]. `module.platform-credential` (kn-dev spec p5/17 C18, a
//! distribution module's own platform credential) is [`super::module_platform`]. `notify.relay` (kn-dev spec p5/12 C7, a tenant's own relay)
//! is [`super::relay`]. `notify.smtp` is kn-notify's platform relay login: the platform credential
//! `notify.smtp.credential` names, of type `smtp-login`, only when `notify.smtp.tls` is
//! `starttls` or `tls` (else `CREDENTIAL_NEEDS_TLS`) and its `host` is `notify.smtp.host` after
//! normalization (else `CREDENTIAL_BINDING_MISMATCH`). Anything else that keeps the secret from
//! being opened (no setting, no credential, inactive, another type, no secret, an envelope that
//! does not open) is `CREDENTIAL_UNAVAILABLE`.
//!
//! A read sets `lastUsedAt` at most once a minute, counts `kn_vault_reads_total{capability,
//! outcome}`, and is audited through a coalescing window (spec p2/11) per credential, capability
//! and consumer over `vault.read-audit-window-seconds`: the first read is a
//! `platform-credential.read` entry, and the window closes with one carrying `repeats` (the reads
//! after the first, `0` included), written by the read that finds it past its deadline or by
//! [`close_windows`], the background closer.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_outbox::Emitter;
use core_protection::vault::VaultScope;
use core_vault::{CredentialTypes, Slot};
use kn_audit::details::{Coalescing, Phase, PlatformCredentialRead};
use kn_audit::{AuditEvent, Target};
use kn_db::{Db, PlatformTx};
use kn_outbox::PendingReceipt;
use kn_service::is_internal_caller;
use kn_settings::{Settings, View};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::VaultState;
use super::store::{self, Read, Window};

/// The route of every capability's reads.
pub const PATH: &str = "/internal/vault/capabilities/{key}/reads";

/// kn-notify's relay login.
pub const NOTIFY_SMTP: &str = "notify.smtp";
/// Its consumer service.
pub const NOTIFY: &str = "kn-notify";
/// The platform setting naming its credential.
pub const NOTIFY_SMTP_CREDENTIAL: &str = "notify.smtp.credential";
/// The relay's transport.
pub const NOTIFY_SMTP_TLS: &str = "notify.smtp.tls";
/// The relay host the credential must be bound to.
pub const NOTIFY_SMTP_HOST: &str = "notify.smtp.host";
/// The credential type `notify.smtp` accepts.
pub const SMTP_LOGIN: &str = "smtp-login";

/// The audit window's length (C19).
pub const READ_AUDIT_WINDOW: &str = "vault.read-audit-window-seconds";
/// The closer's longest sleep (spec p2/11).
pub const REFRESH_MS: &str = "audit.capacity.refresh-ms";

/// The background closer's label.
pub const CLOSER: &str = "vault read windows";
/// Its platform transaction's label.
const CLOSER_TX: &str = "vault: close read windows";
/// The capability read's platform transaction's label.
const READ_TX: &str = "vault: capability read";
/// Windows closed per transaction.
const CLOSE_BATCH: i64 = 100;

/// The refusals (kn-protocol `vault-capability-read.v1` `$defs/refusal`).
pub const UNAVAILABLE: &str = "CREDENTIAL_UNAVAILABLE";
/// See [`UNAVAILABLE`].
pub const NEEDS_TLS: &str = "CREDENTIAL_NEEDS_TLS";
/// See [`UNAVAILABLE`].
pub const BINDING_MISMATCH: &str = "CREDENTIAL_BINDING_MISMATCH";

/// `kn_vault_reads_total{capability,outcome}` (C13).
#[derive(Clone, Debug)]
pub struct Metrics {
    reads: Counter<u64>,
}

impl Metrics {
    /// The counter on the global meter.
    pub fn global() -> Self {
        Self {
            reads: opentelemetry::global::meter("kn-core")
                .u64_counter("kn.vault.reads")
                .with_description("Credential reads through a capability, by outcome (spec p3/05 C13).")
                .build(),
        }
    }

    pub(crate) fn count(&self, capability: &str, outcome: &str) {
        self.reads.add(
            1,
            &[
                KeyValue::new("capability", capability.to_owned()),
                KeyValue::new("outcome", outcome.to_owned()),
            ],
        );
    }
}

/// A refusal: its code, and the reason for the log (never a value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// The answer's code.
    pub code: &'static str,
    /// Why, for the log.
    pub reason: &'static str,
}

const fn refused(code: &'static str, reason: &'static str) -> Refusal {
    Refusal { code, reason }
}

fn detail(code: &str) -> &'static str {
    match code {
        NEEDS_TLS => "The relay transport does not protect the credential",
        BINDING_MISMATCH => "The credential is not bound to the configured destination",
        _ => "The credential is unavailable",
    }
}

pub(super) fn errors(status: StatusCode, code: &str, detail: &str) -> Response {
    let mut response = kn_jsonapi::render(
        status,
        &json!({ "errors": [{
            "status": status.as_u16().to_string(),
            "code": code,
            "title": status.canonical_reason().unwrap_or("Error"),
            "detail": detail,
        }] }),
    )
    .into_response();
    no_store(&mut response);
    response
}

fn no_store(response: &mut Response) {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// `POST /internal/vault/capabilities/{key}/reads`: see the module docs.
pub async fn read(
    State(state): State<VaultState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let outcome = match key.as_str() {
        NOTIFY_SMTP => {
            if !serde_json::from_slice::<Value>(&body)
                .is_ok_and(|v| v.as_object().is_some_and(serde_json::Map::is_empty))
            {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be an empty object",
                );
            }
            notify_smtp(&state).await
        }
        super::relay::NOTIFY_RELAY => {
            let Some(request) = super::relay::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"tenantId\"}",
                );
            };
            super::relay::read(&state, &request).await
        }
        // Kn-dev spec p5/06 C3.
        super::oidc_client::OIDC_CLIENT => {
            let Some(request) = super::oidc_client::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"tenantId\", \"provider\"}",
                );
            };
            super::oidc_client::read(&state, &request).await
        }
        // Kn-dev spec p8/02 R52.
        super::apns::NOTIFY_APNS => {
            let Some(request) = super::apns::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"appId\"}",
                );
            };
            super::apns::read(&state, &request).await
        }
        // Kn-dev spec p10/13 R40.
        super::fcm::NOTIFY_FCM => {
            let Some(request) = super::fcm::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"appId\"}",
                );
            };
            super::fcm::read(&state, &request).await
        }
        super::web_push::NOTIFY_WEB_PUSH => {
            let Some(request) = super::web_push::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request must name a tenant, connected app and optional key version",
                );
            };
            super::web_push::read(&state, &request).await
        }
        // Kn-dev spec p6/14 R13.
        super::web_push_delivery::NOTIFY_WEB_PUSH_DELIVERY => {
            let Some(request) = super::web_push_delivery::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"tenantId\", \"memberId\", \"deviceId\", \"revision\"}",
                );
            };
            super::web_push_delivery::read(&state, &request).await
        }
        super::module_platform::MODULE_PLATFORM_CREDENTIAL => {
            let Some(request) = super::module_platform::Request::parse(&body) else {
                return errors(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The request body must be exactly {\"module\", \"credential\"}",
                );
            };
            super::module_platform::read(&state, &request).await
        }
        _ => return errors(StatusCode::NOT_FOUND, "NOT_FOUND", "No such capability"),
    };
    let capability = match key.as_str() {
        NOTIFY_SMTP => NOTIFY_SMTP,
        super::oidc_client::OIDC_CLIENT => super::oidc_client::OIDC_CLIENT,
        super::module_platform::MODULE_PLATFORM_CREDENTIAL => super::module_platform::MODULE_PLATFORM_CREDENTIAL,
        super::apns::NOTIFY_APNS => super::apns::NOTIFY_APNS,
        super::fcm::NOTIFY_FCM => super::fcm::NOTIFY_FCM,
        super::web_push::NOTIFY_WEB_PUSH => super::web_push::NOTIFY_WEB_PUSH,
        super::web_push_delivery::NOTIFY_WEB_PUSH_DELIVERY => super::web_push_delivery::NOTIFY_WEB_PUSH_DELIVERY,
        _ => super::relay::NOTIFY_RELAY,
    };
    match outcome {
        Ok(Ok(answer)) => {
            state.metrics.count(capability, "OK");
            let mut response = (StatusCode::OK, axum::Json(answer)).into_response();
            no_store(&mut response);
            response
        }
        Ok(Err(refusal)) => {
            state.metrics.count(capability, refusal.code);
            tracing::info!(
                capability,
                code = refusal.code,
                reason = refusal.reason,
                "a capability read was refused"
            );
            // Kn-dev spec p5/17 C18: a module's read learns nothing of what it may not open.
            if refusal.code == super::module_platform::NOT_FOUND {
                return errors(StatusCode::NOT_FOUND, "NOT_FOUND", "No such credential");
            }
            errors(StatusCode::UNPROCESSABLE_ENTITY, refusal.code, detail(refusal.code))
        }
        Err(error) => {
            state.metrics.count(capability, "ERROR");
            tracing::warn!(capability, %error, "a capability read failed");
            let mut response = errors(
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE",
                "The vault cannot answer now; retry shortly",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
            response
        }
    }
}

/// The platform credential row a capability reads.
pub(crate) struct Row {
    id: Uuid,
    name: String,
    credential_type: String,
    active: bool,
    properties: Value,
}

async fn by_name(tx: &mut PlatformTx<'_>, name: &str) -> Result<Option<Row>, sqlx::Error> {
    let row: Option<(Uuid, String, String, bool, Value)> =
        sqlx::query_as("SELECT id, name, credential_type, active, properties FROM platform_credential WHERE name = $1")
            .bind(name)
            .fetch_optional(tx.conn())
            .await?;
    Ok(row.map(|(id, name, credential_type, active, properties)| Row {
        id,
        name,
        credential_type,
        active,
        properties,
    }))
}

/// The settings `notify.smtp` reads: the credential's name, the transport and the relay host.
pub(crate) struct Source {
    credential: Option<String>,
    tls: Option<String>,
    host: Option<String>,
}

impl Source {
    fn of(view: &View) -> Self {
        let text = |key: &str| view.get::<Option<String>>(key).ok().flatten().filter(|v| !v.is_empty());
        Self {
            credential: text(NOTIFY_SMTP_CREDENTIAL),
            tls: text(NOTIFY_SMTP_TLS),
            host: text(NOTIFY_SMTP_HOST),
        }
    }
}

/// The checks of C13 and C14 before the secret is opened, in order.
pub(crate) fn check(types: &CredentialTypes, source: &Source, row: Option<&Row>) -> Result<(), Refusal> {
    if source.credential.is_none() {
        return Err(refused(UNAVAILABLE, "notify.smtp.credential names no credential"));
    }
    if !matches!(source.tls.as_deref(), Some("starttls" | "tls")) {
        return Err(refused(NEEDS_TLS, "notify.smtp.tls is not starttls or tls"));
    }
    let Some(row) = row else {
        return Err(refused(UNAVAILABLE, "the named credential does not exist"));
    };
    if row.credential_type != SMTP_LOGIN {
        return Err(refused(UNAVAILABLE, "the named credential is not smtp-login"));
    }
    if !row.active {
        return Err(refused(UNAVAILABLE, "the named credential is inactive"));
    }
    let Some(kind) = types.get(SMTP_LOGIN) else {
        return Err(refused(UNAVAILABLE, "the smtp-login type is not in the catalog"));
    };
    let destination = json!({ "host": source.host.clone().unwrap_or_default() });
    match (kind.binding_digest(&row.properties), kind.binding_digest(&destination)) {
        (Some(bound), Some(wanted)) if bound == wanted => Ok(()),
        _ => Err(refused(
            BINDING_MISMATCH,
            "the credential's host is not notify.smtp.host",
        )),
    }
}

async fn notify_smtp(state: &VaultState) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let platform = state.settings.platform();
    let source = Source::of(&platform);
    let window = platform.u64_or(READ_AUDIT_WINDOW, 3600).clamp(60, 86_400);
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let row = match &source.credential {
        Some(name) => by_name(&mut tx, name).await?,
        None => None,
    };
    if let Err(refusal) = check(state.types, &source, row.as_ref()) {
        return Ok(Err(refusal));
    }
    let Some(row) = row else {
        return Ok(Err(refused(UNAVAILABLE, "the named credential does not exist")));
    };
    let mut owner = core_metadata::store::Tx::Platform(&mut tx);
    let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
        return Ok(Err(refused(UNAVAILABLE, "the named credential has no secret")));
    };
    let Some(binding) = state
        .types
        .get(SMTP_LOGIN)
        .and_then(|kind| kind.binding_digest(&row.properties))
    else {
        return Ok(Err(refused(UNAVAILABLE, "the credential's binding does not normalize")));
    };
    let slot = Slot {
        scope: VaultScope::Platform,
        credential: row.id,
        credential_type: SMTP_LOGIN,
        binding,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(refused(UNAVAILABLE, "the credential's envelope does not open")));
    };
    store::mark_used(&mut owner, row.id).await?;
    let (closed, read) = store::read_window(&mut tx, row.id, &row.name, NOTIFY_SMTP, NOTIFY, window).await?;
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(close(&state.emitter, &mut tx, &closed).await?);
    }
    if let Read::Opened(opened) = read {
        pending.push(open_event(&state.emitter, &mut tx, &opened).await?);
    }
    state.emitter.outbox().commit_platform(tx, pending).await?;
    let answer = json!({
        "credential": row.name,
        "credentialType": row.credential_type,
        "properties": row.properties,
        "secret": secret.expose(),
    });
    drop(secret);
    Ok(Ok(answer))
}

fn target(window: &Window) -> Option<Target> {
    Some(Target::new(
        "platform-credential",
        window.credential.to_string(),
        Some(window.name.clone()),
    ))
}

async fn enqueue(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    event: kn_audit::AuditEventBuilder,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let queue = emitter.audit().ok_or("the vault needs the audit queue")?;
    let event = event.build_platform()?;
    Ok(kn_audit::enqueue_platform(queue, tx, event).await?)
}

/// The `details` of `window`'s `platform-credential.read` event in `phase`: the closed event
/// always carries `repeats`, `0` included (spec p2/11). `consumer` is a service (`kn-notify`) or a
/// distribution module (`module:<id>`, spec p5/17 C18); the catalog's schema takes both.
fn read_details(window: &Window, phase: Phase) -> PlatformCredentialRead {
    let (coalescing, repeats) = match phase {
        Phase::First => (Coalescing::first(window.id, window.ends_at.clone(), false), None),
        Phase::Closed => (
            Coalescing::closed(window.id, window.ends_at.clone(), window.first_event, false),
            Some(u64::try_from(window.repeats).unwrap_or(0)),
        ),
    };
    PlatformCredentialRead {
        capability: window.capability.clone(),
        consumer: window.consumer.clone(),
        coalescing,
        repeats,
    }
}

/// The first event of `window`, with the id the window recorded.
pub(crate) async fn open_event(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    window: &Window,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = read_details(window, Phase::First);
    let event = AuditEvent::builder("platform-credential.read")
        .id(window.first_event)
        .actor(kn_audit::Actor::system())
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

/// The closed event of `window`: always written, `repeats` `0` included (spec p2/11).
pub(crate) async fn close(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    window: &Window,
) -> Result<PendingReceipt, kn_service::BoxError> {
    let details = read_details(window, Phase::Closed);
    let event = AuditEvent::builder("platform-credential.read")
        .actor(kn_audit::Actor::system())
        .target(target(window))
        .details(&details);
    enqueue(emitter, tx, event).await
}

/// Closes every window past its deadline; how many it closed.
pub(crate) async fn close_due(db: &Db, emitter: &Emitter) -> Result<usize, kn_service::BoxError> {
    let mut closed = 0;
    loop {
        let mut tx = db.begin_platform(CLOSER_TX).await?;
        let due = store::due_windows(&mut tx, CLOSE_BATCH).await?;
        let mut pending = Vec::with_capacity(due.len());
        for window in &due {
            pending.push(close(emitter, &mut tx, window).await?);
        }
        emitter.outbox().commit_platform(tx, pending).await?;
        closed += due.len();
        if i64::try_from(due.len()).unwrap_or(i64::MAX) < CLOSE_BATCH {
            return Ok(closed);
        }
    }
}

/// The background closer (C19): closes due windows, then sleeps until the earliest deadline,
/// at most `audit.capacity.refresh-ms`.
pub async fn close_windows(db: Db, emitter: Emitter, settings: Settings, cancel: CancellationToken) {
    let longest = kn_config::Live::from_fn(move || {
        Duration::from_millis(settings.platform().u64_or(REFRESH_MS, 1000).clamp(10, 60_000))
    });
    close_windows_every(db, emitter, longest, cancel).await;
}

/// [`close_windows`] with its longest sleep read from `longest` once per pass. A pass whose
/// close failed sleeps `longest` (a window it cannot close stays due, so it is not retried at
/// once); every other pass sleeps [`closer_wait`].
pub(crate) async fn close_windows_every(
    db: Db,
    emitter: Emitter,
    longest: kn_config::Live<Duration>,
    cancel: CancellationToken,
) {
    loop {
        let failed = match close_due(&db, &emitter).await {
            Ok(_) => false,
            Err(error) => {
                tracing::warn!(%error, "closing the vault's read windows failed");
                true
            }
        };
        let longest = longest.get();
        let next = if failed {
            None
        } else {
            async {
                let mut tx = db.begin_platform(CLOSER_TX).await.ok()?;
                let micros = store::next_deadline(&mut tx).await.ok().flatten();
                tx.commit().await.ok()?;
                micros
            }
            .await
        };
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(closer_wait(next, longest)) => {}
        }
    }
}

/// The closer's shortest sleep: a deadline already past (another replica holds that window's
/// row lock) never makes it re-poll at once.
const CLOSER_MIN_WAIT: Duration = Duration::from_millis(10);

/// How long the closer sleeps after a pass: until the earliest open window's deadline
/// (`next_micros`, `None` without an open window), at most `longest`, at least
/// [`CLOSER_MIN_WAIT`].
fn closer_wait(next_micros: Option<i64>, longest: Duration) -> Duration {
    next_micros
        .map(|micros| Duration::from_micros(u64::try_from(micros).unwrap_or(0)))
        .map_or(longest, |until| until.min(longest))
        .max(CLOSER_MIN_WAIT)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The audit writer stores both events of a read window (spec p3/05 C19, p5/17 C18): the
    /// first and the closed `platform-credential.read` details, built as the closer builds them,
    /// fit the catalog's `detailsSchema` the writer checks, for a service consumer (`notify.smtp`)
    /// and a distribution module's (`module.platform-credential`, consumer `module:<id>`). A
    /// details shape the writer refuses is dead-lettered on every re-publication and never stored.
    #[test]
    fn read_window_details_pass_the_writers_schema_check() {
        let schemas = crate::audit::DetailsSchemas::load().unwrap();
        for (capability, consumer) in [
            ("notify.smtp", "kn-notify"),
            (
                crate::vault::module_platform::MODULE_PLATFORM_CREDENTIAL,
                "module:kn-files",
            ),
            (
                crate::vault::module_platform::MODULE_PLATFORM_CREDENTIAL,
                "module:acc-telemetry",
            ),
        ] {
            let window = Window {
                id: Uuid::now_v7(),
                credential: Uuid::now_v7(),
                name: "backend".to_owned(),
                capability: capability.to_owned(),
                consumer: consumer.to_owned(),
                ends_at: store::instant(Some(1_700_000_000_123_456)).as_str().unwrap().to_owned(),
                first_event: Uuid::now_v7(),
                repeats: 41,
            };
            for phase in [Phase::First, Phase::Closed] {
                let details = serde_json::to_value(read_details(&window, phase)).unwrap();
                assert!(
                    schemas.accepts("platform-credential.read", &details),
                    "{consumer} {phase:?}: {details}"
                );
            }
            let closed = serde_json::to_value(read_details(&window, Phase::Closed)).unwrap();
            assert_eq!(closed["repeats"], json!(41));
            assert_eq!(closed["coalescing"]["firstEventId"], json!(window.first_event));
        }
        // The pattern still refuses what is neither a service nor a module.
        for consumer in ["notify", "module:", "module:Acc", "tenant:acme"] {
            let details = json!({"capability": "notify.smtp", "consumer": consumer});
            assert!(!schemas.accepts("platform-credential.read", &details), "{consumer}");
        }
    }

    /// Without an open window the closer sleeps its longest wait; it never re-polls at once.
    #[test]
    fn closer_waits_its_longest_without_a_window() {
        assert_eq!(closer_wait(None, Duration::from_secs(1)), Duration::from_secs(1));
    }

    #[test]
    fn closer_waits_for_the_next_deadline_bounded_both_ways() {
        let longest = Duration::from_secs(1);
        assert_eq!(closer_wait(Some(250_000), longest), Duration::from_millis(250));
        assert_eq!(closer_wait(Some(5_000_000), longest), longest);
        assert_eq!(closer_wait(Some(0), longest), CLOSER_MIN_WAIT);
        assert_eq!(closer_wait(Some(-3), longest), CLOSER_MIN_WAIT);
    }

    /// The compiled index's types and kn-notify's (`smtp-login`), which kn-notify registers
    /// (kn-dev spec p4/07 C27).
    fn types() -> CredentialTypes {
        let mut set = core_modules::seed::modules().unwrap().to_vec();
        set.push(crate::testing::kn_notify());
        super::super::types_of(&set).unwrap()
    }

    fn source(credential: Option<&str>, tls: Option<&str>, host: Option<&str>) -> Source {
        Source {
            credential: credential.map(str::to_owned),
            tls: tls.map(str::to_owned),
            host: host.map(str::to_owned),
        }
    }

    fn row(kind: &str, active: bool, host: &str) -> Row {
        Row {
            id: Uuid::nil(),
            name: "relay".into(),
            credential_type: kind.into(),
            active,
            properties: json!({"host": host, "username": "mailer"}),
        }
    }

    #[test]
    fn the_checks_refuse_in_order() {
        let types = types();
        let ok = source(Some("relay"), Some("starttls"), Some("Smtp.Example.TEST."));
        assert_eq!(
            check(&types, &ok, Some(&row(SMTP_LOGIN, true, "smtp.example.test"))),
            Ok(())
        );
        let code = |source: &Source, row: Option<&Row>| check(&types, source, row).unwrap_err().code;
        assert_eq!(code(&source(None, Some("tls"), Some("h")), None), UNAVAILABLE);
        assert_eq!(
            code(
                &source(Some("relay"), Some("none"), Some("h")),
                Some(&row(SMTP_LOGIN, true, "h"))
            ),
            NEEDS_TLS
        );
        assert_eq!(code(&ok, None), UNAVAILABLE);
        assert_eq!(
            code(&ok, Some(&row("github-token", true, "smtp.example.test"))),
            UNAVAILABLE
        );
        assert_eq!(
            code(&ok, Some(&row(SMTP_LOGIN, false, "smtp.example.test"))),
            UNAVAILABLE
        );
        assert_eq!(
            code(&ok, Some(&row(SMTP_LOGIN, true, "other.example.test"))),
            BINDING_MISMATCH
        );
    }
}
