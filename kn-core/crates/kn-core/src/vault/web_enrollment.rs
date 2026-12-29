//! P6.14 A1–A8: the only core handler accepting a forwarded kn-notify audience proof.
//! A shared internal token alone confers no enrollment authority. The push service must be one of
//! the process's [`Providers`] (R12, R16), checked here as well as in kn-notify.
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use core_identity_data::{assignments::Bound, browser_enrollment as identity};
use core_metadata::store::Tx;
use core_protection::{Owner, PURPOSE_VAULT};
use core_vault::web_push::{self, provider::Providers};
use kn_config::Secret;
use kn_db::{NodeBinding, TenantId, TenantTx};
use kn_service::{
    RequestId,
    assertion::{Assertion, CLOCK_SKEW_SECS, Credential, Verifier, web_enrollment as proof},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

use super::{VaultState, web_push_store};

/// The enrollment authority takes only the dependencies needed at its own boundary. No general
/// core caller verifier is exposed to it; its keys are used solely for the fixed-audience reader.
#[derive(Clone)]
pub(crate) struct Authority {
    pub(crate) db: kn_db::Db,
    pub(crate) tenants: core_tenancy::TenantRegistry,
    pub(crate) keys: std::sync::Arc<core_protection::FieldKeys>,
    pub(crate) emitter: core_outbox::Emitter,
    pub(crate) token: Secret<String>,
    pub(crate) assertion_keys: kn_service::assertion::AssertionKeys,
    pub(crate) egress: std::sync::Arc<kn_egress::Egress>,
    pub(crate) providers: Providers,
    pub(crate) metrics: Metrics,
}

/// A narrow internal route, deliberately not the generic vault capability dispatcher.
pub const PATH: &str = "/internal/vault/web-push/enrollments";
const CLEANUP_BATCH: i64 = 512;
// Bounds receipt growth even if upstream rate budgets are misconfigured. Closed on capacity.
const RECEIPT_CAP: i64 = 32_768;
const EVENT_TYPE: &str = "vault-credential.web-enrolled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    Unauthorized,
    Refused,
    Invalid,
    Unsupported,
    Disabled,
    Unavailable,
    Replay,
    Stale,
    Limit,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
impl From<kn_db::DbError> for Error {
    fn from(_: kn_db::DbError) -> Self {
        Self::Unavailable
    }
}
impl From<web_push_store::Error> for Error {
    fn from(value: web_push_store::Error) -> Self {
        match value {
            web_push_store::Error::Unavailable => Self::Unavailable,
            web_push_store::Error::Refused => Self::Refused,
            web_push_store::Error::Stale => Self::Stale,
            web_push_store::Error::Limit => Self::Limit,
        }
    }
}
impl Error {
    fn outcome(self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::Refused => "refused",
            Self::Invalid => "invalid",
            Self::Unsupported => "unsupported",
            Self::Disabled => "disabled",
            Self::Unavailable => "unavailable",
            Self::Replay => "replay",
            Self::Stale => "stale",
            Self::Limit => "limit",
        }
    }
    fn response(self) -> Response {
        let (status, code) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
            Self::Refused => (StatusCode::FORBIDDEN, "FORBIDDEN"),
            Self::Invalid => (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
            Self::Unsupported => (StatusCode::UNPROCESSABLE_ENTITY, "PUSH_PROVIDER_UNSUPPORTED"),
            Self::Disabled => (StatusCode::CONFLICT, "PUSH_DISABLED"),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "SERVICE_UNAVAILABLE"),
            Self::Replay => (StatusCode::CONFLICT, "PUSH_ENROLLMENT_REPLAY"),
            Self::Stale => (StatusCode::CONFLICT, "PUSH_KEY_STALE"),
            Self::Limit => (StatusCode::CONFLICT, "PUSH_DEVICE_LIMIT"),
        };
        super::capability::errors(status, code, "The browser enrollment was refused")
    }
}

