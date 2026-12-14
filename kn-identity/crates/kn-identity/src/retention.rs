//! `kn-identity.authorization.retention` (kn-dev spec p5/08 C24): kn-identity's native job.
//!
//! Core's job engine calls `POST /modules/kn-identity/jobs/authorization.retention`
//! (`job-call.v1`, `Idempotency-Key` the run id) at kn-identity's native address (`kn serve`'s
//! loopback; a split stack's internal listener), with a `kn-module-call+jwt` signed by core's
//! `module-call` ring for the native base [`NATIVE_BASE`]. [`JobCalls::admit`] checks the token's
//! header and key before any byte of the body is read; [`JobCalls::verify`] runs kn-jose's call
//! verifier (spec p4/02 M1–M14) and takes the tenant from the assertion, which must be a routable
//! tenant of kn-identity's registry with the claim's slug. A refused call is `401` with no body,
//! or `503` while a `kid` is unknown and the last fetch failed or the issuer is not set.
//!
//! - **Issuer**: `{platform.public-base-url}/api/modules`, read per call.
//! - **Keys**: core's `GET /internal/modules/module-call-jwks` through [`CoreApi`] (the internal
//!   token, the core-call deadline, the 64 KiB cap), in kn-jose's [`JwksCache`]; the
//!   `module-signing-keys` `ConfigChanged` handler refetches it (rule 3).
//! - **Replay**: a per-process [`MemoryReplayGuard`]; the sweep is idempotent.
//!
//! The sweep runs like core's retention types (spec p3/04 C4): oldest first, in batches of
//! `retention.batch-size`, at most `retention.max-batches`, each batch its own `TenantTx`, the
//! grants whose `expires_at` is before the database's now less
//! `identity.grant-retention.max-age-days`, revoked or not; their tokens go with them
//! (`ON DELETE CASCADE`). A grant that has not expired, such as a live refresh family whose rotated
//! rows the reuse check reads, is never selected. Dry-run selects the same and deletes nothing.
//! The answer is the shared output (kn-protocol `retention-output.v1`).

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kn_db::{Db, TenantScope};
use kn_jose::KeyLookup;
use kn_jose::cache::{FetchError, Fetched, Intervals, JwksCache, KeySource};
use kn_jose::call::{CALL_TYP, MAX_ASSERTION_BYTES, native_request_url};
use kn_jose::jws::{check_header, decode};
use kn_jose::verify::{CallError, CallRequest, CallVerifier, MemoryReplayGuard};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::core_client::CoreApi;
use crate::core_client::TenantDoc;
use crate::web::{AppState, Identity};

/// The module's one job type.
pub const JOB_TYPE: &str = "kn-identity.authorization.retention";
/// The job's key in the manifest.
pub const JOB_KEY: &str = "authorization.retention";
/// The path every module-protocol route of kn-identity is under.
pub const BASE_PATH: &str = "/modules/kn-identity";
/// The job's route.
pub const JOB_PATH: &str = "/modules/kn-identity/jobs/authorization.retention";
/// kn-identity's native base: the audience of every call to it.
pub const NATIVE_BASE: &str = "kn-native://kn-identity";
/// `Kn-Access-Token`: a native call never carries one.
const ACCESS_TOKEN: &str = "kn-access-token";
/// `Idempotency-Key`.
const IDEMPOTENCY_KEY: &str = "idempotency-key";
/// The job call's largest body.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// Core's `module-call` JWKS through the core client.
pub struct ModuleCallKeys {
    core: Arc<dyn CoreApi>,
}

impl KeySource for ModuleCallKeys {
    async fn fetch(&self) -> Result<Fetched, FetchError> {
        self.core
            .module_call_jwks()
            .await
            .map(|body| Fetched {
                body: body.to_vec(),
                max_age: None,
            })
            .map_err(|_| FetchError("the module-call JWKS fetch failed".to_owned()))
    }
}

/// Why a call is not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `401`, no body.
    Unauthorized,
    /// `503`, no body, `Retry-After: 1`.
    Unavailable,
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED.into_response(),
            Self::Unavailable => {
                let mut response = StatusCode::SERVICE_UNAVAILABLE.into_response();
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
                response
            }
        }
    }
}

