//! Module signing keys in the core service (kn-dev spec p4/02 C3–C6, C20, C25–C27). **Security
//! path** (CODEOWNERS: module-host code).
//!
//! - `GET /api/modules/.well-known/jwks.json` (route `core.modules.jwks`, tenantless and public):
//!   the `module-call` ring's public keys from memory, RFC 7517, with a strong `ETag`.
//! - `GET /internal/modules/principal-grant-jwks` (`KN_INTERNAL_TOKEN`): the `principal-grant`
//!   ring's public keys, which only kn-identity reads (C20).
//! - `/{slug}/api/admin/module-signing-keys[/{id}]` and `…/module-signing-key-rotations[/{id}]`
//!   (C5): a platform admin on a session; the rows' public halves and the rotations, never a
//!   private member or an envelope.
//! - [`rotate`]: one rotation, shared by the admin route, the background task
//!   [`ROTATION_TASK`] and `kn modules keys rotate`. It enqueues `ConfigChanged` for
//!   `module-signing-keys` and the audit entry `module-signing-key.rotated` in the rotation's
//!   transaction.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::Caller;
use core_authz::error::{ApiError, created, document};
use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_modules::keys::{self, KeyRow, RESOURCE, RingError, RotateRequest, Rotation, Trigger};
use core_modules::ring::Purpose;
use core_modules::signing::{Published, Rings};
use core_outbox::Emitter;
use core_protection::FieldKeys;
use core_settings::api::RequestHead;
use kn_audit::details::ModuleSigningKeyRotated;
use kn_audit::{Actor as AuditActor, AuditEvent, Target};
use kn_config::Secret;
use kn_db::{Db, PlatformTx};
use kn_jsonapi::LinkBuilder;
use kn_nats::EventContext;
use kn_outbox::{EventScope, PendingReceipt};
use kn_service::assertion::Amr;
use kn_service::{BackgroundTask, BoxError, Routes, StartupTask, is_internal_caller};
use kn_settings::Settings;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub mod calls;
pub mod cli;

/// The module JWKS (C6).
pub const JWKS_PATH: &str = "/api/modules/.well-known/jwks.json";
/// The `principal-grant` keys, for kn-identity (C20).
pub const GRANT_JWKS_PATH: &str = "/internal/modules/principal-grant-jwks";
/// The `module-call` ring for native modules (kn-dev spec p4/07 C18), behind the internal token.
pub const MODULE_CALL_JWKS_PATH: &str = "/internal/modules/module-call-jwks";
/// The stored keys (C5).
pub const KEYS_PATH: &str = "/{slug}/api/admin/module-signing-keys";
/// See [`KEYS_PATH`].
pub const KEY_PATH: &str = "/{slug}/api/admin/module-signing-keys/{id}";
/// The rotations (C5).
pub const ROTATIONS_PATH: &str = "/{slug}/api/admin/module-signing-key-rotations";
/// See [`ROTATIONS_PATH`].
pub const ROTATION_PATH: &str = "/{slug}/api/admin/module-signing-key-rotations/{id}";

/// The resource type of a stored key.
pub const KEYS: &str = "module-signing-keys";

/// The background task that rotates a ring past `modules.signing.rotation-days` (C3 (a)).
pub const ROTATION_TASK: &str = "module signing rotation";

/// How often the task looks (C3 (a)).
pub const ROTATION_TICK: Duration = Duration::from_secs(600);

/// `modules.signing.rotation-days` (C27).
pub const ROTATION_DAYS: &str = "modules.signing.rotation-days";
/// `modules.signing.min-rotation-interval-seconds` (C27).
pub const MIN_ROTATION_INTERVAL: &str = "modules.signing.min-rotation-interval-seconds";
/// `modules.jwks.max-age-seconds` (C27).
pub const JWKS_MAX_AGE: &str = "modules.jwks.max-age-seconds";

