//! Self-signup's internal routes (kn-dev spec p5/11 → Self-signup). **Security path** (CODEOWNERS;
//! kn-dev CLAUDE.md rule 10). Contract: kn-protocol `openapi/internal/core.yaml` and
//! `schemas/internal/portal-signup.v1.schema.json`.
//!
//! - `POST /internal/tenants/{tenantId}/portal-signups`: creates a signup user (`PORTAL`,
//!   `PENDING_ACTIVATION`, `signupPendingUntil` set), or resets the signup user that has the email to
//!   this request. `201` or `200` with `{userId, subjectGeneration}`.
//! - `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation`: the redeemed link's
//!   user becomes `ACTIVE` and verified. `200` with `{subjectGeneration, activated}`; a replay of a
//!   completed activation is `activated: false` and writes nothing.
//! - `POST /internal/tenants/{tenantId}/portal-signups/expired`: anonymizes up to
//!   `identity.portal-signup.cleanup-batch` expired signups, oldest first. `200` with
//!   `{anonymized, more}`.
//!
//! The caller is kn-identity alone, as p5/03's email-verification stamp: `KN_INTERNAL_TOKEN` opens
//! the routes and names no one (`401`, no body), and the request carries a `Kn-System-Call` whose
//! `sub` is `kn-identity` (`403`, no body, otherwise; `503` while kn-identity's keys cannot be read)
//! and whose `tenant_id` is the path's (`403`). Then the path and the body (`400
//! INVALID_PAYLOAD`), and the tenant is `ACTIVE` (`404 TENANT_NOT_FOUND`).
//!
//! Each route runs in one `TenantTx` of the tenant: the metadata fence of a `users` write first,
//! then the tenant's signup lock (so a signup, an activation and a cleanup of one tenant run one at
//! a time), then the reads and the writes. Every write is the `users` pipeline as
//! [`PlatformWriter::PORTAL_SIGNUP`]: validation, the record-change event (`users` keeps no record
//! history), the users' audit entries, and the quota stage for a seat. Core writes no audit entry of its own here:
//! kn-identity records `portal-signup.completed`. No email or name is logged.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_identity_data::connected_apps::{DEFAULT_SIGNUP_PROFILE, signup_profile_eligible};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request, WriteError};
use kn_db::{TenantId, TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use kn_service::is_internal_caller;
use opentelemetry::metrics::Counter;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{InternalCalls, SystemCallFailure, TENANT_NOT_FOUND};

/// The signup route.
pub const SIGNUPS_PATH: &str = "/internal/tenants/{tenantId}/portal-signups";
/// The activation route.
pub const ACTIVATION_PATH: &str = "/internal/tenants/{tenantId}/portal-signups/{userId}/activation";
/// The cleanup route.
pub const EXPIRED_PATH: &str = "/internal/tenants/{tenantId}/portal-signups/expired";

/// The one system module that may call them.
pub const CALLER: &str = "kn-identity";

/// `409`: the app is unknown, inactive or without `selfSignup`, or its profile is not eligible.
pub const PORTAL_SIGNUP_OFF: &str = "PORTAL_SIGNUP_OFF";
/// `409`: a user that is not a signup user has the email.
pub const PORTAL_SIGNUP_EMAIL_TAKEN: &str = "PORTAL_SIGNUP_EMAIL_TAKEN";
/// `409`: the user is not a pending signup with the body's email and generation.
pub const PORTAL_SIGNUP_NOT_PENDING: &str = "PORTAL_SIGNUP_NOT_PENDING";
/// `409`: the tenant holds `identity.portal-signup.max-pending` unexpired signups or more.
pub const PORTAL_SIGNUP_PENDING_LIMIT: &str = "PORTAL_SIGNUP_PENDING_LIMIT";
/// `400`: the path or the body is malformed.
pub const INVALID_PAYLOAD: &str = "INVALID_PAYLOAD";

/// The largest body the routes read.
pub const MAX_BODY_BYTES: usize = 4 * 1024;
/// How far ahead a signup's `expiresAt` may be: 24 hours.
pub const MAX_EXPIRES_AHEAD_SECONDS: i64 = 24 * 60 * 60;
/// How many expired signups a signup anonymizes first (step 2).
pub const ANONYMIZE_FIRST: i64 = 100;

/// The tenant's cap on unexpired signups (at most the portal quota).
pub const MAX_PENDING: &str = "identity.portal-signup.max-pending";
/// Its default.
pub const DEFAULT_MAX_PENDING: u64 = 200;
/// The absolute lifetime of a signup user, from its `createdAt`, in seconds.
pub const MAX_PENDING_SECONDS: &str = "identity.portal-signup.max-pending-seconds";
/// Its default.
pub const DEFAULT_MAX_PENDING_SECONDS: u64 = 86_400;
/// How many expired signups one cleanup call anonymizes.
pub const CLEANUP_BATCH: &str = "identity.portal-signup.cleanup-batch";
/// Its default.
pub const DEFAULT_CLEANUP_BATCH: u64 = 500;
/// The portal seat quota (spec p2/06).
pub const PORTAL_QUOTA: &str = "quota.max-portal-users";

const PORTAL_SIGNUP: PlatformWriter = PlatformWriter::PORTAL_SIGNUP;

/// `core_portal_signup_profile_refused_total`: a signup refused because the app's profile is no
/// longer eligible (review finding 3); no tenant label.
fn profile_refused() -> Counter<u64> {
    opentelemetry::global::meter("kn-core")
        .u64_counter("core_portal_signup_profile_refused_total")
        .with_description(
            "Portal signups refused because the app's signup profile is no longer eligible (kn-dev spec p5/11).",
        )
        .build()
}

/// The signup's body (`portal-signup.v1`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SignupBody {
    client_id: String,
    email: String,
    #[serde(default)]
    first_name: Option<String>,
    #[serde(default)]
    last_name: Option<String>,
    expires_at: String,
}