/// The verifier of core's calls to kn-identity.
pub struct JobCalls {
    keys: JwksCache<ModuleCallKeys>,
    replay: MemoryReplayGuard,
}

impl std::fmt::Debug for JobCalls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobCalls").finish_non_exhaustive()
    }
}

fn header_of<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Refused> {
    headers
        .get(name)
        .map(|value| value.to_str().map_err(|_| Refused::Unauthorized))
        .transpose()
}

impl JobCalls {
    /// An empty verifier over `core`: the first call loads the keys.
    pub fn new(core: Arc<dyn CoreApi>) -> Arc<Self> {
        Arc::new(Self {
            keys: JwksCache::new(ModuleCallKeys { core }),
            replay: MemoryReplayGuard::default(),
        })
    }

    /// Refetches core's keys: the `module-signing-keys` handler (rule 3).
    ///
    /// # Errors
    ///
    /// The fetch failed; the current set is kept.
    pub async fn refresh(&self) -> Result<(), kn_jose::cache::RefreshError> {
        self.keys.refresh().await
    }

    /// M1–M3 from the headers alone: a call refused here reads no body.
    ///
    /// # Errors
    ///
    /// [`Refused`].
    pub async fn admit(&self, headers: &HeaderMap) -> Result<(), Refused> {
        let token = header_of(headers, header::AUTHORIZATION.as_str())?
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|token| !token.is_empty())
            .ok_or(Refused::Unauthorized)?;
        let decoded = decode(token, MAX_ASSERTION_BYTES).map_err(|_| Refused::Unauthorized)?;
        let kid = check_header(&decoded.header, CALL_TYP).map_err(|_| Refused::Unauthorized)?;
        match self.keys.key(kid, Intervals::MODULE).await {
            KeyLookup::Found(_) => Ok(()),
            KeyLookup::Unknown => Err(Refused::Unauthorized),
            KeyLookup::Unavailable => Err(Refused::Unavailable),
        }
    }

    /// M1–M14 for one request and its body, then the tenant: routable, with the claim's slug.
    ///
    /// # Errors
    ///
    /// [`Refused`].
    pub async fn verify(&self, state: &Identity, parts: &Parts, body: &[u8]) -> Result<Verified, Refused> {
        let issuer = state
            .settings
            .platform()
            .module_call_issuer()
            .ok_or(Refused::Unavailable)?;
        let verifier = CallVerifier::new(issuer, NATIVE_BASE, kn_jose::call::MAX_SKEW_SECONDS)
            .map_err(|_| Refused::Unavailable)?;
        let received = parts
            .uri
            .path_and_query()
            .map_or_else(|| parts.uri.path(), |path| path.as_str());
        let url = native_request_url(NATIVE_BASE, BASE_PATH, received).ok_or(Refused::Unauthorized)?;
        let idempotency_key = header_of(&parts.headers, IDEMPOTENCY_KEY)?;
        let request = CallRequest {
            method: parts.method.as_str(),
            url: &url,
            authorization: header_of(&parts.headers, header::AUTHORIZATION.as_str())?,
            content_type: header_of(&parts.headers, header::CONTENT_TYPE.as_str())?,
            idempotency_key,
            access_token: header_of(&parts.headers, ACCESS_TOKEN)?,
            principal_token: None,
            body,
        };
        let now = state.clock.now().as_second();
        let verified = verifier
            .verify(&request, &self.keys, Intervals::MODULE, now, &self.replay)
            .await
            .map_err(|error| match error {
                CallError::Refused(_) => Refused::Unauthorized,
                CallError::Unavailable => Refused::Unavailable,
            })?;
        if verified.is_platform_scope() {
            return Err(Refused::Unauthorized);
        }
        let tenant_id = verified
            .tenant_id()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or(Refused::Unauthorized)?;
        let tenant = state.tenants.by_id(tenant_id).ok_or(Refused::Unauthorized)?;
        if !tenant.is_routable() || Some(tenant.slug.as_str()) != verified.tenant_slug() {
            return Err(Refused::Unauthorized);
        }
        Ok(Verified {
            tenant,
            idempotency_key: idempotency_key.map(str::to_owned),
        })
    }
}