/// `409` of a rotation too soon after the last (C3).
pub const ROTATION_TOO_SOON: &str = "ROTATION_TOO_SOON";

/// The detail of a PAT, a service token or a missing `amr` on the admin routes.
pub const SESSION_REQUIRED: &str = "Module signing keys need a signed-in session";

/// The longest `reason` (C5).
const MAX_REASON_CHARS: usize = 500;

const READ_TX: &str = "module signing keys: read";
const ROTATE_TX: &str = "module signing keys: rotate";
const SCHEDULE_TX: &str = "module signing keys: schedule";

/// The state of the module signing routes.
#[derive(Clone)]
pub struct ModuleSigningState {
    pub(crate) rings: Rings,
    pub(crate) authz: core_authz::AuthzState,
    pub(crate) db: Db,
    pub(crate) emitter: Emitter,
    pub(crate) settings: Settings,
    pub(crate) token: Secret<String>,
    /// The process's module call client (C11, C22); `None` without kn-identity's address.
    #[allow(dead_code)] // slices p4/03 to p4/05 send their calls through it
    pub(crate) calls: Option<core_modules::call::CallClient>,
}

impl ModuleSigningState {
    /// The state with `calls` as the process's module call client.
    pub fn with_calls(mut self, calls: Option<core_modules::call::CallClient>) -> Self {
        self.calls = calls;
        self
    }
}

impl std::fmt::Debug for ModuleSigningState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSigningState").finish_non_exhaustive()
    }
}

/// Adds the routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModuleSigningState: axum::extract::FromRef<S>,
{
    routes
        .get(JWKS_PATH, jwks)
        .get(GRANT_JWKS_PATH, grant_jwks)
        .get(MODULE_CALL_JWKS_PATH, module_call_jwks)
        .get_api(
            KEYS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(list_keys),
        )
        .get_api(
            KEY_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(get_key),
        )
        .get_api(
            ROTATIONS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(list_rotations),
        )
        .post_api(
            ROTATIONS_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(create_rotation),
        )
        .get_api(
            ROTATION_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(get_rotation),
        )
}

/// The startup task `module signing keys` (C4): fills each ring, then loads both. `serve` is not
/// ready until each purpose has a `current` and a `next` that open and match.
pub fn startup(rings: Rings) -> StartupTask {
    StartupTask::new(core_modules::signing::STARTUP, move || {
        let rings = rings.clone();
        async move { rings.load().await.map_err(BoxError::from) }
    })
}

// ---- The published keys (C6, C20) ----

/// Whether `If-None-Match` matches `etag` (RFC 9110 §13.1.2: a weak comparison, `*` matches).
fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    let opaque = etag.trim_start_matches("W/");
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.trim_start_matches("W/") == opaque)
}

fn key_set(published: &Published, max_age: u64, headers: &HeaderMap) -> Response {
    let mut response = if not_modified(headers, &published.etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, published.body.to_vec()).into_response()
    };
    let answer = response.headers_mut();
    answer.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(kn_jose::jwk::JWK_SET_MEDIA_TYPE),
    );
    if let Ok(cache) = HeaderValue::from_str(&format!("public, max-age={max_age}")) {
        answer.insert(header::CACHE_CONTROL, cache);
    }
    if let Ok(etag) = HeaderValue::from_str(&published.etag) {
        answer.insert(header::ETAG, etag);
    }
    response
}

fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, HeaderValue::from_static("1"))],
    )
        .into_response()
}

/// `GET /api/modules/.well-known/jwks.json`: the `module-call` ring, from memory, no assertion
/// (the route is tenantless). `HEAD` answers the same headers.
async fn jwks(State(state): State<ModuleSigningState>, headers: HeaderMap) -> Response {
    let Some(ring) = state.rings.ring(Purpose::ModuleCall) else {
        return unavailable();
    };
    let max_age = state.settings.platform().u64_or(JWKS_MAX_AGE, 300);
    key_set(ring.published(), max_age, &headers)
}