/// The activation's body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ActivationBody {
    email: String,
    client_id: String,
    subject_generation: String,
}

/// The cleanup's body: `{}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpiredBody {}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, INVALID_PAYLOAD, detail, pointer)
}

fn conflict(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

fn plain(status: StatusCode, body: Value) -> Response {
    let mut response = (status, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The caller rule, the path's tenant and its body size, in order; the tenant's scope.
async fn admit(
    state: &InternalCalls,
    headers: &HeaderMap,
    tenant: &str,
    body: &Bytes,
) -> Result<TenantScope, Box<Response>> {
    if !is_internal_caller(headers, &state.token) {
        return Err(Box::new(StatusCode::UNAUTHORIZED.into_response()));
    }
    let verified = match state.system_call(headers, body).await {
        Ok(verified) => verified,
        Err(SystemCallFailure::Refused) => return Err(Box::new(StatusCode::FORBIDDEN.into_response())),
        Err(SystemCallFailure::Unavailable) => return Err(Box::new(StatusCode::SERVICE_UNAVAILABLE.into_response())),
    };
    if verified.sub != CALLER {
        tracing::info!(target: "security", caller = %verified.sub, "a portal signup call came from another module");
        return Err(Box::new(StatusCode::FORBIDDEN.into_response()));
    }
    let Ok(tenant) = Uuid::parse_str(tenant) else {
        return Err(Box::new(invalid("tenantId is not a UUID", "").into_response()));
    };
    if tenant.to_string() != verified.tenant_id {
        tracing::info!(target: "security", "a portal signup call named another tenant than its system call");
        return Err(Box::new(StatusCode::FORBIDDEN.into_response()));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(Box::new(invalid("The body is too large", "").into_response()));
    }
    let found = TenantId::from_uuid(tenant)
        .ok()
        .and_then(|id| state.tenants.get(id))
        .filter(|tenant| tenant.is_routable());
    let Some(found) = found else {
        return Err(Box::new(
            ApiError::new(StatusCode::NOT_FOUND, TENANT_NOT_FOUND, "The tenant is not active").into_response(),
        ));
    };
    // Checked: the token, kn-identity's verified system call and an ACTIVE tenant (kn-dev spec
    // p5/17 C5).
    kn_telemetry::tenant::record(&tracing::Span::current(), found.id.as_uuid());
    Ok(found.scope())
}

fn email_of(raw: &str, pointer: &str) -> Result<String, ApiError> {
    let email = raw.trim().to_lowercase();
    if !(3..=320).contains(&email.chars().count()) {
        return Err(invalid("The email is 3 to 320 characters", pointer));
    }
    Ok(email)
}

fn name_of(raw: Option<&str>, pointer: &str) -> Result<Value, ApiError> {
    match raw.map(str::trim).filter(|name| !name.is_empty()) {
        None => Ok(Value::Null),
        Some(name) if name.chars().count() <= 100 => Ok(Value::String(name.to_owned())),
        Some(_) => Err(invalid("A name is at most 100 characters", pointer)),
    }
}

fn users(pipeline: &Pipeline) -> Result<&core_model::Collection, ApiError> {
    pipeline
        .registry()
        .get(core_model::kernel::USERS)
        .ok_or_else(|| ApiError::internal(&"users is not in the registry"))
}

fn record_id(record: &Record) -> Result<Uuid, ApiError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| ApiError::internal(&"a stored record has no id"))
}

/// A pipeline refusal: an email another row took meanwhile is `PORTAL_SIGNUP_EMAIL_TAKEN`; the
/// quota stage's `QUOTA_EXCEEDED` and every other refusal pass as they are.
fn refused(error: WriteError) -> ApiError {
    if let WriteError::Validation(errors) | WriteError::Rule(errors) = &error
        && errors
            .iter()
            .any(|e| e.field.as_deref() == Some("email") && e.code() == "unique")
    {
        return conflict(PORTAL_SIGNUP_EMAIL_TAKEN, "A user has this email");
    }
    ApiError::from(error)
}

/// One `TenantTx` of `scope` with the `users` write fence and the tenant's signup lock held.
async fn begin<'a>(state: &'a InternalCalls, scope: &TenantScope) -> Result<TenantTx<'a>, ApiError> {
    let pipeline = state.records.pipeline();
    let mut tx = state
        .records
        .db()
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:internal/portal_signups"))
        .await
        .map_err(|e| ApiError::busy(&e))?;
    Tx::Tenant(&mut tx).security_fence(users(pipeline)?).await?;
    let lock = format!("portal-signup:{}", scope.id().as_uuid());
    store::advisory_lock(&mut Tx::Tenant(&mut tx), &lock).await?;
    Ok(tx)
}