/// An admitted call.
#[derive(Debug)]
pub struct Verified {
    /// The call's tenant.
    pub tenant: TenantDoc,
    /// `Idempotency-Key`, bound to the assertion.
    pub idempotency_key: Option<String>,
}

/// A run's bounds, read once at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The window, in days.
    pub max_age_days: u64,
    /// Select only.
    pub dry_run: bool,
    /// Rows per batch.
    pub batch_size: u64,
    /// Batches per run.
    pub max_batches: u64,
}

impl Bounds {
    /// The tenant's window and dry-run and the platform's shared bounds.
    pub fn of(tenant: &crate::settings::Values, platform: &crate::settings::Values) -> Self {
        let (batch_size, max_batches) = platform.retention_bounds();
        Self {
            max_age_days: tenant.grant_retention_max_age_days().max(1),
            dry_run: tenant.grant_retention_dry_run(),
            batch_size,
            max_batches,
        }
    }
}

/// What a run did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The run's settings.
    pub bounds: Bounds,
    /// The run's start less the window.
    pub cutoff: jiff::Timestamp,
    /// Grants selected.
    pub matched: u64,
    /// Grants deleted.
    pub deleted: u64,
    /// The bound was reached.
    pub remaining: bool,
}

impl Summary {
    /// The shared retention output.
    pub fn output(&self) -> Value {
        json!({
            "dryRun": self.bounds.dry_run,
            "cutoff": self.cutoff.to_string(),
            "matched": self.matched,
            "deleted": self.deleted,
            "remaining": self.remaining,
        })
    }
}

/// The cutoff: the database's now less the window, in microseconds.
const CUTOFF: &str = "SELECT (extract(epoch FROM now() - make_interval(days => $1)) * 1000000)::bigint";
/// Before every row: the epoch less a millennium, in microseconds.
const BEFORE_EVERY_ROW: i64 = -31_556_952_000_000_000;

/// `(expires_at in microseconds, id)` of the grants that expired before the cutoff `$2`, after the
/// keyset `($3, $4)`, oldest first, at most `$5`.
macro_rules! select {
    () => {
        "SELECT (extract(epoch FROM g.expires_at) * 1000000)::bigint, g.id FROM identity.grant g \
         WHERE g.tenant_id = $1 \
           AND g.expires_at < timestamptz 'epoch' + $2::bigint * interval '1 microsecond' \
           AND (g.expires_at, g.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
         ORDER BY g.expires_at, g.id LIMIT $5"
    };
}

/// The dry run's select.
pub const SELECT: &str = select!();
/// The armed run's select.
pub const SELECT_LOCKED: &str = concat!(select!(), " FOR UPDATE OF g SKIP LOCKED");
/// Deletes the batch; a grant whose `expires_at` moved past the cutoff since stays.
pub const DELETE: &str = "DELETE FROM identity.grant WHERE tenant_id = $1 AND id = ANY($2) \
     AND expires_at < timestamptz 'epoch' + $3::bigint * interval '1 microsecond' RETURNING id";

/// One sweep of `tenant`'s grants under `bounds`.
///
/// # Errors
///
/// A storage failure: the batches committed so far stay.
pub async fn sweep(db: &Db, tenant: &TenantScope, bounds: Bounds) -> Result<Summary, sqlx::Error> {
    let storage = |_| sqlx::Error::PoolClosed;
    let cutoff_us: i64 = {
        let mut tx = db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-identity:retention"))
            .await
            .map_err(storage)?;
        let cutoff = sqlx::query_scalar(CUTOFF)
            .bind(i32::try_from(bounds.max_age_days).unwrap_or(i32::MAX))
            .fetch_one(tx.conn())
            .await?;
        tx.commit().await.map_err(storage)?;
        cutoff
    };
    let mut summary = Summary {
        bounds,
        cutoff: jiff::Timestamp::from_microsecond(cutoff_us).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
        matched: 0,
        deleted: 0,
        remaining: false,
    };
    let limit = i64::try_from(bounds.batch_size).unwrap_or(1000);
    let mut cursor: (i64, Uuid) = (BEFORE_EVERY_ROW, Uuid::nil());
    let mut full = 0;
    for _ in 0..bounds.max_batches {
        let mut tx = db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-identity:retention"))
            .await
            .map_err(storage)?;
        let rows: Vec<(i64, Uuid)> = sqlx::query_as(if bounds.dry_run { SELECT } else { SELECT_LOCKED })
            .bind(tenant.id().as_uuid())
            .bind(cutoff_us)
            .bind(cursor.0)
            .bind(cursor.1)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?;
        let count = u64::try_from(rows.len()).unwrap_or(0);
        summary.matched += count;
        if !bounds.dry_run && !rows.is_empty() {
            let ids: Vec<Uuid> = rows.iter().map(|(_, id)| *id).collect();
            let gone = sqlx::query(DELETE)
                .bind(tenant.id().as_uuid())
                .bind(&ids)
                .bind(cutoff_us)
                .fetch_all(tx.conn())
                .await?;
            summary.deleted += u64::try_from(gone.len()).unwrap_or(0);
        }
        tx.commit().await.map_err(storage)?;
        if let Some(last) = rows.last() {
            cursor = *last;
        }
        if count < bounds.batch_size {
            break;
        }
        full += 1;
    }
    summary.remaining = full == bounds.max_batches;
    Ok(summary)
}