/// `GET /internal/modules/module-call-jwks` (kn-dev spec p4/07 C18): the `module-call` ring's
/// `next`, `current` and `previous`, for a native module, which is not behind the edge.
async fn module_call_jwks(State(state): State<ModuleSigningState>, headers: HeaderMap) -> Response {
    internal_jwks(&state, &headers, Purpose::ModuleCall)
}

/// `GET /internal/modules/principal-grant-jwks`: the `principal-grant` ring, for kn-identity.
async fn grant_jwks(State(state): State<ModuleSigningState>, headers: HeaderMap) -> Response {
    internal_jwks(&state, &headers, Purpose::PrincipalGrant)
}

/// The published keys of the `purpose` ring to an internal caller, `no-store`.
fn internal_jwks(state: &ModuleSigningState, headers: &HeaderMap, purpose: Purpose) -> Response {
    if !is_internal_caller(headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(ring) = state.rings.ring(purpose) else {
        return unavailable();
    };
    let mut response = key_set(ring.published(), 0, &HeaderMap::new());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

// ---- Rotation (C3, C25, C26) ----

/// Why a rotation did not happen.
#[derive(Debug, thiserror::Error)]
pub enum RotateError {
    /// The ring.
    #[error(transparent)]
    Ring(#[from] RingError),
    /// The event or the audit entry.
    #[error("{0}")]
    Emit(String),
    /// The database.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// The transaction did not begin or commit.
    #[error(transparent)]
    Tx(#[from] kn_db::DbError),
}

impl From<RotateError> for ApiError {
    fn from(error: RotateError) -> Self {
        match error {
            RotateError::Ring(RingError::TooSoon) => ApiError::new(
                StatusCode::CONFLICT,
                ROTATION_TOO_SOON,
                "The ring rotated less than modules.signing.min-rotation-interval-seconds ago",
            ),
            RotateError::Ring(RingError::Db(e)) | RotateError::Db(e) => ApiError::from(e),
            RotateError::Tx(e) => ApiError::from(e),
            other => ApiError::internal(&other),
        }
    }
}

/// `kn_module_signing_rotations_total{purpose,trigger}` and
/// `kn_module_signing_key_age_seconds{purpose,state}` (C26).
#[derive(Clone, Debug)]
pub struct Metrics {
    rotations: Counter<u64>,
    age: Gauge<u64>,
}

impl Metrics {
    /// The process's instruments.
    pub fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-core");
        Self {
            rotations: meter
                .u64_counter("kn.module_signing.rotations")
                .with_description("Module signing key rotations by purpose and trigger (spec p4/02 C26).")
                .build(),
            age: meter
                .u64_gauge("kn.module_signing.key_age_seconds")
                .with_description("Age of each module signing key by purpose and state (spec p4/02 C26).")
                .build(),
        }
    }

    fn rotated(&self, rotation: &Rotation) {
        self.rotations.add(
            1,
            &[
                KeyValue::new("purpose", rotation.purpose.as_str()),
                KeyValue::new("trigger", rotation.trigger.as_str()),
            ],
        );
    }

    fn ages(&self, rows: &[KeyRow], now: jiff::Timestamp) {
        for row in rows {
            let age = now.duration_since(row.created_at).as_secs().max(0);
            self.age.record(
                u64::try_from(age).unwrap_or(0),
                &[
                    KeyValue::new("purpose", row.purpose.as_str()),
                    KeyValue::new("state", row.state.as_str()),
                ],
            );
        }
    }
}

/// The audit actor of a rotation: the platform admin, or the operator (the schedule and the
/// command).
/// A rotation's audit actor (C25): the platform admin of the route, the operator of
/// `kn modules keys rotate`, or the system for the schedule.
fn audit_actor(by: Option<(Uuid, Uuid)>, trigger: Trigger) -> AuditActor {
    match (by, trigger) {
        (Some((tenant, user)), _) => AuditActor::platform_admin_of(tenant, user),
        (None, Trigger::Schedule) => AuditActor::system(),
        (None, _) => AuditActor::operator(),
    }
}

/// Enqueues `ConfigChanged` for `module-signing-keys` in `tx` (rule 3): every replica reads its
/// rings again. `record` is the rotation, or the key a `clear` removed.
pub(crate) async fn keys_changed(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    record: Uuid,
    change: ConfigChange,
    user: Option<Uuid>,
) -> Result<PendingReceipt, BoxError> {
    let changed = ConfigChanged {
        collection: RESOURCE.to_owned(),
        record_id: record,
        change,
        version: None,
        changed_fields: Vec::new(),
        parents: Default::default(),
    };
    let context = EventContext {
        correlation_id: None,
        user_id: user,
        org_node: None,
    };
    emit_platform_config_changed(emitter, tx, EventScope::Platform, &context, changed)
        .await
        .map_err(|e| BoxError::from(e.to_string()))
}

/// One rotation in `tx` (C3): the ring step, `ConfigChanged` for `module-signing-keys` and the
/// audit entry, enqueued in the same transaction. The caller commits the receipts.
pub async fn rotate_in(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    keys: &FieldKeys,
    request: &RotateRequest,
    by: Option<(Uuid, Uuid)>,
    correlation: Option<&str>,
) -> Result<(Rotation, Vec<PendingReceipt>), RotateError> {
    let rotation = keys::rotate(tx, keys, request).await?;
    let event = keys_changed(emitter, tx, rotation.id, ConfigChange::Created, rotation.rotated_by)
        .await
        .map_err(|e| RotateError::Emit(e.to_string()))?;
    let queue = emitter
        .audit()
        .ok_or_else(|| RotateError::Emit("a rotation needs the audit queue".to_owned()))?;
    let details = ModuleSigningKeyRotated {
        purpose: rotation.purpose.as_str().to_owned(),
        emergency: rotation.emergency,
        reason: rotation.reason.clone(),
        trigger: rotation.trigger.as_str().to_owned(),
        activated_kid: rotation.activated_kid.clone(),
        retired_kid: rotation.retired_kid.clone(),
        discarded_kids: rotation.discarded_kids.clone(),
        next_kid: rotation.next_kid.clone(),
    };
    let entry = AuditEvent::builder("module-signing-key.rotated")
        .actor(audit_actor(by, request.trigger))
        .correlation(correlation.map(str::to_owned))
        .target(Some(Target::new(
            keys::ROTATIONS,
            rotation.id.to_string(),
            Some(rotation.purpose.as_str().to_owned()),
        )))
        .details(&details)
        .build_platform()
        .map_err(|e| RotateError::Emit(e.to_string()))?;
    let audit = kn_audit::enqueue_platform(queue, tx, entry)
        .await
        .map_err(|e| RotateError::Emit(e.to_string()))?;
    Ok((rotation, vec![event, audit]))
}

/// One rotation in its own transaction: [`rotate_in`], committed.
pub async fn rotate(
    db: &Db,
    emitter: &Emitter,
    keys: &FieldKeys,
    request: &RotateRequest,
    by: Option<(Uuid, Uuid)>,
    correlation: Option<&str>,
) -> Result<Rotation, RotateError> {
    // Spec p10/18 R16: the seal reads the key cache, filled before the transaction opens.
    let _ = keys
        .ensure_seal(core_protection::Owner::Platform, core_protection::PURPOSE_VAULT)
        .await;
    let _ = keys.ensure_owner(core_protection::Owner::Platform).await;
    let mut tx = db.begin_platform(ROTATE_TX).await?;
    let (rotation, receipts) = rotate_in(emitter, &mut tx, keys, request, by, correlation).await?;
    emitter
        .outbox()
        .commit_platform(tx, receipts)
        .await
        .map_err(|e| RotateError::Emit(e.to_string()))?;
    rotated(&rotation);
    Ok(rotation)
}

/// The `security` line of a committed rotation (C26).
fn rotated(rotation: &Rotation) {
    tracing::warn!(
        target: "security",
        action = "module_signing.rotated",
        purpose = rotation.purpose.as_str(),
        trigger = rotation.trigger.as_str(),
        emergency = rotation.emergency,
        activated_kid = rotation.activated_kid.as_str(),
        next_kid = rotation.next_kid.as_str(),
        "a module signing ring rotated"
    );
}

/// The task's look at one purpose: under the purpose's lock (a replica that does not get it does
/// nothing), a rotation when `current` became `current` more than `rotation-days` ago. `true`
/// when it rotated.
pub(crate) async fn scheduled(
    db: &Db,
    emitter: &Emitter,
    keys: &FieldKeys,
    settings: &Settings,
    metrics: &Metrics,
    purpose: Purpose,
) -> Result<bool, RotateError> {
    let platform = settings.platform();
    let days = platform.u64_or(ROTATION_DAYS, 30);
    let mut tx = db.begin_platform(SCHEDULE_TX).await?;
    if !keys::try_lock(&mut tx, purpose).await? {
        return Ok(false);
    }
    let rows = keys::ring(&mut tx, purpose).await?;
    metrics.ages(&rows, jiff::Timestamp::now());
    let due: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM module_signing_key WHERE purpose = $1 AND state = 'current' \
         AND activated_at > now() - make_interval(days => $2))",
    )
    .bind(purpose.as_str())
    .bind(i32::try_from(days).unwrap_or(i32::MAX))
    .fetch_one(tx.conn())
    .await?;
    if !due {
        return Ok(false);
    }
    let request = RotateRequest {
        purpose,
        emergency: false,
        reason: None,
        trigger: Trigger::Schedule,
        rotated_by: None,
        min_interval_seconds: i64::try_from(platform.u64_or(MIN_ROTATION_INTERVAL, 60)).unwrap_or(60),
    };
    let (rotation, receipts) = match rotate_in(emitter, &mut tx, keys, &request, None, None).await {
        // The schedule skips a ring that rotated too recently.
        Err(RotateError::Ring(RingError::TooSoon)) => return Ok(false),
        other => other?,
    };
    emitter
        .outbox()
        .commit_platform(tx, receipts)
        .await
        .map_err(|e| RotateError::Emit(e.to_string()))?;
    rotated(&rotation);
    metrics.rotated(&rotation);
    Ok(true)
}

/// The background task `module signing rotation` (C3 (a)): every [`ROTATION_TICK`] on every
/// replica, each purpose.
pub fn rotation_task(rings: Rings, emitter: Emitter, settings: Settings, metrics: Metrics) -> BackgroundTask {
    BackgroundTask::restartable(ROTATION_TASK, move |cancel: CancellationToken| {
        let (rings, emitter, settings, metrics) = (rings.clone(), emitter.clone(), settings.clone(), metrics.clone());
        async move {
            let mut tick = tokio::time::interval(ROTATION_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = cancel.cancelled() => return Ok(()),
                    _ = tick.tick() => {}
                }
                for purpose in Purpose::ALL {
                    if let Err(error) =
                        scheduled(rings.db(), &emitter, rings.field_keys(), &settings, &metrics, purpose).await
                    {
                        tracing::warn!(purpose = purpose.as_str(), %error, "the scheduled module signing rotation failed");
                    }
                }
            }
        }
    })
}