/// Commits `tx` with `pending`, or rolls it back when nothing was written.
async fn finish(pipeline: &Pipeline, tx: TenantTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), ApiError> {
    if pending.is_empty() {
        tx.rollback().await.map_err(|e| ApiError::internal(&e))?;
        return Ok(());
    }
    pipeline
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    Ok(())
}

/// The user's subject generation after this transaction's writes (spec p2/17's tuple).
async fn generation(tx: &mut TenantTx<'_>, user: Uuid) -> Result<String, ApiError> {
    Ok(core_identity_data::security::target(tx, user)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| ApiError::internal(&"the signup user has no generation"))?
        .subject_generation)
}

/// The signup profile of the active `selfSignup` app `client_id`, by name, or `None`.
async fn signup_app(tx: &mut TenantTx<'_>, client_id: &str) -> Result<Option<String>, ApiError> {
    let tenant = tx.tenant().as_uuid();
    let found: Option<Option<String>> = sqlx::query_scalar(
        "SELECT signup_profile FROM connected_app WHERE tenant_id = $1 AND client_id = $2 AND active AND self_signup",
    )
    .bind(tenant)
    .bind(client_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(found.map(|name| name.unwrap_or_else(|| DEFAULT_SIGNUP_PROFILE.to_owned())))
}

fn signup_off() -> ApiError {
    conflict(PORTAL_SIGNUP_OFF, "The app does not take self-signups")
}

/// Up to `limit` expired signups of the tenant, oldest first, anonymized: status `ANONYMIZED`,
/// the email and names erased, `signupPendingUntil` cleared. How many, and whether more are left.
async fn anonymize_expired(
    pipeline: &Pipeline,
    tx: &mut TenantTx<'_>,
    limit: i64,
    pending: &mut Vec<PendingReceipt>,
) -> Result<(i64, bool), ApiError> {
    let tenant = tx.tenant().as_uuid();
    let expired: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform_user WHERE tenant_id = $1 AND user_type = 'PORTAL' \
         AND status = 'PENDING_ACTIVATION' AND signup_pending_until <= now() \
         ORDER BY signup_pending_until, id LIMIT $2",
    )
    .bind(tenant)
    .bind(limit.saturating_add(1))
    .fetch_all(tx.conn())
    .await?;
    let more = i64::try_from(expired.len()).unwrap_or(i64::MAX) > limit;
    let users = users(pipeline)?;
    let request = Request::platform(PORTAL_SIGNUP, None, None);
    let mut done = 0;
    for user in expired.into_iter().take(usize::try_from(limit).unwrap_or(0)) {
        let mut changes = Record::new();
        changes.insert("status".into(), json!("ANONYMIZED"));
        for field in ["email", "firstName", "lastName", "signupPendingUntil"] {
            changes.insert(field.into(), Value::Null);
        }
        let written = pipeline
            .update(&mut Tx::Tenant(tx), &request, users, user, changes)
            .await
            .map_err(refused)?;
        pending.extend(written.pending);
        done += 1;
    }
    Ok((done, more))
}