/// Low-cardinality outcomes; never an app, member, tenant, nonce or subscription label.
#[derive(Clone)]
pub(crate) struct Metrics {
    outcomes: opentelemetry::metrics::Counter<u64>,
}
impl Metrics {
    pub(crate) fn new() -> Self {
        Self {
            outcomes: opentelemetry::global::meter("kn-core")
                .u64_counter("kn.web_push.enrollments")
                .with_description("Browser enrollment outcomes")
                .build(),
        }
    }
    fn record(&self, outcome: &'static str) {
        self.outcomes
            .add(1, &[opentelemetry::KeyValue::new("outcome", outcome)]);
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CurrentPolicy {
    denied_cidrs: Vec<String>,
    push_enabled: bool,
}

async fn current_policy(tx: &mut TenantTx<'_>) -> Result<CurrentPolicy, Error> {
    let policy: serde_json::Value = sqlx::query_scalar("SELECT web_push_provider_policy()")
        .fetch_one(tx.conn())
        .await?;
    serde_json::from_value(policy).map_err(|_| Error::Unavailable)
}

fn identity_json_api(headers: &HeaderMap) -> bool {
    let mut types = headers.get_all(header::CONTENT_TYPE).iter();
    let mut encodings = headers.get_all(header::CONTENT_ENCODING).iter();
    matches!((types.next(), types.next()), (Some(value), None) if value == "application/vnd.api+json")
        && match (encodings.next(), encodings.next()) {
            (None, None) => true,
            (Some(value), None) => value.to_str().is_ok_and(|value| value.eq_ignore_ascii_case("identity")),
            _ => false,
        }
}

/// The exact internal wire result. The public API maps this safe metadata to its normal
/// push-device resource; neither a revision, credential id nor subscription material is served.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceReceipt {
    /// Stable device id.
    pub id: Uuid,
    /// Current VAPID key version.
    pub key_version: String,
    /// The browser locale as sent.
    pub locale: String,
    /// Device creation time, epoch microseconds.
    pub created_us: i64,
    /// Fresh device update time, epoch microseconds.
    pub updated_us: i64,
    /// True for a new, previously unknown endpoint.
    pub created: bool,
}

struct Authorized {
    assertion: Assertion,
    commitment: Secret<[u8; 32]>,
    slug: String,
    body: proof::Body,
}

fn verify(state: &Authority, headers: &HeaderMap, body: &[u8]) -> Result<Authorized, Error> {
    if !kn_service::is_internal_caller(headers, &state.token) {
        return Err(Error::Unauthorized);
    }
    if !identity_json_api(headers) || body.len() as u64 > proof::MAX_PROOF_BODY_BYTES {
        return Err(Error::Invalid);
    }
    let (assertion, slug, commitment) =
        Verifier::verify_forwarded_web_enrollment(state.assertion_keys.clone(), headers)
            .map_err(|_| Error::Unauthorized)?;
    if !assertion
        .web_enrollment
        .as_ref()
        .is_some_and(|proof| proof.matches(body))
    {
        return Err(Error::Unauthorized);
    }
    let body = proof::parse_body(body).ok_or(Error::Invalid)?;
    if assertion.app.as_deref() != Some(body.app_id.as_str())
        || !web_push::app_id(&body.app_id)
        || !web_push::version(&body.key_version)
        || !proof::valid_locale(&body.locale)
        || !web_push::Subscription::valid_format(body.endpoint.expose(), body.p256dh.expose(), body.auth.expose())
    {
        return Err(Error::Invalid);
    }
    Ok(Authorized {
        assertion,
        commitment,
        slug,
        body,
    })
}

/// The ordinary internal token and exact original assertion/body are required independently.
/// Every failure has a static safe response; no input, commitment or nonce is echoed or logged.
pub async fn enroll(
    State(state): State<VaultState>,
    request_id: RequestId,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    enroll_request(
        &state.enrollment,
        request_id.as_str(),
        &headers,
        &bytes,
        &state.enrollment.egress,
        &state.enrollment.providers,
    )
    .await
}

async fn enroll_request(
    state: &Authority,
    request_id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
    egress: &kn_egress::Egress,
    providers: &Providers,
) -> Response {
    if !kn_service::is_internal_caller(headers, &state.token) {
        state.metrics.record("unauthorized");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let authorized = match verify(state, headers, bytes) {
        Ok(proof) => proof,
        Err(error) => {
            state.metrics.record(error.outcome());
            return error.response();
        }
    };
    let response = match enroll_proof(state, request_id, authorized, egress, providers).await {
        Ok(receipt) => {
            state.metrics.record("committed");
            (
                if receipt.created {
                    StatusCode::CREATED
                } else {
                    StatusCode::OK
                },
                axum::Json(receipt),
            )
                .into_response()
        }
        Err(error) => {
            state.metrics.record(error.outcome());
            error.response()
        }
    };
    let mut response = response;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    response
}

/// Synthetic-only test adapter to the identical request authority, including internal token,
/// signed bytes, database transaction and audit. Production has no caller-supplied origin policy.
#[cfg(test)]
pub(crate) async fn enroll_synthetic(
    state: &Authority,
    request_id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
    origins: &[&str],
    egress: &kn_egress::Egress,
) -> Response {
    enroll_request(
        state,
        request_id,
        headers,
        bytes,
        egress,
        &Providers::synthetic(origins),
    )
    .await
}

/// Same implementation is used for synthetic-origin tests. The production handler is the only
/// caller taking the process's own list; no request can supply a provider or resolver.
async fn enroll_proof(
    state: &Authority,
    request_id: &str,
    authorized: Authorized,
    egress: &kn_egress::Egress,
    providers: &Providers,
) -> Result<DeviceReceipt, Error> {
    let expires = authorized.assertion.expires_at.saturating_add(CLOCK_SKEW_SECS);
    let remaining = expires
        .saturating_sub(jiff::Timestamp::now().as_second())
        .saturating_add(1);
    let seconds = u64::try_from(remaining)
        .ok()
        .filter(|seconds| *seconds > 0)
        .ok_or(Error::Unauthorized)?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    tokio::time::timeout_at(
        deadline,
        enroll_before(state, request_id, authorized, egress, providers, deadline, expires),
    )
    .await
    .map_err(|_| Error::Unauthorized)?
}

async fn live_member(
    tx: &mut TenantTx<'_>,
    lock: &identity::MemberLock,
    user: Uuid,
    credential: &identity::Credential<'_>,
    slug: &str,
) -> Result<(), Error> {
    if identity::live_grant(tx, lock, credential).await?.is_none() {
        return Err(Error::Refused);
    }
    // Direct same-connection current principal read, under the metadata fence. No cached positive
    // authorization or platform admin bypass is accepted for this member permission.
    let principal = core_authz::principal::read_bound(tx, user, false, Bound::Assignment(credential.signed_assignment))
        .await?
        .ok_or(Error::Refused)?;
    if !principal.has_write("API_ACCESS")
        || !principal.assignment.as_ref().is_some_and(|a| {
            a.live() && a.org_node_id == credential.signed_node && a.id == credential.signed_assignment
        })
    {
        return Err(Error::Refused);
    }
    let routable: bool = sqlx::query_scalar("SELECT web_push_tenant_routable($1)")
        .bind(slug)
        .fetch_one(tx.conn())
        .await?;
    if !routable {
        return Err(Error::Refused);
    }
    Ok(())
}

async fn enroll_before(
    state: &Authority,
    request_id: &str,
    authorized: Authorized,
    egress: &kn_egress::Egress,
    providers: &Providers,
    deadline: Instant,
    expires: i64,
) -> Result<DeviceReceipt, Error> {
    let Authorized {
        assertion,
        commitment,
        slug,
        body,
    } = authorized;
    let tenant_id = TenantId::from_uuid(assertion.tenant).map_err(|_| Error::Unauthorized)?;
    let tenant = state
        .tenants
        .get(tenant_id)
        .filter(|tenant| tenant.slug == slug && tenant.is_routable())
        .ok_or(Error::Refused)?;
    let tenant_scope = tenant.scope();
    let user = assertion.subject.ok_or(Error::Unauthorized)?;
    let binding = assertion.binding.ok_or(Error::Unauthorized)?;
    let signed_app = assertion.app.as_deref().ok_or(Error::Unauthorized)?;
    let Some(Credential::AccessToken { expires_at, jti }) = assertion.credential.as_ref() else {
        return Err(Error::Unauthorized);
    };
    let credential = identity::Credential {
        tenant_slug: &slug,
        client_id: signed_app,
        access_jti: Uuid::parse_str(jti).map_err(|_| Error::Unauthorized)?,
        access_expiry_seconds: *expires_at,
        signed_node: binding.node,
        signed_assignment: binding.assignment,
    };
    let proof = assertion.web_enrollment.as_ref().ok_or(Error::Unauthorized)?;
    let node = NodeBinding::assigned(binding.node, binding.assignment).with_user(user);

    let mut observation = state.db.begin_tenant(&tenant_scope, node).await?;
    let policy = current_policy(&mut observation).await?;
    observation.commit().await?;
    if !policy.push_enabled {
        return Err(Error::Disabled);
    }
    let provider = providers.policy(&policy.denied_cidrs).map_err(|_| Error::Unavailable)?;
    let subscription = provider
        .enrollment(
            egress,
            body.endpoint.expose().clone(),
            body.p256dh.expose().clone(),
            body.auth.expose().clone(),
        )
        .await
        .map_err(|error| match error {
            web_push::provider::Error::Unsupported => Error::Unsupported,
            // The subscription's format was checked in `verify`: what is left is a listed service
            // whose name resolves to an address the platform refuses, which is no fault of the
            // browser's registration.
            web_push::provider::Error::Destination | web_push::provider::Error::Unavailable => Error::Unavailable,
        })?;

    // A provisional durable check gates the DEK warm-up only; the final authoritative read
    // starts from a fresh transaction and repeats all checks. No provider call is made under locks.
    let mut warm = state.db.begin_tenant(&tenant_scope, node).await?;
    let warm_lock = identity::lock(&mut warm, user, deadline).await?;
    live_member(&mut warm, &warm_lock, user, &credential, &slug).await?;
    let deks = super::web_push::candidate_deks(&mut warm, signed_app).await?;
    warm.commit().await?;
    if deks.is_empty() {
        return Err(Error::Refused);
    }
    let owner = Owner::Tenant(assertion.tenant);
    for dek in deks {
        state
            .keys
            .ensure_open(owner, dek)
            .await
            .map_err(|_| Error::Unavailable)?;
    }
    state
        .keys
        .ensure_seal(owner, PURPOSE_VAULT)
        .await
        .map_err(|_| Error::Unavailable)?;

    let mut tx = state.db.begin_tenant(&tenant_scope, node).await?;
    let member = identity::lock(&mut tx, user, deadline).await?;
    live_member(&mut tx, &member, user, &credential, &slug).await?;
    // The global setting fence is held through commit; a policy change during DNS/warm-up
    // causes refusal and requires a fresh externally authenticated request.
    if current_policy(&mut tx).await? != policy {
        return Err(Error::Refused);
    }
    reserve(&mut tx, proof.nonce(), commitment.expose(), expires).await?;
    let registered = web_push_store::register_cached(
        &mut tx,
        &state.keys,
        web_push_store::Registration {
            member: user,
            caller_app: signed_app,
            app_id: &body.app_id,
            key_version: &body.key_version,
            subscription: &subscription,
            locale: &body.locale,
        },
    )
    .await?;
    // Registry has held current app and exact key rows, member-cap and endpoint locks. It sealed
    // from cache only, and returns the credential identity selected under those same row locks.
    let mut owner = Tx::Tenant(&mut tx);
    super::store::mark_used(&mut owner, registered.credential_id).await?;
    let current = web_push_store::list(&mut tx, user, signed_app)
        .await?
        .into_iter()
        .find(|device| device.id == registered.id)
        .ok_or(Error::Unavailable)?;
    let changed = sqlx::query("UPDATE notify.web_push_enrollment_receipt SET device_id=$3 WHERE tenant_id=$1 AND nonce=$2 AND device_id IS NULL")
        .bind(assertion.tenant).bind(proof.nonce().as_slice()).bind(registered.id).execute(tx.conn()).await?.rows_affected();
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    let result = if registered.created {
        "created"
    } else if registered.moved {
        "moved"
    } else {
        "updated"
    };
    let details = kn_audit::details::VaultCredentialWebEnrolled {
        app_id: signed_app.to_owned(),
        key_version: body.key_version.clone(),
        device_id: registered.id,
        result: result.to_owned(),
    };
    let event = kn_audit::AuditEvent::builder(EVENT_TYPE)
        .actor(
            kn_audit::Actor::user(user)
                .with_kind(kn_audit::ActorKind::App)
                .at(binding.node, Some(binding.assignment)),
        )
        .user(Some(user))
        .target(Some(kn_audit::Target::new(
            "credential",
            registered.credential_id.to_string(),
            None,
        )))
        .correlation(Some(request_id.to_owned()))
        .client(Some(kn_audit::Client::new(assertion.client_ip, None)))
        .details(&details);
    let audit = super::config_git::enqueue(&state.emitter, &mut tx, event)
        .await
        .map_err(|_| Error::Unavailable)?;
    // Recheck the actual credential/tenant/member and assertion clock after every lock wait,
    // including protected audit enqueue. Any failure rolls back nonce, revision and audit alike.
    live_member(&mut tx, &member, user, &credential, &slug).await?;
    let current_assertion: bool =
        sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint <= $1")
            .bind(expires)
            .fetch_one(tx.conn())
            .await?;
    if !current_assertion {
        return Err(Error::Unauthorized);
    }
    state
        .emitter
        .outbox()
        .commit(tx, vec![audit])
        .await
        .map_err(|_| Error::Unavailable)?;
    Ok(DeviceReceipt {
        id: current.id,
        key_version: current.key_version,
        locale: current.locale,
        created_us: current.created_us,
        updated_us: current.updated_us,
        created: registered.created,
    })
}

/// Deletes one batch of receipts past their retention; answers how many.
async fn cleanup(tx: &mut TenantTx<'_>) -> Result<u64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let deleted = sqlx::query("DELETE FROM notify.web_push_enrollment_receipt r USING (SELECT nonce FROM notify.web_push_enrollment_receipt WHERE tenant_id=$1 AND retain_until < clock_timestamp() ORDER BY retain_until,nonce LIMIT $2 FOR UPDATE SKIP LOCKED) expired WHERE r.tenant_id=$1 AND r.nonce=expired.nonce")
        .bind(tenant).bind(CLEANUP_BATCH).execute(tx.conn()).await?.rows_affected();
    Ok(deleted)
}

async fn reserve(tx: &mut TenantTx<'_>, nonce: &[u8; 16], commitment: &[u8; 32], expires: i64) -> Result<(), Error> {
    let tenant = tx.tenant().as_uuid();
    // Capacity, pruning and insert share a per-tenant fence. The uniqueness constraint remains
    // authoritative even for a concurrent request or alternate signature with the same nonce.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,7313))")
        .bind(tenant.to_string())
        .execute(tx.conn())
        .await?;
    cleanup(tx).await?;
    let live: bool = sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint <= $1")
        .bind(expires)
        .fetch_one(tx.conn())
        .await?;
    if !live {
        return Err(Error::Unauthorized);
    }
    let replay: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM notify.web_push_enrollment_receipt WHERE tenant_id=$1 AND nonce=$2)",
    )
    .bind(tenant)
    .bind(nonce.as_slice())
    .fetch_one(tx.conn())
    .await?;
    if replay {
        return Err(Error::Replay);
    }
    // The sweep runs every minute and drains each tenant, so this much lag means it does not run.
    let lagged: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM notify.web_push_enrollment_receipt WHERE tenant_id=$1 AND retain_until < clock_timestamp()-interval '10 minutes')")
        .bind(tenant).fetch_one(tx.conn()).await?;
    if lagged {
        return Err(Error::Unavailable);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notify.web_push_enrollment_receipt WHERE tenant_id=$1")
        .bind(tenant)
        .fetch_one(tx.conn())
        .await?;
    if count >= RECEIPT_CAP {
        return Err(Error::Unavailable);
    }
    let inserted = sqlx::query("INSERT INTO notify.web_push_enrollment_receipt(tenant_id,nonce,assertion_commitment,expires_at,retain_until) VALUES ($1,$2,$3,to_timestamp($4),to_timestamp($4)+interval '5 minutes') ON CONFLICT (tenant_id,nonce) DO NOTHING")
        .bind(tenant).bind(nonce.as_slice()).bind(commitment.as_slice()).bind(expires as f64).execute(tx.conn()).await?.rows_affected();
    if inserted != 1 {
        return Err(Error::Replay);
    }
    Ok(())
}