/// `job-call.v1`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobCall {
    run_id: Uuid,
    job: String,
    parameters: Value,
    timeout_ms: u64,
}

fn job_error(status: StatusCode, code: &str, detail: &str, pointer: Option<&str>) -> Response {
    let mut error = json!({"status": status.as_str(), "code": code, "detail": detail});
    if let (Some(pointer), Some(map)) = (pointer, error.as_object_mut()) {
        map.insert("source".into(), json!({"pointer": pointer}));
    }
    (
        status,
        [(header::CONTENT_TYPE, "application/vnd.api+json")],
        json!({"errors": [error]}).to_string(),
    )
        .into_response()
}

/// `POST /modules/kn-identity/jobs/authorization.retention`: `401`/`503` until admitted; `400`
/// `INVALID_PAYLOAD` or `PARAMETERS_INVALID` (the job takes `{}`); `503` past the call's deadline
/// or while the database fails (core retries); else `200 {output}`.
pub async fn job(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    if let Err(refused) = state.job_calls.admit(&parts.headers).await {
        return refused.into_response();
    }
    let bytes: Bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return job_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "The body is too large",
                None,
            );
        }
    };
    let call = match state.job_calls.verify(&state, &parts, &bytes).await {
        Ok(call) => call,
        Err(refused) => return refused.into_response(),
    };
    let invalid = || {
        job_error(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "The body is not a job-call.v1 request of the retention job",
            None,
        )
    };
    let Ok(run) = serde_json::from_slice::<JobCall>(&bytes) else {
        return invalid();
    };
    if run.job != JOB_KEY
        || run.timeout_ms == 0
        || call.idempotency_key.as_deref() != Some(run.run_id.to_string().as_str())
    {
        return invalid();
    }
    if run.parameters.as_object().is_none_or(|members| !members.is_empty()) {
        return job_error(
            StatusCode::BAD_REQUEST,
            "PARAMETERS_INVALID",
            "The job takes no parameters",
            Some("/parameters"),
        );
    }
    let unavailable = || Refused::Unavailable.into_response();
    let Ok(tenant) = kn_db::TenantId::from_uuid(call.tenant.id) else {
        return unavailable();
    };
    let Ok(values) = state.settings.tenant(tenant).await else {
        return unavailable();
    };
    let bounds = Bounds::of(&values, &state.settings.platform());
    let swept = tokio::time::timeout(
        std::time::Duration::from_millis(run.timeout_ms),
        sweep(&state.db, &crate::store::scope(tenant), bounds),
    )
    .await;
    match swept {
        Ok(Ok(summary)) => {
            tracing::info!(
                job = JOB_TYPE,
                tenant_id = %call.tenant.id,
                matched = summary.matched,
                deleted = summary.deleted,
                dry_run = summary.bounds.dry_run,
                "grant retention ran"
            );
            (StatusCode::OK, axum::Json(json!({"output": summary.output()}))).into_response()
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, tenant_id = %call.tenant.id, "grant retention failed; core retries");
            unavailable()
        }
        Err(_) => unavailable(),
    }
}

#[cfg(test)]
pub(crate) mod it;
