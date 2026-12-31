//! `POST /internal/port-calls` (kn-dev spec p4/07 C9): the port broker's route for system modules.
//! **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! `KN_INTERNAL_TOKEN` opens the route and names no one: the edge and kn-notify hold it too (C26).
//! The caller and the tenant come from the `Kn-System-Call` header, a `kn-system-call+jwt` that
//! kn-identity signs with its access-token ring (`kn_jose::system_call`): core verifies it with
//! kn-identity's JWKS, which it reads itself from `GET {identity internal}/internal/jwks` with
//! the token, a deadline and a 64 KiB cap, again on an unknown `kid` at most once per 10 s, one
//! fetch at a time. A `jti` is single use within its lifetime (a TTL map per process).
//!
//! Checks, in order: the token (`401`, no body); the system call (`401`, no body; `503` while the
//! keys cannot be read or the replay map is full); the body (`400`: `ports::checked`, so a
//! `module` or `tenantId` member is refused); `sub` is a `system`-tier distribution module whose
//! manifest `requires` the port (`403 PORT_NOT_DECLARED`); `tenant_id` names an `ACTIVE` tenant
//! (`404 TENANT_NOT_FOUND`); then `ports::call`. The answer is `200` with the `port-calls`
//! result as a plain object and `Cache-Control: no-store`. No rate limit: a system module is the
//! platform's own code. No body is logged.
//!
//! [`module_records`] adds kn-dev spec p5/13 C24's record routes for native modules on the same
//! state, and [`email_verifications`] kn-dev spec p5/03 C9's verification stamp, kn-identity's
//! only, behind the same system call. [`record_access`] is kn-dev spec p6/04 C6's record-access
//! check for native platform modules, verified by the forwarded `module-call` assertion.

pub mod email_verifications;
pub mod module_records;
pub mod portal_signups;
mod public_media;
pub mod record_access;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{FromRef, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::{ApiError, meta};
use core_modules::api::ModulesState;
use core_modules::manifest::Tier;
use core_modules::ports::{self, Requester};
use core_tenancy::registry::TenantRegistry;
use kn_config::Secret;
use kn_db::TenantId;
use kn_jose::system_call::{self, RsaKeySet, RsaPublicKey, SystemCallError, SystemCallVerifier};
use kn_jose::verify::MemoryReplayGuard;
use kn_service::{Routes, is_internal_caller};
use kn_settings::Settings;
use serde_json::json;
use serde_json::value::RawValue;
use url::Url;

/// The route.
pub const PORT_CALLS_PATH: &str = "/internal/port-calls";

/// kn-identity's JWKS route on its internal listener.
pub const IDENTITY_JWKS_PATH: &str = "/internal/jwks";

/// The most bytes of kn-identity's JWKS.
pub const MAX_JWKS_BYTES: usize = 64 * 1024;

/// The deadline of one JWKS read (rule 8).
pub const JWKS_TIMEOUT: Duration = Duration::from_secs(5);

/// The least time between two reads of the JWKS for an unknown `kid`.
pub const REFETCH_INTERVAL: Duration = Duration::from_secs(10);

/// The clock skew a system call is allowed (the most `kn-jose` takes).
pub const SKEW_SECONDS: i64 = system_call::MAX_SKEW_SECONDS;

/// The most `jti`s the replay map holds.
pub const MAX_REPLAY_ENTRIES: usize = kn_jose::verify::DEFAULT_MAX_REPLAY_ENTRIES;

/// `404 TENANT_NOT_FOUND`.
pub const TENANT_NOT_FOUND: &str = "TENANT_NOT_FOUND";

/// The caller kind in metrics and logs.
const SYSTEM: &str = "system";

/// Where kn-identity's keys come from: its internal listener and issuer base.
#[derive(Clone, Debug)]
pub struct Identity {
    /// kn-identity's internal listener.
    pub internal_url: Url,
    /// The issuer base (`KELTA_AUTH_ISSUER_URI`): a system call's `iss`.
    pub issuer_base: String,
}

/// kn-identity's access-token keys, read on demand: at the first call, then on an unknown `kid`
/// at most once per [`REFETCH_INTERVAL`] after a read that ended, one read at a time; a read whose
/// caller went away counts for nothing. A key cache, not configuration:
/// a key identity adds is found by its `kid`, and one it drops stays until the next read (an
/// access token signed with it is refused at the edge by its own JWKS refresh).
struct IdentityKeys {
    url: Url,
    token: Secret<String>,
    http: reqwest::Client,
    state: tokio::sync::Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
    set: Option<RsaKeySet>,
    read_at: Option<Instant>,
}

/// Why no key answers a `kid`.
enum KeyLookup {
    /// The JWKS does not list it (`401`).
    Unknown,
    /// The JWKS cannot be read and does not list it (`503`).
    Unavailable,
}

impl IdentityKeys {
    fn new(identity: &Url, token: Secret<String>) -> Option<Self> {
        let url = identity.join(IDENTITY_JWKS_PATH.trim_start_matches('/')).ok()?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(JWKS_TIMEOUT)
            .build()
            .ok()?;
        Some(Self {
            url,
            token,
            http,
            state: tokio::sync::Mutex::new(Keys::default()),
        })
    }