/// Inspect and prune a bounded batch in each tenant's own transaction. No cross-tenant receipt
/// fields are collected and there are no network calls. Capacity refusal remains independent.
pub(crate) async fn cleanup_receipts(
    db: kn_db::Db,
    tenants: core_tenancy::TenantRegistry,
    cancel: tokio_util::sync::CancellationToken,
) {
    let meter = opentelemetry::global::meter("kn-core");
    let receipt_count = meter
        .u64_gauge("kn.web_push.enrollment.receipts")
        .with_description("Aggregate retained browser enrollment receipts")
        .build();
    let cleanup_lag = meter
        .u64_gauge("kn.web_push.enrollment.cleanup_lag_seconds")
        .with_description("Maximum expired receipt cleanup lag in seconds")
        .build();
    loop {
        let scopes: Vec<_> = tenants.snapshot().iter().map(|tenant| tenant.scope()).collect();
        let mut total = 0_u64;
        let mut lag = 0_u64;
        let mut unavailable = 0_u64;
        for scope in scopes {
            if cancel.is_cancelled() {
                return;
            }
            let run = async {
                let mut tx = db
                    .begin_tenant(&scope, NodeBinding::root("kn-core:vault/web-enrollment-cleanup"))
                    .await?;
                let exists: bool =
                    sqlx::query_scalar("SELECT to_regclass('notify.web_push_enrollment_receipt') IS NOT NULL")
                        .fetch_one(tx.conn())
                        .await?;
                if !exists {
                    tx.commit().await?;
                    return Ok::<_, kn_service::BoxError>((0_i64, 0_i64));
                }
                // A burst of enrollments expires together: drain it, one short transaction a batch.
                while cleanup(&mut tx).await? == CLEANUP_BATCH as u64 {
                    tx.commit().await?;
                    tx = db
                        .begin_tenant(&scope, NodeBinding::root("kn-core:vault/web-enrollment-cleanup"))
                        .await?;
                }
                let values: (i64,i64) = sqlx::query_as("SELECT count(*),coalesce(greatest(0,floor(extract(epoch FROM clock_timestamp()-min(retain_until))))::bigint,0) FROM notify.web_push_enrollment_receipt WHERE tenant_id=$1")
                    .bind(scope.id().as_uuid()).fetch_one(tx.conn()).await?;
                tx.commit().await?;
                Ok(values)
            };
            match tokio::time::timeout(Duration::from_secs(5), run).await {
                Ok(Ok((count, oldest))) => {
                    total = total.saturating_add(u64::try_from(count).unwrap_or(0));
                    lag = lag.max(u64::try_from(oldest).unwrap_or(0));
                }
                _ => unavailable += 1,
            }
        }
        if unavailable == 0 {
            receipt_count.record(total, &[]);
            cleanup_lag.record(lag, &[]);
        } else {
            tracing::warn!(
                unavailable_tenants = unavailable,
                "browser enrollment receipt cleanup unavailable"
            );
        }
        tokio::select! { () = cancel.cancelled() => return, () = tokio::time::sleep(Duration::from_secs(60)) => {} }
    }
}