// ---- The admin routes (C5) ----

/// A platform admin on a session: `403` for anyone else, a PAT, a service token or a missing
/// `amr` (the routes are `session-only` at the edge too).
async fn admin(state: &ModuleSigningState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.authz.platform_admin(head).await?;
    if caller.amr != Some(Amr::Oidc) {
        return Err(ApiError::forbidden(SESSION_REQUIRED));
    }
    Ok(caller)
}

fn instant(at: Option<jiff::Timestamp>) -> Value {
    at.map_or(Value::Null, |t| Value::String(t.to_string()))
}

fn key_resource(row: &KeyRow, links: &LinkBuilder) -> Value {
    let id = row.id.to_string();
    json!({
        "type": KEYS,
        "id": id,
        "attributes": {
            "purpose": row.purpose.as_str(),
            "kid": row.kid,
            "state": row.state.as_str(),
            "publicJwk": row.public_jwk,
            "createdAt": instant(Some(row.created_at)),
            "activatedAt": instant(row.activated_at),
            "retiredAt": instant(row.retired_at),
        },
        "links": { "self": links.path(&["admin", KEYS, &id]) },
    })
}

fn rotation_resource(rotation: &Rotation, links: &LinkBuilder) -> Value {
    let id = rotation.id.to_string();
    json!({
        "type": keys::ROTATIONS,
        "id": id,
        "attributes": {
            "purpose": rotation.purpose.as_str(),
            "emergency": rotation.emergency,
            "reason": rotation.reason,
            "trigger": rotation.trigger.as_str(),
            "activatedKid": rotation.activated_kid,
            "retiredKid": rotation.retired_kid,
            "discardedKids": rotation.discarded_kids,
            "nextKid": rotation.next_kid,
            "rotatedAt": instant(Some(rotation.rotated_at)),
            "rotatedBy": rotation.rotated_by.map(|u| u.to_string()),
        },
        "links": { "self": links.path(&["admin", keys::ROTATIONS, &id]) },
    })
}