    /// The key `kid`, reading the JWKS when it is not known yet.
    async fn get(&self, kid: &str) -> Result<RsaPublicKey, KeyLookup> {
        let mut keys = self.state.lock().await;
        if let Some(key) = keys.set.as_ref().and_then(|set| set.get(kid)) {
            return Ok(key.clone());
        }
        let due = keys.read_at.is_none_or(|at| at.elapsed() >= REFETCH_INTERVAL);
        if !due {
            return Err(KeyLookup::Unknown);
        }
        // Stamped once the read ends, never before: a caller that goes away mid-read cancels
        // this future, and a stamp left behind would answer every `kid` unknown (`401`) for
        // `REFETCH_INTERVAL` without a key set.
        let started = Instant::now();
        let read = self.read().await;
        keys.read_at = Some(started);
        match read {
            Ok(set) => {
                let found = set.get(kid).cloned();
                keys.set = Some(set);
                found.ok_or(KeyLookup::Unknown)
            }
            Err(why) => {
                tracing::warn!(target: "security", reason = why, "kn-identity's JWKS could not be read");
                Err(KeyLookup::Unavailable)
            }
        }
    }

    async fn read(&self) -> Result<RsaKeySet, &'static str> {
        let read = async {
            let mut response = self
                .http
                .get(self.url.clone())
                .bearer_auth(self.token.expose())
                .send()
                .await
                .map_err(|_| "unreachable")?;
            if response.status() != StatusCode::OK {
                return Err("status");
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| "body")? {
                if body.len() + chunk.len() > MAX_JWKS_BYTES {
                    return Err("too large");
                }
                body.extend_from_slice(&chunk);
            }
            RsaKeySet::parse(&body).map_err(|_| "not a key set")
        };
        tokio::time::timeout(JWKS_TIMEOUT, read).await.unwrap_or(Err("timeout"))
    }
}

/// The route's state.
#[derive(Clone)]
pub struct InternalCalls {
    modules: ModulesState,
    settings: Settings,
    tenants: TenantRegistry,
    token: Secret<String>,
    verifier: Option<(SystemCallVerifier, Arc<IdentityKeys>)>,
    replay: Arc<MemoryReplayGuard>,
    records: module_records::ModuleRecords,
}

impl std::fmt::Debug for InternalCalls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalCalls")
            .field("verifies", &self.verifier.is_some())
            .finish_non_exhaustive()
    }
}

impl InternalCalls {
    /// The internal token, for routes of other modules on this listener.
    pub(crate) fn token(&self) -> &Secret<String> {
        &self.token
    }