/// The stored user a signup or an activation reads, locked.
struct Stored {
    id: Uuid,
    user_type: String,
    status: String,
    email: Option<String>,
    pending: bool,
    unexpired: bool,
    verified: bool,
}

type StoredRow = (Uuid, String, String, Option<String>, bool, bool, bool);

macro_rules! stored {
    ($where:literal) => {
        concat!(
            "SELECT id, user_type, status, email, signup_pending_until IS NOT NULL, \
             coalesce(signup_pending_until > now(), false), email_verified_at IS NOT NULL FROM platform_user ",
            $where
        )
    };
}

fn stored((id, user_type, status, email, pending, unexpired, verified): StoredRow) -> Stored {
    Stored {
        id,
        user_type,
        status,
        email,
        pending,
        unexpired,
        verified,
    }
}

impl Stored {
    /// A signup user: `PORTAL`, `PENDING_ACTIVATION`, `signupPendingUntil` set.
    fn is_signup(&self) -> bool {
        self.user_type == "PORTAL" && self.status == "PENDING_ACTIVATION" && self.pending
    }
}

/// `POST /internal/tenants/{tenantId}/portal-signups`.
pub(crate) async fn signup(
    State(state): State<InternalCalls>,
    headers: HeaderMap,
    Path(tenant): Path<String>,
    body: Bytes,
) -> Response {
    let scope = match admit(&state, &headers, &tenant, &body).await {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    let Ok(request) = serde_json::from_slice::<SignupBody>(&body) else {
        return invalid("The body is {clientId, email, firstName?, lastName?, expiresAt}", "").into_response();
    };
    match run_signup(&state, &scope, &request).await {
        Ok((status, user, subject_generation)) => plain(
            status,
            json!({ "userId": user, "subjectGeneration": subject_generation }),
        ),
        Err(error) => error.into_response(),
    }
}

async fn run_signup(
    state: &InternalCalls,
    scope: &TenantScope,
    request: &SignupBody,
) -> Result<(StatusCode, Uuid, String), ApiError> {
    let email = email_of(&request.email, "/email")?;
    let first = name_of(request.first_name.as_deref(), "/firstName")?;
    let last = name_of(request.last_name.as_deref(), "/lastName")?;
    let expires: jiff::Timestamp = request
        .expires_at
        .parse()
        .map_err(|_| invalid("expiresAt is not a date-time", "/expiresAt"))?;
    let now = jiff::Timestamp::now();
    let latest = now
        .checked_add(jiff::SignedDuration::from_secs(MAX_EXPIRES_AHEAD_SECONDS))
        .map_err(|e| ApiError::internal(&e))?;
    if expires <= now || expires > latest {
        return Err(invalid("expiresAt is within 24 hours from now", "/expiresAt"));
    }
    let view = state
        .settings
        .tenant(scope.id())
        .await
        .map_err(|e| ApiError::busy(&e))?;
    let pipeline = state.records.pipeline();
    let mut tx = begin(state, scope).await?;

    // (1) The app takes signups, and its profile is still eligible.
    let Some(profile_name) = signup_app(&mut tx, &request.client_id).await? else {
        return Err(signup_off());
    };
    let Some(profile) = signup_profile_eligible(&mut Tx::Tenant(&mut tx), &profile_name).await? else {
        tracing::warn!(target: "security", "a portal signup app's profile is no longer eligible");
        profile_refused().add(1, &[]);
        return Err(signup_off());
    };

    // (2) Expired signups go first.
    let mut pending = Vec::new();
    anonymize_expired(pipeline, &mut tx, ANONYMIZE_FIRST, &mut pending).await?;

    let users = users(pipeline)?;
    let write = Request::platform(PORTAL_SIGNUP, None, None);
    let tenant = tx.tenant();
    let found: Option<StoredRow> = sqlx::query_as(stored!("WHERE tenant_id = $1 AND lower(email) = $2 FOR UPDATE"))
        .bind(tenant.as_uuid())
        .bind(&email)
        .fetch_optional(tx.conn())
        .await?;
    let (status, user) = match found.map(stored) {
        // (3) A signup user is reset to this request, never past its lifetime bound.
        Some(user) if user.is_signup() => {
            if core_authz::principal::grant_held(state.records.db(), tenant, user.id)
                .await
                .map_err(|e| ApiError::busy(&e))?
            {
                return Err(conflict(PORTAL_SIGNUP_EMAIL_TAKEN, "A user has this email"));
            }
            let lifetime = view.u64_or(MAX_PENDING_SECONDS, DEFAULT_MAX_PENDING_SECONDS);
            let until: String = sqlx::query_scalar(
                "SELECT to_char(least($3::timestamptz, created_at + make_interval(secs => $4)) AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') FROM platform_user WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant.as_uuid())
            .bind(user.id)
            .bind(expires.to_string())
            .bind(f64::from(u32::try_from(lifetime).unwrap_or(u32::MAX)))
            .fetch_one(tx.conn())
            .await?;
            let mut changes = Record::new();
            changes.insert("signupPendingUntil".into(), json!(until));
            changes.insert("firstName".into(), first);
            changes.insert("lastName".into(), last);
            changes.insert("profileId".into(), json!(profile));
            let written = pipeline
                .update(&mut Tx::Tenant(&mut tx), &write, users, user.id, changes)
                .await
                .map_err(refused)?;
            pending.extend(written.pending);
            (StatusCode::OK, user.id)
        }
        Some(_) => return Err(conflict(PORTAL_SIGNUP_EMAIL_TAKEN, "A user has this email")),
        // (4) A new signup user, within the pending cap and the seat quota.
        None => {
            let unexpired: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND user_type = 'PORTAL' \
                 AND status = 'PENDING_ACTIVATION' AND signup_pending_until > now()",
            )
            .bind(tenant.as_uuid())
            .fetch_one(tx.conn())
            .await?;
            let mut cap = i64::try_from(view.u64_or(MAX_PENDING, DEFAULT_MAX_PENDING)).unwrap_or(i64::MAX);
            if let Some(seats) = view.get_or::<Option<i64>>(PORTAL_QUOTA, None) {
                cap = cap.min(seats);
            }
            if unexpired >= cap {
                return Err(conflict(
                    PORTAL_SIGNUP_PENDING_LIMIT,
                    "The tenant has too many pending signups",
                ));
            }
            let mut record = Record::new();
            record.insert("email".into(), json!(email));
            record.insert("userType".into(), json!("PORTAL"));
            record.insert("status".into(), json!("PENDING_ACTIVATION"));
            record.insert("profileId".into(), json!(profile));
            record.insert("signupPendingUntil".into(), json!(expires.to_string()));
            for (field, value) in [("firstName", first), ("lastName", last)] {
                if !value.is_null() {
                    record.insert(field.into(), value);
                }
            }
            let written = pipeline
                .create(&mut Tx::Tenant(&mut tx), &write, users, record)
                .await
                .map_err(refused)?;
            let user = record_id(&written.record)?;
            pending.extend(written.pending);
            (StatusCode::CREATED, user)
        }
    };

    // (5) The answer's generation is the one after the write.
    let subject_generation = generation(&mut tx, user).await?;
    finish(pipeline, tx, pending).await?;
    Ok((status, user, subject_generation))
}

/// `POST /internal/tenants/{tenantId}/portal-signups/{userId}/activation`.
pub(crate) async fn activation(
    State(state): State<InternalCalls>,
    headers: HeaderMap,
    Path((tenant, user)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    let scope = match admit(&state, &headers, &tenant, &body).await {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    let Ok(user) = Uuid::parse_str(&user) else {
        return invalid("userId is not a UUID", "").into_response();
    };
    let Ok(request) = serde_json::from_slice::<ActivationBody>(&body) else {
        return invalid("The body is {email, clientId, subjectGeneration}", "").into_response();
    };
    match run_activation(&state, &scope, user, &request).await {
        Ok((subject_generation, activated)) => plain(
            StatusCode::OK,
            json!({ "subjectGeneration": subject_generation, "activated": activated }),
        ),
        Err(error) => error.into_response(),
    }
}

/// Whether the user's last status change is this route's activation: `users` keeps no history,
/// so the proof is the row. The activation stamps `emailVerifiedAt` with the transaction's clock,
/// the clock the status trigger stamps `status_changed_at` with (migration `0005`), so the two are
/// equal only after a write that verified the email and changed the status at once; a later status
/// change moves `status_changed_at` and an email change clears `email_verified_at` (`0101`).
const ACTIVATED_LAST: &str = "SELECT email_verified_at = status_changed_at FROM platform_user \
     WHERE tenant_id = $1 AND id = $2";

/// The transaction's clock as an RFC 3339 UTC timestamp with microseconds.
const TRANSACTION_NOW: &str = "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')";

async fn run_activation(
    state: &InternalCalls,
    scope: &TenantScope,
    user: Uuid,
    request: &ActivationBody,
) -> Result<(String, bool), ApiError> {
    let email = email_of(&request.email, "/email")?;
    let pipeline = state.records.pipeline();
    let mut tx = begin(state, scope).await?;
    if signup_app(&mut tx, &request.client_id).await?.is_none() {
        return Err(signup_off());
    }
    let tenant = tx.tenant();
    let found: Option<StoredRow> = sqlx::query_as(stored!("WHERE tenant_id = $1 AND id = $2 FOR UPDATE"))
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    let Some(found) = found.map(stored).filter(|u| u.status != "ANONYMIZED") else {
        return Err(ApiError::not_found("User not found"));
    };
    let not_pending = || conflict(PORTAL_SIGNUP_NOT_PENDING, "The user is not a pending signup");
    let same_email = found.email.as_deref() == Some(email.as_str());
    if found.is_signup() {
        let current = generation(&mut tx, user).await?;
        if !same_email || !found.unexpired || current != request.subject_generation {
            return Err(not_pending());
        }
        if core_authz::principal::grant_held(state.records.db(), tenant, user)
            .await
            .map_err(|e| ApiError::busy(&e))?
        {
            return Err(not_pending());
        }
        let mut changes = Record::new();
        changes.insert("status".into(), json!("ACTIVE"));
        let now: String = sqlx::query_scalar(TRANSACTION_NOW).fetch_one(tx.conn()).await?;
        changes.insert("emailVerifiedAt".into(), json!(now));
        changes.insert("signupPendingUntil".into(), Value::Null);
        let written = pipeline
            .update(
                &mut Tx::Tenant(&mut tx),
                &Request::platform(PORTAL_SIGNUP, None, None),
                users(pipeline)?,
                user,
                changes,
            )
            .await
            .map_err(refused)?;
        let subject_generation = generation(&mut tx, user).await?;
        finish(pipeline, tx, written.pending).await?;
        return Ok((subject_generation, true));
    }
    // A replay after a crash between activation and redemption: nothing is written.
    if found.user_type == "PORTAL" && found.status == "ACTIVE" && same_email && found.verified && !found.pending {
        let last: Option<bool> = sqlx::query_scalar(ACTIVATED_LAST)
            .bind(tenant.as_uuid())
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
        if last == Some(true) {
            let subject_generation = generation(&mut tx, user).await?;
            finish(pipeline, tx, Vec::new()).await?;
            return Ok((subject_generation, false));
        }
    }
    Err(not_pending())
}

/// `POST /internal/tenants/{tenantId}/portal-signups/expired`.
pub(crate) async fn expired(
    State(state): State<InternalCalls>,
    headers: HeaderMap,
    Path(tenant): Path<String>,
    body: Bytes,
) -> Response {
    let scope = match admit(&state, &headers, &tenant, &body).await {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    if serde_json::from_slice::<ExpiredBody>(&body).is_err() {
        return invalid("The body is {}", "").into_response();
    }
    match run_expired(&state, &scope).await {
        Ok((anonymized, more)) => plain(StatusCode::OK, json!({ "anonymized": anonymized, "more": more })),
        Err(error) => error.into_response(),
    }
}

async fn run_expired(state: &InternalCalls, scope: &TenantScope) -> Result<(i64, bool), ApiError> {
    let batch = state
        .settings
        .platform()
        .u64_or(CLEANUP_BATCH, DEFAULT_CLEANUP_BATCH)
        .clamp(1, 10_000);
    let pipeline = state.records.pipeline();
    let mut tx = begin(state, scope).await?;
    let mut pending = Vec::new();
    let limit = i64::try_from(batch).unwrap_or(10_000);
    let (anonymized, more) = anonymize_expired(pipeline, &mut tx, limit, &mut pending).await?;
    finish(pipeline, tx, pending).await?;
    Ok((anonymized, more))
}