fn key_not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Module signing key '{id}' not found"))
}

fn rotation_not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Module signing key rotation '{id}' not found"))
}

/// `GET /{slug}/api/admin/module-signing-keys`: every stored key, by purpose, then `next`,
/// `current`, `previous`.
async fn list_keys(
    State(state): State<ModuleSigningState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let rows = keys::all(&mut tx).await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = rows.iter().map(|row| key_resource(row, &links)).collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/admin/module-signing-keys/{id}`.
async fn get_key(
    State(state): State<ModuleSigningState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| key_not_found(&id))?;
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let row = keys::by_id(&mut tx, uuid).await?.ok_or_else(|| key_not_found(&id))?;
    tx.commit().await?;
    let resource = key_resource(&row, &LinkBuilder::new(&slug));
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

/// `GET /{slug}/api/admin/module-signing-key-rotations`: every rotation, newest first.
async fn list_rotations(
    State(state): State<ModuleSigningState>,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let rows = keys::rotations(&mut tx).await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = rows.iter().map(|row| rotation_resource(row, &links)).collect();
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

/// `GET /{slug}/api/admin/module-signing-key-rotations/{id}`.
async fn get_rotation(
    State(state): State<ModuleSigningState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| rotation_not_found(&id))?;
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let row = keys::rotation(&mut tx, uuid)
        .await?
        .ok_or_else(|| rotation_not_found(&id))?;
    tx.commit().await?;
    let resource = rotation_resource(&row, &LinkBuilder::new(&slug));
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

fn malformed(pointer: &str, detail: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail.to_owned(), pointer)
}

/// The rotation a `POST` asks for: `purpose` (required), `emergency` (default `false`) and
/// `reason` (at most 500 characters). Any other attribute is refused.
fn rotation_input(bytes: &[u8]) -> Result<(Purpose, bool, Option<String>), ApiError> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|_| malformed("/data", "Malformed module-signing-key-rotations document"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data", "Malformed module-signing-key-rotations document"))?;
    if data.get("type").and_then(Value::as_str) != Some(keys::ROTATIONS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource type must be module-signing-key-rotations",
            "/data/type",
        ));
    }
    if data.contains_key("id") {
        return Err(ApiError::at(
            StatusCode::FORBIDDEN,
            "CLIENT_ID_UNSUPPORTED",
            "A rotation's id is assigned by the server",
            "/data/id",
        ));
    }
    let empty = Map::new();
    let attributes = match data.get("attributes") {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(malformed("/data/attributes", "attributes must be an object")),
    };
    if let Some(unknown) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "purpose" | "emergency" | "reason"))
    {
        return Err(malformed(
            &format!("/data/attributes/{unknown}"),
            "Only purpose, emergency and reason are accepted",
        ));
    }
    let purpose = attributes
        .get("purpose")
        .and_then(Value::as_str)
        .and_then(Purpose::parse)
        .ok_or_else(|| {
            malformed(
                "/data/attributes/purpose",
                "purpose must be module-call or principal-grant",
            )
        })?;
    let emergency = match attributes.get("emergency") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(malformed("/data/attributes/emergency", "emergency must be a boolean")),
    };
    let reason = match attributes.get("reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.chars().count() <= MAX_REASON_CHARS => Some(text.clone()),
        Some(_) => {
            return Err(malformed(
                "/data/attributes/reason",
                "reason must be a string of at most 500 characters",
            ));
        }
    };
    Ok((purpose, emergency, reason))
}

/// `POST /{slug}/api/admin/module-signing-key-rotations` (C3 (b), C5): `201` with `Location`.
async fn create_rotation(
    State(state): State<ModuleSigningState>,
    request_id: kn_service::RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let (purpose, emergency, reason) = rotation_input(&bytes)?;
    let min_interval = state.settings.platform().u64_or(MIN_ROTATION_INTERVAL, 60);
    let request = RotateRequest {
        purpose,
        emergency,
        reason,
        trigger: Trigger::Admin,
        rotated_by: Some(caller.principal.user_id),
        min_interval_seconds: i64::try_from(min_interval).unwrap_or(60),
    };
    let by = Some((caller.principal.tenant_id.as_uuid(), caller.principal.user_id));
    let rotation = rotate(
        &state.db,
        &state.emitter,
        state.rings.field_keys(),
        &request,
        by,
        Some(request_id.as_str()),
    )
    .await?;
    Metrics::global().rotated(&rotation);
    Ok(created(
        json!({ "data": rotation_resource(&rotation, &LinkBuilder::new(&slug)) }),
    ))
}

/// The rings' `Arc` for the router state.
pub fn state(
    rings: Rings,
    authz: core_authz::AuthzState,
    db: Db,
    emitter: Emitter,
    settings: Settings,
    token: Secret<String>,
) -> ModuleSigningState {
    ModuleSigningState {
        rings,
        authz,
        db,
        emitter,
        settings,
        token,
        calls: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn if_none_match_is_a_weak_comparison() {
        let mut headers = HeaderMap::new();
        assert!(!not_modified(&headers, "\"abc\""));
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"x\", W/\"abc\""));
        assert!(not_modified(&headers, "\"abc\""));
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(not_modified(&headers, "\"abc\""));
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"abd\""));
        assert!(!not_modified(&headers, "\"abc\""));
    }

    #[test]
    fn a_rotation_body_takes_three_attributes() {
        let body = |attributes: Value| {
            serde_json::to_vec(&json!({"data": {"type": keys::ROTATIONS, "attributes": attributes}}))
                .unwrap_or_default()
        };
        assert_eq!(
            rotation_input(&body(json!({"purpose": "module-call"}))).ok(),
            Some((Purpose::ModuleCall, false, None))
        );
        assert_eq!(
            rotation_input(&body(
                json!({"purpose": "principal-grant", "emergency": true, "reason": "leak"})
            ))
            .ok(),
            Some((Purpose::PrincipalGrant, true, Some("leak".to_owned())))
        );
        assert!(rotation_input(&body(json!({}))).is_err());
        assert!(rotation_input(&body(json!({"purpose": "other"}))).is_err());
        assert!(rotation_input(&body(json!({"purpose": "module-call", "kid": "x"}))).is_err());
        let long = "x".repeat(501);
        assert!(rotation_input(&body(json!({"purpose": "module-call", "reason": long}))).is_err());
    }
}