    /// The routes' state: `identity` is where kn-identity's keys are; without it every system
    /// call is `503`. `records` serves the module-record routes.
    pub fn new(
        modules: ModulesState,
        settings: Settings,
        tenants: TenantRegistry,
        token: Secret<String>,
        identity: Option<&Identity>,
        records: module_records::ModuleRecords,
    ) -> Self {
        let verifier = identity.and_then(|identity| {
            let verifier = SystemCallVerifier::new(identity.issuer_base.clone(), SKEW_SECONDS).ok()?;
            let keys = IdentityKeys::new(&identity.internal_url, token.clone())?;
            Some((verifier, Arc::new(keys)))
        });
        Self {
            modules,
            settings,
            tenants,
            token,
            verifier,
            replay: Arc::new(MemoryReplayGuard::new(MAX_REPLAY_ENTRIES)),
            records,
        }
    }
}

/// Why a request's `Kn-System-Call` names no caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SystemCallFailure {
    /// Missing, or it failed a check S1–S9 (logged at `security`).
    Refused,
    /// kn-identity's keys are not configured or cannot be read, or the replay map is full.
    Unavailable,
}

impl InternalCalls {
    /// The verified `Kn-System-Call` of a request whose exact body is `body` (S1–S9, with
    /// kn-identity's JWKS): who calls, and for which tenant. Each admitted `jti` is single use
    /// across every route of this state.
    pub(crate) async fn system_call(
        &self,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<system_call::VerifiedSystemCall, SystemCallFailure> {
        let Some((verifier, keys)) = &self.verifier else {
            tracing::warn!(target: "security", "a system call came, and kn-identity's keys are not configured");
            return Err(SystemCallFailure::Unavailable);
        };
        let presented = headers.get(system_call::HEADER).and_then(|v| v.to_str().ok());
        let admitted = match verifier.admit(presented) {
            Ok(admitted) => admitted,
            Err(refusal) => {
                tracing::info!(target: "security", %refusal, "a system call was refused");
                return Err(SystemCallFailure::Refused);
            }
        };
        let key = match keys.get(admitted.kid()).await {
            Ok(key) => key,
            Err(KeyLookup::Unknown) => {
                tracing::info!(target: "security", refusal = %SystemCallVerifier::unknown_kid(), "a system call was refused");
                return Err(SystemCallFailure::Refused);
            }
            Err(KeyLookup::Unavailable) => return Err(SystemCallFailure::Unavailable),
        };
        let now = jiff::Timestamp::now().as_second();
        match verifier.finish(admitted, &key, body, now, self.replay.as_ref()).await {
            Ok(verified) => Ok(verified),
            Err(SystemCallError::Refused(refusal)) => {
                tracing::info!(target: "security", %refusal, "a system call was refused");
                Err(SystemCallFailure::Refused)
            }
            Err(SystemCallError::Unavailable) => {
                tracing::warn!(target: "security", "the system call replay map is full");
                Err(SystemCallFailure::Unavailable)
            }
        }
    }
}

/// Adds the routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    InternalCalls: FromRef<S>,
{
    routes
        .post(PORT_CALLS_PATH, port_calls)
        .post(module_records::LOOKUPS_PATH, module_records::lookups)
        .post(module_records::UPSERTS_PATH, module_records::upserts)
        .post(email_verifications::PATH, email_verifications::post)
        .post(portal_signups::SIGNUPS_PATH, portal_signups::signup)
        .post(portal_signups::EXPIRED_PATH, portal_signups::expired)
        .post(portal_signups::ACTIVATION_PATH, portal_signups::activation)
        .post(record_access::PATH, record_access::post)
        .post(public_media::PATH, public_media::post)
}

fn status_only(status: StatusCode) -> Response {
    status.into_response()
}

fn refused(port: Option<&str>, op: Option<&str>, reason: &'static str, error: ApiError) -> Response {
    ports::refused(SYSTEM, port, op, reason, error).into_response()
}

/// `POST /internal/port-calls`.
async fn port_calls(State(state): State<InternalCalls>, headers: HeaderMap, body: Bytes) -> Response {
    // (1) The token: it opens the route and names no one.
    if !is_internal_caller(&headers, &state.token) {
        return status_only(StatusCode::UNAUTHORIZED);
    }

    // (2) The system call: who calls, for which tenant.
    let verified = match state.system_call(&headers, &body).await {
        Ok(verified) => verified,
        Err(SystemCallFailure::Refused) => return status_only(StatusCode::UNAUTHORIZED),
        Err(SystemCallFailure::Unavailable) => return status_only(StatusCode::SERVICE_UNAVAILABLE),
    };

    // (3) The body: C8's members as a plain object; `module` and `tenantId` are refused.
    let platform = state.settings.platform();
    let max_bytes = ports::max_payload_bytes(&platform);
    let request = match plain(&body, max_bytes) {
        Ok(request) => request,
        Err(error) => return refused(None, None, "invalid", error),
    };
    let (port, op) = (request.port.as_str(), request.op.as_str());

    // (4) The caller is a system-tier distribution module whose manifest requires the port.
    let module_id = verified.sub;
    let version = match core_modules::native::distribution(&state.modules, &module_id).await {
        Ok(version) => version,
        Err(why) => {
            tracing::warn!(error = why, "the registry read of a system call failed");
            return status_only(StatusCode::SERVICE_UNAVAILABLE);
        }
    };
    let required = version
        .as_ref()
        .filter(|version| version.tier == Tier::System)
        .and_then(|version| version.manifest.as_ref())
        .map(requires)
        .unwrap_or_default();
    let Some(port_version) = ports::declared(&required, port) else {
        let error = ApiError::new(
            StatusCode::FORBIDDEN,
            ports::NOT_DECLARED,
            format!("The caller does not require port '{port}'"),
        )
        .with_meta(meta(&[("port", json!(port))]));
        return refused(Some(port), Some(op), "not-declared", error);
    };

    // (5) The tenant is ACTIVE.
    let tenant = TenantId::parse(&verified.tenant_id)
        .ok()
        .and_then(|id| state.tenants.get(id))
        .filter(|tenant| tenant.is_routable());
    let Some(tenant) = tenant else {
        let error = ApiError::new(StatusCode::NOT_FOUND, TENANT_NOT_FOUND, "The tenant is not active");
        return refused(Some(port), Some(op), "tenant-not-found", error);
    };
    // Checked: the token, the verified system call and an ACTIVE tenant (kn-dev spec p5/17 C5).
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());

