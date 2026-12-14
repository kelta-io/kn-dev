//! Core's signed calls to kn-notify, a native module (kn-dev spec p4/07 C15, C18, C24). A security
//! path (CODEOWNERS).
//!
//! Core calls kn-notify at its native address (`KN_NATIVE_MODULE_URLS`: the internal listener's
//! [`BASE_PATH`] in split, the shared loopback's in `kn serve`) with a `kn-module-call+jwt` signed
//! by its `module-call` ring for the native base [`NATIVE_BASE`]. Every route under [`BASE_PATH`]
//! runs [`Calls::admit`] (M1–M3, from the headers, before any byte of the body is read) and then
//! [`Calls::verify`] (spec p4/02 M1–M14 with kn-jose's verifier, then the rest of M13: the
//! `tenant_id` names an `ACTIVE` tenant whose slug is `tenant_slug`, or the call is the
//! platform-scope credential test). A refused call is `401` with no body, or `503` while a `kid`
//! is unknown and the last fetch failed (or the issuer is not configured yet).
//!
//! - **Issuer**: `{platform.public-base-url}/api/modules`, read per call from the setting.
//! - **Keys**: core's `GET /internal/modules/module-call-jwks` (the internal token, a 5 s
//!   deadline, a 64 KiB cap, no redirect), cached by kn-jose's [`JwksCache`]: an unknown `kid`
//!   refetches at most once per 10 s, single-flight. [`Calls::refresh`] runs in the
//!   `ConfigChanged` handler of `module-signing-keys` (rule 3): a rotation's new set replaces
//!   the old, so a `kid` no longer listed is dropped.
//! - **Replay**: a per-process [`MemoryReplayGuard`]; every operation is idempotent on its key.
//! - Nothing here logs a claim, a header value or a body.
use crate::{core_client, settings::NotifySettings};
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use kn_jose::{
    JwksCache, KeyLookup, KeySource,
    cache::{FetchError, Fetched, Intervals},
    call::{CALL_TYP, Caller, MAX_ASSERTION_BYTES, native_request_url},
    jws::{check_header, decode},
    verify::{CallError, CallRequest, CallVerifier, MemoryReplayGuard},
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

/// The path every module-protocol route of kn-notify is under, on its internal listener.
pub const BASE_PATH: &str = "/modules/kn-notify";
/// kn-notify's native base (kn-dev spec p4/07 C15): the audience of every call to it.
pub const NATIVE_BASE: &str = "kn-native://kn-notify";
/// The clock skew allowed on `iat` and `exp` (kn-jose's maximum).
pub const SKEW_SECONDS: i64 = kn_jose::call::MAX_SKEW_SECONDS;
/// The `ConfigChanged` collection of a rotation of core's signing rings.
pub const KEYS_CONFIG: &str = "module-signing-keys";
/// The JWKS fetch's deadline: connection, head and body.
pub const JWKS_DEADLINE: Duration = Duration::from_secs(5);
/// `Kn-Access-Token`: a native call never carries one (M10).
const ACCESS_TOKEN: &str = "kn-access-token";
/// `Idempotency-Key`.
pub const IDEMPOTENCY_KEY: &str = "idempotency-key";

/// Core's `module-call` JWKS, read with the internal token (kn-notify still presents it for its
/// reads, kn-dev spec p4/07 C26).
pub struct Source {
    core: core_client::Client,
    deadline: Duration,
}

impl KeySource for Source {
    async fn fetch(&self) -> Result<Fetched, FetchError> {
        self.core
            .module_call_jwks(self.deadline)
            .await
            .map(|body| Fetched {
                body,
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
    /// `503`, no body, `Retry-After: 1`: the keys or the issuer cannot be read now.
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

/// An admitted call.
pub struct Call {
    /// The call's tenant: `None` exactly on the platform-scope credential test.
    pub tenant: Option<core_client::Tenant>,
    /// The `caller` claim: the user (or the system module, on a port call) whose action caused
    /// the call. Information, not authority.
    pub caller: Option<Caller>,
    /// `Idempotency-Key`, bound to the assertion (`idk`).
    pub idempotency_key: Option<String>,
}

impl Call {
    /// `caller.sub` as a user id: the message's `sentBy`. A system module's `sub` is its module
    /// id, so a system caller sends as no user.
    pub fn caller_user(&self) -> Option<Uuid> {
        self.caller
            .as_ref()
            .and_then(|caller| Uuid::parse_str(&caller.sub).ok())
            .filter(|id| !id.is_nil())
    }
}

/// The verifier of core's calls, shared by every module-protocol route.
pub struct Calls {
    keys: JwksCache<Source>,
    replay: MemoryReplayGuard,
    settings: NotifySettings,
    core: core_client::Client,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Refused> {
    headers
        .get(name)
        .map(|value| value.to_str().map_err(|_| Refused::Unauthorized))
        .transpose()
}

impl Calls {
    /// The verifier over core's internal JWKS route.
    pub fn new(core: core_client::Client, settings: NotifySettings) -> Arc<Self> {
        Self::with_deadline(core, settings, JWKS_DEADLINE)
    }

    /// [`Calls::new`] with another JWKS deadline (tests).
    pub fn with_deadline(
        core: core_client::Client,
        settings: NotifySettings,
        deadline: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            keys: JwksCache::new(Source {
                core: core.clone(),
                deadline,
            }),
            replay: MemoryReplayGuard::default(),
            settings,
            core,
        })
    }

    /// Refetches core's keys: the `ConfigChanged` handler of `module-signing-keys` (rule 3). A
    /// failure keeps the old set, and the handler retries the delivery.
    pub async fn refresh(&self) -> Result<(), kn_service::BoxError> {
        self.keys
            .refresh()
            .await
            .map_err(|_| kn_service::BoxError::from("module-call JWKS refresh failed"))
    }

    /// The `kid`s of the set held now (tests and diagnostics).
    pub fn kids(&self) -> Vec<String> {
        self.keys
            .set()
            .map(|set| set.keys().iter().map(|key| key.kid().to_owned()).collect())
            .unwrap_or_default()
    }

    /// M1–M3 from the headers alone: a call refused here reads no body.
    pub async fn admit(&self, headers: &HeaderMap) -> Result<(), Refused> {
        let token = header(headers, header::AUTHORIZATION.as_str())?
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

    /// M1–M14 and the rest of M13 for one received request and its body.
    pub async fn verify(&self, parts: &Parts, body: &[u8]) -> Result<Call, Refused> {
        let platform = self.settings.platform();
        let issuer = platform.module_call_issuer().ok_or(Refused::Unavailable)?;
        let verifier = CallVerifier::new(issuer, NATIVE_BASE, SKEW_SECONDS)
            .map_err(|_| Refused::Unavailable)?;
        let received = parts
            .uri
            .path_and_query()
            .map_or_else(|| parts.uri.path(), |path| path.as_str());
        let url =
            native_request_url(NATIVE_BASE, BASE_PATH, received).ok_or(Refused::Unauthorized)?;
        let idempotency_key = header(&parts.headers, IDEMPOTENCY_KEY)?;
        let request = CallRequest {
            method: parts.method.as_str(),
            url: &url,
            authorization: header(&parts.headers, header::AUTHORIZATION.as_str())?,
            content_type: header(&parts.headers, header::CONTENT_TYPE.as_str())?,
            idempotency_key,
            access_token: header(&parts.headers, ACCESS_TOKEN)?,
            principal_token: None,
            body,
        };
        let now = jiff::Timestamp::now().as_second();
        let verified = verifier
            .verify(&request, &self.keys, Intervals::MODULE, now, &self.replay)
            .await
            .map_err(|error| match error {
                CallError::Refused(_) => Refused::Unauthorized,
                CallError::Unavailable => Refused::Unavailable,
            })?;
        let caller = verified.caller();
        let idempotency_key = idempotency_key.map(str::to_owned);
        if verified.is_platform_scope() {
            return Ok(Call {
                tenant: None,
                caller,
                idempotency_key,
            });
        }
        // The rest of M13 (C18): the tenant is ACTIVE and its slug is the claim's.
        let tenant_id = verified
            .tenant_id()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or(Refused::Unauthorized)?;
        let tenant = self
            .core
            .tenant(tenant_id, platform.core_timeout())
            .await
            .map_err(|_| Refused::Unavailable)?
            .ok_or(Refused::Unauthorized)?;
        if tenant.status != "ACTIVE" || Some(tenant.slug.as_str()) != verified.tenant_slug() {
            return Err(Refused::Unauthorized);
        }
        Ok(Call {
            tenant: Some(tenant),
            caller,
            idempotency_key,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