    // (6) The provider, the call and its answer.
    let requester = Requester::System { module_id };
    let outcome = match ports::call(
        &state.modules,
        &tenant,
        &requester,
        port_version,
        &request,
        ports::traceparent(&headers),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            let reason = error.outcome();
            return refused(Some(port), Some(op), reason, error.api(port, op));
        }
    };
    core_modules::metrics::port_call(SYSTEM, outcome.answer.outcome());
    let mut response = (StatusCode::OK, outcome.result()).into_response();
    let answer = response.headers_mut();
    answer.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    answer.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The body as C9 takes it: one JSON object of C8's members.
fn plain(body: &[u8], max_bytes: u64) -> Result<ports::PortRequest, ApiError> {
    let not_an_object = || {
        ApiError::at(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "The body is not a JSON object",
            "",
        )
    };
    let text = std::str::from_utf8(body).map_err(|_| not_an_object())?;
    let members: BTreeMap<String, &RawValue> = serde_json::from_str(text).map_err(|_| not_an_object())?;
    ports::checked(&members, "", max_bytes)
}

/// The manifest's `requires`, as `(port, version)`.
fn requires(manifest: &serde_json::Value) -> Vec<(String, u64)> {
    manifest
        .get("requires")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry.get("port")?.as_str()?.to_owned(), entry.get("version")?.as_u64()?)))
        .collect()
}

#[cfg(test)]
mod tests;
